// SPDX-License-Identifier: MIT
// Copyright (c) 2026 The Bathysphere contributors. From @bathysphere/codemod (MIT).
// localStorage -> host.storage (permission storage; one key, "decky.localStorage", ≤ 512 KiB).
import { host } from "@bathysphere/sdk";
import { features } from "../compat";

const KEY = "decky.localStorage";

features.storage = {
  async load() {
    const v = await host.storage.get(KEY);
    if (typeof v !== "object" || v === null || Array.isArray(v)) return {};
    const out: Record<string, string> = {};
    for (const [k, x] of Object.entries(v)) if (typeof x === "string") out[k] = x;
    return out;
  },
  async save(data) {
    await host.storage.set(KEY, data);
  },
};
