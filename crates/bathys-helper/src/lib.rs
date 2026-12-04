// SPDX-License-Identifier: GPL-2.0-or-later
//! The reviewed action types (SPEC §12) and the root-owned path check, shared by `bathys-helper`
//! and hostd, which checks each action's `params` at install and sends the approval key.

pub mod files;
pub mod types;
