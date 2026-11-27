// SPDX-License-Identifier: GPL-2.0-or-later
// manifest.json v1 validation (SPEC §3.2), mirrored from bathys-proto `Manifest::validate`.
// If schemas/manifest.schema.json exists (or --schema is given), the package is also validated
// against it with Ajv, so the review and the store agree on what a valid manifest is.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";
import {
  CONTRIBUTION_LAYER, HOST_API_VERSION, KNOWN_PERMISSIONS, permissionsForLayers, robustness,
} from "./spec.js";
import { parseRange, parseSemver, satisfies } from "./semver.js";
import type { ManifestSummary, RawFinding, Severity } from "./types.js";

export interface ManifestV1 {
  manifestVersion?: unknown;
  id?: unknown;
  name?: unknown;
  version?: unknown;
  description?: unknown;
  authors?: unknown;
  license?: unknown;
  source?: unknown;
  api?: unknown;
  main?: unknown;
  icon?: unknown;
  categories?: unknown;
  contributes?: unknown;
  permissions?: unknown;
  network?: unknown;
  settings?: unknown;
  tier?: unknown;
  [k: string]: unknown;
}

export interface ManifestResult {
  manifest: ManifestV1 | null;
  text: string;
  findings: RawFinding[];
  summary: ManifestSummary;
}

const TOP_KEYS = new Set([
  "$schema", "manifestVersion", "id", "name", "version", "description", "authors", "license", "source", "api", "main", "icon",
  "categories", "contributes", "permissions", "network", "settings", "tier",
]);
const CONTRIB_KINDS = new Set([...Object.keys(CONTRIBUTION_LAYER), "background"]);
const ID_RE = /^[a-z0-9]+(\.[a-z0-9-]+){2,}$/;
const CONTRIB_ID_RE = /^[a-z0-9][a-z0-9-]{0,47}$/;
const SETTING_KEY_RE = /^[a-zA-Z][a-zA-Z0-9_]{0,31}$/;
const HOST_LABEL_RE = /^(?!-)[a-z0-9-]{1,63}(?<!-)$/;
const CATEGORY_RE = /^[a-z0-9][a-z0-9-]{0,31}$/;
const CONTROL_RE = /[\x00-\x1F\x7F]/;
/** Fields each contribution kind may have (bathys-proto rejects others). */
const CONTRIB_FIELDS: Record<string, string[]> = {
  panels: ["id", "title", "icon"], gamePageSections: ["id", "title"], quickAccessTabs: ["id", "title", "icon"],
  libraryContextMenu: ["id", "label"], commands: ["id", "title"], themes: ["id", "title", "tokens"], looks: ["id", "title", "lut"],
};
const SETTING_FIELDS: Record<string, string[]> = {
  toggle: ["type", "key", "label", "default"], slider: ["type", "key", "label", "default", "min", "max", "step"],
  select: ["type", "key", "label", "default", "options"], text: ["type", "key", "label", "default"],
};

/** bathys-proto `check_text`: min..max characters, no control characters, not blank. */
export function textProblem(v: unknown, min: number, max: number): string | null {
  if (typeof v !== "string") return "must be a string";
  const n = [...v].length;
  if (n < min || n > max) return `must be ${min} to ${max} characters (got ${n})`;
  if (CONTROL_RE.test(v)) return "must not contain control characters";
  if (min > 0 && v.trim() === "") return "must not be blank";
  return null;
}

/** bathys-proto `is_https_url`. */
export function isHttpsUrl(s: unknown): boolean {
  return typeof s === "string" && s.length <= 512 && /^https:\/\/[A-Za-z0-9.-]+(?::[0-9]{1,5})?(?:\/[\x21-\x7E]*)?$/.test(s);
}

/** bathys-proto `check_rel_path`, plus (for assets) the assets/ prefix and allowed extensions. */
export function pathProblem(s: unknown, assetExts?: readonly string[]): string | null {
  if (typeof s !== "string" || s.length < 1 || s.length > 256) return "must be a path of 1 to 256 characters";
  if (s.startsWith("/")) return "must be relative to the package root, not absolute";
  const segs = s.split("/");
  if (segs.some((x) => x === "." || x === "..")) return "must stay inside the package (no . or .. segments)";
  if (!segs.every((x) => /^[A-Za-z0-9_-][A-Za-z0-9._-]*$/.test(x))) return "segments must match [A-Za-z0-9_-][A-Za-z0-9._-]*";
  if (assetExts) {
    if (!s.startsWith("assets/")) return "must be under assets/";
    if (!assetExts.some((e) => s.toLowerCase().endsWith("." + e))) return `must end in ${assetExts.map((e) => "." + e).join(", ")}`;
  }
  return null;
}
const IMAGE_EXTS = ["png", "jpg", "jpeg", "webp"];

/** Is `h` an exact public hostname as §3.2 requires? Returns a reason if not. */
export function hostProblem(h: unknown): string | null {
  if (typeof h !== "string") return "not a string";
  if (h !== h.toLowerCase()) return "must be lowercase";
  if (h.includes("*")) return "wildcards are not allowed";
  if (/[/:?#@\s]/.test(h)) return "must be a bare hostname (no scheme, port, path or user)";
  if (/^\d+(\.\d+){3}$/.test(h) || h.includes("[") || /^[0-9a-f:]+$/i.test(h) && h.includes(":")) return "IP addresses are not allowed";
  if (h === "localhost" || h.endsWith(".localhost")) return "localhost is not allowed";
  if (/\.(local|internal|lan|home|corp|intranet|localdomain)$/.test(h)) return "private/LAN names are not allowed";
  const labels = h.split(".");
  if (labels.length < 2) return "must be a fully qualified hostname";
  if (!labels.every((l) => HOST_LABEL_RE.test(l))) return "contains an invalid label";
  if (/^\d+$/.test(labels[labels.length - 1]!)) return "top-level label cannot be numeric";
  if (h.length > 253) return "too long";
  return null;
}

/** Find the 1-based line of the first `"key"` (optionally followed by a value needle) in JSON text. */
export function jsonLine(text: string, key: string, valueNeedle?: string): number {
  const k = text.indexOf(JSON.stringify(key));
  if (k === -1) return 1;
  let idx = k;
  if (valueNeedle !== undefined) {
    const v = text.indexOf(JSON.stringify(valueNeedle), k);
    if (v !== -1) idx = v;
  }
  return text.slice(0, idx).split("\n").length;
}

/** Count keys of the top-level JSON object (duplicates are invisible after JSON.parse). */
export function topLevelKeyCounts(text: string): Map<string, number> {
  const counts = new Map<string, number>();
  let depth = 0;
  let i = 0;
  while (i < text.length) {
    const ch = text[i]!;
    if (ch === '"') {
      let j = i + 1;
      while (j < text.length && text[j] !== '"') j += text[j] === "\\" ? 2 : 1;
      const raw = text.slice(i, j + 1);
      i = j + 1;
      if (depth === 1) {
        let k = i;
        while (k < text.length && /\s/.test(text[k]!)) k++;
        if (text[k] === ":") {
          try {
            const key = JSON.parse(raw) as string;
            counts.set(key, (counts.get(key) ?? 0) + 1);
          } catch { /* malformed string: JSON.parse of the document already failed or will */ }
        }
      }
      continue;
    }
    if (ch === "{" || ch === "[") depth++;
    else if (ch === "}" || ch === "]") depth--;
    i++;
  }
  return counts;
}

function isRelInside(p: unknown): boolean {
  if (typeof p !== "string" || p === "") return false;
  if (p.startsWith("/") || p.includes("\\") || /^[A-Za-z]:/.test(p)) return false;
  return !p.split("/").some((s) => s === ".." || s === "");
}

export function validateManifest(
  text: string | null,
  files: ReadonlyMap<string, Buffer>,
  opts: { schemaPath?: string | null } = {},
): ManifestResult {
  const findings: RawFinding[] = [];
  const add = (severity: Severity, rule: string, line: number, message: string, evidence = "") =>
    findings.push({ rule, severity, category: "manifest", file: "manifest.json", line, message, evidence: evidence.slice(0, 200) });
  const emptySummary: ManifestSummary = {
    id: null, name: null, version: null, api: null, license: null, permissions: [], network: [], contributes: {},
    background: false, layers: [], robustness: null, valid: false, schemaChecked: false,
  };
  if (text === null) {
    findings.push({ rule: "manifest.missing", severity: "high", category: "manifest", file: "manifest.json", line: 0, message: "manifest.json is missing; the store refuses the package", evidence: "" });
    return { manifest: null, text: "", findings, summary: emptySummary };
  }
  let m: ManifestV1;
  try {
    const parsed: unknown = JSON.parse(text.replace(/^﻿/, ""));
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) throw new Error("top level is not an object");
    m = parsed as ManifestV1;
  } catch (e) {
    add("high", "manifest.invalid-json", 1, `manifest.json is not valid JSON: ${(e as Error).message}`);
    return { manifest: null, text, findings, summary: emptySummary };
  }
  const L = (key: string, val?: string) => jsonLine(text, key, val);

  // Duplicate keys: JSON.parse keeps the last one, other parsers may keep the first.
  for (const [k, n] of topLevelKeyCounts(text)) {
    if (n > 1) add("high", "manifest.duplicate-key", L(k), `top-level key "${k}" appears ${n} times; parsers disagree on which value wins`, k);
  }

  if (m.manifestVersion !== 1) add("high", "manifest.version", L("manifestVersion"), `manifestVersion must be 1 (got ${JSON.stringify(m.manifestVersion)})`);
  for (const k of Object.keys(m)) if (!TOP_KEYS.has(k)) add("high", "manifest.unknown-key", L(k), `unknown manifest key "${k}"; bathys-proto rejects fields that are not part of manifest v1`, k);

  if (typeof m.id !== "string" || !ID_RE.test(m.id) || m.id.length > 128) {
    add("high", "manifest.id", L("id"), "id must be reverse-DNS (^[a-z0-9]+(\\.[a-z0-9-]+){2,}$), at most 128 characters", String(m.id));
  }
  if (typeof m.version !== "string" || m.version.length > 64 || !parseSemver(m.version)) add("high", "manifest.semver", L("version"), "version must be SemVer 2.0 (at most 64 characters)", String(m.version));
  if (typeof m.api !== "string" || !parseRange(m.api)) add("high", "manifest.api", L("api"), "api must be a SemVer range", String(m.api));
  else if (!satisfies(HOST_API_VERSION, m.api)) add("high", "manifest.api-unsatisfied", L("api"), `api range "${m.api}" does not include the host API ${HOST_API_VERSION}`, m.api);
  const nameWhy = textProblem(m.name, 1, 64);
  if (nameWhy) add("high", "manifest.name", L("name"), `name ${nameWhy}`, String(m.name));
  const descWhy = textProblem(m.description, 1, 300);
  if (descWhy) add("high", "manifest.description", L("description"), `description ${descWhy}`, String(m.description).slice(0, 80));
  // authors, license and source are optional for bathys-proto (invalid values are errors) but the catalog wants them.
  if (m.authors === undefined) add("medium", "manifest.authors", 1, "authors should list the plugin's authors (the catalog shows them)");
  else if (!Array.isArray(m.authors)) add("high", "manifest.authors", L("authors"), "authors must be an array of names");
  else {
    if (m.authors.length > 16) add("high", "manifest.authors", L("authors"), `at most 16 authors (got ${m.authors.length})`);
    if (m.authors.length === 0) add("medium", "manifest.authors", L("authors"), "authors is empty; the catalog shows who wrote the plugin");
    m.authors.forEach((a, i) => { const why = textProblem(a, 1, 64); if (why) add("high", "manifest.authors", L("authors"), `authors[${i}] ${why}`, String(a)); });
  }
  if (m.license === undefined) add("medium", "manifest.license", 1, "license (SPDX expression) is required for the catalog");
  else if (typeof m.license !== "string" || !/^[A-Za-z0-9.+:() -]{1,64}$/.test(m.license) || !/[A-Za-z0-9]/.test(m.license)) add("high", "manifest.license", L("license"), "license must be an SPDX expression like MIT (1 to 64 of [A-Za-z0-9.+:() -])", String(m.license));
  if (m.source === undefined) add("medium", "manifest.source", 1, "source should be the https URL of the source repository (the store builds from it)");
  else if (!isHttpsUrl(m.source)) add("high", "manifest.source", L("source"), "source must be an https:// URL", String(m.source));

  if (m.tier !== undefined && m.tier !== "sandboxed") {
    add("high", "manifest.tier", L("tier"), `tier is reserved and must be absent or "sandboxed" (got ${JSON.stringify(m.tier)}); v1 has no unrestricted plugins`, String(m.tier));
  }

  // main / icon paths
  const main = m.main === undefined ? "main.js" : m.main;
  const mainWhy = pathProblem(main) ?? (typeof main === "string" && !main.endsWith(".js") ? "must be a .js file" : null);
  if (mainWhy || !isRelInside(main)) add("high", "manifest.path", L("main"), `main ${mainWhy ?? "must be a relative path inside the package"}`, String(main));
  else if (!files.has(main as string)) add("high", "manifest.path-missing", L("main"), `main "${String(main)}" does not exist in the package`, String(main));
  else if (main !== "main.js") add("medium", "manifest.main", L("main"), `main is "${String(main)}"; v1 packages ship one bundled main.js`, String(main));
  if (m.icon !== undefined) {
    const why = pathProblem(m.icon, IMAGE_EXTS);
    if (why || !isRelInside(m.icon)) add("high", "manifest.path", L("icon"), `icon ${why ?? "must be a relative path inside the package"}`, String(m.icon));
    else if (!files.has(m.icon as string)) add("high", "manifest.path-missing", L("icon"), `icon "${String(m.icon)}" does not exist in the package`, String(m.icon));
  }
  if (m.categories !== undefined) {
    if (!Array.isArray(m.categories)) add("high", "manifest.categories", L("categories"), "categories must be an array");
    else {
      if (m.categories.length > 8) add("high", "manifest.categories", L("categories"), `at most 8 categories (got ${m.categories.length})`);
      const seen = new Set<unknown>();
      for (const c of m.categories) {
        if (typeof c !== "string" || !CATEGORY_RE.test(c)) add("high", "manifest.categories", L("categories"), `category ${JSON.stringify(c)} must match ^[a-z0-9][a-z0-9-]{0,31}$`, String(c));
        else if (seen.has(c)) add("high", "manifest.categories", L("categories", c), `category "${c}" listed twice`, c);
        seen.add(c);
      }
    }
  }

  // permissions
  const perms: string[] = [];
  if (m.permissions !== undefined && !Array.isArray(m.permissions)) add("high", "manifest.permissions", L("permissions"), "permissions must be an array");
  for (const p of Array.isArray(m.permissions) ? m.permissions : []) {
    if (typeof p !== "string" || !KNOWN_PERMISSIONS.includes(p)) {
      add("high", "manifest.unknown-permission", L("permissions", String(p)), `unknown permission ${JSON.stringify(p)}; the host refuses unknown permissions`, String(p));
      continue;
    }
    if (perms.includes(p)) add("high", "manifest.duplicate-permission", L("permissions", p), `permission "${p}" listed twice`, p);
    else perms.push(p);
  }

  // network
  const net: string[] = [];
  if (m.network !== undefined && !Array.isArray(m.network)) add("high", "manifest.network", L("network"), "network must be an array of hostnames");
  const netArr = Array.isArray(m.network) ? m.network : [];
  if (netArr.length > 16) add("high", "manifest.network-count", L("network"), `at most 16 network hosts (got ${netArr.length})`);
  for (const h of netArr) {
    const why = hostProblem(h);
    if (why) add("high", "manifest.network-host", L("network", String(h)), `network entry ${JSON.stringify(h)}: ${why}`, String(h));
    else if (net.includes(h as string)) add("high", "manifest.duplicate-host", L("network", String(h)), `host "${String(h)}" listed twice`, String(h));
    else net.push(h as string);
  }
  if (netArr.length > 0 && !perms.includes("network")) add("high", "manifest.network-permission", L("network"), 'a non-empty "network" list requires the "network" permission');

  // contributes
  const contributes: Record<string, string[]> = {};
  let background = false;
  const c = m.contributes;
  if (c !== undefined && (typeof c !== "object" || c === null || Array.isArray(c))) add("high", "manifest.contributes", L("contributes"), "contributes must be an object");
  else if (c) {
    for (const [kind, val] of Object.entries(c as Record<string, unknown>)) {
      if (!CONTRIB_KINDS.has(kind)) { add("high", "manifest.contribution-kind", L(kind), `unknown contribution kind "${kind}"; bathys-proto rejects it`, kind); continue; }
      if (kind === "background") {
        if (typeof val !== "boolean") add("high", "manifest.background", L("background"), "contributes.background must be a boolean");
        background = val === true;
        continue;
      }
      if (!Array.isArray(val)) { add("high", "manifest.contribution", L(kind), `contributes.${kind} must be an array`); continue; }
      if (val.length > 8) add("high", "manifest.contribution-count", L(kind), `at most 8 ${kind} (got ${val.length})`);
      const ids: string[] = [];
      for (const item of val) {
        if (!item || typeof item !== "object" || Array.isArray(item)) { add("high", "manifest.contribution", L(kind), `contributes.${kind} entries must be objects`); continue; }
        const o = item as Record<string, unknown>;
        for (const f of Object.keys(o)) if (!CONTRIB_FIELDS[kind]!.includes(f)) add("high", "manifest.contribution-field", L(f), `contributes.${kind}: unknown field "${f}"`, f);
        const id = o.id;
        if (typeof id !== "string" || !CONTRIB_ID_RE.test(id)) add("high", "manifest.contribution-id", L(kind), `contributes.${kind}: id ${JSON.stringify(id)} must match ^[a-z0-9][a-z0-9-]{0,47}$`, String(id));
        else if (ids.includes(id)) add("high", "manifest.contribution-id-dup", L(kind, id), `contributes.${kind}: duplicate id "${id}"`, id);
        else ids.push(id);
        const label = kind === "libraryContextMenu" ? o.label : o.title;
        const labelWhy = textProblem(label, 1, 64);
        if (labelWhy) add("high", "manifest.contribution-title", L(kind), `contributes.${kind}["${String(id)}"] ${kind === "libraryContextMenu" ? "label" : "title"} ${label === undefined ? "is required" : labelWhy}`);
        for (const pk of ["icon", "tokens", "lut"]) {
          if (o[pk] === undefined || !CONTRIB_FIELDS[kind]!.includes(pk)) continue;
          const why = pathProblem(o[pk], pk === "icon" ? IMAGE_EXTS : pk === "tokens" ? ["json"] : ["cube"]);
          if (why || !isRelInside(o[pk])) add("high", "manifest.path", L(pk, String(o[pk])), `contributes.${kind}["${String(id)}"].${pk} ${why ?? "must be a relative path inside the package"}`, String(o[pk]));
          else if (!files.has(o[pk] as string)) add("high", "manifest.path-missing", L(pk, String(o[pk])), `contributes.${kind}["${String(id)}"].${pk} "${String(o[pk])}" does not exist`, String(o[pk]));
        }
        if (kind === "themes" && o.tokens === undefined) add("high", "manifest.path", L(kind), `themes["${String(id)}"] needs "tokens"`);
        if (kind === "looks" && o.lut === undefined) add("high", "manifest.path", L(kind), `looks["${String(id)}"] needs "lut"`);
      }
      contributes[kind] = ids;
    }
  }

  // settings
  if (m.settings !== undefined) {
    if (!Array.isArray(m.settings)) add("high", "manifest.settings", L("settings"), "settings must be an array");
    else {
      if (m.settings.length > 32) add("high", "manifest.settings-count", L("settings"), `at most 32 settings (got ${m.settings.length})`);
      const keys: string[] = [];
      for (const s of m.settings) {
        const o = (s && typeof s === "object" ? s : {}) as Record<string, unknown>;
        const key = o.key;
        const line = typeof key === "string" ? L("key", key) : L("settings");
        if (typeof key !== "string" || !SETTING_KEY_RE.test(key)) { add("high", "manifest.setting-key", line, `setting key ${JSON.stringify(key)} must match ^[a-zA-Z][a-zA-Z0-9_]{0,31}$`, String(key)); continue; }
        if (keys.includes(key)) add("high", "manifest.setting-key-dup", line, `duplicate setting key "${key}"`, key);
        keys.push(key);
        const labelWhy = textProblem(o.label, 1, 64);
        if (labelWhy) add("high", "manifest.setting-label", line, `setting "${key}" label ${o.label === undefined ? "is required" : labelWhy}`, key);
        const t = o.type;
        if (typeof t === "string" && SETTING_FIELDS[t]) for (const f of Object.keys(o)) if (!SETTING_FIELDS[t]!.includes(f)) add("high", "manifest.setting-field", line, `setting "${key}" (${t}): unknown field "${f}"`, f);
        if (t === "toggle") { if (typeof o.default !== "boolean") add("high", "manifest.setting-default", line, `toggle "${key}" needs a boolean default`, key); }
        else if (t === "slider") {
          const nums = ["min", "max", "step", "default"].map((k) => o[k]);
          if (!nums.every((n) => typeof n === "number" && Number.isFinite(n))) add("high", "manifest.setting-slider", line, `slider "${key}" needs numeric min, max, step and default`, key);
          else {
            const [min, max, step, def] = nums as number[];
            if (!(min! < max!) || !(step! > 0) || def! < min! || def! > max!) add("high", "manifest.setting-slider", line, `slider "${key}": need min < max, step > 0 and min <= default <= max`, key);
          }
        } else if (t === "select") {
          const opts = Array.isArray(o.options) ? o.options : [];
          const values = opts.map((x) => (x && typeof x === "object" ? (x as Record<string, unknown>).value : undefined));
          if (!opts.length || opts.length > 64 || values.some((v) => typeof v !== "string")) add("high", "manifest.setting-select", line, `select "${key}" needs 1 to 64 options [{value, label}]`, key);
          else if (!values.includes(o.default)) add("high", "manifest.setting-select", line, `select "${key}": default must be one of the option values`, key);
          if (new Set(values).size !== values.length) add("high", "manifest.setting-select", line, `select "${key}": option values must be unique`, key);
          for (const x of opts) {
            const ob = (x && typeof x === "object" ? x : {}) as Record<string, unknown>;
            const bad = Object.keys(ob).filter((f) => f !== "value" && f !== "label");
            const why = textProblem(ob.value, 1, 64) ?? textProblem(ob.label, 1, 64);
            if (bad.length || why) { add("high", "manifest.setting-select", line, `select "${key}": each option is {value, label} of 1 to 64 characters${bad.length ? ` (unknown field "${bad[0]}")` : ""}`, key); break; }
          }
        } else if (t === "text") {
          if (typeof o.default !== "string") add("high", "manifest.setting-default", line, `text "${key}" needs a string default`, key);
          else if ([...o.default].length > 1024 || CONTROL_RE.test(o.default)) add("high", "manifest.setting-default", line, `text "${key}": default must be at most 1024 characters without control characters`, key);
        }
        else add("high", "manifest.setting-type", line, `setting "${key}" has unknown type ${JSON.stringify(t)}`, key);
      }
    }
  }

  // JSON Schema (when the repository ships one)
  let schemaChecked = false;
  const schemaPath = opts.schemaPath === undefined ? findManifestSchema() : opts.schemaPath;
  if (schemaPath) {
    const r = validateAgainstSchema(m, schemaPath);
    schemaChecked = r.ok !== null;
    if (r.loadError) add("info", "manifest.schema-unavailable", 0, `could not use ${schemaPath}: ${r.loadError}`);
    const reported = new Set(findings.map((f) => f.line));
    for (const e of r.errors) {
      const top = e.instancePath.split("/")[1] ?? "";
      const line = top ? L(top) : 1;
      // Avoid repeating what the built-in validation already rejected on the same line; a schema error
      // where the built-in rules only had a warning is still an error.
      if (top && reported.has(line) && findings.some((f) => f.line === line && (f.severity === "high" || f.severity === "critical"))) continue;
      add("high", "manifest.schema", line, `schema: ${e.instancePath || "(root)"} ${e.message}`, e.instancePath);
    }
  }

  const layers = permissionsForLayers(perms, contributes);
  const valid = !findings.some((f) => f.severity === "high" || f.severity === "critical");
  const summary: ManifestSummary = {
    id: typeof m.id === "string" ? m.id : null,
    name: typeof m.name === "string" ? m.name : null,
    version: typeof m.version === "string" ? m.version : null,
    api: typeof m.api === "string" ? m.api : null,
    license: typeof m.license === "string" ? m.license : null,
    permissions: perms,
    network: net,
    contributes,
    background,
    layers,
    robustness: robustness(layers),
    valid,
    schemaChecked,
  };
  return { manifest: m, text, findings, summary };
}

/** Look for schemas/manifest.schema.json: env override, then walking up from this file to the repo root. */
export function findManifestSchema(): string | null {
  const env = process.env.BATHYS_MANIFEST_SCHEMA;
  if (env) return env;
  let dir = path.dirname(fileURLToPath(import.meta.url));
  for (let i = 0; i < 8; i++) {
    const cand = path.join(dir, "schemas", "manifest.schema.json");
    if (fs.existsSync(cand)) return cand;
    const parent = path.dirname(dir);
    if (parent === dir) break;
    dir = parent;
  }
  return null;
}

interface SchemaError { instancePath: string; message: string }

const require = createRequire(import.meta.url);

export function validateAgainstSchema(doc: unknown, schemaPath: string): { ok: boolean | null; errors: SchemaError[]; loadError?: string } {
  let schema: Record<string, unknown>;
  try {
    schema = JSON.parse(fs.readFileSync(schemaPath, "utf8")) as Record<string, unknown>;
  } catch (e) {
    return { ok: null, errors: [], loadError: (e as Error).message };
  }
  try {
    const draft = String(schema.$schema ?? "");
    const mod = draft.includes("2020-12") ? require("ajv/dist/2020") : draft.includes("2019-09") ? require("ajv/dist/2019") : require("ajv");
    const AjvCtor = (mod.default ?? mod) as new (o: object) => {
      compile(s: object): ((d: unknown) => boolean) & { errors?: { instancePath: string; message?: string }[] | null };
    };
    const ajv = new AjvCtor({ allErrors: true, strict: false });
    const formats = require("ajv-formats");
    (formats.default ?? formats)(ajv);
    const validate = ajv.compile(schema);
    const ok = validate(doc);
    return { ok, errors: (validate.errors ?? []).map((e) => ({ instancePath: e.instancePath, message: e.message ?? "invalid" })) };
  } catch (e) {
    return { ok: null, errors: [], loadError: (e as Error).message };
  }
}
