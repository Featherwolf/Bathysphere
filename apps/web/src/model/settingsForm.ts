// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * The plugin settings form (SPEC §3.2 `settings`, §8.2 `plugin.settings.get/set`).
 *
 * §8.2 gives web clients the values (`plugin.settings.get`) but not the manifest's setting
 * definitions: `plugins.list` carries `contributes` only, and Home and the overlay read the
 * installed manifest from disk. So the form is built from the definitions when a hostd sends them
 * (`PluginEntry.settings`, not in v1.1) and otherwise from the values alone: booleans become
 * toggles, strings text fields, numbers number fields (no range is known; hostd checks the value).
 */
import type { SettingDef } from "../api/protocol.js";
import type { SettingDescriptor } from "@bathysphere/renderer";

export const TEXT_MAX_CHARS = 1024;

export type FieldSpec =
  | { key: string; kind: "toggle"; label: string; value: boolean; inferred: boolean }
  | { key: string; kind: "slider"; label: string; value: number; min: number; max: number; step: number; inferred: false }
  | { key: string; kind: "select"; label: string; value: string; options: { value: string; label: string }[]; inferred: false }
  | { key: string; kind: "text"; label: string; value: string; inferred: boolean }
  | { key: string; kind: "number"; label: string; value: number; inferred: true }
  | { key: string; kind: "readonly"; label: string; value: unknown; inferred: true };

/** `showPlaytime` → "Show playtime", `font_size` → "Font size". */
export function humanize(key: string): string {
  const words = key
    .replace(/_/g, " ")
    .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
    .trim()
    .toLowerCase();
  return words.charAt(0).toUpperCase() + words.slice(1);
}

function isDef(d: unknown): d is SettingDef {
  if (!d || typeof d !== "object") return false;
  const o = d as Record<string, unknown>;
  if (typeof o["key"] !== "string" || typeof o["label"] !== "string") return false;
  switch (o["type"]) {
    case "toggle":
      return true;
    case "text":
      return true;
    case "slider":
      return [o["min"], o["max"], o["step"]].every((n) => typeof n === "number" && Number.isFinite(n)) && (o["step"] as number) > 0;
    case "select":
      return Array.isArray(o["options"]) && (o["options"] as unknown[]).every((x) => !!x && typeof (x as { value?: unknown }).value === "string");
    default:
      return false;
  }
}

/** Fields in manifest order (definitions) or in the values' key order (inferred). */
export function buildFields(values: Record<string, unknown>, defs?: unknown): FieldSpec[] {
  if (Array.isArray(defs) && defs.length > 0 && defs.every(isDef)) {
    return (defs as SettingDef[]).map((d): FieldSpec => {
      const v = values[d.key];
      switch (d.type) {
        case "toggle":
          return { key: d.key, kind: "toggle", label: d.label, value: typeof v === "boolean" ? v : d.default, inferred: false };
        case "slider":
          return {
            key: d.key,
            kind: "slider",
            label: d.label,
            value: typeof v === "number" ? v : d.default,
            min: d.min,
            max: d.max,
            step: d.step,
            inferred: false,
          };
        case "select":
          return {
            key: d.key,
            kind: "select",
            label: d.label,
            value: typeof v === "string" ? v : d.default,
            options: d.options.map((o) => ({ value: o.value, label: o.label })),
            inferred: false,
          };
        case "text":
          return { key: d.key, kind: "text", label: d.label, value: typeof v === "string" ? v : d.default, inferred: false };
      }
    });
  }
  return Object.entries(values).map(([key, v]): FieldSpec => {
    const label = humanize(key);
    if (typeof v === "boolean") return { key, kind: "toggle", label, value: v, inferred: true };
    if (typeof v === "string") return { key, kind: "text", label, value: v, inferred: true };
    if (typeof v === "number" && Number.isFinite(v)) return { key, kind: "number", label, value: v, inferred: true };
    return { key, kind: "readonly", label, value: v, inferred: true };
  });
}

export type Coerced = { ok: true; value: boolean | number | string } | { ok: false; error: string };

/** Turn what the user entered into the setting's JSON value (hostd checks it again). */
export function coerce(f: FieldSpec, raw: string | boolean): Coerced {
  switch (f.kind) {
    case "toggle":
      return typeof raw === "boolean" ? { ok: true, value: raw } : { ok: false, error: "Expected on or off" };
    case "select": {
      const s = String(raw);
      return f.options.some((o) => o.value === s) ? { ok: true, value: s } : { ok: false, error: "Choose one of the options" };
    }
    case "text": {
      const s = String(raw);
      return [...s].length <= TEXT_MAX_CHARS ? { ok: true, value: s } : { ok: false, error: `At most ${TEXT_MAX_CHARS} characters` };
    }
    case "slider":
    case "number": {
      const s = String(raw).trim();
      const n = s === "" ? Number.NaN : Number(s);
      if (!Number.isFinite(n)) return { ok: false, error: "Enter a number" };
      if (f.kind === "slider") {
        if (n < f.min || n > f.max) return { ok: false, error: `Between ${f.min} and ${f.max}` };
        const steps = Math.round((n - f.min) / f.step);
        const snapped = Math.min(f.max, f.min + steps * f.step);
        return { ok: true, value: Number(snapped.toFixed(10)) };
      }
      return { ok: true, value: n };
    }
    case "readonly":
      return { ok: false, error: "This setting cannot be changed here" };
  }
}

/** The renderer's descriptor for a `setting` node (§6.2), when the control can be drawn. */
export function descriptor(f: FieldSpec | undefined): SettingDescriptor | undefined {
  if (!f) return undefined;
  switch (f.kind) {
    case "toggle":
      return { type: "toggle", label: f.label, value: f.value };
    case "slider":
      return { type: "slider", label: f.label, value: f.value, min: f.min, max: f.max, step: f.step };
    case "select":
      return { type: "select", label: f.label, value: f.value, options: f.options };
    case "text":
      return { type: "text", label: f.label, value: f.value };
    default:
      return undefined;
  }
}
