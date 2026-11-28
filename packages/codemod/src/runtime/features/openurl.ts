// SPDX-License-Identifier: MIT
// Copyright (c) 2026 The Bathysphere contributors. From @bathysphere/codemod (MIT).
// Navigation.NavigateToExternalWeb / window.open -> host.ui.openUrl (permission ui.openUrl; https only,
// within 2 s of a press, the user confirms, SPEC §5.3).
import { host } from "@bathysphere/sdk";
import { features } from "../compat";

features.openUrl = (url) => host.ui.openUrl(url);
