// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// The bundle entry (scripts/build.mjs wraps it): `start(nonce, boot)` with the values hostd
// embedded, returning a status string (hostd evaluates shim-l3.js by value).
import { startL3 } from "./l3";

export function start(nonce: unknown, boot: unknown): string {
  try {
    return startL3(nonce, boot).status;
  } catch {
    return "inert: failed to start";
  }
}
