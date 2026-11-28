// SPDX-License-Identifier: MIT
// Copyright (c) 2026 The Bathysphere contributors. From @bathysphere/codemod (MIT).
// Read-only SteamClient methods on the plugin-callable allowlist -> host.steam.call (permission steam.shim
// plus the entry's own permission; L2, SPEC §7.2).
import { host, type Json } from "@bathysphere/sdk";
import { features } from "../compat";

features.steam = { ...features.steam, call: (method, args) => host.steam.call(method, ...(args as Json[])) };
