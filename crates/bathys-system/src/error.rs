// SPDX-License-Identifier: GPL-2.0-or-later
//! Error type shared by every module of this crate.
//!
//! Each variant maps onto one of the broker error codes of SPEC §5.2 through
//! [`Error::code`], so `bathys-hostd` can turn any failure into a runtime
//! `result` without matching on variants itself.

use std::io;

/// Result alias used throughout the crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Everything that can go wrong when talking to the hardware and session services.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The feature is not available on this device (missing D-Bus interface, no
    /// gamescope, protocol global absent, ...). Maps to `ENOTSUP`.
    #[error("not supported on this device: {0}")]
    Unsupported(String),

    /// The request was rejected before reaching the device, typically because a
    /// value is outside the bounds the device reports. Maps to `EINVAL`.
    #[error("invalid argument: {0}")]
    InvalidArgument(String),

    /// The service refused the caller (polkit, D-Bus policy, steamos-manager's
    /// in-game sender check). Maps to `EPERM`.
    #[error("permission denied: {0}")]
    PermissionDenied(String),

    /// polkit did not authorize hostd for a service it holds state with
    /// (power-profiles-daemon or tuned-ppd `HoldProfile`): the feature is not available to
    /// hostd, as SPEC §5.3 asks, and health reports it (`ppd: "unauthorized"`). Maps to
    /// `ENOTSUP`. Callers match the variant, never the message.
    #[error("not authorized: {0}")]
    NotAuthorized(String),

    /// A service did not answer in time. Maps to `ETIMEDOUT`.
    #[error("timed out: {0}")]
    Timeout(String),

    /// The backend refused the change for now: another writer or lease holder, a read-back
    /// mismatch ("not applied"), a session that is not active, a locked constraint
    /// (SPEC §5.3 hardware methods, §11.5 error table). Maps to `EBUSY`.
    #[error("busy: {0}")]
    Busy(String),

    /// The backend's own rate limit (Hw1 `LimitsExceeded`). Maps to `ERATE`.
    #[error("rate limited: {0}")]
    RateLimited(String),

    /// A D-Bus level failure that is none of the above. Maps to `EINTERNAL`.
    #[error("D-Bus error: {0}")]
    DBus(String),

    /// An X11 protocol or connection failure. Maps to `EINTERNAL`.
    #[error("X11 error: {0}")]
    X11(String),

    /// A Wayland protocol or connection failure. Maps to `EINTERNAL`.
    #[error("Wayland error: {0}")]
    Wayland(String),

    /// Local I/O failure (reading sysfs, opening a LUT, ...). Maps to `EINTERNAL`.
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

impl Error {
    /// The SPEC §5.2 error code for this error (`ENOTSUP`, `EINVAL`, `EPERM`,
    /// `ETIMEDOUT`, `EBUSY`, `ERATE` or `EINTERNAL`).
    pub fn code(&self) -> &'static str {
        match self {
            Error::Unsupported(_) | Error::NotAuthorized(_) => "ENOTSUP",
            Error::InvalidArgument(_) => "EINVAL",
            Error::PermissionDenied(_) => "EPERM",
            Error::Timeout(_) => "ETIMEDOUT",
            Error::Busy(_) => "EBUSY",
            Error::RateLimited(_) => "ERATE",
            Error::DBus(_) | Error::X11(_) | Error::Wayland(_) | Error::Io(_) => "EINTERNAL",
        }
    }

    /// `true` for [`Error::Unsupported`] (not for [`Error::NotAuthorized`], which has the same
    /// code but says why).
    pub fn is_unsupported(&self) -> bool {
        matches!(self, Error::Unsupported(_))
    }

    /// `true` for [`Error::NotAuthorized`].
    pub fn is_not_authorized(&self) -> bool {
        matches!(self, Error::NotAuthorized(_))
    }

    pub(crate) fn unsupported(msg: impl Into<String>) -> Self {
        Error::Unsupported(msg.into())
    }

    pub(crate) fn invalid(msg: impl Into<String>) -> Self {
        Error::InvalidArgument(msg.into())
    }

    pub(crate) fn busy(msg: impl Into<String>) -> Self {
        Error::Busy(msg.into())
    }
}

/// D-Bus error names that mean "this object/interface/property is not there".
const MISSING_NAMES: &[&str] = &[
    "org.freedesktop.DBus.Error.UnknownInterface",
    "org.freedesktop.DBus.Error.UnknownProperty",
    "org.freedesktop.DBus.Error.UnknownObject",
    "org.freedesktop.DBus.Error.UnknownMethod",
    "org.freedesktop.DBus.Error.ServiceUnknown",
    "org.freedesktop.DBus.Error.NameHasNoOwner",
];

/// Prefix of the bus daemon's activation failures (`Spawn.ChildExited`, `Spawn.ExecFailed`, ...).
const ACTIVATION_FAILED_PREFIX: &str = "org.freedesktop.DBus.Error.Spawn.";

/// D-Bus error names that mean "you may not do this".
const DENIED_NAMES: &[&str] = &[
    "org.freedesktop.DBus.Error.AccessDenied",
    "org.freedesktop.DBus.Error.AuthFailed",
    "org.freedesktop.DBus.Error.InteractiveAuthorizationRequired",
];

impl From<zbus::Error> for Error {
    fn from(err: zbus::Error) -> Self {
        match &err {
            zbus::Error::MethodError(name, msg, _) => {
                let name = name.as_str();
                let detail = msg.clone().unwrap_or_default();
                classify_dbus_error(name, &detail)
                    .unwrap_or_else(|| Error::DBus(format!("{name}: {detail}")))
            }
            zbus::Error::FDO(fdo) => Error::from((**fdo).clone()),
            zbus::Error::InterfaceNotFound => Error::unsupported("D-Bus interface not found"),
            zbus::Error::InputOutput(io) => Error::DBus(format!("I/O: {io}")),
            _ => Error::DBus(err.to_string()),
        }
    }
}

impl From<zbus::fdo::Error> for Error {
    fn from(err: zbus::fdo::Error) -> Self {
        use zbus::DBusError;
        let name = err.name();
        let detail = err.description().unwrap_or_default().to_string();
        classify_dbus_error(name.as_str(), &detail)
            .unwrap_or_else(|| Error::DBus(format!("{}: {}", name.as_str(), detail)))
    }
}

/// Map well-known D-Bus error names (and the "not authorized" texts some services
/// use with a generic `Failed`) onto our variants.
fn classify_dbus_error(name: &str, detail: &str) -> Option<Error> {
    // `Spawn.*`: the name is bus-activatable but activation failed (unit masked, binary
    // missing), which for a feature probe means "not available".
    if MISSING_NAMES.contains(&name) || name.starts_with(ACTIVATION_FAILED_PREFIX) {
        return Some(Error::Unsupported(format!("{name}: {detail}")));
    }
    if DENIED_NAMES.contains(&name) {
        return Some(Error::PermissionDenied(format!("{name}: {detail}")));
    }
    if name == "org.freedesktop.DBus.Error.InvalidArgs" {
        return Some(Error::InvalidArgument(detail.to_string()));
    }
    if name == "org.freedesktop.DBus.Error.Timeout" || name == "org.freedesktop.DBus.Error.NoReply"
    {
        return Some(Error::Timeout(format!("{name}: {detail}")));
    }
    // InputPlumber reports polkit refusals as `Failed("Not authorized for <action>")`.
    if detail.starts_with("Not authorized") || detail.starts_with("Authentication required") {
        return Some(Error::PermissionDenied(detail.to_string()));
    }
    None
}

impl From<x11rb::errors::ConnectionError> for Error {
    fn from(err: x11rb::errors::ConnectionError) -> Self {
        Error::X11(err.to_string())
    }
}

impl From<x11rb::errors::ConnectError> for Error {
    fn from(err: x11rb::errors::ConnectError) -> Self {
        Error::X11(err.to_string())
    }
}

impl From<x11rb::errors::ReplyError> for Error {
    fn from(err: x11rb::errors::ReplyError) -> Self {
        Error::X11(err.to_string())
    }
}

impl From<x11rb::errors::ReplyOrIdError> for Error {
    fn from(err: x11rb::errors::ReplyOrIdError) -> Self {
        Error::X11(err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_follow_spec() {
        assert_eq!(Error::unsupported("x").code(), "ENOTSUP");
        assert_eq!(Error::invalid("x").code(), "EINVAL");
        assert_eq!(Error::PermissionDenied("x".into()).code(), "EPERM");
        assert_eq!(Error::Timeout("x".into()).code(), "ETIMEDOUT");
        assert_eq!(Error::DBus("x".into()).code(), "EINTERNAL");
        assert_eq!(Error::busy("x").code(), "EBUSY");
        assert_eq!(Error::RateLimited("x".into()).code(), "ERATE");
        let e = Error::NotAuthorized("x".into());
        assert_eq!(e.code(), "ENOTSUP");
        assert!(e.is_not_authorized() && !e.is_unsupported());
    }

    #[test]
    fn dbus_names_are_classified() {
        let e = Error::from(zbus::fdo::Error::UnknownInterface("TdpLimit1".into()));
        assert!(e.is_unsupported());
        let e = Error::from(zbus::fdo::Error::UnknownProperty("TdpLimit".into()));
        assert!(e.is_unsupported());
        let e = Error::from(zbus::fdo::Error::SpawnChildExited("unit masked".into()));
        assert!(e.is_unsupported(), "{e}");
        let e = Error::from(zbus::fdo::Error::AccessDenied("no".into()));
        assert_eq!(e.code(), "EPERM");
        let e = Error::from(zbus::fdo::Error::Failed(
            "Not authorized for org.shadowblip.Input.CompositeDevice.SetInterceptMode".into(),
        ));
        assert_eq!(e.code(), "EPERM");
        let e = Error::from(zbus::fdo::Error::Failed("boom".into()));
        assert_eq!(e.code(), "EINTERNAL");
    }
}
