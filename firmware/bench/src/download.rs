//! HTTP client for the test files, and the download speed test.
//!
//! The test files come from an HTTP server on the local network, for
//! example `python3 -m http.server` on a computer.

use std::fmt::Write as _;
use std::io;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use esp_idf_svc::http::Method;
use esp_idf_svc::http::client::{Configuration, EspHttpConnection};

use crate::memory::{self, INTERNAL_RESERVE, Probe};
use crate::stats::{milliseconds, summary};
use crate::worker::let_idle_tasks_run;

/// Time limit of each network operation of the HTTP client.
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
/// Buffer of esp_http_client for the request and the response headers.
const CLIENT_BUFFER_SIZE: usize = 1024;
/// Size of each read from the HTTP client.
pub const READ_SIZE: usize = 4096;

/// Response of a `GET` request, before the body.
pub struct Response {
    connection: EspHttpConnection,
    /// Value of the `Content-Length` header.
    pub length: Option<usize>,
}

/// Sends a `GET` request, and reads the status and the headers.
pub fn get(url: &str) -> Result<Response> {
    let mut connection = EspHttpConnection::new(&Configuration {
        buffer_size: Some(CLIENT_BUFFER_SIZE),
        timeout: Some(HTTP_TIMEOUT),
        ..Default::default()
    })?;
    connection
        .initiate_request(Method::Get, url, &[])
        .with_context(|| format!("GET {url}"))?;
    connection
        .initiate_response()
        .with_context(|| format!("GET {url}: no response"))?;
    let status = connection.status();
    ensure!(status == 200, "GET {url}: status {status}");
    let length = connection
        .header("Content-Length")
        .and_then(|value| value.parse().ok());
    Ok(Response { connection, length })
}

impl Response {
    /// Reads the next bytes of the body. Gives 0 at the end of the body.
    pub fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        Ok(self.connection.read(buffer)?)
    }
}

/// Body of a response as a byte stream, for the decoders. It counts
/// the time that the decoders wait for the network.
pub struct Stream {
    response: Response,
    pub wait: Duration,
    pub bytes: usize,
}

impl Stream {
    pub fn new(response: Response) -> Self {
        Self {
            response,
            wait: Duration::ZERO,
            bytes: 0,
        }
    }
}

impl Stream {
    /// Gives an error if the body stopped before its `Content-Length`.
    pub fn ensure_complete(&self) -> Result<()> {
        if let Some(length) = self.response.length {
            ensure!(
                self.bytes == length,
                "the body stopped after {} bytes of {length}",
                self.bytes
            );
        }
        Ok(())
    }
}

impl io::Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let start = Instant::now();
        let count = self
            .response
            .connection
            .read(buffer)
            .map_err(io::Error::other)?;
        self.wait += start.elapsed();
        self.bytes += count;
        Ok(count)
    }
}

/// A file in RAM, and the time of its download.
pub struct Download {
    pub data: Vec<u8>,
    pub time: Duration,
}

impl Download {
    pub fn line(&self) -> String {
        format!(
            "File: {} bytes, download {:.0} ms\n",
            self.data.len(),
            milliseconds(self.time)
        )
    }
}

/// Downloads a file into RAM: PSRAM if the device has a PSRAM and the
/// file is larger than 16 KiB, internal RAM if not.
///
/// `decoder_memory` is the RAM that the decoder needs after the
/// download. The function keeps it free, with the reserve for Wi-Fi.
pub fn to_memory(
    url: &str,
    max_size: usize,
    decoder_memory: usize,
    probe: &mut Probe,
) -> Result<Download> {
    let start = Instant::now();
    let mut response = get(url)?;
    let length = response
        .length
        .context("the server did not give a Content-Length")?;
    ensure!(
        length <= max_size,
        "the file has {length} bytes, the limit is {max_size} bytes"
    );
    ensure!(
        memory::can_hold(length, INTERNAL_RESERVE + decoder_memory),
        "the file has {length} bytes: the free RAM is not sufficient for the file \
         and the decoder ({decoder_memory} bytes)"
    );
    let mut data = memory::buffer(length, 0u8)?;
    probe.sample();
    let mut received = 0;
    while received < length {
        let end = length.min(received + READ_SIZE);
        let count = response.read(&mut data[received..end])?;
        ensure!(count > 0, "the body stopped after {received} bytes");
        received += count;
    }
    probe.sample();
    Ok(Download {
        data,
        time: start.elapsed(),
    })
}

/// Downloads a file `count` times, and gives the speed of each run.
///
/// The time starts before the request and stops after the last byte.
/// With `keep`, the test also keeps the file in RAM.
pub fn measure(url: &str, count: usize, read_size: usize, keep: bool) -> Result<String> {
    let mut probe = Probe::start();
    let mut buffer = memory::buffer(read_size, 0u8)?;

    let mut text = String::from("Test: download\n");
    let _ = writeln!(text, "URL: {url}");
    let _ = writeln!(
        text,
        "Read size: {read_size} bytes, keep in RAM: {}",
        if keep { "yes" } else { "no" }
    );
    text.push_str(&memory::wifi_line());

    let mut speeds = Vec::with_capacity(count);
    let mut header_times = Vec::with_capacity(count);
    for run in 1..=count {
        let start = Instant::now();
        let mut response = get(url)?;
        let header_time = start.elapsed();
        let mut kept = Vec::new();
        if keep {
            let length = response
                .length
                .context("the server did not give a Content-Length")?;
            ensure!(
                memory::can_hold(length, INTERNAL_RESERVE),
                "the file has {length} bytes: the free RAM is not sufficient"
            );
            kept.try_reserve_exact(length)?;
        }
        let mut bytes = 0;
        loop {
            let count = response.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            if keep {
                ensure!(
                    kept.len() + count <= kept.capacity(),
                    "the body is longer than its Content-Length"
                );
                kept.extend_from_slice(&buffer[..count]);
            }
            bytes += count;
        }
        let time = start.elapsed();
        probe.sample();
        if let Some(length) = response.length {
            ensure!(
                bytes == length,
                "run {run}: {bytes} bytes, but the Content-Length is {length}"
            );
        }
        let speed = bytes as f32 / 1024.0 / time.as_secs_f32();
        speeds.push(speed);
        header_times.push(milliseconds(header_time));
        let _ = writeln!(
            text,
            "Run {run}: {bytes} bytes in {:.0} ms, {speed:.0} KiB/s, headers after {:.0} ms",
            milliseconds(time),
            milliseconds(header_time)
        );
        drop(kept);
        drop(response);
        let_idle_tasks_run();
    }
    let _ = writeln!(text, "Speed: {}", summary(&speeds, "KiB/s"));
    let _ = writeln!(
        text,
        "Time to the headers: {}",
        summary(&header_times, "ms")
    );
    text.push_str(&probe.report());
    Ok(text)
}
