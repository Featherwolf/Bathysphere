// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * Shape checks for what hostd sends that the whole page keeps in its state (§8.2 `plugins.list`).
 * Every screen reads the plugin list, so an entry the page cannot draw (a field of the wrong type,
 * an enum value it does not know, an own `__proto__` key standing in for a field) is dropped here
 * instead of breaking every screen that touches it. hostd is trusted to send valid data; this is
 * what keeps a hostd bug, a version mismatch or something else answering on its port from wedging
 * the page.
 */
import type { PluginEntry } from "../api/protocol.js";
import { PLUGIN_STATE, ROBUSTNESS, SURFACE_KIND, SURFACE_STATUS } from "./labels.js";

type Obj = Record<string, unknown>;

const own = (o: object, k: string): boolean => Object.prototype.hasOwnProperty.call(o, k);
const isObj = (v: unknown): v is Obj => typeof v === "object" && v !== null && !Array.isArray(v);
const isStr = (v: unknown): v is string => typeof v === "string";
const strs = (v: unknown): v is string[] => Array.isArray(v) && v.every(isStr);
const optStr = (o: Obj, k: string): boolean => !own(o, k) || o[k] === undefined || isStr(o[k]);

/** Contribution lists the screens iterate (each entry an object whose names and titles are text). */
const CONTRIBUTION_LISTS = ["panels", "gamePageSections", "quickAccessTabs", "libraryContextMenu", "commands", "looks"] as const;

function contributesOk(c: unknown): boolean {
  if (!isObj(c)) return false;
  for (const k of CONTRIBUTION_LISTS) {
    if (!own(c, k) || c[k] === undefined) continue;
    const list = c[k];
    if (!Array.isArray(list)) return false;
    for (const e of list) {
      if (!isObj(e) || !isStr(e["id"])) return false;
      for (const f of ["title", "label", "icon", "description"]) if (!optStr(e, f)) return false;
    }
  }
  if (own(c, "background") && c["background"] !== undefined && typeof c["background"] !== "boolean") return false;
  if (own(c, "instructions") && c["instructions"] !== undefined) {
    const list = c["instructions"];
    if (!Array.isArray(list)) return false;
    for (const i of list) {
      if (!isObj(i) || !isStr(i["id"]) || !isStr(i["title"]) || typeof i["admin"] !== "boolean" || !Array.isArray(i["steps"])) return false;
      for (const s of i["steps"] as unknown[]) {
        if (!isObj(s) || !isStr(s["text"])) return false;
        for (const f of ["command", "url", "sha256"]) if (!optStr(s, f)) return false;
        if (own(s, "runsCode") && s["runsCode"] !== undefined && typeof s["runsCode"] !== "boolean") return false;
      }
    }
  }
  return true;
}

/** Why `v` is not a plugin entry this page can draw, or `null` when it is one. */
export function pluginEntryProblem(v: unknown): string | null {
  if (!isObj(v)) return "not an object";
  for (const k of ["id", "name", "version"]) if (!isStr(v[k]) || (k === "id" && (v[k] as string).length === 0)) return `\`${k}\` is not text`;
  if (typeof v["enabled"] !== "boolean") return "`enabled` is not a boolean";
  if (!isStr(v["state"]) || !own(PLUGIN_STATE, v["state"])) return "unknown `state`";
  if (!isStr(v["robustness"]) || !own(ROBUSTNESS, v["robustness"])) return "unknown `robustness`";
  if (v["source"] !== "catalog" && v["source"] !== "file") return "unknown `source`";
  if (!contributesOk(v["contributes"])) return "`contributes` has the wrong shape";
  if (!strs(v["permissions"]) || !strs(v["granted"])) return "`permissions` or `granted` is not a list of names";
  if (!Array.isArray(v["surfaces"])) return "`surfaces` is not a list";
  for (const s of v["surfaces"] as unknown[]) {
    if (!isObj(s) || !isStr(s["id"]) || !isStr(s["title"])) return "a surface has the wrong shape";
    if (!isStr(s["surface"]) || !own(SURFACE_KIND, s["surface"])) return "unknown surface kind";
    if (!isStr(s["status"]) || !own(SURFACE_STATUS, s["status"])) return "unknown surface status";
  }
  if (typeof v["lateReplies"] !== "number" || !Number.isFinite(v["lateReplies"])) return "`lateReplies` is not a number";
  // Each definition names its key, type and label; one the form cannot draw (an unknown type, no
  // default of its type) is left out of the form (settingsForm.ts), not the whole plugin.
  if (own(v, "settings") && v["settings"] !== undefined && !(Array.isArray(v["settings"]) && v["settings"].every((d) => isObj(d) && isStr(d["key"]) && isStr(d["type"]) && isStr(d["label"])))) {
    return "`settings` has the wrong shape";
  }
  if (!optStr(v, "icon")) return "`icon` is not text";
  if (own(v, "shimCallsSuspended") && v["shimCallsSuspended"] !== undefined && typeof v["shimCallsSuspended"] !== "boolean") {
    return "`shimCallsSuspended` is not a boolean";
  }
  return null;
}

/** `health.focusAppid` when it is a Steam app id (§5.2), else `null` (absent: no focus ctx). */
export function focusAppidOf(h: { focusAppid?: unknown } | null | undefined): number | null {
  const f = h?.focusAppid;
  return typeof f === "number" && Number.isInteger(f) && f > 0 && f <= 0xffffffff ? f : null;
}

/** The entries of a `plugins.list` result the page can draw, and how many it dropped. */
export function readPluginEntries(v: unknown): { entries: PluginEntry[]; dropped: number } {
  if (!Array.isArray(v)) return { entries: [], dropped: 1 };
  const entries: PluginEntry[] = [];
  const seen = new Set<string>();
  let dropped = 0;
  for (const e of v) {
    if (pluginEntryProblem(e) === null && !seen.has((e as PluginEntry).id)) {
      seen.add((e as PluginEntry).id);
      entries.push(e as PluginEntry);
    } else dropped++;
  }
  return { entries, dropped };
}
