// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * The plugin settings form (SPEC §3.2 `settings`, §8.2 `plugins.list` `settings`,
 * `plugin.settings.get/set`).
 *
 * The form is generated from the installed manifest's setting definitions, which `plugins.list`
 * carries (labels, types, select options, slider min/max/step), in manifest order. The values come
 * from `plugin.settings.get` (hostd fills in defaults); a value that is missing or that the
 * definition does not accept shows the definition's `default`, as Home and the CLI do. A plugin
 * without `settings` has none. Values hostd sends for keys no definition names are not drawn.
 */
import type { SettingDef } from "../api/protocol.js";
import type { SettingDescriptor } from "@bathysphere/renderer";

/** §3.2: a text setting's value is at most 1,024 characters (`MAX_TEXT_SETTING_CHARS`). */
export const TEXT_MAX_CHARS = 1024;

export type FieldSpec =
  | { key: string; kind: "toggle"; label: string; value: boolean; default: boolean }
  | { key: string; kind: "slider"; label: string; value: number; min: number; max: number; step: number; default: number }
  | { key: string; kind: "select"; label: string; value: string; options: { value: string; label: string }[]; default: string }
  | { key: string; kind: "text"; label: string; value: string; default: string };

const isObj = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const own = (o: object, k: string): boolean => Object.prototype.hasOwnProperty.call(o, k);
const finite = (n: unknown): n is number => typeof n === "number" && Number.isFinite(n);

/** Is `d` a §3.2 setting definition this page can draw (with a default of its type)? */
export function isSettingDef(d: unknown): d is SettingDef {
  if (!isObj(d)) return false;
  for (const k of ["key", "type", "label", "default"]) if (!own(d, k)) return false;
  if (typeof d["key"] !== "string" || d["key"].length === 0 || typeof d["label"] !== "string") return false;
  switch (d["type"]) {
    case "toggle":
      return typeof d["default"] === "boolean";
    case "text":
      return typeof d["default"] === "string";
    case "slider": {
      const [min, max, step, def] = [d["min"], d["max"], d["step"], d["default"]];
      return finite(min) && finite(max) && finite(step) && finite(def) && step > 0 && min < max;
    }
    case "select": {
      const opts = d["options"];
      return (
        Array.isArray(opts) &&
        opts.length > 0 &&
        opts.every((o) => isObj(o) && typeof o["value"] === "string" && typeof o["label"] === "string") &&
        typeof d["default"] === "string"
      );
    }
    default:
      return false;
  }
}

/** Is `v` a value `d` accepts (the same rule as hostd's `check_value`, length aside)? */
function accepts(d: SettingDef, v: unknown): boolean {
  switch (d.type) {
    case "toggle":
      return typeof v === "boolean";
    case "slider":
      return finite(v) && v >= d.min && v <= d.max;
    case "select":
      return typeof v === "string" && d.options.some((o) => o.value === v);
    case "text":
      return typeof v === "string";
  }
}

/**
 * The form's fields, in manifest order: each definition with its current value, or its `default`
 * when `values` has none it accepts. Definitions this page cannot draw are left out.
 */
export function buildFields(values: Record<string, unknown>, defs: readonly unknown[] | undefined): FieldSpec[] {
  const out: FieldSpec[] = [];
  const seen = new Set<string>();
  for (const raw of defs ?? []) {
    if (!isSettingDef(raw) || seen.has(raw.key)) continue;
    seen.add(raw.key);
    const d = raw;
    const v = own(values, d.key) ? values[d.key] : undefined;
    const cur = accepts(d, v) ? v : d.default;
    switch (d.type) {
      case "toggle":
        out.push({ key: d.key, kind: "toggle", label: d.label, value: cur as boolean, default: d.default });
        break;
      case "slider":
        out.push({ key: d.key, kind: "slider", label: d.label, value: cur as number, min: d.min, max: d.max, step: d.step, default: d.default });
        break;
      case "select":
        out.push({
          key: d.key,
          kind: "select",
          label: d.label,
          value: cur as string,
          options: d.options.map((o) => ({ value: o.value, label: o.label })),
          default: d.default,
        });
        break;
      case "text":
        out.push({ key: d.key, kind: "text", label: d.label, value: cur as string, default: d.default });
        break;
    }
  }
  return out;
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
    case "slider": {
      const s = String(raw).trim();
      const n = s === "" ? Number.NaN : Number(s);
      if (!Number.isFinite(n)) return { ok: false, error: "Enter a number" };
      if (n < f.min || n > f.max) return { ok: false, error: `Between ${f.min} and ${f.max}` };
      const steps = Math.round((n - f.min) / f.step);
      const snapped = Math.min(f.max, f.min + steps * f.step);
      return { ok: true, value: Number(snapped.toFixed(10)) };
    }
  }
}

/** The renderer's descriptor for a `setting` node (§6.2), from the definition and current value. */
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
  }
}
