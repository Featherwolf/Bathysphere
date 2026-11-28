// SPDX-License-Identifier: GPL-2.0-or-later
// The bundle entry. scripts/build.mjs wraps the bundle so that shim.js is one classic-script
// expression, `(function (binding, nonce) { …; return start(binding, nonce); })("<binding>", "<nonce>")`,
// whose completion value is the handler object (SPEC §7.1). hostd replaces the two placeholders
// with the injection's binding name and nonce before Runtime.evaluate; both stay in that closure.
import { startShim, type Handler } from "./shim";

export function start(binding: string, nonce: string): Handler {
  return startShim(binding, nonce);
}
