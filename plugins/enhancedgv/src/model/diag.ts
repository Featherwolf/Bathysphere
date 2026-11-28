// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/** What the Troubleshooting rows show: the last store fetch and the last game page's error. */

interface FetchInfo {
  what: string;
  startedAt: number;
  settledAt: number;
  ok: boolean;
}

let fetchInfo: FetchInfo | undefined;
let lastError: string | undefined;

export function noteFetchStart(what: string): void {
  fetchInfo = { what, startedAt: Date.now(), settledAt: 0, ok: false };
}

export function noteFetchEnd(what: string, error?: string): void {
  if (fetchInfo?.what === what) fetchInfo = { ...fetchInfo, settledAt: Date.now(), ok: error === undefined };
  lastError = error;
}

export function lastFetchError(): string | undefined {
  return lastError;
}

/** "steam:570 in flight for 3 s", "ok (steam:570) in 1 s", or "idle". */
export function fetchLine(now = Date.now()): string {
  if (!fetchInfo) return "idle";
  if (!fetchInfo.settledAt) return `${fetchInfo.what} in flight for ${Math.round((now - fetchInfo.startedAt) / 1000)} s`;
  const took = Math.round((fetchInfo.settledAt - fetchInfo.startedAt) / 1000);
  return `${fetchInfo.ok ? "ok" : "error"} (${fetchInfo.what}) in ${took} s`;
}
