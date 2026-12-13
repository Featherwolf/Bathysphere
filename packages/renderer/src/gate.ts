// SPDX-License-Identifier: MIT
/**
 * The renderer's gate: checks a delivered tree (SPEC §6, §6.2, §6.3, §6.4) before anything of it is
 * drawn. hostd validates every tree first and sends an error card instead of an invalid one; this
 * check makes sure an invalid tree never reaches the views even so, and the renderer then draws the
 * error card itself (the plugin name and the first error's JSON pointer, §6.3).
 *
 * The prop rules come from `@bathysphere/sdk`'s `validateWireTree` (the same rules, error codes and
 * pointers as `bathys_proto::ui::validate_tree`), applied node by node to the node's plugin-tree
 * equivalent; the rules that differ for delivered trees (`bathys_proto::ui::validate_delivered`)
 * and the rules across nodes are checked here:
 * - no `date`, `dateStyle` or `number` (formatted by hostd), `text.text` required;
 * - `data-sha256:<64 hex>` references in place of `data:` image URLs (a `data:` URL is invalid);
 * - `richText` as `{type, key?, chunk, clamp?, doc}` with a valid sanitised `doc`;
 * - `setting` expanded by hostd to `{key, label, control, value, min?, max?, step?, options?,
 *   homeOnly?}` (or the bare `{key}` of an older hostd), with the control's rules and the
 *   manifest's rules for a setting's key, label, options and text value;
 * - `text.text`, `listItem.description` and `field.value` up to 4 KiB + 128 bytes (hostd formats
 *   `date`/`number` into them), every other string 4 KiB;
 * - the compact JSON ≤ 2 MiB, one `doc` ≤ 512 KiB;
 * - node count, depth, unique keys, handler and remote image counts (richText images and clip
 *   posters included), panel/list placement,
 *   children only on containers, no focusable node inside an interactive card.
 */
import { containsFocusable, mediaUrlProblem, NODE_PROPS, validateWireTree } from "@bathysphere/sdk";
import { utf8Length } from "./text.js";

export interface GateError {
  /** JSON Pointer of the offending node or prop (`""` = root). */
  pointer: string;
  /** The host's error code (`bathys_proto::ui::UiErrorKind::code()`), e.g. `unknown-prop`. */
  code: string;
  message: string;
}

export const DELIVERED_LIMITS = Object.freeze({
  maxDeliveredBytes: 2 * 1024 * 1024,
  maxDocBytes: 512 * 1024,
  maxNodes: 2000,
  maxDepth: 32,
  maxStringBytes: 4096,
  maxFormattedExtraBytes: 128,
  maxHandlers: 500,
  maxRemoteImages: 200,
  maxDocNodes: 2000,
  maxDocImages: 50,
  maxDocClips: 10,
  maxDocNesting: 16,
});

const CONTAINERS = new Set(["panel", "section", "row", "column", "list", "tabs", "card"]);
const HANDLER_PROPS = ["onClick", "onChange", "onSubmit", "onToggle", "onIndexChange"];
const FORMATTED = new Set(["text", "listItem", "field"]);
const KNOWN = new Set([
  "panel", "section", "row", "column", "text", "image", "divider", "spacer", "progress", "badge", "button", "toggle",
  "slider", "select", "textField", "list", "listItem", "tabs", "code", "callout", "instructions", "setting", "video",
  "richText", "mediaGallery", "card", "chips", "skeleton", "tags", "field",
]);
/** What hostd adds to a delivered `setting` (bathys_proto::ui::SETTING_EXPANDED_PROPS, code point order). */
const SETTING_EXPANDED = ["control", "homeOnly", "label", "max", "min", "options", "step", "value"];
const SETTING_CONTROLS = ["toggle", "slider", "select", "text"];
/** A valid stand-in for a `data-sha256:` reference when the SDK checks the image rules. */
const DATA_STANDIN = "data:image/png;base64,AAAA";
const DATA_REF = /^data-sha256:[0-9a-f]{64}$/;

type Obj = Record<string, unknown>;

function isObj(v: unknown): v is Obj {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

function esc(k: string): string {
  return k.replace(/~/g, "~0").replace(/\//g, "~1");
}

class Fail {
  constructor(readonly e: GateError) {}
}

function fail(pointer: string, code: string, message: string): never {
  throw new Fail({ pointer, code, message });
}

/** Truncate `s` to at most `max` UTF-8 bytes on a code point boundary. */
function truncateBytes(s: string, max: number): string {
  let out = "";
  let n = 0;
  for (const ch of s) {
    const b = utf8Length(ch);
    if (n + b > max) break;
    out += ch;
    n += b;
  }
  return out;
}

/** The props hostd formats `date`/`number` into, by node type (bathys_proto::ui formatted props). */
const FORMATTED_PROP: Record<string, string> = { text: "text", listItem: "description", field: "value" };

/**
 * The SDK checks strings against 4 KiB; a formatted prop of a delivered node may be 128 bytes
 * longer (hostd formats `date`/`number` into it). Such a string in that band is shortened for the
 * SDK; a longer one is left for the SDK to report, in its order of checks.
 */
function fitFormatted(v: unknown): unknown {
  const max = DELIVERED_LIMITS.maxStringBytes;
  if (typeof v !== "string") return v;
  const n = utf8Length(v);
  return n > max && n <= max + DELIVERED_LIMITS.maxFormattedExtraBytes ? truncateBytes(v, max) : v;
}

/** The props a delivered node of `type` may carry (the SDK's plugin props, adjusted for delivery). */
function deliveredProps(type: string): Set<string> {
  const base = NODE_PROPS[type] ?? [];
  let props: readonly string[] = base;
  if (FORMATTED.has(type)) props = base.filter((p) => p !== "date" && p !== "dateStyle" && p !== "number");
  if (type === "richText") props = ["chunk", "clamp", "doc"];
  if (type === "setting") props = [...base, ...SETTING_EXPANDED];
  return new Set([...props, "type", "children", ...(type === "setting" ? [] : ["key"])]);
}

/** One expanded `setting` prop's own rules (bathys_proto::ui PropKind of each). */
function settingProp(k: string, v: unknown, pp: string): void {
  const bad = (reason: string): never => fail(pp, "invalid-prop", `invalid \`${k}\`: ${reason}`);
  const str = (x: unknown, p: string): string => {
    if (typeof x !== "string") fail(p, "invalid-prop", `invalid \`${k}\`: must be a string`);
    if (utf8Length(x as string) > DELIVERED_LIMITS.maxStringBytes) fail(p, "string-too-long", "string longer than 4 KiB");
    return x as string;
  };
  switch (k) {
    case "label": {
      const n = [...str(v, pp)].length;
      if (n < 1 || n > 64) bad("must be 1 to 64 characters");
      return;
    }
    case "control":
      if (typeof v !== "string" || !SETTING_CONTROLS.includes(v)) bad(`must be one of ${SETTING_CONTROLS.join(", ")}`);
      return;
    case "value":
      if (typeof v === "string") str(v, pp);
      else if (typeof v !== "boolean" && typeof v !== "number") bad("must be a boolean, a number or a string");
      return;
    case "min":
    case "max":
      if (typeof v !== "number") bad("must be a number");
      return;
    case "step":
      if (typeof v !== "number" || !(v > 0)) bad("must be a number greater than 0");
      return;
    case "homeOnly":
      if (typeof v !== "boolean") bad("must be a boolean");
      return;
    case "options": {
      if (!Array.isArray(v)) bad("must be an array");
      const items = v as unknown[];
      const values: string[] = [];
      items.forEach((it, i) => {
        const ip = `${pp}/${i}`;
        if (!isObj(it)) fail(ip, "invalid-prop", `invalid \`${k}\`: items must be objects`);
        const o = it as Obj;
        for (const f of Object.keys(o).sort(byCodePoint)) {
          if (f !== "value" && f !== "label") fail(`${ip}/${esc(f)}`, "invalid-prop", `invalid \`${k}\`: unknown item field \`${f}\``);
        }
        for (const f of ["value", "label"]) {
          if (!(f in o)) fail(`${ip}/${f}`, "invalid-prop", `invalid \`${k}\`: item is missing \`${f}\``);
          str(o[f], `${ip}/${f}`);
        }
        values.push(o.value as string);
      });
      if (items.length < 1 || items.length > 64) bad("must have 1 to 64 options");
      const seen = new Set<string>();
      values.forEach((x, i) => {
        if (seen.has(x)) fail(`${pp}/${i}/value`, "invalid-prop", `invalid \`${k}\`: \`value\` values must be unique`);
        seen.add(x);
      });
      return;
    }
  }
}

/** The rules across an expanded `setting`'s props (bathys_proto::ui delivered_setting_checks). */
function settingChecks(n: Obj, pointer: string): void {
  const at = (k: string): string => `${pointer}/${k}`;
  const control = n.control;
  if (typeof control !== "string") {
    const k = SETTING_EXPANDED.find((x) => x in n);
    if (k !== undefined) fail(at(k), "invalid-prop", `invalid \`${k}\`: an expanded setting needs \`control\``);
    return;
  }
  const own = control === "toggle" ? ["homeOnly"] : control === "slider" ? ["max", "min", "step"] : control === "select" ? ["options"] : [];
  for (const k of SETTING_EXPANDED) {
    if (k in n && !["control", "label", "value"].includes(k) && !own.includes(k)) {
      fail(at(k), "invalid-prop", `invalid \`${k}\`: not a prop of a ${control} setting`);
    }
  }
  for (const k of ["label", "value", ...own.filter((x) => x !== "homeOnly")]) {
    if (!(k in n)) fail(pointer, "missing-prop", `missing prop \`${k}\``);
  }
  const v = n.value;
  const fits = control === "toggle" ? typeof v === "boolean" : control === "slider" ? typeof v === "number" : typeof v === "string";
  if (!fits) fail(at("value"), "invalid-prop", `invalid \`value\`: a ${control} setting's value does not have its type`);
  if (control === "slider") {
    const [min, max, x] = [n.min as number, n.max as number, v as number];
    if (min >= max) fail(at("max"), "invalid-prop", "invalid `max`: must be greater than `min`");
    if (x < min || x > max) fail(at("value"), "invalid-prop", "invalid `value`: must be within [min, max]");
  }
  if (control === "select" && !(n.options as Obj[]).some((o) => o.value === v)) {
    fail(at("value"), "invalid-prop", "invalid `value`: must be one of the option values");
  }
  // What the manifest rules for settings (§3.2) guarantee of anything hostd fills in.
  if (typeof n.key !== "string" || !SETTING_KEY.test(n.key)) fail(at("key"), "invalid-prop", "invalid `key`: must be a setting key (^[a-zA-Z][a-zA-Z0-9_]{0,31}$)");
  settingText(n.label, at("label"), "label", 1, 64);
  if (control === "select") {
    (n.options as Obj[]).forEach((o, i) => {
      for (const f of ["value", "label"]) settingText(o[f], `${pointer}/options/${i}/${f}`, "options", 1, 64);
    });
  }
  if (control === "text") settingText(v, at("value"), "value", 0, 1024);
}

/** A manifest setting key. */
const SETTING_KEY = /^[a-zA-Z][a-zA-Z0-9_]{0,31}$/;
// General_Category Cc, Cf, Zl, Zp, Co, Cs or Cn (SPEC Conventions), as bathys_proto::rules. The
// engine's Unicode tables stand in for proto's generated ones: they can differ for code points
// assigned in a newer Unicode version than one of the two knows (Cn).
const CONTROL = /[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\p{Co}\p{Cs}\p{Cn}]/u;

/** Manifest text (bathys_proto::rules::check_text): `min`–`max` characters, no control characters, not blank. */
function settingText(v: unknown, pointer: string, prop: string, min: number, max: number): void {
  if (typeof v !== "string") fail(pointer, "invalid-prop", `invalid \`${prop}\`: must be a string`);
  const s = v as string;
  const n = [...s].length;
  if (n < min || n > max) fail(pointer, "invalid-prop", `invalid \`${prop}\`: must be ${min} to ${max} characters`);
  if (CONTROL.test(s)) fail(pointer, "invalid-prop", `invalid \`${prop}\`: must not contain control characters`);
  if (min > 0 && /^\p{White_Space}*$/u.test(s)) fail(pointer, "invalid-prop", `invalid \`${prop}\`: must not be blank`);
}

/** Replace `data-sha256:` references (and reject `data:` URLs) in an image-rule prop. */
function imageRef(v: unknown, pointer: string, prop: string): unknown {
  if (typeof v !== "string") return v;
  if (v.startsWith("data:")) fail(pointer, "invalid-prop", `invalid \`${prop}\`: delivered trees carry data-sha256: references, not data URLs`);
  if (v.startsWith("data-sha256:")) {
    if (!DATA_REF.test(v)) fail(pointer, "invalid-prop", `invalid \`${prop}\`: a data-sha256: reference is 64 lowercase hex digits`);
    return DATA_STANDIN;
  }
  return v;
}

// ---------------------------------------------------------------------------------------------
// richText doc (bathys_proto::ui::richtext::validate_doc)

export interface DocStats {
  nodes: number;
  images: number;
  clips: number;
  links: string[];
  /** Remote image URLs (block and inline `img` `src`, clip `poster`) with their pointer in the doc. */
  imageRefs: { pointer: string; url: string }[];
}

/** Validate a delivered richText `doc`; throws a pointer relative to the doc. */
export function checkDoc(doc: unknown): DocStats {
  const L = DELIVERED_LIMITS;
  const stats: DocStats = { nodes: 0, images: 0, clips: 0, links: [], imageRefs: [] };
  const derr = (p: string, reason: string): never => {
    throw new Fail({ pointer: p, code: "invalid-prop", message: `invalid \`doc\`: ${reason}` });
  };
  const obj = (v: unknown, p: string): Obj => (isObj(v) ? v : derr(p, "must be an object"));
  const only = (o: Obj, p: string, allowed: string[]): void => {
    for (const k of Object.keys(o)) if (!allowed.includes(k)) derr(`${p}/${esc(k)}`, `unknown field \`${k}\``);
  };
  const str = (o: Obj, p: string, k: string): string => {
    if (!(k in o)) derr(p, `missing \`${k}\``);
    const v = o[k];
    return typeof v === "string" ? v : derr(`${p}/${k}`, "must be a string");
  };
  const arr = (o: Obj, p: string, k: string): unknown[] => {
    if (!(k in o)) derr(p, `missing \`${k}\``);
    const v = o[k];
    return Array.isArray(v) ? v : derr(`${p}/${k}`, "must be an array");
  };
  const https = (o: Obj, p: string, k: string): string => {
    const s = str(o, p, k);
    const problem = mediaUrlProblem(s);
    if (problem !== undefined) derr(`${p}/${k}`, problem);
    return s;
  };
  const align = (o: Obj, p: string): void => {
    if ("align" in o && !["left", "right", "center", "justify"].includes(o.align as string)) derr(`${p}/align`, "must be left, right, center or justify");
  };
  const node = (p: string, depth: number): void => {
    stats.nodes++;
    if (stats.nodes > L.maxDocNodes) derr(p, `more than ${L.maxDocNodes} nodes`);
    if (depth > L.maxDocNesting) derr(p, `nested deeper than ${L.maxDocNesting}`);
  };
  const image = (p: string): void => {
    stats.images++;
    if (stats.images > L.maxDocImages) derr(p, `more than ${L.maxDocImages} images`);
  };
  const dim = /^[0-9]{1,4}%?$/;
  const inlines = (v: unknown[], p: string, depth: number, inLink: boolean): void => v.forEach((x, i) => inline(x, `${p}/${i}`, depth, inLink));
  const inline = (v: unknown, p: string, depth: number, inLink: boolean): void => {
    const o = obj(v, p);
    node(p, depth);
    const t = str(o, p, "t");
    switch (t) {
      case "text":
        only(o, p, ["t", "s", "b", "i", "u", "strike", "sup", "sub", "code"]);
        str(o, p, "s");
        for (const f of ["b", "i", "u", "strike", "sup", "sub", "code"]) if (f in o && o[f] !== true) derr(`${p}/${f}`, "flags are `true` when present");
        return;
      case "br":
        only(o, p, ["t"]);
        return;
      case "a": {
        only(o, p, ["t", "href", "inl"]);
        if (inLink) derr(p, "links do not nest");
        stats.links.push(https(o, p, "href"));
        inlines(arr(o, p, "inl"), `${p}/inl`, depth + 1, true);
        return;
      }
      case "img":
        only(o, p, ["t", "src", "alt"]);
        image(p);
        stats.imageRefs.push({ pointer: `${p}/src`, url: https(o, p, "src") });
        str(o, p, "alt");
        return;
      default:
        derr(`${p}/t`, `unknown inline type \`${t}\``);
    }
  };
  const blocks = (v: unknown[], p: string, depth: number): void => v.forEach((b, i) => block(b, `${p}/${i}`, depth));
  const block = (v: unknown, p: string, depth: number): void => {
    const o = obj(v, p);
    node(p, depth);
    const t = str(o, p, "t");
    switch (t) {
      case "p":
        only(o, p, ["t", "align", "inl"]);
        align(o, p);
        inlines(arr(o, p, "inl"), `${p}/inl`, depth + 1, false);
        return;
      case "h":
        only(o, p, ["t", "level", "align", "inl"]);
        if (![1, 2, 3].includes(o.level as number)) derr(`${p}/level`, "must be 1, 2 or 3");
        align(o, p);
        inlines(arr(o, p, "inl"), `${p}/inl`, depth + 1, false);
        return;
      case "ul":
      case "ol":
        only(o, p, ["t", "items"]);
        arr(o, p, "items").forEach((item, i) => {
          const ip = `${p}/items/${i}`;
          if (!Array.isArray(item)) derr(ip, "a list item must be an array of blocks");
          blocks(item as unknown[], ip, depth + 1);
        });
        return;
      case "quote":
        only(o, p, ["t", "blocks"]);
        blocks(arr(o, p, "blocks"), `${p}/blocks`, depth + 1);
        return;
      case "pre":
        only(o, p, ["t", "text"]);
        str(o, p, "text");
        return;
      case "hr":
        only(o, p, ["t"]);
        return;
      case "table":
        only(o, p, ["t", "rows"]);
        arr(o, p, "rows").forEach((row, r) => {
          const rp = `${p}/rows/${r}`;
          const ro = obj(row, rp);
          only(ro, rp, ["cells"]);
          arr(ro, rp, "cells").forEach((cell, c) => {
            const cp = `${rp}/cells/${c}`;
            const co = obj(cell, cp);
            only(co, cp, ["th", "inl"]);
            if (typeof co.th !== "boolean") derr(`${cp}/th`, "must be a boolean");
            inlines(arr(co, cp, "inl"), `${cp}/inl`, depth + 1, false);
          });
        });
        return;
      case "img":
        only(o, p, ["t", "src", "alt", "w", "h", "align"]);
        align(o, p);
        image(p);
        stats.imageRefs.push({ pointer: `${p}/src`, url: https(o, p, "src") });
        str(o, p, "alt");
        for (const k of ["w", "h"]) if (k in o && !dim.test(str(o, p, k))) derr(`${p}/${k}`, "must match ^[0-9]{1,4}%?$");
        return;
      case "clip": {
        only(o, p, ["t", "sources", "poster", "align"]);
        align(o, p);
        stats.clips++;
        if (stats.clips > L.maxDocClips) derr(p, `more than ${L.maxDocClips} clips`);
        const sources = arr(o, p, "sources");
        if (sources.length === 0) derr(`${p}/sources`, "needs at least one source");
        sources.forEach((s, i) => {
          const sp = `${p}/sources/${i}`;
          const so = obj(s, sp);
          only(so, sp, ["url", "type"]);
          https(so, sp, "url");
          if ("type" in so && utf8Length(str(so, sp, "type")) > 128) derr(`${sp}/type`, "at most 128 bytes");
        });
        if ("poster" in o) stats.imageRefs.push({ pointer: `${p}/poster`, url: https(o, p, "poster") });
        return;
      }
      default:
        derr(`${p}/t`, `unknown block type \`${t}\``);
    }
  };
  let bytes: number;
  try {
    bytes = utf8Length(JSON.stringify(doc) ?? "");
  } catch {
    return derr("", "is not JSON");
  }
  if (bytes > L.maxDocBytes) derr("", `doc is ${bytes} bytes; at most ${L.maxDocBytes}`);
  const o = obj(doc, "");
  only(o, "", ["v", "blocks"]);
  if (o.v !== 1) derr("/v", "must be 1");
  blocks(arr(o, "", "blocks"), "/blocks", 1);
  return stats;
}

// ---------------------------------------------------------------------------------------------

interface WalkState {
  /** Props of the current node that only plugin trees carry (date, number, html, …). */
  deliveredOnly: string[];
  /** The first failure of this gate's own prop rules on the current node. */
  own: { err: GateError; key: string } | null;
  nodes: number;
  handlers: number;
  keys: Set<string>;
  remote: Set<string>;
}

/** Image-rule props of a node, for the remote-image count and the data reference rules. */
function imageProps(type: string): string[] {
  switch (type) {
    case "image":
      return ["src", "srcFull"];
    case "video":
      return ["poster"];
    default:
      return [];
  }
}

/** The node's plugin-tree equivalent for the SDK's prop rules (children stripped). */
function pluginForm(n: Obj, pointer: string, st: WalkState): Obj {
  const type = n.type as string;
  // Null prototype: an own `__proto__` prop must reach the SDK as a prop (unknown-prop), not as the
  // object's prototype.
  const out: Obj = Object.create(null) as Obj;
  const keys = Object.keys(n).sort(byCodePoint);
  const allowed = deliveredProps(type);
  for (const k of keys) {
    if (k === "children") continue;
    const pp = `${pointer}/${esc(k)}`;
    const v = n[k];
    // Props the SDK knows for plugin trees but delivered trees never carry: reported by sdkCheck in
    // the host's order (after any earlier prop's own error).
    if (!allowed.has(k) && (NODE_PROPS[type] ?? []).includes(k)) {
      st.deliveredOnly.push(k);
      continue;
    }
    // This gate's own rules for a prop; the first failure is kept (with a valid stand-in for the
    // SDK) and reported by sdkCheck in the host's key order.
    const own = (check: () => void, standIn: () => void): void => {
      try {
        check();
      } catch (e) {
        if (!(e instanceof Fail)) throw e;
        if (!st.own) st.own = { err: e.e, key: k };
        standIn();
      }
    };
    if (k === "key" && type !== "setting") {
      out[k] = v;
      own(() => {
        if (typeof v !== "string") fail(pp, "invalid-prop", "invalid `key`: must be a string");
        if (utf8Length(v) > DELIVERED_LIMITS.maxStringBytes) fail(pp, "string-too-long", "key longer than 4 KiB");
        if (st.keys.has(v)) fail(pp, "duplicate-key", `duplicate key \`${v}\``);
        st.keys.add(v);
      }, () => undefined);
      continue;
    }
    if (HANDLER_PROPS.includes(k)) {
      out[k] = v;
      own(() => {
        st.handlers++;
        if (st.handlers > DELIVERED_LIMITS.maxHandlers) fail(pp, "too-many-handlers", "more than 500 handler props");
      }, () => undefined);
      continue;
    }
    if (k === "actions" && isObj(v)) {
      own(() => {
        for (const a of Object.keys(v).sort()) {
          st.handlers++;
          if (st.handlers > DELIVERED_LIMITS.maxHandlers) fail(`${pp}/${esc(a)}/handler`, "too-many-handlers", "more than 500 handler props");
        }
      }, () => undefined);
    }
    if (type === "setting" && SETTING_EXPANDED.includes(k)) {
      own(() => settingProp(k, v, pp), () => undefined);
      continue;
    }
    if (type === "richText" && k === "doc") {
      out.html = "x";
      own(() => {
        let stats: DocStats;
        try {
          stats = checkDoc(v);
        } catch (e) {
          if (e instanceof Fail) fail(`${pp}${e.e.pointer}`, e.e.code, e.e.message);
          throw e;
        }
        for (const r of stats.imageRefs) countRemote(st, r.url, `${pp}${r.pointer}`);
      }, () => undefined);
      continue;
    }
    // Image-rule values keep the host's 4 KiB string limit (no formatting band).
    if (imageProps(type).includes(k)) {
      own(() => {
        out[k] = imageRef(v, pp, k);
        if (typeof v === "string" && v.startsWith("https://")) countRemote(st, v, pp);
      }, () => (out[k] = DATA_STANDIN));
    } else if (type === "mediaGallery" && k === "items" && Array.isArray(v)) {
      out[k] = v.map((it, i) => {
        if (!isObj(it)) return it;
        // Null prototype: an own `__proto__` key stays an own key (and stays an unknown field).
        const c = Object.assign(Object.create(null) as Obj, it);
        for (const f of ["thumb", "full", "poster"]) {
          if (f in it) {
            const fp = `${pp}/${i}/${f}`;
            const raw = it[f];
            own(() => {
              c[f] = imageRef(raw, fp, k);
              if (typeof raw === "string" && raw.startsWith("https://")) countRemote(st, raw, fp);
            }, () => (c[f] = DATA_STANDIN));
          }
        }
        return c;
      });
    } else out[k] = FORMATTED_PROP[type] === k ? fitFormatted(v) : v;
  }
  // Required in delivered form: stand-ins let the SDK check every other rule first (the host
  // checks props, then required props); the missing prop is reported after it (see sdkCheck).
  if (type === "text" && !("text" in n)) out.text = "x";
  if (type === "richText") {
    if (!("chunk" in n)) out.chunk = 1100;
    if (!("doc" in n)) out.html = "x";
  }
  return out;
}

/** Required props of the delivered form the SDK does not require (checked after the SDK's rules). */
function deliveredRequired(n: Obj, pointer: string): void {
  const type = n.type;
  const need = type === "text" ? ["text"] : type === "richText" ? ["chunk", "doc"] : [];
  for (const k of need) if (!(k in n)) fail(pointer, "missing-prop", `missing prop \`${k}\``);
}

/** Code point order (the host's JSON map order). */
function byCodePoint(a: string, b: string): number {
  const n = Math.min(a.length, b.length);
  for (let i = 0; i < n; i++) {
    const x = a.codePointAt(i)!;
    const y = b.codePointAt(i)!;
    if (x !== y) return x - y;
    if (x > 0xffff) i++;
  }
  return a.length - b.length;
}

function countRemote(st: WalkState, url: string, pointer: string): void {
  if (st.remote.has(url)) return;
  st.remote.add(url);
  if (st.remote.size > DELIVERED_LIMITS.maxRemoteImages) fail(pointer, "too-many-remote-images", "more than 200 distinct remote image URLs");
}

function unesc(seg: string): string {
  return seg.replace(/~1/g, "/").replace(/~0/g, "~");
}

/**
 * Run the SDK's rules on the node's plugin form, then report the error the host would report first:
 * errors of props in key order (the SDK's, this gate's own, and props delivered trees never carry),
 * then the node-level ones (required props, rules across props).
 */
function sdkCheck(form: Obj, pointer: string, st: WalkState): void {
  const isRoot = pointer === "";
  const tree = isRoot ? form : { type: "panel", children: [form] };
  let found: GateError | null = null;
  try {
    validateWireTree(tree);
  } catch (e) {
    const err = e as { code?: string; pointer?: string; message?: string };
    if (typeof err.code !== "string") throw e;
    let p = err.pointer ?? "";
    if (!isRoot) p = p.startsWith("/children/0") ? pointer + p.slice("/children/0".length) : pointer;
    else p = pointer + p;
    found = { pointer: p, code: err.code, message: err.message ?? err.code };
  }
  const candidates: { key: string | null; err: GateError }[] = [];
  if (found) {
    const prop = found.pointer.startsWith(`${pointer}/`) ? unesc(found.pointer.slice(pointer.length + 1).split("/")[0]!) : null;
    candidates.push({ key: prop, err: found });
  }
  if (st.own) candidates.push({ key: st.own.key, err: st.own.err });
  const extra = [...st.deliveredOnly].sort(byCodePoint)[0];
  if (extra !== undefined) {
    const why = extra === "html" || extra === "format" ? " (delivered richText carries `doc`)" : " (hostd formats it before delivery)";
    candidates.push({ key: extra, err: { pointer: `${pointer}/${esc(extra)}`, code: "unknown-prop", message: `unknown prop \`${extra}\`${why}` } });
  }
  if (!candidates.length) return;
  // Prop-level errors in key order first; a node-level error (key null) last.
  candidates.sort((a, b) => (a.key === null ? 1 : b.key === null ? -1 : byCodePoint(a.key, b.key)));
  throw new Fail(candidates[0]!.err);
}

function walk(v: unknown, pointer: string, depth: number, parent: string | null, st: WalkState): void {
  if (!isObj(v)) fail(pointer, "not-an-object", "a node must be an object");
  st.nodes++;
  if (st.nodes > DELIVERED_LIMITS.maxNodes) fail(pointer, "too-many-nodes", "more than 2,000 nodes");
  if (depth > DELIVERED_LIMITS.maxDepth) fail(pointer, "too-deep", "deeper than 32");
  const type = v.type;
  if (typeof type !== "string") fail(pointer, "missing-type", "a node needs a string `type`");
  if (!KNOWN.has(type)) fail(pointer, "unknown-type", `unknown node type \`${type.slice(0, 64)}\``);
  if (parent === null && type !== "panel") fail(pointer, "root-not-panel", "the root must be a panel");
  if (parent !== null && type === "panel") fail(pointer, "panel-not-root", "a panel can only be the root");
  if (parent === "list" && type !== "listItem") fail(pointer, "invalid-child", "list children must be listItems");
  st.deliveredOnly = [];
  st.own = null;
  const form = pluginForm(v, pointer, st);
  sdkCheck(form, pointer, st);
  deliveredRequired(v, pointer);
  if (type === "setting") settingChecks(v, pointer);
  if ("children" in v) {
    const cp = `${pointer}/children`;
    const children = v.children;
    if (!Array.isArray(children)) fail(cp, "invalid-prop", "invalid `children`: must be an array");
    if (children.length > 0 && !CONTAINERS.has(type)) fail(cp, "children-not-allowed", `\`${type}\` has no children`);
    children.forEach((c, i) => walk(c, `${cp}/${i}`, depth + 1, type, st));
    if (type === "card" && ("onClick" in v || "actions" in v || "details" in v)) {
      const i = children.findIndex((c) => containsFocusable(c));
      if (i >= 0) fail(`${cp}/${i}`, "focusable-in-card", "an interactive card must not contain focusable nodes");
    }
  }
}

/** Check a delivered tree; `null` when it may be drawn. */
export function checkDeliveredTree(tree: unknown): GateError | null {
  try {
    let json: string | undefined;
    try {
      json = JSON.stringify(tree);
    } catch {
      fail("", "not-an-object", "the tree is not JSON (cycle or unserialisable value)");
    }
    if (json === undefined) fail("", "not-an-object", "the tree is not JSON");
    const bytes = utf8Length(json);
    if (bytes > DELIVERED_LIMITS.maxDeliveredBytes) fail("", "tree-too-large", `tree is ${bytes} bytes; at most 2 MiB`);
    walk(tree, "", 1, null, { deliveredOnly: [], own: null, nodes: 0, handlers: 0, keys: new Set(), remote: new Set() });
    return null;
  } catch (e) {
    if (e instanceof Fail) return e.e;
    return { pointer: "", code: "internal", message: String(e) };
  }
}
