// SPDX-License-Identifier: MIT
/**
 * Validates a wire tree (handlers are `"h:<n>"` ids) against every rule of SPEC §6 the way the host
 * does before drawing it (`bathys_proto::ui::validate_tree` / `validate_tree_with`): same rules,
 * same order, same error codes and JSON Pointers. The shared fixtures in `schemas/fixtures/ui-trees/`
 * pin this down; the SDK's tests run every one of them through this function and compare code and
 * pointer.
 *
 * Order of checks:
 * - before the walk, the compact JSON size against the hard limit, 960 KiB (`tree-too-large`);
 * - per node, depth first:
 *   1. the node is an object (`not-an-object`); node count (`too-many-nodes`), depth (`too-deep`);
 *   2. `type` (`missing-type`, `unknown-type`); root/`panel`/`list` placement (`root-not-panel`,
 *      `panel-not-root`, `invalid-child`);
 *   3. every prop in code point order (the host's JSON map order): `key` (a string, unique in the
 *      tree: `duplicate-key`; on `setting` it is the setting key instead), unknown props
 *      (`unknown-prop`), then the prop's own rules (`invalid-prop`, `string-too-long`,
 *      `invalid-handler`, `too-many-handlers`, `too-many-remote-images`);
 *   4. required props in §6.1 order (`missing-prop`);
 *   5. rules across props: `key` where it is required (`missing-prop`), `details` vs
 *      `actions.options`, `dateStyle` without `date`, `date`/`number` and their `{}`, ranges,
 *      `value` among `options`, `size` vs `width`/`height`, `code` copy text (`invalid-prop`), and,
 *      with a {@link TreeContext}, `instructions` and `setting` references (`unknown-reference`);
 *   6. `children`: an array (`invalid-prop`), allowed for this type (`children-not-allowed`), each
 *      child; then, for a `card` with `onClick`, `actions` or `details`, the first child holding a
 *      focusable node (`focusable-in-card`, at that child);
 * - after the walk, 512 KiB when the tree has no `richText` (`tree-too-large`).
 *
 * Limits written in chars count Unicode scalar values; limits in bytes count UTF-8 (§Conventions).
 */
import { charLength, utf8Length } from "../internal/json.js";
import { ICON_NAMES } from "./nodes.js";

/** Stable error codes, equal to `bathys_proto::ui::UiErrorKind::code()`. */
export type TreeErrorCode =
  | "tree-too-large"
  | "too-many-nodes"
  | "too-deep"
  | "too-many-handlers"
  | "too-many-remote-images"
  | "not-an-object"
  | "missing-type"
  | "unknown-type"
  | "root-not-panel"
  | "panel-not-root"
  | "invalid-child"
  | "children-not-allowed"
  | "unknown-prop"
  | "missing-prop"
  | "invalid-prop"
  | "string-too-long"
  | "invalid-handler"
  | "duplicate-key"
  | "focusable-in-card"
  | "unknown-reference"
  /** SDK only: the authored tree could not be turned into a wire tree (e.g. a function in a data prop). */
  | "not-serializable";

/** Limits the host enforces before drawing a tree (SPEC §6.3). */
export const LIMITS = Object.freeze({
  maxNodes: 2000,
  maxDepth: 32,
  /** Any string, in UTF-8 bytes (image data URLs and `richText.html` have their own limits). */
  maxStringBytes: 4 * 1024,
  /** Serialized tree, in UTF-8 bytes. */
  maxTreeBytes: 512 * 1024,
  /** Serialized tree that contains a `richText` node. */
  maxRichTextTreeBytes: 960 * 1024,
  /** Handler props (occurrences: one function used by two buttons counts twice; `actions` count). */
  maxHandlers: 500,
  /** `data:image/...;base64,…` image sources, the whole URL. */
  maxImageDataBytes: 256 * 1024,
  /** `richText.html`. */
  maxRichTextBytes: 256 * 1024,
  /** Remote (`https://`) URLs of images, posters, thumbnails and video sources. */
  maxUrlBytes: 2048,
  /** Distinct remote image URLs per tree. */
  maxRemoteImages: 200,
  /** `mediaGallery.items`. */
  maxGalleryItems: 64,
  /** Largest handler number (`Number.MAX_SAFE_INTEGER`). */
  maxHandlerNumber: Number.MAX_SAFE_INTEGER,
  /** Package-relative paths (`asset:<path>`), in characters. */
  maxAssetPathLength: 256,
  /** Largest `date` (9999-12-31T23:59:59Z), Unix seconds. */
  maxDate: 253402300799,
});

/** A tree that cannot be sent: wrong shape or over a limit. */
export class TreeError extends Error {
  override name = "TreeError";
  /**
   * Where: for wire-tree errors the JSON Pointer of the offending node or prop (`""` = root); for
   * errors found while serializing an authored tree a readable path such as `panel/section[0].title`.
   */
  readonly path: string;
  /** Machine-readable reason, the host's `UiErrorKind::code()` for the same problem. */
  readonly code: TreeErrorCode;
  /** JSON Pointer into the wire tree, when the error comes from wire validation. */
  readonly pointer: string | undefined;

  constructor(message: string, path: string, code: TreeErrorCode = "not-serializable", pointer?: string) {
    super(path ? `invalid UI tree at ${path}: ${message}` : `invalid UI tree: ${message}`);
    this.path = path;
    this.code = code;
    this.pointer = pointer;
  }
}

/**
 * What the manifest contributes to tree validation (§6.2; `bathys_proto::ui::PluginContext`):
 * `instructions` nodes name one of the plugin's `contributes.instructions` (and their step count
 * bounds `steps`), `setting` nodes one of its `settings` keys. Without a context those checks are
 * skipped, as in `validate_tree`.
 */
export interface TreeContext {
  /** Instruction id → number of steps. */
  instructions?: Readonly<Record<string, number>>;
  /** Setting keys. */
  settings?: readonly string[];
}

/** The {@link TreeContext} of a manifest (`Manifest::tree_context`). */
export function treeContextFromManifest(manifest: unknown): TreeContext {
  const ctx: { instructions: Record<string, number>; settings: string[] } = { instructions: Object.create(null), settings: [] };
  if (!isObject(manifest)) return ctx;
  const contributes = manifest.contributes;
  if (isObject(contributes) && Array.isArray(contributes.instructions)) {
    for (const ins of contributes.instructions) {
      if (isObject(ins) && typeof ins.id === "string") ctx.instructions[ins.id] = Array.isArray(ins.steps) ? ins.steps.length : 0;
    }
  }
  if (Array.isArray(manifest.settings)) {
    for (const s of manifest.settings) if (isObject(s) && typeof s.key === "string") ctx.settings.push(s.key);
  }
  return ctx;
}

type Kind =
  | { k: "str" }
  /** A string of `min`..`max` chars. */
  | { k: "chars"; min: number; max: number }
  | { k: "bool" }
  | { k: "handler" }
  | { k: "number" }
  /** Number > 0. */
  | { k: "step" }
  /** Number in [1, 4096]. */
  | { k: "dimension" }
  | { k: "enum"; values: readonly string[] }
  /** Integer in [min, max] (integral floats accepted). */
  | { k: "int"; min: number; max: number }
  | { k: "progress" }
  | { k: "image" }
  | { k: "url" }
  | { k: "icon" }
  | { k: "aspect" }
  | { k: "options" }
  | { k: "chipOptions" }
  | { k: "notches" }
  | { k: "tabs" }
  | { k: "details" }
  | { k: "actions" }
  | { k: "date" }
  | { k: "chunk" }
  | { k: "sources" }
  | { k: "gallery" }
  | { k: "html" }
  | { k: "tags" }
  | { k: "steps" };

interface PropSpec {
  readonly name: string;
  readonly kind: Kind;
  readonly required: boolean;
}

const r = (name: string, kind: Kind): PropSpec => ({ name, kind, required: true });
const o = (name: string, kind: Kind): PropSpec => ({ name, kind, required: false });

const STR: Kind = { k: "str" };
const BOOL: Kind = { k: "bool" };
const HANDLER: Kind = { k: "handler" };
const NUMBER: Kind = { k: "number" };
const en = (...values: string[]): Kind => ({ k: "enum", values });
const int = (min: number, max: number): Kind => ({ k: "int", min, max });

const ALIGN = en("start", "center", "end");
const VARIANT = en("body", "caption", "heading", "mono", "muted");
const TONE = en("neutral", "good", "warn", "bad");
const BUTTON_VARIANT = en("primary", "secondary", "danger");
const DATE_STYLE = en("short", "medium", "long");
const ICON: Kind = { k: "icon" };
const LABEL32: Kind = { k: "chars", min: 1, max: 32 };
const DETAILS: Kind = { k: "details" };
const ACTIONS: Kind = { k: "actions" };
const DATE: Kind = { k: "date" };
const IMAGE: Kind = { k: "image" };
const GAP: Kind = int(0, 4);

/** The §6.1 table: props per node type (besides `type`, `key`, `children`), in table order. */
const PROPS: Readonly<Record<string, readonly PropSpec[]>> = {
  panel: [o("title", STR)],
  section: [o("title", STR), o("subtitle", STR), o("collapsible", BOOL), o("defaultOpen", BOOL), o("onToggle", HANDLER)],
  row: [o("gap", GAP), o("align", ALIGN), o("wrap", BOOL)],
  column: [o("gap", GAP), o("align", ALIGN)],
  text: [
    o("text", STR),
    o("variant", VARIANT),
    o("wrap", BOOL),
    o("tone", TONE),
    o("focusStop", BOOL),
    o("date", DATE),
    o("dateStyle", DATE_STYLE),
    o("number", NUMBER),
    o("icon", ICON),
  ],
  image: [
    r("src", IMAGE),
    r("alt", STR),
    o("width", { k: "dimension" }),
    o("height", { k: "dimension" }),
    o("srcFull", IMAGE),
    o("fit", en("contain", "cover")),
    o("aspect", { k: "aspect" }),
    o("size", en("thumb", "inline", "hero")),
    o("lazy", BOOL),
    o("zoomable", BOOL),
  ],
  divider: [],
  spacer: [],
  progress: [r("value", { k: "progress" }), o("label", STR), o("tone", TONE)],
  badge: [r("text", STR), o("tone", TONE), o("icon", ICON)],
  button: [
    r("label", STR),
    o("icon", ICON),
    o("variant", BUTTON_VARIANT),
    o("disabled", BOOL),
    r("onClick", HANDLER),
    o("details", DETAILS),
    o("actionLabel", LABEL32),
    o("actions", ACTIONS),
  ],
  toggle: [
    r("label", STR),
    o("description", STR),
    r("value", BOOL),
    o("disabled", BOOL),
    r("onChange", HANDLER),
    o("details", DETAILS),
    o("actionLabel", LABEL32),
    o("actions", ACTIONS),
  ],
  slider: [
    r("label", STR),
    r("min", NUMBER),
    r("max", NUMBER),
    r("step", { k: "step" }),
    r("value", NUMBER),
    o("valueLabel", STR),
    o("notches", { k: "notches" }),
    r("onChange", HANDLER),
    o("details", DETAILS),
    o("actions", ACTIONS),
  ],
  select: [
    r("label", STR),
    r("options", { k: "options" }),
    r("value", STR),
    r("onChange", HANDLER),
    o("details", DETAILS),
    o("actionLabel", LABEL32),
    o("actions", ACTIONS),
  ],
  textField: [r("label", STR), r("value", STR), o("placeholder", STR), o("onChange", HANDLER), o("onSubmit", HANDLER), o("secret", BOOL)],
  list: [],
  listItem: [
    r("label", STR),
    o("description", STR),
    o("icon", ICON),
    o("trailing", STR),
    o("onClick", HANDLER),
    o("tone", TONE),
    o("details", DETAILS),
    o("actionLabel", LABEL32),
    o("actions", ACTIONS),
    o("date", DATE),
    o("dateStyle", DATE_STYLE),
    o("number", NUMBER),
  ],
  tabs: [r("tabs", { k: "tabs" }), r("value", STR), r("onChange", HANDLER)],
  code: [r("text", STR), o("copy", BOOL)],
  callout: [o("title", { k: "chars", min: 0, max: 80 }), r("text", STR), o("tone", TONE), o("focusStop", BOOL)],
  instructions: [r("id", STR), o("steps", { k: "steps" })],
  // `key` here is the manifest setting key, not a node key.
  setting: [r("key", STR)],
  video: [
    o("title", STR),
    r("poster", IMAGE),
    r("sources", { k: "sources" }),
    o("dash", { k: "url" }),
    o("autoplay", en("muted", "off")),
    o("loop", BOOL),
  ],
  richText: [r("html", { k: "html" }), o("format", en("html", "bbcode", "markdown")), o("chunk", { k: "chunk" }), o("clamp", int(1, 50))],
  mediaGallery: [r("items", { k: "gallery" }), o("dwellMs", int(1000, 60000)), o("startIndex", int(0, 63)), o("onIndexChange", HANDLER)],
  card: [
    o("tone", TONE),
    o("onClick", HANDLER),
    o("actionLabel", LABEL32),
    o("actions", ACTIONS),
    o("details", DETAILS),
    o("clampLines", int(1, 20)),
  ],
  chips: [r("value", STR), r("options", { k: "chipOptions" }), r("onChange", HANDLER)],
  skeleton: [r("shape", en("lines", "hero", "strip", "bars")), o("count", int(1, 12))],
  tags: [r("items", { k: "tags" })],
  field: [r("label", { k: "chars", min: 1, max: 80 }), o("value", STR), o("date", DATE), o("dateStyle", DATE_STYLE), o("number", NUMBER)],
};

/** The props of each node type (besides `type`, `key`, `children`) in §6.1 table order; `setting`'s `key` is its setting key. */
export const NODE_PROPS: Readonly<Record<string, readonly string[]>> = Object.freeze(
  Object.fromEntries(Object.entries(PROPS).map(([t, specs]) => [t, Object.freeze(specs.map((sp) => sp.name))])),
);

/** Node types that must carry a `key` (`section` only with `collapsible: true`). */
const KEY_REQUIRED: ReadonlySet<string> = new Set(["video", "mediaGallery"]);
const CONTAINERS: ReadonlySet<string> = new Set(["panel", "section", "row", "column", "list", "tabs", "card"]);
const IMAGE_EXTENSIONS: readonly string[] = ["png", "jpg", "jpeg", "webp"];
const DATA_MIMES: readonly string[] = ["png", "jpeg", "webp"];
const ICONS: ReadonlySet<string> = new Set(ICON_NAMES);
const MAX_SAFE_DIGITS = String(Number.MAX_SAFE_INTEGER);

/**
 * General_Category Cf of Unicode 15.1, the table bathys-proto uses (`is_format_char`), so the SDK
 * does not depend on the JavaScript engine's Unicode version.
 */
const FORMAT_CHARS: ReadonlyArray<readonly [number, number]> = [
  [0x00ad, 0x00ad],
  [0x0600, 0x0605],
  [0x061c, 0x061c],
  [0x06dd, 0x06dd],
  [0x070f, 0x070f],
  [0x0890, 0x0891],
  [0x08e2, 0x08e2],
  [0x180e, 0x180e],
  [0x200b, 0x200f],
  [0x202a, 0x202e],
  [0x2060, 0x2064],
  [0x2066, 0x206f],
  [0xfeff, 0xfeff],
  [0xfff9, 0xfffb],
  [0x110bd, 0x110bd],
  [0x110cd, 0x110cd],
  [0x13430, 0x1343f],
  [0x1bca0, 0x1bca3],
  [0x1d173, 0x1d17a],
  [0xe0001, 0xe0001],
  [0xe0020, 0xe007f],
];

/** Is `cp` a format character (Cf)? */
export function isFormatChar(cp: number): boolean {
  return FORMAT_CHARS.some(([lo, hi]) => cp >= lo && cp <= hi);
}

/** Text a `code` node with a Copy button may not hold: Cc other than LF and TAB, or Cf (§6.2). */
function hasCopyForbidden(s: string): boolean {
  for (const ch of s) {
    const cp = ch.codePointAt(0)!;
    if (((cp <= 0x1f || (cp >= 0x7f && cp <= 0x9f)) && cp !== 0x0a && cp !== 0x09) || isFormatChar(cp)) return true;
  }
  return false;
}

/** Is `s` a handler id `h:<n>` the host accepts? */
export function isHandlerId(s: unknown): s is `h:${number}` {
  if (typeof s !== "string" || !s.startsWith("h:")) return false;
  const d = s.slice(2);
  if (d.length === 0 || d.length > MAX_SAFE_DIGITS.length || !/^[0-9]+$/.test(d)) return false;
  if (d.length > 1 && d[0] === "0") return false;
  return d.length < MAX_SAFE_DIGITS.length || d <= MAX_SAFE_DIGITS;
}

/** Why `p` is not a package-relative path (`bathys_proto` `check_rel_path`), or `undefined`. */
export function packagePathProblem(p: string): string | undefined {
  if (p.length === 0 || p.length > LIMITS.maxAssetPathLength) return `must be 1 to ${LIMITS.maxAssetPathLength} characters`;
  if (p.startsWith("/")) return "must be relative to the package root, not absolute";
  const segments = p.split("/");
  if (segments.some((s) => s === "." || s === "..")) return "must stay inside the package (no `.` or `..` segments)";
  if (!segments.every((s) => /^[A-Za-z0-9_-][A-Za-z0-9._-]*$/.test(s))) {
    return "segments must match [A-Za-z0-9_-][A-Za-z0-9._-]* (no empty or hidden segments)";
  }
  return undefined;
}

/** A package path of a raster image (`bathys_proto::rules::is_image_path`). */
function isImagePath(p: string): boolean {
  const dot = p.lastIndexOf(".");
  return packagePathProblem(p) === undefined && dot >= 0 && IMAGE_EXTENSIONS.includes(p.slice(dot + 1));
}

const PRIVATE_HOST_SUFFIXES: readonly string[] = ["localhost", "local", "internal", "lan", "localdomain", "home.arpa"];

const isLowerAlnum = (c: string): boolean => (c >= "a" && c <= "z") || (c >= "0" && c <= "9");

/** One DNS label: `[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?`. */
function isLabel(l: string): boolean {
  if (l.length === 0 || l.length > 63 || !isLowerAlnum(l[0]!) || !isLowerAlnum(l[l.length - 1]!)) return false;
  for (const c of l) if (!isLowerAlnum(c) && c !== "-") return false;
  return true;
}

/**
 * Why `s` is not a public hostname under the §3.2 rules (`bathys_proto::rules::check_hostname`):
 * lowercase, at least two labels, the last starting with a letter (no IP literals), ≤ 253 chars,
 * no `*` or port, not a local or private name.
 */
export function hostnameProblem(s: string): string | undefined {
  if (s.length === 0 || s.length > 253) return "must be 1 to 253 characters";
  if (s.includes("*")) return "wildcards are not allowed";
  if (s.includes(":")) return "ports and IPv6 literals are not allowed";
  if (/[A-Z]/.test(s)) return "must be lowercase";
  const labels = s.split(".");
  if (labels.length < 2) return "must be a fully qualified hostname with at least two labels";
  if (!labels.every(isLabel)) return "each label must be 1 to 63 of [a-z0-9-], not starting or ending with `-`";
  const last = labels[labels.length - 1]!;
  if (!(last[0]! >= "a" && last[0]! <= "z")) return "IP addresses are not allowed; use a hostname";
  for (const suffix of PRIVATE_HOST_SUFFIXES) {
    if (s === suffix || s.endsWith(`.${suffix}`)) return "local or private network names are not allowed";
  }
  return undefined;
}

/** Visible ASCII except `\`, after a leading `/`, `?` or `#` (or nothing). */
function urlTailOk(tail: string): boolean {
  if (tail.length === 0) return true;
  if (tail[0] !== "/" && tail[0] !== "?" && tail[0] !== "#") return false;
  for (let i = 0; i < tail.length; i++) {
    const c = tail.charCodeAt(i);
    if (c < 0x21 || c > 0x7e || c === 0x5c) return false;
  }
  return true;
}

/**
 * Why `s` is not a web URL a plugin may use (`bathys_proto::rules::parse_web_url`, §5.3, §5.4,
 * §6.2): `https://` only, ≤ `maxBytes` UTF-8 bytes, no userinfo, a public hostname (§3.2 rules after
 * ASCII lowercasing), an optional decimal port, and a tail of visible ASCII without `\`.
 * Returns `{port}` for a valid URL.
 */
export function webUrlProblem(s: string, maxBytes: number = LIMITS.maxUrlBytes): string | { port: number | undefined } {
  if (utf8Length(s) > maxBytes) return "URL is too long";
  if (!s.startsWith("https://")) return "must be an https:// URL";
  const rest = s.slice("https://".length);
  const m = /[/?#]/.exec(rest);
  const end = m ? m.index : rest.length;
  const authority = rest.slice(0, end);
  const tail = rest.slice(end);
  if (authority.includes("@")) return "URL must not carry a user name or password";
  if (authority.includes("\\") || !urlTailOk(tail)) return "URL may contain only visible ASCII characters and no backslash";
  let host = authority;
  let port: number | undefined;
  const colon = authority.lastIndexOf(":");
  if (colon >= 0) {
    const p = authority.slice(colon + 1);
    if (p.length === 0 || p.length > 5 || !/^[0-9]+$/.test(p) || Number(p) > 65535) return "invalid port";
    host = authority.slice(0, colon);
    port = Number(p);
  }
  if (hostnameProblem(host.replace(/[A-Z]+/g, (x) => x.toLowerCase())) !== undefined) {
    return "URL host must be a public hostname (no IP address, no local name)";
  }
  return { port };
}

/**
 * Why `s` is not an `https://` URL of an image or video source in a UI tree (§6.2, §6.4;
 * `bathys_proto::rules::check_media_url`): a web URL ({@link webUrlProblem}) ≤ 2,048 bytes without
 * a port. `undefined` when it is fine.
 */
export function mediaUrlProblem(s: string): string | undefined {
  const res = webUrlProblem(s, LIMITS.maxUrlBytes);
  if (typeof res === "string") return res;
  return res.port !== undefined ? "media URLs must not carry a port" : undefined;
}

function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

function isNumber(v: unknown): v is number {
  return typeof v === "number" && Number.isFinite(v);
}

/** An integer (JSON Schema `integer`: integral floats too) with |n| < 2^53, like the host's `float_int`. */
function intOf(v: unknown): number | undefined {
  return isNumber(v) && Number.isInteger(v) && Math.abs(v) < 2 ** 53 ? v : undefined;
}

function has(obj: Record<string, unknown>, key: string): boolean {
  return Object.prototype.hasOwnProperty.call(obj, key);
}

/** Code point order (= UTF-8 byte order), the iteration order of the host's JSON maps. */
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

function sortedKeys(obj: Record<string, unknown>): string[] {
  return Object.keys(obj).sort(byCodePoint);
}

function escape(key: string): string {
  return key.replace(/~/g, "~0").replace(/\//g, "~1");
}

function isBase64(s: string): boolean {
  if (s.length === 0 || s.length % 4 !== 0) return false;
  let pad = 0;
  while (pad < s.length && s[s.length - 1 - pad] === "=") pad++;
  return pad <= 2 && /^[A-Za-z0-9+/]*$/.test(s.slice(0, s.length - pad));
}

function placeholders(s: string): number {
  return s.split("{}").length - 1;
}

function cardIsInteractive(n: Record<string, unknown>): boolean {
  return has(n, "onClick") || has(n, "actions") || has(n, "details");
}

/** Is this node focusable (§6.1 focusable column; `bathys_proto::ui::is_focusable_node`)? Its children are not considered. */
export function isFocusableNode(v: unknown): boolean {
  if (!isObject(v)) return false;
  const flag = (k: string): boolean => v[k] === true;
  switch (v.type) {
    case "button":
      return !flag("disabled");
    case "toggle":
    case "slider":
    case "select":
    case "textField":
    case "tabs":
    case "instructions":
    case "setting":
    case "video":
    case "mediaGallery":
    case "chips":
      return true;
    case "section":
      return flag("collapsible");
    case "text":
    case "callout":
      return flag("focusStop");
    case "image":
      return flag("zoomable");
    case "listItem":
      return has(v, "onClick") || has(v, "details") || has(v, "actions");
    case "code":
      return v.copy !== false;
    case "richText":
      return has(v, "clamp") || !isNumber(v.chunk) || v.chunk !== 0;
    case "card":
      return cardIsInteractive(v);
    default:
      return false;
  }
}

/** Does this node or any descendant focus? */
export function containsFocusable(v: unknown): boolean {
  return isFocusableNode(v) || (isObject(v) && Array.isArray(v.children) && v.children.some(containsFocusable));
}

/** Statistics of a valid tree. */
export interface TreeStats {
  nodes: number;
  /** Depth (root = 1). */
  depth: number;
  /** Handler props, `actions` handlers included. */
  handlers: number;
  /** UTF-8 size of `JSON.stringify(tree)`. */
  bytes: number;
  /** `richText` nodes. */
  richTexts: number;
  /** Distinct remote image URLs. */
  remoteImages: number;
}

/**
 * Checks a wire tree against SPEC §6 the way the host does. Throws {@link TreeError} (with
 * `code` and `pointer`) for the first problem; returns the tree's statistics otherwise. With a
 * `context` (the plugin's manifest, see {@link treeContextFromManifest}) it also checks that
 * `instructions` and `setting` nodes name the plugin's own instructions and settings, as
 * `validate_tree_with` does.
 */
export function validateWireTree(tree: unknown, context?: TreeContext): TreeStats {
  const fail = (pointer: string, code: TreeErrorCode, message: string): never => {
    throw new TreeError(message, pointer, code, pointer);
  };
  const invalid = (pointer: string, prop: string, reason: string): never => fail(pointer, "invalid-prop", `invalid \`${prop}\`: ${reason}`);
  const checkString = (pointer: string, s: string, max: number): void => {
    if (s.length * 3 > max) {
      const bytes = utf8Length(s);
      if (bytes > max) fail(pointer, "string-too-long", `string is ${bytes} bytes; at most ${max} allowed`);
    }
  };
  const str = (pointer: string, prop: string, v: unknown): string => {
    if (typeof v !== "string") invalid(pointer, prop, "must be a string");
    checkString(pointer, v as string, LIMITS.maxStringBytes);
    return v as string;
  };
  const chars = (pointer: string, prop: string, v: unknown, min: number, max: number): void => {
    const n = charLength(str(pointer, prop, v));
    if (n < min || n > max) invalid(pointer, prop, `must be ${min} to ${max} characters`);
  };

  let json: string | undefined;
  try {
    json = JSON.stringify(tree);
  } catch {
    json = undefined;
  }
  const bytes = json === undefined ? 0 : utf8Length(json);
  if (bytes > LIMITS.maxRichTextTreeBytes) {
    fail("", "tree-too-large", `tree is ${bytes} bytes; at most ${LIMITS.maxRichTextTreeBytes} allowed`);
  }
  const stats: TreeStats = { nodes: 0, depth: 0, handlers: 0, bytes, richTexts: 0, remoteImages: 0 };
  const keys = new Set<string>();
  const remote = new Set<string>();

  const handler = (pp: string, name: string, v: unknown): void => {
    if (typeof v !== "string") invalid(pp, name, "must be a handler id string `h:<n>`");
    checkString(pp, v as string, LIMITS.maxStringBytes);
    if (!isHandlerId(v)) fail(pp, "invalid-handler", `invalid handler id \`${String(v)}\` (expected \`h:<n>\`)`);
    stats.handlers++;
    if (stats.handlers > LIMITS.maxHandlers) fail(pp, "too-many-handlers", `more than ${LIMITS.maxHandlers} handlers`);
  };

  /** An image-rule value (`image.src`, `srcFull`, `video.poster`, gallery `thumb`/`full`/`poster`). */
  const imageSrc = (pp: string, name: string, v: unknown): void => {
    if (typeof v !== "string") invalid(pp, name, "must be a string");
    const s = v as string;
    if (s.startsWith("asset:")) {
      checkString(pp, s, LIMITS.maxStringBytes);
      if (!isImagePath(s.slice("asset:".length))) invalid(pp, name, "asset must be a package path ending in .png, .jpg, .jpeg or .webp");
      return;
    }
    if (s.startsWith("data:image/")) {
      checkString(pp, s, LIMITS.maxImageDataBytes);
      const rest = s.slice("data:image/".length);
      const mime = DATA_MIMES.find((m) => rest.startsWith(`${m};base64,`));
      if (mime === undefined) invalid(pp, name, "data URL must be data:image/png|jpeg|webp;base64,…");
      if (!isBase64(rest.slice(`${mime};base64,`.length))) invalid(pp, name, "data URL payload is not padded base64");
      return;
    }
    if (/^data-sha256:[0-9a-f]{64}$/.test(s)) invalid(pp, name, "data-sha256: references exist only in delivered trees");
    checkString(pp, s, LIMITS.maxStringBytes);
    if (s.startsWith("https://")) {
      const problem = mediaUrlProblem(s);
      if (problem) invalid(pp, name, problem);
      if (!remote.has(s)) {
        remote.add(s);
        stats.remoteImages++;
        if (stats.remoteImages > LIMITS.maxRemoteImages) {
          fail(pp, "too-many-remote-images", `more than ${LIMITS.maxRemoteImages} distinct remote image URLs`);
        }
      }
      return;
    }
    invalid(pp, name, "must be `asset:<path>`, a data:image/png|jpeg|webp;base64 URL or an https:// URL");
  };

  const httpsUrl = (pp: string, name: string, v: unknown): void => {
    const problem = mediaUrlProblem(str(pp, name, v));
    if (problem) invalid(pp, name, problem);
  };

  const videoSources = (pp: string, name: string, v: unknown): void => {
    if (!Array.isArray(v)) invalid(pp, name, "must be an array");
    const list = v as unknown[];
    if (list.length < 1 || list.length > 8) invalid(pp, name, "must have 1 to 8 sources");
    list.forEach((it, i) => {
      const ip = `${pp}/${i}`;
      if (!isObject(it)) invalid(ip, name, "items must be objects");
      const src = it as Record<string, unknown>;
      for (const k of sortedKeys(src)) if (k !== "url" && k !== "type") invalid(`${ip}/${escape(k)}`, name, `unknown item field \`${k}\``);
      if (!has(src, "url")) invalid(`${ip}/url`, name, "item is missing `url`");
      httpsUrl(`${ip}/url`, name, src.url);
      if (has(src, "type") && utf8Length(str(`${ip}/type`, name, src.type)) > 128) invalid(`${ip}/type`, name, "a MIME type of at most 128 bytes");
    });
  };

  /** `[{a: string|number, b: string}]` items (options, tabs, notches, chips); returns the first fields. */
  const items = (pp: string, name: string, v: unknown, idField: string, numeric: boolean): unknown[] => {
    if (!Array.isArray(v)) invalid(pp, name, "must be an array");
    const firsts: unknown[] = [];
    (v as unknown[]).forEach((item, i) => {
      const ip = `${pp}/${i}`;
      if (!isObject(item)) invalid(ip, name, "items must be objects");
      const obj = item as Record<string, unknown>;
      for (const k of sortedKeys(obj)) {
        if (k !== idField && k !== "label") invalid(`${ip}/${escape(k)}`, name, `unknown item field \`${k}\``);
      }
      for (const [field, isNum] of [
        [idField, numeric],
        ["label", false],
      ] as const) {
        const fp = `${ip}/${field}`;
        const x = obj[field];
        if (!has(obj, field)) invalid(fp, name, `item is missing \`${field}\``);
        else if (isNum && isNumber(x)) continue;
        else if (!isNum && typeof x === "string") checkString(fp, x, LIMITS.maxStringBytes);
        else invalid(fp, name, `item \`${field}\` must be ${isNum ? "a number" : "a string"}`);
      }
      firsts.push(obj[idField]);
    });
    return firsts;
  };

  const uniqueFirsts = (pp: string, name: string, firsts: unknown[], what: string): void => {
    const seen = new Set<string>();
    firsts.forEach((f, i) => {
      const id = JSON.stringify(f);
      if (seen.has(id)) invalid(`${pp}/${i}/${what}`, name, `\`${what}\` values must be unique`);
      seen.add(id);
    });
  };

  const details = (pp: string, v: unknown): void => {
    const name = "details";
    if (!isObject(v)) invalid(pp, name, "must be an object {title, body, lines?}");
    const d = v as Record<string, unknown>;
    for (const k of sortedKeys(d)) if (k !== "title" && k !== "body" && k !== "lines") invalid(`${pp}/${escape(k)}`, name, `unknown field \`${k}\``);
    if (!has(d, "title")) invalid(pp, name, "missing `title`");
    chars(`${pp}/title`, name, d.title, 1, 80);
    if (!has(d, "body")) invalid(pp, name, "missing `body`");
    if (str(`${pp}/body`, name, d.body).length === 0) invalid(`${pp}/body`, name, "`body` must be 1 byte to 4 KiB");
    if (has(d, "lines")) {
      const lp = `${pp}/lines`;
      if (!Array.isArray(d.lines)) invalid(lp, name, "`lines` must be an array");
      const lines = d.lines as unknown[];
      if (lines.length > 32) invalid(lp, name, "at most 32 lines");
      lines.forEach((l, i) => chars(`${lp}/${i}`, name, l, 0, 200));
    }
  };

  const actions = (pp: string, v: unknown): void => {
    const name = "actions";
    if (!isObject(v)) invalid(pp, name, "must be an object {secondary?, options?}");
    const a = v as Record<string, unknown>;
    if (Object.keys(a).length === 0) invalid(pp, name, "needs `secondary` or `options`");
    for (const k of sortedKeys(a)) {
      const ap = `${pp}/${escape(k)}`;
      if (k !== "secondary" && k !== "options") invalid(ap, name, `unknown action \`${k}\``);
      if (!isObject(a[k])) invalid(ap, name, "an action is {label, handler}");
      const act = a[k] as Record<string, unknown>;
      for (const f of sortedKeys(act)) if (f !== "label" && f !== "handler") invalid(`${ap}/${escape(f)}`, name, `unknown field \`${f}\``);
      if (!has(act, "label")) invalid(ap, name, "missing `label`");
      chars(`${ap}/label`, name, act.label, 1, 32);
      if (!has(act, "handler")) invalid(ap, name, "missing `handler`");
      handler(`${ap}/handler`, name, act.handler);
    }
  };

  const gallery = (pp: string, v: unknown): void => {
    const name = "items";
    if (!Array.isArray(v)) invalid(pp, name, "must be an array");
    const list = v as unknown[];
    if (list.length < 1 || list.length > LIMITS.maxGalleryItems) invalid(pp, name, `must have 1 to ${LIMITS.maxGalleryItems} items`);
    const itemKeys = new Set<string>();
    list.forEach((item, i) => {
      const ip = `${pp}/${i}`;
      if (!isObject(item)) invalid(ip, name, "items must be objects");
      const it = item as Record<string, unknown>;
      const allowed =
        it.kind === "image"
          ? ["kind", "key", "thumb", "full", "title"]
          : it.kind === "video"
            ? ["kind", "key", "thumb", "poster", "sources", "dash", "title"]
            : invalid(`${ip}/kind`, name, '`kind` must be "image" or "video"');
      for (const k of sortedKeys(it)) if (!allowed.includes(k)) invalid(`${ip}/${escape(k)}`, name, `unknown item field \`${k}\``);
      const required = it.kind === "image" ? ["key", "thumb", "full"] : ["key", "thumb", "poster", "sources"];
      for (const f of required) if (!has(it, f)) invalid(`${ip}/${f}`, name, `item is missing \`${f}\``);
      const key = str(`${ip}/key`, name, it.key);
      if (itemKeys.has(key)) invalid(`${ip}/key`, name, "item keys must be unique");
      itemKeys.add(key);
      for (const f of ["thumb", "full", "poster"]) if (has(it, f)) imageSrc(`${ip}/${f}`, name, it[f]);
      if (has(it, "sources")) videoSources(`${ip}/sources`, name, it.sources);
      if (has(it, "dash")) httpsUrl(`${ip}/dash`, name, it.dash);
      if (has(it, "title")) str(`${ip}/title`, name, it.title);
    });
  };

  const prop = (pp: string, spec: PropSpec, v: unknown): void => {
    const { name, kind } = spec;
    switch (kind.k) {
      case "str":
        str(pp, name, v);
        return;
      case "chars":
        chars(pp, name, v, kind.min, kind.max);
        return;
      case "bool":
        if (typeof v !== "boolean") invalid(pp, name, "must be a boolean");
        return;
      case "handler":
        handler(pp, name, v);
        return;
      case "number":
        if (!isNumber(v)) invalid(pp, name, "must be a number");
        return;
      case "step":
        if (!isNumber(v) || !(v > 0)) invalid(pp, name, "must be a number greater than 0");
        return;
      case "dimension":
        if (!isNumber(v) || v < 1 || v > 4096) invalid(pp, name, "must be 1 to 4096 logical pixels");
        return;
      case "enum":
        if (typeof v !== "string" || !kind.values.includes(v)) invalid(pp, name, `must be one of ${kind.values.join(", ")}`);
        return;
      case "int": {
        const n = intOf(v);
        if (n === undefined || n < kind.min || n > kind.max) invalid(pp, name, `must be an integer from ${kind.min} to ${kind.max}`);
        return;
      }
      case "chunk": {
        const n = intOf(v);
        if (n === undefined || (n !== 0 && (n < 80 || n > 2000))) invalid(pp, name, "must be 0 or an integer from 80 to 2000");
        return;
      }
      case "date": {
        const n = intOf(v);
        if (n === undefined || n < 0 || n > LIMITS.maxDate) invalid(pp, name, `must be integer Unix seconds from 0 to ${LIMITS.maxDate}`);
        return;
      }
      case "progress":
        if (v !== null && (!isNumber(v) || v < 0 || v > 1)) invalid(pp, name, "must be a number from 0 to 1, or null for busy");
        return;
      case "image":
        imageSrc(pp, name, v);
        return;
      case "url":
        httpsUrl(pp, name, v);
        return;
      case "icon": {
        const s = str(pp, name, v);
        if (!ICONS.has(s) && !(s.startsWith("asset:") && isImagePath(s.slice("asset:".length)))) {
          invalid(pp, name, "must be an icon name from §6.7 or an asset: path to a png, jpg, jpeg or webp");
        }
        return;
      }
      case "aspect": {
        const s = str(pp, name, v);
        const colon = s.indexOf(":");
        const part = (p: string): boolean => p.length >= 1 && p.length <= 3 && /^[0-9]+$/.test(p) && p[0] !== "0";
        if (colon < 0 || !part(s.slice(0, colon)) || !part(s.slice(colon + 1))) {
          invalid(pp, name, "must look like 16:9 (^[1-9][0-9]{0,2}:[1-9][0-9]{0,2}$)");
        }
        return;
      }
      case "options": {
        const firsts = items(pp, name, v, "value", false);
        if (firsts.length < 1 || firsts.length > 64) invalid(pp, name, "must have 1 to 64 options");
        uniqueFirsts(pp, name, firsts, "value");
        return;
      }
      case "chipOptions": {
        const firsts = items(pp, name, v, "value", false);
        if (firsts.length < 1 || firsts.length > 12) invalid(pp, name, "must have 1 to 12 options");
        uniqueFirsts(pp, name, firsts, "value");
        (v as Array<Record<string, unknown>>).forEach((it, i) => chars(`${pp}/${i}/label`, name, it.label, 1, 32));
        return;
      }
      case "notches":
        if (items(pp, name, v, "value", true).length > 32) invalid(pp, name, "at most 32 notches");
        return;
      case "tabs": {
        const firsts = items(pp, name, v, "id", false);
        if (firsts.length < 1 || firsts.length > 12) invalid(pp, name, "must have 1 to 12 tabs");
        uniqueFirsts(pp, name, firsts, "id");
        return;
      }
      case "tags": {
        if (!Array.isArray(v)) invalid(pp, name, "must be an array of strings");
        const list = v as unknown[];
        if (list.length < 1 || list.length > 64) invalid(pp, name, "must have 1 to 64 items");
        list.forEach((t, i) => chars(`${pp}/${i}`, name, t, 1, 64));
        return;
      }
      case "details":
        details(pp, v);
        return;
      case "actions":
        actions(pp, v);
        return;
      case "steps": {
        if (!Array.isArray(v)) invalid(pp, name, "must be an array of step indexes");
        const list = v as unknown[];
        if (list.length < 1 || list.length > 12) invalid(pp, name, "must have 1 to 12 step indexes");
        const seen = new Set<number>();
        list.forEach((s, i) => {
          const n = intOf(s);
          if (n === undefined || n < 0 || n > 11) invalid(`${pp}/${i}`, name, "a 0-based step index from 0 to 11");
          if (seen.has(n!)) invalid(`${pp}/${i}`, name, "step indexes must be unique");
          seen.add(n!);
        });
        return;
      }
      case "sources":
        videoSources(pp, name, v);
        return;
      case "html": {
        if (typeof v !== "string") invalid(pp, name, "must be a string");
        checkString(pp, v as string, LIMITS.maxRichTextBytes);
        if ((v as string).length === 0) invalid(pp, name, "must be 1 byte to 256 KiB");
        return;
      }
      case "gallery":
        gallery(pp, v);
        return;
    }
  };

  /** Rules across props of one node (props are valid on their own by now). */
  const crossChecks = (ty: string, n: Record<string, unknown>, pointer: string): void => {
    const at = (p: string): string => `${pointer}/${p}`;
    if ((KEY_REQUIRED.has(ty) || (ty === "section" && n.collapsible === true)) && !has(n, "key")) {
      fail(pointer, "missing-prop", "missing required prop `key`");
    }
    if (has(n, "details") && isObject(n.actions) && has(n.actions, "options")) {
      invalid(at("details"), "details", "a node with details must not also have actions.options");
    }
    if (has(n, "dateStyle") && !has(n, "date")) invalid(at("dateStyle"), "dateStyle", "needs `date`");
    const formatted = (host: string, required: boolean): void => {
      const hasDate = has(n, "date");
      const hasNum = has(n, "number");
      if (hasDate && hasNum) invalid(at("number"), "number", "`date` and `number` exclude each other");
      if (required && !has(n, host) && !hasDate && !hasNum) invalid(pointer, host, `needs at least one of \`${host}\`, \`date\`, \`number\``);
      if ((hasDate || hasNum) && typeof n[host] === "string" && placeholders(n[host] as string) !== 1) {
        invalid(at(host), host, "with `date` or `number`, must contain `{}` exactly once");
      }
    };
    switch (ty) {
      case "text":
        formatted("text", true);
        break;
      case "listItem":
        formatted("description", false);
        break;
      case "field":
        formatted("value", true);
        break;
      case "slider": {
        const min = n.min as number;
        const max = n.max as number;
        if (min >= max) invalid(at("max"), "max", "must be greater than `min`");
        const value = n.value as number;
        if (value < min || value > max) invalid(at("value"), "value", "must be within [min, max]");
        if (Array.isArray(n.notches)) {
          (n.notches as Array<Record<string, unknown>>).forEach((notch, i) => {
            const x = notch.value as number;
            if (x < min || x > max) invalid(`${pointer}/notches/${i}/value`, "notches", "values must be within [min, max]");
          });
        }
        break;
      }
      case "select":
      case "chips":
        if (!(n.options as Array<Record<string, unknown>>).some((op) => op.value === n.value)) invalid(at("value"), "value", "must be one of the option values");
        break;
      case "tabs":
        if (!(n.tabs as Array<Record<string, unknown>>).some((t) => t.id === n.value)) invalid(at("value"), "value", "must be one of the tab ids");
        break;
      case "image":
        if (has(n, "size") && (has(n, "width") || has(n, "height"))) invalid(at("size"), "size", "`size` and `width`/`height` exclude each other");
        break;
      case "code":
        if (n.copy !== false && hasCopyForbidden(n.text as string)) {
          invalid(at("text"), "text", "with copy, must not contain control (other than LF and TAB) or format characters");
        }
        break;
      case "mediaGallery":
        if (has(n, "startIndex") && (n.startIndex as number) >= (n.items as unknown[]).length) invalid(at("startIndex"), "startIndex", "must be a valid item index");
        break;
      case "instructions": {
        if (context === undefined) break;
        const id = n.id as string;
        const count = context.instructions !== undefined && has(context.instructions, id) ? context.instructions[id] : undefined;
        if (count === undefined) fail(at("id"), "unknown-reference", `\`${id}\` is not one of the plugin's instructions`);
        if (Array.isArray(n.steps)) {
          (n.steps as number[]).forEach((s, i) => {
            if (s >= count!) fail(`${pointer}/steps/${i}`, "unknown-reference", `instruction \`${id}\` has ${count} steps`);
          });
        }
        break;
      }
      case "setting": {
        if (context === undefined) break;
        const key = n.key as string;
        if (!(context.settings ?? []).includes(key)) fail(at("key"), "unknown-reference", `\`${key}\` is not one of the plugin's settings`);
        break;
      }
    }
  };

  const node = (v: unknown, pointer: string, depth: number, parent: string | undefined): void => {
    if (!isObject(v)) fail(pointer, "not-an-object", "node must be an object");
    const obj = v as Record<string, unknown>;
    stats.nodes++;
    if (stats.nodes > LIMITS.maxNodes) fail(pointer, "too-many-nodes", `more than ${LIMITS.maxNodes} nodes`);
    if (depth > LIMITS.maxDepth) fail(pointer, "too-deep", `deeper than ${LIMITS.maxDepth} levels`);
    stats.depth = Math.max(stats.depth, depth);

    const type = obj.type;
    if (typeof type !== "string") fail(pointer, "missing-type", "node has no string `type`");
    const ty = type as string;
    const specs = has(PROPS, ty) ? PROPS[ty] : undefined;
    if (specs === undefined) {
      checkString(`${pointer}/type`, ty, LIMITS.maxStringBytes);
      fail(pointer, "unknown-type", `unknown node type \`${ty}\``);
    }
    if (parent === undefined && ty !== "panel") fail(pointer, "root-not-panel", "the root node must be a `panel`");
    if (parent !== undefined && ty === "panel") fail(pointer, "panel-not-root", "`panel` is allowed only as the root");
    if (parent === "list" && ty !== "listItem") fail(pointer, "invalid-child", `\`list\` cannot contain \`${ty}\``);
    if (ty === "richText") stats.richTexts++;

    for (const k of sortedKeys(obj)) {
      const pv = obj[k];
      const pp = `${pointer}/${escape(k)}`;
      if (k === "type" || k === "children") continue;
      // `setting` nodes have a `key` prop (the setting key), and no node key.
      if (k === "key" && ty !== "setting") {
        if (typeof pv !== "string") invalid(pp, "key", "must be a string");
        checkString(pp, pv as string, LIMITS.maxStringBytes);
        if (keys.has(pv as string)) fail(pp, "duplicate-key", `key \`${String(pv)}\` is used twice in the tree`);
        keys.add(pv as string);
        continue;
      }
      const spec = specs!.find((s) => s.name === k);
      if (spec === undefined) fail(pp, "unknown-prop", `unknown prop \`${k}\``);
      prop(pp, spec!, pv);
    }
    for (const spec of specs!) {
      if (spec.required && !has(obj, spec.name)) fail(pointer, "missing-prop", `missing required prop \`${spec.name}\``);
    }
    crossChecks(ty, obj, pointer);

    if (has(obj, "children")) {
      const cp = `${pointer}/children`;
      const children = obj.children;
      if (!Array.isArray(children)) invalid(cp, "children", "must be an array");
      const kids = children as unknown[];
      if (kids.length > 0 && !CONTAINERS.has(ty)) fail(cp, "children-not-allowed", `\`${ty}\` cannot have children`);
      kids.forEach((child, i) => node(child, `${cp}/${i}`, depth + 1, ty));
      if (ty === "card" && cardIsInteractive(obj)) {
        const i = kids.findIndex(containsFocusable);
        if (i >= 0) fail(`${cp}/${i}`, "focusable-in-card", "a card with onClick, actions or details must not contain focusable nodes");
      }
    }
  };

  node(tree, "", 1, undefined);
  if (stats.richTexts === 0 && bytes > LIMITS.maxTreeBytes) {
    fail("", "tree-too-large", `tree is ${bytes} bytes; at most ${LIMITS.maxTreeBytes} allowed`);
  }
  return stats;
}
