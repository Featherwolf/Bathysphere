// SPDX-License-Identifier: MIT
// Copyright (c) 2026 The Bathysphere contributors. From @bathysphere/codemod (MIT).
// Decky's toaster.toast -> host.toasts.show (permission notifications; 1/s, 10/min, SPEC §5.3).
import { host } from "@bathysphere/sdk";
import { features } from "../compat";

features.toast = (t) => host.toasts.show(t);
