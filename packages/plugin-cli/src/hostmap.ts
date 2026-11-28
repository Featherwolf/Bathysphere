// SPDX-License-Identifier: MIT
/**
 * Which broker method (§5.3) each `host.*` wrapper of `@bathysphere/sdk` calls. Most wrappers are
 * named after their method (`host.storage.get` → `storage.get`); the table lists the others.
 * `test/hostmap.test.ts` calls every leaf of the real SDK's `host` object against a recording
 * bridge and checks this table, so it cannot drift from the SDK.
 */

/** Wrapper path (after `host.`) → broker method, for wrappers not named after their method. */
export const HOST_ALIASES: Readonly<Record<string, string>> = {
  "plugin.asset.readBytes": "plugin.asset.read",
  "plugin.asset.json": "plugin.asset.read",
  "events.on": "events.subscribe",
  "events.once": "events.subscribe",
  "fs.readBytes": "fs.read",
  "fs.append": "fs.write",
  "fs.home.readBytes": "fs.home.read",
  "fs.system.readBytes": "fs.system.read",
  "steam.gamefiles.readBytes": "steam.gamefiles.read",
};

/** Wrappers whose first argument names the broker method (`host.call("storage.get", …)`). */
export const RAW_CALLS: ReadonlySet<string> = new Set(["call"]);

/** Wrappers whose first argument is an event name (each event has its own permission, §5.2). */
export const EVENT_WRAPPERS: ReadonlySet<string> = new Set(["events.on", "events.once"]);

/**
 * The broker method for a `host.` member path (e.g. `steam.apps.list`), trying the longest prefix
 * first so `host.storage.get.bind(x)` still counts as `storage.get`. `undefined` when the path is
 * no wrapper (or the raw `call`).
 */
export function methodForHostPath(path: string, methods: ReadonlySet<string>): string | undefined {
  const segs = path.split(".");
  for (let n = segs.length; n > 0; n--) {
    const p = segs.slice(0, n).join(".");
    const alias = HOST_ALIASES[p];
    if (alias) return alias;
    if (methods.has(p)) return p;
  }
  return undefined;
}
