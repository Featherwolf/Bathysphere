// SPDX-License-Identifier: GPL-2.0-or-later
//! Chrome DevTools Protocol plumbing for the L2 shim and L3 points (SPEC §4 "Shim", §7).
//!
//! - [`flag`]: Steam's `.cef-enable-remote-debugging` flag file (status / enable / disable, with a
//!   record of whether Bathysphere created it).
//! - [`list_targets`] / [`TargetMatcher`]: the HTTP `/json` target list and the rule Decky Loader
//!   uses to pick Steam's `SharedJSContext` target.
//! - [`CdpSession`]: an async WebSocket client with `Runtime.evaluate` and event subscription.
//! - [`Injector`]: keeps scripts injected into the `SharedJSContext` across reloads and Steam
//!   restarts, and reports its status through a `tokio::sync::watch` channel.
//!
//! Everything here is tokio-based and cancellation-safe at the call level (dropping a future
//! abandons that call only).

pub mod flag;
mod http;
pub mod injector;
pub mod session;
pub mod target;

use std::fmt;
use std::time::Duration;

use serde::Serialize;

pub use injector::{InjectScript, Injector, InjectorConfig, InjectorHandle, InjectorState, InjectorStatus};
pub use session::{CdpEvent, CdpSession, EvaluateOptions, RemoteObject};
pub use target::{find_target, list_targets, TargetInfo, TargetMatcher};

/// Steam's default DevTools port.
pub const DEFAULT_CDP_PORT: u16 = 8080;

/// Default timeout for one HTTP request or protocol call.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

/// Where the DevTools HTTP endpoint listens.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct CdpEndpoint {
    /// Host (default `127.0.0.1`).
    pub host: String,
    /// Port (default 8080).
    pub port: u16,
}

impl Default for CdpEndpoint {
    fn default() -> Self {
        Self { host: "127.0.0.1".into(), port: DEFAULT_CDP_PORT }
    }
}

impl CdpEndpoint {
    /// `127.0.0.1:<port>`.
    pub fn localhost(port: u16) -> Self {
        Self { host: "127.0.0.1".into(), port }
    }

    /// `http://host:port/json`.
    pub fn json_url(&self) -> String {
        format!("http://{}:{}/json", self.host, self.port)
    }
}

impl fmt::Display for CdpEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.host, self.port)
    }
}

/// A JavaScript exception reported by `Runtime.evaluate` (`exceptionDetails`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JsException {
    /// `exceptionDetails.text`, e.g. `Uncaught` or `Uncaught (in promise)`.
    pub text: String,
    /// `exception.description`, usually `Error: message` plus the stack.
    pub description: Option<String>,
    /// `exception.value` for thrown non-Error values (when serializable).
    pub value: Option<serde_json::Value>,
    /// 0-based line.
    pub line: u32,
    /// 0-based column.
    pub column: u32,
    /// Script URL, if known.
    pub url: Option<String>,
}

impl JsException {
    /// Build from a CDP `ExceptionDetails` object.
    pub fn from_details(d: &serde_json::Value) -> Self {
        let exc = d.get("exception");
        JsException {
            text: d.get("text").and_then(|v| v.as_str()).unwrap_or("exception").to_owned(),
            description: exc.and_then(|e| e.get("description")).and_then(|v| v.as_str()).map(str::to_owned),
            value: exc.and_then(|e| e.get("value")).cloned(),
            line: d.get("lineNumber").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
            column: d.get("columnNumber").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
            url: d.get("url").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(str::to_owned),
        }
    }

    /// The most useful one-line message: the first line of the description, else the value,
    /// else the text.
    pub fn message(&self) -> String {
        if let Some(d) = &self.description {
            return d.lines().next().unwrap_or(d).to_owned();
        }
        if let Some(v) = &self.value {
            return format!("{} {v}", self.text);
        }
        self.text.clone()
    }
}

impl fmt::Display for JsException {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (line {}, column {})", self.message(), self.line + 1, self.column + 1)
    }
}

/// CDP client errors.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum CdpError {
    /// The HTTP endpoint could not be reached (Steam not running, or the port is closed).
    #[error("cannot reach DevTools at {endpoint}: {message}")]
    Unreachable {
        /// `host:port`.
        endpoint: String,
        /// The connect/read error.
        message: String,
    },
    /// The HTTP endpoint answered with a non-200 status.
    #[error("DevTools HTTP status {status} for {url}")]
    HttpStatus {
        /// Request URL.
        url: String,
        /// Status code.
        status: u16,
    },
    /// A response could not be understood.
    #[error("invalid DevTools response: {0}")]
    InvalidResponse(String),
    /// WebSocket connect or transport error.
    #[error("DevTools WebSocket error: {0}")]
    WebSocket(String),
    /// The protocol returned an error object.
    #[error("DevTools protocol error {code}: {message}")]
    Protocol {
        /// Error code.
        code: i64,
        /// Message.
        message: String,
        /// Optional `data`.
        data: Option<String>,
    },
    /// The evaluated script threw.
    #[error("JavaScript exception: {0}")]
    Exception(JsException),
    /// No answer in time.
    #[error("timed out: {0}")]
    Timeout(String),
    /// The WebSocket is closed.
    #[error("DevTools connection closed")]
    Disconnected,
    /// The target has no `webSocketDebuggerUrl`.
    #[error("target {0} has no WebSocket debugger URL")]
    NoWebSocketUrl(String),
}
