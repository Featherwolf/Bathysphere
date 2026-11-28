// SPDX-License-Identifier: MIT
//! Shared Bathysphere protocol types.
//!
//! This crate is the Rust side of the contract in `docs/spec/SPEC.md`. Every other host crate
//! (hostd, sandbox, runtime, store, overlay, CLI) speaks through these types so that the wire
//! formats stay in one place:
//!
//! | module | spec | what |
//! |---|---|---|
//! | [`paths`] | §2 | where every file, socket and directory lives (`BATHYS_HOME` for tests) |
//! | [`manifest`] | §3.2, §3.3 | `manifest.json` v1 types, full validation with field paths, permissions |
//! | [`layers`] | §0, §3.3, §3.4 | layers L0–L3, robustness labels, surface status |
//! | [`caps`] | §3.3, §5.2, §5.3 | broker method → permission and layer, rate limits, events |
//! | [`rpc`] | §5.2, §5.3 | runtime stdio protocol messages, error codes, line codec, broker params and results |
//! | [`launch_options`] | §3.2, §5.3 | the launch-options parser and rewriter hostd uses |
//! | [`ui`] | §6 | UI tree validation (authored and delivered), rich text, typed [`ui::Node`] trees |
//! | [`callable`] | §7, §7.2 | the plugin-callable allowlist, the L2 contract, `steam.call`/`steam.store.get` checks |
//! | [`shim`] | §7.1 | the shim's CDP transport: target matching, shim ops and host pushes |
//! | [`api`] | §8 | hostd WebSocket API: requests, responses, pushes, typed op params/results, settings |
//! | [`store`] | §9.1, §9.2 | catalog index, revocations, TUF target custom metadata, staged rollout |
//! | [`hardware`] | §4, §11 | Phase H knobs, owners, permissions, confirms, `hardware.changed` reasons |
//! | [`doctor`] | §10, §10.1 | tester checklist, doctor report, `doctor.*` shapes |
//! | [`rules`] | §3.2, §6 | shared text, hostname, URL and path rules (Unicode tables generated) |
//! | [`strict`] | §5.2, §8.2 | strict decoding helpers: object-only params, null rules, safe integers |
//!
//! The JSON Schemas in `schemas/` mirror the validators here; `tests/schemas.rs` checks that the
//! Rust validators and the schemas agree on every shared fixture.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod api;
pub mod callable;
pub mod caps;
mod confusable_tables;
pub mod doctor;
pub mod hardware;
pub mod launch_options;
pub mod layers;
pub mod manifest;
pub mod paths;
pub mod rpc;
pub mod rules;
pub mod shim;
pub mod store;
pub mod strict;
pub mod ui;
mod unicode_tables;

pub use layers::{Layer, LayerSet, Robustness, SurfaceStatus};
pub use manifest::{Manifest, ManifestError, Permission, PluginId, SurfaceKind};
pub use paths::Paths;
pub use rpc::{ErrorCode, HostToRuntime, RuntimeToHost};

/// Version of the host API that plugins target with the manifest's `api` range (§3.2).
pub const HOST_API_VERSION: semver::Version = semver::Version::new(1, 1, 0);

/// [`HOST_API_VERSION`] as a string, as sent in `init.api` (§5.2) and `hello` results (§8.2).
pub const HOST_API_VERSION_STR: &str = "1.1.0";

/// Names this crate defines whose SPEC.md wording is still waiting for the spec editor. The
/// tests that compare this crate's lists with SPEC.md skip them; each entry is removed when its
/// wording lands.
#[cfg(test)]
pub(crate) const AWAITING_SPEC: &[&str] = &[
    // §7.2 host-internal list (the L2 contract's suspend/resume registrations).
    "User.RegisterForPrepareForSystemSuspendProgress",
    "User.RegisterForResumeSuspendedGamesProgress",
    // §7.1 host-internal shim event.
    "gamePage.closed",
    // §8.2 op and §7.1 shim op.
    "copy.done",
    // §8.2 push.
    "consent.resolved",
    // §3.2 admin words of the extended instruction rule.
    "sudoedit",
    "kdesu",
    "kdesudo",
    "gksu",
    "gksudo",
    // §3.2 homeRead and systemRead deny-list additions.
    ".config/syncthing",
    ".local/state/syncthing",
    ".config/gcloud",
    ".config/Nextcloud",
    ".config/Slack",
    ".config/Signal",
    ".config/Element",
    ".local/share/heroic",
    "/etc/machine-id",
    "/var/lib/dbus/machine-id",
    "/var/lib/AccountsService",
    "/run/NetworkManager",
    "/run/media",
];

/// Is `name` in [`AWAITING_SPEC`]?
#[cfg(test)]
pub(crate) fn awaiting_spec(name: &str) -> bool {
    AWAITING_SPEC.contains(&name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_api_version_string_matches() {
        assert_eq!(HOST_API_VERSION.to_string(), HOST_API_VERSION_STR);
    }

    #[test]
    fn spec_names_this_version() {
        let spec = include_str!("../../../docs/spec/SPEC.md");
        assert!(spec.starts_with("# Bathysphere build specification v1.1"));
        assert!(spec.contains(&format!("host API `{HOST_API_VERSION_STR}`")));
        assert!(spec.contains(&format!("\"api\":\"{HOST_API_VERSION_STR}\"")));
    }
}
