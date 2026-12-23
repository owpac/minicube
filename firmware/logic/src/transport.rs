//! Text of the transport errors of the HTTP client.
//!
//! An error of `esp_http_client` gives only a general code, for example
//! `ESP_ERR_HTTP_CONNECT`. This code covers a DNS error, a refused
//! connection, a time limit and a TLS error. After the error, ESP-IDF
//! keeps the details of the transport: the error of esp-tls, the error
//! of mbedTLS, the flags of the certificate check and the errno of the
//! socket. The firmware reads them, and this module makes the text of
//! the log.

use std::time::Duration;

/// Details of the last transport error of a connection. A value of 0
/// is "no value".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TransportError {
    /// Error of esp-tls (an `esp_err_t`), for example `0x8006`.
    pub tls_error: i32,
    /// Name of `tls_error`, for example
    /// `ESP_ERR_ESP_TLS_CONNECTION_TIMEOUT`.
    pub tls_error_name: &'static str,
    /// Error of mbedTLS. esp-tls keeps it without its minus sign.
    pub mbedtls_error: i32,
    /// Flags of the certificate check of mbedTLS.
    pub certificate_flags: u32,
    /// errno of the socket, with the values of newlib.
    pub errno: i32,
}

/// Text of an error of the HTTP client for the log: the error, the time
/// of the call, then the details of the transport that are not 0.
///
/// For example `ESP_ERR_HTTP_CONNECT after 15004 ms, esp-tls 0x8006
/// ESP_ERR_ESP_TLS_CONNECTION_TIMEOUT`.
pub fn error_text(error: &str, elapsed: Duration, transport: &TransportError) -> String {
    let mut parts = vec![format!("{error} after {} ms", elapsed.as_millis())];
    if transport.tls_error != 0 {
        parts.push(format!(
            "esp-tls 0x{:X} {}",
            transport.tls_error, transport.tls_error_name
        ));
    }
    if transport.mbedtls_error != 0 {
        parts.push(format!(
            "mbedtls -0x{:04X}",
            transport.mbedtls_error.unsigned_abs()
        ));
    }
    if transport.certificate_flags != 0 {
        parts.push(format!(
            "certificate flags 0x{:X}",
            transport.certificate_flags
        ));
    }
    if transport.errno > 0 {
        parts.push(match errno_name(transport.errno) {
            Some(name) => format!("errno {} {name}", transport.errno),
            None => format!("errno {}", transport.errno),
        });
    }
    parts.join(", ")
}

/// Name of an errno of newlib (`sys/errno.h` of the toolchain
/// esp-14.2.0), for the errors of a socket. These values are not the
/// values of Linux: for example, `ETIMEDOUT` is 116.
pub fn errno_name(errno: i32) -> Option<&'static str> {
    let name = match errno {
        5 => "EIO",
        11 => "EAGAIN",
        12 => "ENOMEM",
        23 => "ENFILE",
        32 => "EPIPE",
        104 => "ECONNRESET",
        105 => "ENOBUFS",
        111 => "ECONNREFUSED",
        112 => "EADDRINUSE",
        113 => "ECONNABORTED",
        114 => "ENETUNREACH",
        115 => "ENETDOWN",
        116 => "ETIMEDOUT",
        117 => "EHOSTDOWN",
        118 => "EHOSTUNREACH",
        119 => "EINPROGRESS",
        128 => "ENOTCONN",
        _ => return None,
    };
    Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_without_details_gives_only_the_time() {
        let text = error_text(
            "ESP_ERR_HTTP_CONNECT",
            Duration::from_millis(15_004),
            &TransportError::default(),
        );
        assert_eq!(text, "ESP_ERR_HTTP_CONNECT after 15004 ms");
    }

    #[test]
    fn a_time_limit_gives_the_error_of_esp_tls() {
        let transport = TransportError {
            tls_error: 0x8006,
            tls_error_name: "ESP_ERR_ESP_TLS_CONNECTION_TIMEOUT",
            ..TransportError::default()
        };
        let text = error_text(
            "ESP_ERR_HTTP_CONNECT",
            Duration::from_millis(15_004),
            &transport,
        );
        assert_eq!(
            text,
            "ESP_ERR_HTTP_CONNECT after 15004 ms, esp-tls 0x8006 \
             ESP_ERR_ESP_TLS_CONNECTION_TIMEOUT"
        );
    }

    #[test]
    fn a_refused_connection_gives_the_errno_of_the_socket() {
        let transport = TransportError {
            tls_error: 0x8004,
            tls_error_name: "ESP_ERR_ESP_TLS_FAILED_CONNECT_TO_HOST",
            errno: 111,
            ..TransportError::default()
        };
        let text = error_text(
            "ESP_ERR_HTTP_CONNECT",
            Duration::from_millis(35),
            &transport,
        );
        assert_eq!(
            text,
            "ESP_ERR_HTTP_CONNECT after 35 ms, esp-tls 0x8004 \
             ESP_ERR_ESP_TLS_FAILED_CONNECT_TO_HOST, errno 111 ECONNREFUSED"
        );
    }

    #[test]
    fn a_tls_error_gives_the_code_of_mbedtls_and_the_certificate_flags() {
        let transport = TransportError {
            tls_error: 0x801A,
            tls_error_name: "ESP_ERR_MBEDTLS_SSL_HANDSHAKE_FAILED",
            mbedtls_error: 0x2700,
            certificate_flags: 0x8,
            ..TransportError::default()
        };
        let text = error_text(
            "ESP_ERR_HTTP_CONNECT",
            Duration::from_millis(812),
            &transport,
        );
        assert_eq!(
            text,
            "ESP_ERR_HTTP_CONNECT after 812 ms, esp-tls 0x801A \
             ESP_ERR_MBEDTLS_SSL_HANDSHAKE_FAILED, mbedtls -0x2700, certificate flags 0x8"
        );
    }

    #[test]
    fn the_code_of_mbedtls_has_a_minus_sign_with_and_without_its_sign() {
        let positive = TransportError {
            mbedtls_error: 0x50,
            ..TransportError::default()
        };
        let negative = TransportError {
            mbedtls_error: -0x50,
            ..positive
        };
        for transport in [positive, negative] {
            assert_eq!(
                error_text("error", Duration::ZERO, &transport),
                "error after 0 ms, mbedtls -0x0050"
            );
        }
    }

    #[test]
    fn an_unknown_or_negative_errno() {
        let unknown = TransportError {
            errno: 200,
            ..TransportError::default()
        };
        assert_eq!(
            error_text("error", Duration::ZERO, &unknown),
            "error after 0 ms, errno 200"
        );
        // esp_http_client_get_errno gives -1 without a transport.
        let negative = TransportError {
            errno: -1,
            ..TransportError::default()
        };
        assert_eq!(
            error_text("error", Duration::ZERO, &negative),
            "error after 0 ms"
        );
    }

    #[test]
    fn the_errno_names_have_the_values_of_newlib() {
        assert_eq!(errno_name(116), Some("ETIMEDOUT"));
        assert_eq!(errno_name(118), Some("EHOSTUNREACH"));
        assert_eq!(errno_name(110), None);
    }
}
