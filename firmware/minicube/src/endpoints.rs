//! Local HTTP endpoints of the minicube firmware.
//!
//! Each `POST` endpoint needs `confirm=yes`. The endpoints have no
//! token yet: a later Beads task adds it, in `guarded` only. Use the
//! firmware only on a network that you trust.
//!
//! An endpoint changes nothing in the drivers: it sends a command to
//! the main loop. Exceptions: `/validate` and `/ota` call the OTA
//! functions of ESP-IDF.

use std::sync::mpsc::Sender;

use anyhow::Result;
use esp_idf_svc::http::Method;
use esp_idf_svc::http::server::EspHttpServer;
use esp_idf_svc::io::Write;
use minicube_device::http::{self, HttpRequest, send_text};
use minicube_device::ota::{self, State};
use minicube_device::system;
use minicube_logic::form;
use minicube_logic::settings;

use crate::APP;
use crate::state::{self, ClientCommand, Command, ScreenKind, Shared};

/// Largest body of `POST /config`.
const MAX_FORM_BYTES: usize = 1024;
const CONFIRMATION_HELP: &str = "Add confirm=yes to the URL or to the form to do this action.\n";

/// Form of the setup access point. It posts the fields to `/config`.
const SETUP_PAGE: &str = r#"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>minicube setup</title>
<style>body{font-family:sans-serif;max-width:28em;margin:1em auto;padding:0 1em}
label{display:block;margin-top:1em}input{width:100%;padding:.4em;box-sizing:border-box}
button{margin-top:1.5em;padding:.6em 1.2em}</style></head>
<body><h1>minicube setup</h1>
<p>The device tries the new Wi-Fi network without a restart. If the connection is correct, it keeps the new settings. Then read the result on <a href="/">the report</a>.</p>
<form method="post" action="/config">
<input type="hidden" name="confirm" value="yes">
<label>Wi-Fi network (SSID)<input name="wifi_ssid" maxlength="32" required></label>
<label>Wi-Fi password<input name="wifi_password" type="password" maxlength="64"></label>
<label>Server URL, for example https://marbre.example.net<input name="server_url" type="url" value="{server_url}" required></label>
<button type="submit">Save</button>
</form></body></html>
"#;

pub fn register(
    server: &mut EspHttpServer<'static>,
    shared: &Shared,
    commands: &Sender<Command>,
) -> Result<()> {
    let report_state = shared.clone();
    server.fn_handler("/", Method::Get, move |request| {
        state::record_stack(&report_state, "httpd");
        let text = system::report(APP) + &state::lock(&report_state).report();
        send_text(request, 200, &text)
    })?;

    let setup_state = shared.clone();
    server.fn_handler("/setup", Method::Get, move |request| {
        // The form keeps the current server: a change of the Wi-Fi
        // network only does not change the server.
        let server_url = state::lock(&setup_state)
            .settings
            .as_ref()
            .map(|settings| settings.server_url.clone())
            .unwrap_or_else(|| settings::DEFAULT_SERVER_URL.to_owned());
        let page = SETUP_PAGE.replace("{server_url}", &escape_html(&server_url));
        let headers = [("Content-Type", "text/html; charset=utf-8")];
        request
            .into_response(200, None, &headers)?
            .write_all(page.as_bytes())?;
        anyhow::Ok(())
    })?;

    let config_state = shared.clone();
    let config_commands = commands.clone();
    server.fn_handler("/config", Method::Post, move |mut request| {
        let body = match read_form(&mut request) {
            Ok(body) => body,
            Err(message) => return send_text(request, 400, &format!("Error: {message}\n")),
        };
        let query = form::query(request.uri()).to_owned();
        let text = if query.is_empty() {
            body
        } else if body.is_empty() {
            query
        } else {
            format!("{query}&{body}")
        };
        let is_confirmed =
            form::parse(&text).is_some_and(|pairs| form::value(&pairs, "confirm") == Some("yes"));
        if !is_confirmed {
            return send_text(request, 400, CONFIRMATION_HELP);
        }
        let result = {
            let mut status = state::lock(&config_state);
            let current = status.settings.clone();
            match current {
                None => Err("the settings are not loaded yet".to_owned()),
                Some(current) => settings::apply_form(&current, &text, &[]).inspect(|(next, _)| {
                    status.settings = Some(next.clone());
                }),
            }
        };
        match result {
            Ok((next, changes)) if changes.any() => {
                let _ = config_commands.send(Command::Settings(Box::new(next)));
                send_text(
                    request,
                    202,
                    "The device applies the change. A change of the Wi-Fi network can take \
                     30 s. Read GET / for the result.\n",
                )
            }
            Ok(_) => send_text(request, 200, "No change.\n"),
            Err(message) => send_text(request, 400, &format!("Error: {message}\n")),
        }
    })?;

    let validate_commands = commands.clone();
    guarded(
        server,
        "/validate",
        move |request| match ota::running_state() {
            Ok(State::PendingVerify) => match ota::mark_valid() {
                Ok(()) => {
                    let _ = validate_commands.send(Command::Validated);
                    send_text(
                        request,
                        200,
                        "The application is valid. The bootloader does not go back to the \
                         previous application any more. The next versions validate \
                         themselves after their checks.\n",
                    )
                }
                Err(error) => send_text(request, 500, &format!("Error: {error:#}\n")),
            },
            Ok(other) => {
                let _ = validate_commands.send(Command::Validated);
                send_text(
                    request,
                    200,
                    &format!(
                        "The OTA state is {}: no validation is necessary.\n",
                        other.text()
                    ),
                )
            }
            Err(error) => send_text(request, 500, &format!("Error: {error:#}\n")),
        },
    )?;

    guarded(server, "/ota", |request| {
        if matches!(ota::running_state(), Ok(State::PendingVerify)) {
            return send_text(
                request,
                409,
                "The application is not valid yet (pending verify): ESP-IDF refuses an OTA \
                 update in this state. Send POST /validate?confirm=yes first, or restart \
                 with POST /reboot?confirm=yes&rollback=yes and use the /update page of \
                 the previous firmware.\n",
            );
        }
        http::install(request)
    })?;

    guarded(server, "/reboot", |request| {
        let is_pending = matches!(ota::running_state(), Ok(State::PendingVerify));
        let rollback = form::parse(form::query(request.uri()))
            .is_some_and(|pairs| form::value(&pairs, "rollback") == Some("yes"));
        if is_pending && !rollback {
            return send_text(
                request,
                409,
                "The application is not valid yet (pending verify): after a restart, the \
                 bootloader starts the previous application. Add rollback=yes to do this \
                 restart.\n",
            );
        }
        http::reboot(request)
    })?;

    guarded(server, "/boot-official", http::boot_official)?;

    let client_commands = commands.clone();
    guarded(server, "/client", move |request| {
        let pairs = form::parse(form::query(request.uri())).unwrap_or_default();
        let mut sent = Vec::new();
        for (name, value) in &pairs {
            let command = match (name.as_str(), value.as_str()) {
                ("step", "display") => ClientCommand::Display,
                ("step", "image") => ClientCommand::Image,
                ("run", "1") => ClientCommand::Run,
                ("run", "0") => ClientCommand::Pause,
                ("keep_decoder", "1") => ClientCommand::KeepDecoder(true),
                ("keep_decoder", "0") => ClientCommand::KeepDecoder(false),
                ("confirm", _) => continue,
                _ => {
                    return send_text(
                        request,
                        400,
                        &format!(
                            "Error: unknown parameter {name}={value}. Use step=display, \
                             step=image, run=0|1 or keep_decoder=0|1.\n"
                        ),
                    );
                }
            };
            sent.push(command);
        }
        // The decoder setting comes before a step.
        sent.sort_by_key(|command| !matches!(command, ClientCommand::KeepDecoder(_)));
        for command in &sent {
            let _ = client_commands.send(Command::Client(*command));
        }
        send_text(
            request,
            202,
            &format!("Commands: {sent:?}. Read GET / for the result.\n"),
        )
    })?;

    let screen_commands = commands.clone();
    guarded(server, "/screen", move |request| {
        let pairs = form::parse(form::query(request.uri())).unwrap_or_default();
        match form::value(&pairs, "name").and_then(ScreenKind::from_name) {
            Some(kind) => {
                let _ = screen_commands.send(Command::Screen(kind));
                send_text(request, 202, &format!("Screen: {}.\n", kind.name()))
            }
            None => send_text(
                request,
                400,
                "Error: name must be server, clock or status.\n",
            ),
        }
    })?;

    let refresh_commands = commands.clone();
    guarded(server, "/refresh", move |request| {
        let _ = refresh_commands.send(Command::Refresh);
        send_text(request, 202, "The device sends /api/display now.\n")
    })?;

    let cache_commands = commands.clone();
    guarded(server, "/cache", move |request| {
        let pairs = form::parse(form::query(request.uri())).unwrap_or_default();
        if form::value(&pairs, "clear") == Some("yes") {
            let _ = cache_commands.send(Command::ClearCache);
            send_text(
                request,
                202,
                "The device removes the GIF files of the cache. Read GET / for the result.\n",
            )
        } else {
            send_text(request, 400, "Error: add clear=yes to the URL.\n")
        }
    })?;

    let access_point_commands = commands.clone();
    guarded(server, "/setup-ap", move |request| {
        let pairs = form::parse(form::query(request.uri())).unwrap_or_default();
        match form::value(&pairs, "open") {
            Some(value @ ("0" | "1")) => {
                let _ = access_point_commands.send(Command::SetupAccessPoint(value == "1"));
                send_text(request, 202, "Read GET / for the setup access point.\n")
            }
            _ => send_text(request, 400, "Error: open must be 0 or 1.\n"),
        }
    })?;

    Ok(())
}

/// Adds a `POST` endpoint that runs only with `confirm=yes` in the
/// query. A later version adds the device token here.
fn guarded(
    server: &mut EspHttpServer<'static>,
    uri: &str,
    action: impl Fn(HttpRequest) -> Result<()> + Send + 'static,
) -> Result<()> {
    server.fn_handler(uri, Method::Post, move |request| {
        http::confirmed(request, &action)
    })?;
    Ok(())
}

/// Text for an HTML attribute value.
fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Reads the body of a form, up to `MAX_FORM_BYTES`.
fn read_form(request: &mut HttpRequest) -> Result<String, String> {
    let mut body = Vec::new();
    let mut buffer = [0u8; 256];
    loop {
        let count = request
            .read(&mut buffer)
            .map_err(|error| format!("the body does not read: {error}"))?;
        if count == 0 {
            break;
        }
        if body.len() + count > MAX_FORM_BYTES {
            return Err(format!("the form has more than {MAX_FORM_BYTES} bytes"));
        }
        body.extend_from_slice(&buffer[..count]);
    }
    String::from_utf8(body).map_err(|_| "the form is not UTF-8 text".to_owned())
}
