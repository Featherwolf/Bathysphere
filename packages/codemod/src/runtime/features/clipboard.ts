// SPDX-License-Identifier: MIT
// Copyright (c) 2026 The Bathysphere contributors. From @bathysphere/codemod (MIT).
// navigator.clipboard.writeText -> host.clipboard.write (permission clipboard.write; within 2 s of a press).
import { host } from "@bathysphere/sdk";
import { features } from "../compat";

features.clipboard = (text) => host.clipboard.write(text);
