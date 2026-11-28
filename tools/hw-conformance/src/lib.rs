// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: MIT

//! The Hw1 provider conformance suite (SPEC §10, §11.7): a fake ONEXPLAYER 3 sysfs tree
//! whose writes follow the kernel's store semantics, a private system bus with fake logind,
//! power-profiles-daemon, PowerStation and systemd, a steamos-manager relay client, and the
//! checks. See README.md.

pub mod bus;
pub mod checks;
pub mod fakes;
pub mod kernel;
pub mod schema;
pub mod supervise;
pub mod uid0;
pub mod world;
