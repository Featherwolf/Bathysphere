// SPDX-License-Identifier: MIT
/**
 * Turns a plugin tree into the delivered tree hostd would send (SPEC §6, §6.2, §6.4), for the
 * shared fixtures: `date`/`number` formatted into the text (en, UTC, as ICU would), `data:` image
 * URLs replaced by `data-sha256:<hex>`, every `richText` replaced by `{type, key?, chunk, clamp?,
 * doc}` with a sanitised document from schemas/fixtures/richtext/valid (round robin within the tree),
 * every `setting` expanded to its control and current value from a manifest (by default
 * schemas/fixtures/sdk-sample-manifest.json at its defaults; `homeOnly` for a `when` toggle). Test
 * code only.
 */
import { createHash } from "node:crypto";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { FIXTURES } from "./paths.js";

type Obj = Record<string, unknown>;

export const RICH_DOCS: { name: string; doc: unknown }[] = readdirSync(join(FIXTURES, "richtext/valid"))
  .filter((f) => f.endsWith(".json"))
  .sort()
  .map((f) => ({ name: f, doc: JSON.parse(readFileSync(join(FIXTURES, "richtext/valid", f), "utf8")) }));

let docCounter = 0;

/** What `setting` nodes are delivered from: a manifest's `settings` and `network`, and the current values. */
export interface SettingsSource {
  settings: Obj[];
  network?: unknown[];
  values?: Record<string, unknown>;
}

export const SAMPLE_MANIFEST = JSON.parse(readFileSync(join(FIXTURES, "sdk-sample-manifest.json"), "utf8")) as { settings: Obj[]; network?: unknown[] };

let settingsSource: SettingsSource = SAMPLE_MANIFEST;

/** hostd's expansion of `{type: "setting", key}` (bathys_proto::ui::DeliveredSetting::from_def). */
function setting(key: string): Obj {
  const def = settingsSource.settings.find((d) => d.key === key);
  // Not in this manifest (a tree checked without one): the bare node, as an older hostd sends it.
  if (!def) return { type: "setting", key };
  const when = (settingsSource.network ?? []).some((n) => typeof n === "object" && n !== null && (n as Obj).when === key);
  const out: Obj = { type: "setting", key, label: def.label, control: def.type, value: settingsSource.values?.[key] ?? def.default };
  if (def.type === "slider") Object.assign(out, { min: def.min, max: def.max, step: def.step });
  if (def.type === "select") out.options = def.options;
  if (def.type === "toggle" && when) out.homeOnly = true;
  return out;
}

function formatDate(sec: number, style: string): string {
  return new Intl.DateTimeFormat("en-US", { dateStyle: style as "short" | "medium" | "long", timeZone: "UTC" }).format(new Date(sec * 1000));
}

function formatNumber(n: number): string {
  const r = (Math.sign(n) * Math.round(Math.abs(n) * 100)) / 100;
  return new Intl.NumberFormat("en-US", { maximumFractionDigits: 2 }).format(r);
}

function dataRef(s: unknown): unknown {
  if (typeof s === "string" && s.startsWith("data:")) return `data-sha256:${createHash("sha256").update(s, "utf8").digest("hex")}`;
  return s;
}

function node(n: unknown): unknown {
  if (typeof n !== "object" || n === null || Array.isArray(n)) return n;
  const o: Obj = { ...(n as Obj) };
  const type = o.type;
  if (type === "text" || type === "listItem" || type === "field") {
    const target = type === "text" ? "text" : type === "listItem" ? "description" : "value";
    let formatted: string | undefined;
    if (typeof o.date === "number") formatted = formatDate(o.date, (o.dateStyle as string) ?? "medium");
    else if (typeof o.number === "number") formatted = formatNumber(o.number);
    if (formatted !== undefined) {
      const tpl = o[target];
      o[target] = typeof tpl === "string" ? tpl.replace("{}", formatted) : formatted;
    }
    delete o.date;
    delete o.dateStyle;
    delete o.number;
  }
  if (type === "image") {
    o.src = dataRef(o.src);
    if ("srcFull" in o) o.srcFull = dataRef(o.srcFull);
  }
  if (type === "video") o.poster = dataRef(o.poster);
  if (type === "mediaGallery" && Array.isArray(o.items)) {
    o.items = o.items.map((it) => {
      const c: Obj = { ...(it as Obj) };
      for (const f of ["thumb", "full", "poster"]) if (f in c) c[f] = dataRef(c[f]);
      return c;
    });
  }
  if (type === "setting" && typeof o.key === "string") return setting(o.key);
  if (type === "richText") {
    const d: Obj = { type: "richText" };
    if ("key" in o) d.key = o.key;
    d.chunk = typeof o.chunk === "number" ? o.chunk : 1100;
    if ("clamp" in o) d.clamp = o.clamp;
    d.doc = RICH_DOCS[docCounter++ % RICH_DOCS.length]!.doc;
    if ("children" in o) d.children = o.children;
    return d;
  }
  if (Array.isArray(o.children)) o.children = o.children.map(node);
  return o;
}

/** Deterministic per tree: richText nodes take the sample docs round robin, from the first, in reading order. */
export function deliver<T = unknown>(tree: unknown, settings: SettingsSource = SAMPLE_MANIFEST): T {
  docCounter = 0;
  settingsSource = settings;
  return node(JSON.parse(JSON.stringify(tree))) as T;
}
