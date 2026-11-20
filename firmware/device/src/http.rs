//! HTTP server on port 80.

use anyhow::Result;
use esp_idf_svc::http::Method;
use esp_idf_svc::http::server::{Configuration, EspHttpConnection, EspHttpServer, Request};
use esp_idf_svc::io::Write;

use crate::system::App;
use crate::{flash, ota, system};

/// The handlers format text and call the OTA functions of ESP-IDF.
const STACK_SIZE: usize = 12 * 1024;
const CONFIRMATION_HELP: &str = "Add ?confirm=yes to the URL to do this action.\n";

pub type HttpRequest<'a, 'b> = Request<&'a mut EspHttpConnection<'b>>;

/// Starts the server with the endpoints that all the applications have:
/// `/`, `/partitions.bin`, `/flash`, `/boot-official`, `/ota` and
/// `/reboot`.
///
/// `details` gives the text that the application adds to the report of
/// `GET /`. The application can add its own endpoints to the server.
pub fn start(
    app: App,
    details: impl Fn() -> String + Send + 'static,
) -> Result<EspHttpServer<'static>> {
    let mut server = server()?;
    server.fn_handler("/", Method::Get, move |request| {
        send_text(request, 200, &(system::report(app) + &details()))
    })?;
    server.fn_handler("/boot-official", Method::Post, |request| {
        confirmed(request, boot_official)
    })?;
    server.fn_handler("/ota", Method::Post, |request| confirmed(request, install))?;
    server.fn_handler("/reboot", Method::Post, |request| {
        confirmed(request, reboot)
    })?;
    flash::register(&server)?;
    Ok(server)
}

/// Starts a server without endpoints. The application adds its own
/// endpoints, and can use the handlers of this module.
pub fn server() -> Result<EspHttpServer<'static>> {
    Ok(EspHttpServer::new(&Configuration {
        stack_size: STACK_SIZE,
        ..Default::default()
    })?)
}

/// Value of a parameter in the query string of a URI.
///
/// The function does not decode percent sequences: the parameters of
/// this server are numbers and the word `yes`.
pub fn query_value<'a>(uri: &'a str, name: &str) -> Option<&'a str> {
    let (_, query) = uri.split_once('?')?;
    query
        .split('&')
        .filter_map(|parameter| parameter.split_once('='))
        .find_map(|(key, value)| (key == name).then_some(value))
}

/// Answers with a plain text body.
pub fn send_text(request: HttpRequest, status: u16, text: &str) -> Result<()> {
    let headers = [("Content-Type", "text/plain; charset=utf-8")];
    request
        .into_response(status, None, &headers)?
        .write_all(text.as_bytes())?;
    Ok(())
}

/// Runs an action only if the URI has `confirm=yes`. If not, answers
/// 400 and does nothing.
pub fn confirmed(
    request: HttpRequest,
    action: impl FnOnce(HttpRequest) -> Result<()>,
) -> Result<()> {
    if query_value(request.uri(), "confirm") == Some("yes") {
        action(request)
    } else {
        send_text(request, 400, CONFIRMATION_HELP)
    }
}

/// Answers with the result of an action that changes the boot
/// partition. If the action was correct, asks for a restart.
fn send_boot_result(request: HttpRequest, result: Result<String>) -> Result<()> {
    match result {
        Ok(label) => {
            let text = format!("Boot partition: {label}. The device restarts.\n");
            send_text(request, 200, &text)?;
            system::request_restart();
            Ok(())
        }
        Err(error) => send_text(request, 500, &format!("Error: {error:#}\n")),
    }
}

/// `POST /boot-official`: selects the other application partition.
pub fn boot_official(request: HttpRequest) -> Result<()> {
    send_boot_result(request, ota::select_other_app())
}

/// `POST /ota`: writes the request body to the other application
/// partition, then selects it.
pub fn install(mut request: HttpRequest) -> Result<()> {
    let length = request
        .header("Content-Length")
        .and_then(|value| value.parse::<usize>().ok());
    let Some(length) = length else {
        return send_text(request, 411, "A Content-Length header is necessary.\n");
    };
    let result = ota::install(length, |buffer| Ok(request.read(buffer)?));
    send_boot_result(request, result)
}

/// `POST /reboot`: answers, then asks for a restart.
pub fn reboot(request: HttpRequest) -> Result<()> {
    send_text(request, 200, "The device restarts.\n")?;
    system::request_restart();
    Ok(())
}
