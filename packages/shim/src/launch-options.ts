// SPDX-License-Identifier: GPL-2.0-or-later
// Launch options for hostd's typed broker methods (SPEC §5.3 steam.apps.launchOptions.*, §7.2
// host-internal list). The shim reads or writes them only when hostd sends shim.internal; it never
// decides anything about their content (hostd parses, rewrites and reads back).
//
// The read registers Apps.RegisterForAppDetails and takes strLaunchOptions from the first details
// callback, unregistering after that callback or 2 s. The pattern (the callback can fire inside
// the register call, before its handle exists) is adapted from EnhancedGV's identity.ts
// getShortcutLaunch; see NOTICE.
import type { Adapter } from "./adapter";
import { ShimError } from "./errors";
import { member, unregisterer } from "./probe";
import { utf8Length } from "./wire";

export const DETAILS_WAIT_MS = 2000;
/** hostd refuses a launch-options text over 4,096 bytes (§5.3); the shim never writes a longer one. */
export const MAX_LAUNCH_OPTIONS_BYTES = 4096;

export interface Timer {
  setTimeout(fn: () => void, ms: number): unknown;
  clearTimeout(h: unknown): void;
}

/** `launchOptions.get`: `{text}` from the first details callback; ETIMEDOUT after 2 s. */
export function readLaunchOptions(
  adapter: Adapter,
  t: Timer,
  appid: number,
  track: (cancel: () => void) => () => void,
): Promise<{ text: string }> {
  return new Promise((resolve, reject) => {
    let done = false;
    let handle: unknown;
    let timer: unknown = null;
    const unregister = (): void => {
      if (handle !== undefined) unregisterer(handle)();
    };
    const finish = (err: ShimError | null, text?: string): void => {
      if (done) return;
      done = true;
      if (timer !== null) t.clearTimeout(timer);
      untrack();
      unregister();
      if (err !== null) reject(err);
      else resolve({ text: text ?? "" });
    };
    const untrack = track(() => finish(new ShimError("EINTERNAL", "the shim was replaced")));
    timer = t.setTimeout(() => finish(new ShimError("ETIMEDOUT", "Steam sent no app details within 2 s")), DETAILS_WAIT_MS);
    const onDetails = (details: unknown): void => {
      const s = member(details, "strLaunchOptions");
      if (typeof s === "string") finish(null, s);
      else finish(new ShimError("EINTERNAL", "Steam's app details carry no launch options"));
    };
    try {
      handle = adapter.call("Apps.RegisterForAppDetails", appid, (d: unknown) => {
        try {
          onDetails(d);
        } catch {
          finish(new ShimError("EINTERNAL", "reading app details failed"));
        }
      });
    } catch (e) {
      finish(e instanceof ShimError ? e : new ShimError("EINTERNAL", "Steam threw"));
      return;
    }
    // The callback may have fired inside the register call, before `handle` was set.
    if (done) unregister();
  });
}

/** `launchOptions.set`: the shim's only write; `{}` once Steam accepted the call. */
export function writeLaunchOptions(adapter: Adapter, appid: number, text: string): Record<string, never> {
  if (utf8Length(text) > MAX_LAUNCH_OPTIONS_BYTES) throw new ShimError("EINVAL", "launch options over 4,096 bytes");
  adapter.call("Apps.SetAppLaunchOptions", appid, text);
  return {};
}
