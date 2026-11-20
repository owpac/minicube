//! HTTP endpoints of the tests.
//!
//! Each test is a `GET` endpoint that gives its results as text. The
//! HTTP server has one task: during a test, the other requests wait.
//! If a test does not complete in the time limit, the endpoint answers
//! 504 and the test continues in the worker thread. A new test during
//! this time gets the status 503.

use std::ops::RangeInclusive;

use anyhow::Result;
use esp_idf_svc::http::Method;
use esp_idf_svc::http::server::EspHttpServer;
use esp_idf_svc::sys::{self, esp};
use minicube_device::http::{HttpRequest, confirmed, query_value, send_text};

use crate::animation::{self, Source};
use crate::download::{self, READ_SIZE};
use crate::worker::{Job, Refusal, Worker};
use crate::{memory, panel, still};

/// Gives the job of a test from the query of its URI.
type Parser = fn(&str) -> Result<Job, String>;

pub fn register(server: &mut EspHttpServer<'static>, worker: &Worker) -> Result<()> {
    add(server, worker, "/bench/download", download_job)?;
    add(server, worker, "/bench/display", display_job)?;
    add(server, worker, "/bench/jpeg", jpeg_job)?;
    add(server, worker, "/bench/png", png_job)?;
    add(server, worker, "/bench/gif", gif_job)?;
    add(server, worker, "/bench/mjpeg", mjpeg_job)?;
    server.fn_handler("/wifi", Method::Post, |request| {
        confirmed(request, set_power_save)
    })?;
    Ok(())
}

fn add(
    server: &mut EspHttpServer<'static>,
    worker: &Worker,
    uri: &str,
    parse: Parser,
) -> Result<()> {
    let worker = worker.clone();
    server.fn_handler(uri, Method::Get, move |request: HttpRequest| {
        let job = match parse(request.uri()) {
            Ok(job) => job,
            Err(message) => return send_text(request, 400, &format!("Error: {message}\n")),
        };
        match worker.run(job) {
            Ok(Ok(text)) => send_text(request, 200, &text),
            Ok(Err(error)) => send_text(request, 500, &format!("Error: {error:#}\n")),
            Err(Refusal::Busy) => send_text(request, 503, "Error: another test runs.\n"),
            Err(Refusal::Timeout) => send_text(
                request,
                504,
                "Error: the test did not complete in the time limit. It continues.\n",
            ),
        }
    })?;
    Ok(())
}

/// `GET /bench/download?url=<url>&count=<1-20>&read=<512-32768>&keep=<0|1>`
fn download_job(uri: &str) -> Result<Job, String> {
    let url = file_url(uri)?;
    let count = number(uri, "count", 5, 1..=20)?;
    let read_size = number(uri, "read", READ_SIZE, 512..=32768)?;
    let keep = number(uri, "keep", 0, 0..=1)? == 1;
    Ok(Box::new(move |_| {
        download::measure(&url, count, read_size, keep)
    }))
}

/// `GET /bench/display?count=<1-200>`
fn display_job(uri: &str) -> Result<Job, String> {
    let count = number(uri, "count", 20, 1..=200)?;
    Ok(Box::new(move |bench| {
        panel::measure(bench.screen()?, count)
    }))
}

/// `GET /bench/jpeg?url=<url>&count=<1-50>`
fn jpeg_job(uri: &str) -> Result<Job, String> {
    let url = file_url(uri)?;
    let count = number(uri, "count", 10, 1..=50)?;
    Ok(Box::new(move |bench| still::jpeg(bench, &url, count)))
}

/// `GET /bench/png?url=<url>&source=<memory|stream>&count=<1-50>`
fn png_job(uri: &str) -> Result<Job, String> {
    let url = file_url(uri)?;
    let source = source(uri)?;
    let count = number(uri, "count", 10, 1..=50)?;
    Ok(Box::new(move |bench| {
        still::png(bench, &url, source, count)
    }))
}

/// `GET /bench/gif?url=<url>&source=<memory|stream>&loops=<1-10>`
fn gif_job(uri: &str) -> Result<Job, String> {
    let url = file_url(uri)?;
    let source = source(uri)?;
    let loops = number(uri, "loops", 2, 1..=10)?;
    Ok(Box::new(move |bench| {
        animation::gif(bench, &url, source, loops)
    }))
}

/// `GET /bench/mjpeg?url=<url>&source=<memory|stream>&loops=<1-10>`
fn mjpeg_job(uri: &str) -> Result<Job, String> {
    let url = file_url(uri)?;
    let source = source(uri)?;
    let loops = number(uri, "loops", 2, 1..=10)?;
    Ok(Box::new(move |bench| {
        animation::mjpeg(bench, &url, source, loops)
    }))
}

/// `POST /wifi?confirm=yes&power-save=<none|min|max>`: power save
/// mode of the Wi-Fi station. The ESP-IDF default is `min`.
fn set_power_save(request: HttpRequest) -> Result<()> {
    let mode = match query_value(request.uri(), "power-save") {
        Some("none") => sys::wifi_ps_type_t_WIFI_PS_NONE,
        Some("min") => sys::wifi_ps_type_t_WIFI_PS_MIN_MODEM,
        Some("max") => sys::wifi_ps_type_t_WIFI_PS_MAX_MODEM,
        _ => {
            return send_text(
                request,
                400,
                "Error: power-save must be none, min or max.\n",
            );
        }
    };
    // SAFETY: the Wi-Fi driver started before the HTTP server.
    esp!(unsafe { sys::esp_wifi_set_ps(mode) })?;
    send_text(request, 200, &memory::wifi_line())
}

/// The URL of a test file. The URL is not percent-encoded: it cannot
/// contain `&`.
fn file_url(uri: &str) -> Result<String, String> {
    let url = query_value(uri, "url").ok_or("the parameter url is necessary")?;
    if !url.starts_with("http://") {
        return Err(format!("url must start with http://, not {url:?}"));
    }
    Ok(url.to_owned())
}

fn source(uri: &str) -> Result<Source, String> {
    match query_value(uri, "source") {
        None | Some("memory") => Ok(Source::Memory),
        Some("stream") => Ok(Source::Stream),
        Some(value) => Err(format!("source must be memory or stream, not {value:?}")),
    }
}

/// Value of an optional number parameter.
fn number(
    uri: &str,
    name: &str,
    default: usize,
    limits: RangeInclusive<usize>,
) -> Result<usize, String> {
    let Some(text) = query_value(uri, name) else {
        return Ok(default);
    };
    match text.parse() {
        Ok(value) if limits.contains(&value) => Ok(value),
        _ => Err(format!(
            "{name} must be a number from {} to {}, not {text:?}",
            limits.start(),
            limits.end()
        )),
    }
}
