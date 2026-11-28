// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * Plugin log lines. Requests are described by host and path only: query strings can carry a game
 * title, and credentials never appear anywhere but in request headers and bodies.
 */
import { log } from "@bathysphere/sdk";
import { describeUrl } from "./url.js";

export function logFetchFailure(what: string, url: string, message: string): void {
  log.warn(`${what}: ${describeUrl(url)}: ${message}`);
}

export function logWarn(message: string): void {
  log.warn(message);
}
