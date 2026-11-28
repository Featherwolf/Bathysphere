// SPDX-License-Identifier: MIT
// Copyright (c) 2026 The Bathysphere contributors. From @bathysphere/codemod (MIT).
// SteamClient.Apps.RunGame -> host.steam.apps.launch (permission steam.apps.launch; user-initiated, 1 per 30 s).
import { host } from "@bathysphere/sdk";
import { features } from "../compat";

features.steam = { ...features.steam, launch: (appid) => host.steam.apps.launch(appid) };
