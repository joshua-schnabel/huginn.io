//! The errors this crate returns.
//!
//! A type of its own rather than `anyhow::Error`: a library that returns
//! `anyhow` leaves its caller nothing to match on, and the binary is where
//! errors become messages (`RUST-05` of the pipeline standard). The texts are
//! the ones the `anyhow` contexts carried, so what an operator reads at
//! startup is unchanged; the cause stays reachable through `source()`, which
//! the binary's `anyhow` report prints as before.
//!
//! Written out by hand instead of with `thiserror`, which this crate does not
//! depend on: one enum is not worth a new entry in its manifest.

use std::fmt;
use std::time::Duration;

/// Why a listener could not be set up, or why the health check failed.
#[derive(Debug)]
pub enum WebError {
    /// The configured bind address is not an IP address.
    InvalidBind {
        /// The setting, as the operator knows it: `ui.bind`, `metrics.bind`, …
        setting: &'static str,
        bind: String,
        source: std::net::AddrParseError,
    },
    /// The address is valid, but the port could not be bound.
    Bind {
        /// The listener, as the operator knows it: `debug UI`, …
        listener: &'static str,
        bind: String,
        port: u16,
        source: std::io::Error,
    },
    /// The health listener did not answer in time.
    HealthTimeout { addr: String, timeout: Duration },
    /// The health listener could not be reached at all.
    HealthUnreachable {
        addr: String,
        source: std::io::Error,
    },
    /// The health listener answered, but not with `200`.
    HealthNotOk { addr: String, status_line: String },
}

impl fmt::Display for WebError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidBind { setting, bind, .. } => {
                write!(f, "{setting} '{bind}' is not a valid IP address")
            }
            Self::Bind {
                listener,
                bind,
                port,
                ..
            } => write!(f, "could not bind the {listener} on {bind}:{port}"),
            Self::HealthTimeout { addr, timeout } => {
                write!(f, "no answer from {addr} within {timeout:?}")
            }
            Self::HealthUnreachable { addr, .. } => {
                write!(f, "could not reach the health listener on {addr}")
            }
            Self::HealthNotOk { addr, status_line } => {
                write!(
                    f,
                    "health listener on {addr} did not answer 200: {status_line}"
                )
            }
        }
    }
}

impl std::error::Error for WebError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidBind { source, .. } => Some(source),
            Self::Bind { source, .. } | Self::HealthUnreachable { source, .. } => Some(source),
            Self::HealthTimeout { .. } | Self::HealthNotOk { .. } => None,
        }
    }
}

/// What this crate's fallible functions return.
pub type Result<T> = std::result::Result<T, WebError>;

/// Bind a TCP listener on `bind`:`port`, naming the setting and the listener
/// in the error. Shared by the health, UI and metrics listeners, which used to
/// spell the same two steps out three times.
pub(crate) async fn bind_listener(
    setting: &'static str,
    listener: &'static str,
    bind: &str,
    port: u16,
) -> Result<tokio::net::TcpListener> {
    let addr: std::net::IpAddr = bind.parse().map_err(|source| WebError::InvalidBind {
        setting,
        bind: bind.to_string(),
        source,
    })?;
    tokio::net::TcpListener::bind((addr, port))
        .await
        .map_err(|source| WebError::Bind {
            listener,
            bind: bind.to_string(),
            port,
            source,
        })
}
