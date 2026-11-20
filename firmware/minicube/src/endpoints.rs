//! HTTP endpoints of this firmware: `/backlight` and `/display`.
//!
//! An endpoint writes the new settings to the state. The main loop
//! applies them at its next cycle.

use anyhow::Result;
use esp_idf_svc::http::Method;
use esp_idf_svc::http::server::EspHttpServer;
use minicube_device::http::{HttpRequest, confirmed, query_value, send_text};

use crate::state::{self, BacklightSettings, DisplaySettings, SharedState, State};

pub fn register(server: &mut EspHttpServer<'static>, state: &SharedState) -> Result<()> {
    add(server, "/backlight", state, |state, uri| {
        state.backlight = backlight_settings(uri, state.backlight)?;
        Ok(())
    })?;
    add(server, "/display", state, |state, uri| {
        state.display = display_settings(uri, state.display)?;
        Ok(())
    })
}

/// Adds a `POST` endpoint that changes the state from the query of
/// its URI. The endpoint needs `confirm=yes`. It answers 400 for
/// incorrect parameters, and the new report of the firmware if not.
fn add(
    server: &mut EspHttpServer<'static>,
    uri: &str,
    state: &SharedState,
    change: fn(&mut State, &str) -> Result<(), String>,
) -> Result<()> {
    let state = state.clone();
    let handler = move |request: HttpRequest| {
        let result = {
            let mut state = state::lock(&state);
            change(&mut state, request.uri()).map(|()| state.report())
        };
        match result {
            Ok(report) => send_text(request, 200, &report),
            Err(message) => send_text(request, 400, &format!("Error: {message}\n")),
        }
    };
    server.fn_handler(uri, Method::Post, move |request| {
        confirmed(request, &handler)
    })?;
    Ok(())
}

/// `POST /backlight?confirm=yes&level=<0-255>&inverted=<0|1>`
fn backlight_settings(uri: &str, current: BacklightSettings) -> Result<BacklightSettings, String> {
    let level = query_value(uri, "level").ok_or("the parameter level is necessary")?;
    Ok(BacklightSettings {
        level: level
            .parse()
            .map_err(|_| format!("level must be a number from 0 to 255, not {level:?}"))?,
        is_inverted: flag(uri, "inverted")?.unwrap_or(current.is_inverted),
    })
}

/// `POST /display?confirm=yes&mirror=<0|1>&invert=<0|1>`
fn display_settings(uri: &str, current: DisplaySettings) -> Result<DisplaySettings, String> {
    Ok(DisplaySettings {
        is_mirrored: flag(uri, "mirror")?.unwrap_or(current.is_mirrored),
        is_inverted: flag(uri, "invert")?.unwrap_or(current.is_inverted),
    })
}

/// Value of an optional parameter that is `0` or `1`.
fn flag(uri: &str, name: &str) -> Result<Option<bool>, String> {
    match query_value(uri, name) {
        None => Ok(None),
        Some("0") => Ok(Some(false)),
        Some("1") => Ok(Some(true)),
        Some(value) => Err(format!("{name} must be 0 or 1, not {value:?}")),
    }
}
