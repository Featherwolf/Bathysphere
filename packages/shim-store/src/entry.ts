// SPDX-License-Identifier: GPL-2.0-or-later
// The bundle entry. scripts/build.mjs wraps the bundle so that shim-store.js is one classic-script expression,
// `(function (binding, nonce) { …; return start(binding, nonce); })("<binding>", "<nonce>")`, whose completion value
// is the handler object {receive(m), stop()} (SPEC §7.4). hostd replaces the two placeholders.
import { startStore, type Handler } from "./store";

export function start(binding: string, nonce: string): Handler {
  return startStore(binding, nonce);
}
