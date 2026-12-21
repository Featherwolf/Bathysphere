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
//! | [`rpc`] | §5.2, §5.3, §5.5 | runtime and backend stdio messages, error codes, line codec, broker params and results |
//! | [`launch_options`] | §3.2, §5.3 | the launch-options parser and rewriter hostd uses |
//! | [`navigate`] | §5.6 | what a `ui.navigate` path opens: a declared route, a reviewed Steam page, or nothing |
//! | [`ui`] | §6 | UI tree validation (authored and delivered), rich text, typed [`ui::Node`] trees; element trees and plugin CSS ([`ui::elements`], [`ui::css`], §6.8, §6.9) |
//! | [`callable`] | §7, §7.2 | the plugin-callable allowlist, the L2 contract, `steam.call`/`steam.store.get` checks |
//! | [`shim`] | §7.1 | the shim's CDP transport: target matching, shim ops and host pushes |
//! | [`api`] | §8 | hostd WebSocket API: requests, responses, pushes, typed op params/results, settings |
//! | [`consent`] | §4.1 | the consent catalogue (`consent-lines.json`) and prompt lines |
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
pub mod consent;
pub mod doctor;
pub mod hardware;
pub mod launch_options;
pub mod layers;
pub mod manifest;
pub mod navigate;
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
pub const HOST_API_VERSION: semver::Version = semver::Version::new(1, 2, 0);

/// [`HOST_API_VERSION`] as a string, as sent in `init.api` (§5.2) and `hello` results (§8.2).
pub const HOST_API_VERSION_STR: &str = "1.2.0";

/// The revision of the consent words (§4.1) this host shows. A plugin's data that a later revision's words name
/// first needs consent asked by a host of that revision: 1 names, under `steam.apps.read`, hidden and Family games
/// and when each was got (`steam.apps.library`).
pub const CONSENT_WORDS: u32 = 1;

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
        assert!(spec.starts_with("# Bathysphere build specification v1.2"));
        assert!(spec.contains(&format!("host API `{HOST_API_VERSION_STR}`")));
        assert!(spec.contains(&format!("\"api\":\"{HOST_API_VERSION_STR}\"")));
    }
}
