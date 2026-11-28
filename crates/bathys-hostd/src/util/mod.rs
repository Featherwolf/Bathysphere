// SPDX-License-Identifier: GPL-2.0-or-later
//! Small shared helpers (architect-owned): atomic file writes and owned directories
//! ([`fs`]), the capped log file ([`logfile`]), randomness ([`random`]) and the systemd
//! readiness protocol ([`notify`]).

pub mod fs;
pub mod logfile;
pub mod notify;
pub mod random;
