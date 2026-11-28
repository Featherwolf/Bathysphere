// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// The bundle entry (scripts/build.mjs wraps it): shim-l3.js evaluates to `start`, and hostd calls
// `start(this.l3port(), boot)` on the L2 shim's handler; `{status, pack}` comes back by value
// (`pack`: the index in boot.pack of the pack shim-l3 took, or null).
import { startL3 } from "./l3";

export function start(port: unknown, boot: unknown): { status: string; pack: number | null } {
  try {
    const { status, pack } = startL3(port, boot);
    return { status, pack };
  } catch {
    return { status: "inert: failed to start", pack: null };
  }
}
