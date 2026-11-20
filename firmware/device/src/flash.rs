//! Endpoints that send raw flash bytes: `/flash` and `/partitions.bin`.
//!
//! A response of `EspHttpServer` uses the chunked transfer encoding,
//! thus it cannot have a `Content-Length` header. These 2 handlers use
//! the C API of the ESP-IDF HTTP server: they write the response
//! header and the body to the socket.

use std::ffi::{CStr, c_int};

use anyhow::{Context, Result, ensure};
use esp_idf_svc::handle::RawHandle;
use esp_idf_svc::http::server::EspHttpServer;
use esp_idf_svc::sys::{self, EspError, esp};
use log::warn;

use crate::http::query_value;
use crate::system;

const CHUNK_SIZE: usize = 4096;
const PARTITION_TABLE_OFFSET: u32 = 0x8000;
const PARTITION_TABLE_SIZE: u32 = 0xC00;

/// Adds the 2 endpoints to the server.
pub fn register(server: &EspHttpServer) -> Result<(), EspError> {
    register_get(server, c"/flash", send_flash)?;
    register_get(server, c"/partitions.bin", send_partition_table)
}

type Handler = unsafe extern "C" fn(*mut sys::httpd_req_t) -> sys::esp_err_t;

fn register_get(
    server: &EspHttpServer,
    uri: &'static CStr,
    handler: Handler,
) -> Result<(), EspError> {
    let descriptor = sys::httpd_uri_t {
        uri: uri.as_ptr(),
        method: sys::http_method_HTTP_GET,
        handler: Some(handler),
        ..Default::default()
    };
    // SAFETY: the server handle is valid. The server copies the
    // descriptor, and the URI is a static string.
    esp!(unsafe { sys::httpd_register_uri_handler(server.handle(), &descriptor) })
}

/// `GET /flash?offset=<n>&length=<n>`: the flash, or a part of it.
unsafe extern "C" fn send_flash(request: *mut sys::httpd_req_t) -> sys::esp_err_t {
    // SAFETY: the server gives a valid request with a C string URI.
    let uri = unsafe { CStr::from_ptr((*request).uri.as_ptr()) }.to_string_lossy();
    match flash_range(&uri) {
        Ok((offset, length)) => send_range(request, offset, length),
        Err(error) => {
            let message = format!("Error: {error:#}\n");
            // SAFETY: the request is valid. The function copies the text.
            unsafe {
                sys::httpd_resp_set_status(request, c"400 Bad Request".as_ptr());
                sys::httpd_resp_set_type(request, c"text/plain".as_ptr());
                sys::httpd_resp_send(request, message.as_ptr().cast(), message.len() as isize)
            }
        }
    }
}

/// `GET /partitions.bin`: the raw partition table.
unsafe extern "C" fn send_partition_table(request: *mut sys::httpd_req_t) -> sys::esp_err_t {
    send_range(request, PARTITION_TABLE_OFFSET, PARTITION_TABLE_SIZE)
}

/// Offset and length that the query of a `/flash` URI asks for.
///
/// The default range is the full flash. The range must stay in the
/// flash size.
fn flash_range(uri: &str) -> Result<(u32, u32)> {
    let flash_size = system::flash_size().context("cannot read the flash size")?;
    let offset = match query_value(uri, "offset") {
        Some(value) => parse_number(value)?,
        None => 0,
    };
    ensure!(
        offset <= flash_size,
        "the offset {offset} is more than the flash size {flash_size}"
    );
    let length = match query_value(uri, "length") {
        Some(value) => parse_number(value)?,
        None => flash_size - offset,
    };
    ensure!(
        length <= flash_size - offset,
        "the range {offset} + {length} is more than the flash size {flash_size}"
    );
    Ok((offset, length))
}

/// Reads a decimal number, or a hexadecimal number that starts with `0x`.
fn parse_number(value: &str) -> Result<u32> {
    let number = match value.strip_prefix("0x") {
        Some(digits) => u32::from_str_radix(digits, 16),
        None => value.parse(),
    };
    number.with_context(|| format!("incorrect number {value:?}"))
}

/// Sends a flash range as a binary response with a `Content-Length`.
///
/// If an error occurs after the response header, the function returns
/// `ESP_FAIL`: the server closes the socket, and the client finds that
/// the body is too short.
fn send_range(request: *mut sys::httpd_req_t, offset: u32, length: u32) -> sys::esp_err_t {
    let header = format!(
        "HTTP/1.1 200 OK\r\n\
         Content-Type: application/octet-stream\r\n\
         Content-Length: {length}\r\n\r\n"
    );
    let mut buffer = vec![0u8; CHUNK_SIZE];
    let result = send_all(request, header.as_bytes()).and_then(|()| {
        let end = offset + length;
        let mut position = offset;
        while position < end {
            let chunk = &mut buffer[..CHUNK_SIZE.min((end - position) as usize)];
            system::read_flash(position, chunk).context("flash read")?;
            send_all(request, chunk)?;
            position += chunk.len() as u32;
        }
        Ok(())
    });
    match result {
        Ok(()) => sys::ESP_OK,
        Err(error) => {
            warn!("Flash range {offset:#x} + {length:#x}: {error:#}");
            sys::ESP_FAIL
        }
    }
}

/// Writes all the bytes to the socket of the request.
fn send_all(request: *mut sys::httpd_req_t, mut data: &[u8]) -> Result<()> {
    while !data.is_empty() {
        // SAFETY: the request is valid in its handler, and the buffer
        // is valid for `data.len()` bytes.
        let sent: c_int = unsafe { sys::httpd_send(request, data.as_ptr().cast(), data.len()) };
        ensure!(sent > 0, "socket error {sent}");
        data = &data[sent as usize..];
    }
    Ok(())
}
