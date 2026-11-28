// SPDX-License-Identifier: GPL-2.0-or-later
//! Bathysphere media worker (SPEC §5.1 "Media worker" and "Media framing").
//!
//! hostd never decodes a plugin-supplied image itself. It hands the bytes to a sandbox of the
//! same kind as a plugin's (bwrap or NoBwrap, Landlock, seccomp, a cgroup scope where systemd
//! allows one) running `bathys-sandbox --media` with media.wasm, and gets back a PNG or lossy
//! WebP carrying nothing but pixels. This crate holds both halves:
//!
//! - [`frame`]: the §5.1 media framing, shared by everything below.
//! - [`codec`] (feature `codec`): the decode/re-encode pipeline. The `bathys-media` program built
//!   from it for `wasm32-wasip1` is media.wasm: one run reads one frame from stdin and writes one
//!   result to stdout. bathys-sandbox gives every frame a fresh instance (new Store, new linear
//!   memory, at most 192 MiB and 2 s), so no state survives between images and a decoder bug,
//!   panic, trap or timeout costs only that image (status 2).
//! - [`client`] (feature `client`, native only): what hostd links. A [`client::MediaWorker`]
//!   starts the worker on demand through `bathys_sandbox::spawn_with`, sends one frame at a time,
//!   enforces a host-side deadline, checks every result, restarts the worker after a crash, and
//!   stops it after 60 s idle (§2).

pub mod frame;

#[cfg(feature = "codec")]
pub mod codec;

#[cfg(all(feature = "client", not(target_arch = "wasm32")))]
pub mod client;
