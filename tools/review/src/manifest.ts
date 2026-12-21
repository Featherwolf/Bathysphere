// SPDX-License-Identifier: GPL-2.0-or-later
// manifest.json validation (SPEC §3.2, v1.1 fields included), mirrored rule by rule from bathys-proto
// `Manifest::parse` (crates/bathys-proto/src/manifest/parse.rs, rules.rs, instructions.rs,
// allowlists.rs). Each finding carries the JSON Pointer of the value it is about.
//
// Two optional second opinions:
// - schemas/manifest.schema.json (or --schema) with Ajv, so the review and the store agree on what a
//   valid manifest is;
// - bathys-proto itself, compiled to wasm (packages/plugin-cli/dist/bathys-proto.wasm or
//   BATHYS_PROTO_WASM): what it refuses and the built-in rules missed becomes `manifest.proto`.
//
// Besides the store's rules (high: the store refuses the package) the review adds advisories for the
// approver (instruction commands that need root or download code, unpinned downloads, gated hosts on
// by default, sensitive reads the denylists do not name); those never claim the store refuses.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";
import {
  ACTION_TYPES, CONTRIBUTION_LAYER, EVENT_PERMISSION, HOST_API_VERSION, HOST_INTERNAL_EVENTS, HOST_PLUGIN_ID, KNOWN_PERMISSIONS, LAUNCH_VARS, MEDIA_GROUPS,
  NOT_IN_V1_1, PACKAGE_LIMITS, permissionsForLayers, robustness,
} from "./spec.js";
import { parseRange, parseSemver, satisfies } from "./semver.js";
import { hasControl } from "./unicode-tables.js";
import {
  ADMIN_WORDS, adminReason, basename, commandDownloadProblems, expansionAdminReason, extraAdminReason, extraRunsCode, parseable, runsCode, unpinnedUrl,
  urlProblem, urlsInCommand,
} from "./instructions.js";
import { analyzeValues, VALUES_SIZE_LIMIT } from "./rust-regex.js";
import { callableAllowlist, isReadName, neverCallable } from "./callable.js";
import { findProtoWasm, protoText, protoValidate } from "./proto-wasm.js";
import { CREDENTIAL_PROMPT_RE, LOGIN_PROMPT_RE, LURE_RE } from "./text-scan.js";
import type { InstructionSummary, ManifestSummary, NetworkEntry, RawFinding, Severity } from "./types.js";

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
  /** v1.1 */
  media?: unknown;
  events?: unknown;
  launchOptions?: unknown;
  homeRead?: unknown;
  envRead?: unknown;
  userUnits?: unknown;
  /** Phase H */
  systemRead?: unknown;
  settings?: unknown;
  tier?: unknown;
  [k: string]: unknown;
}

export interface ManifestResult {
  manifest: ManifestV1 | null;
  text: string;
  findings: RawFinding[];
  summary: ManifestSummary;
  /** JSON Pointer -> 1-based line of that value (or its key) in the manifest text. */
  lineOf: (pointer: string) => number;
}

export interface ValidateOptions {
  /** Path of a manifest JSON Schema; undefined = auto-discover; null = do not use one. */
  schemaPath?: string | null;
  /** Path of bathys-proto.wasm; undefined = auto-discover; null = do not use it. */
  protoWasm?: string | null;
}

/** The top-level fields of §3.2 (bathys-proto TOP_LEVEL_FIELDS). */
export const TOP_KEYS = new Set([
  "$schema", "manifestVersion", "id", "name", "version", "description", "authors", "license", "source", "api", "main", "icon",
  "categories", "contributes", "permissions", "network", "media", "events", "launchOptions", "homeRead", "envRead", "userUnits",
  "systemRead", "backend", "programs", "actions", "steamWrites", "upstream", "look", "settings", "tier",
]);
const CONTRIB_KINDS = new Set([...Object.keys(CONTRIBUTION_LAYER), "background"]);
const ID_RE = /^[a-z0-9]+(\.[a-z0-9-]+){2,}$/;
const CONTRIB_ID_RE = /^[a-z0-9][a-z0-9-]{0,47}$/;
const SETTING_KEY_RE = /^[a-zA-Z][a-zA-Z0-9_]{0,31}$/;
const CATEGORY_RE = /^[a-z0-9][a-z0-9-]{0,31}$/;
/** Fields each contribution kind may have (bathys-proto rejects others). */
export const CONTRIB_FIELDS: Readonly<Record<string, readonly string[]>> = {
  panels: ["id", "title", "icon"], gamePageSections: ["id", "title"], storePageSections: ["id", "title", "position"], quickAccessTabs: ["id", "title", "icon"],
  libraryContextMenu: ["id", "label"], commands: ["id", "title"], looks: ["id", "title", "lut"], instructions: ["id", "title", "admin", "steps"],
  routes: ["id", "title", "path"],
};
const CONTRIB_MAX: Readonly<Record<string, number>> = { instructions: 24 };
/** `contributes.storePageSections[].position` (§3.2). */
const STORE_POSITIONS = ["topLeft", "topCenter", "topRight", "bottomLeft", "bottomCenter", "bottomRight"];
const SETTING_FIELDS: Record<string, string[]> = {
  toggle: ["type", "key", "label", "default"], slider: ["type", "key", "label", "default", "min", "max", "step"],
  select: ["type", "key", "label", "default", "options"], text: ["type", "key", "label", "default"],
};
const IMAGE_EXTS = ["png", "jpg", "jpeg", "webp"];
/** bathys-proto rules.rs PRIVATE_HOST_SUFFIXES. */
const PRIVATE_HOST_SUFFIXES = ["localhost", "local", "internal", "lan", "localdomain", "home.arpa"];
/** Names that are not public on the Internet but that bathys-proto accepts: advisory only. */
const NONPUBLIC_SUFFIXES = ["home", "corp", "intranet", "test", "example", "invalid"];

export const HOME_READ_PREFIXES = [".config/", ".cache/", ".local/share/"];
/** bathys-proto parse.rs HOME_READ_DENYLIST (whole segments, ASCII case-insensitive). */
export const HOME_READ_DENYLIST = [
  ".local/share/keyrings", ".local/share/kwalletd", ".local/share/Steam", ".local/share/bathysphere", ".cache/bathysphere",
  ".config/bathysphere", ".config/chromium", ".config/google-chrome", ".config/BraveSoftware", ".config/vivaldi", ".config/opera",
  ".config/microsoft-edge", ".cache/mozilla", ".config/gh", ".config/rclone", ".config/heroic", ".config/legendary", ".config/lutris",
  ".local/share/lutris", ".config/sunshine", ".config/Moonlight Game Streaming Project", ".config/chiaki", ".config/kdeconnect",
  ".config/discord", ".config/obs-studio", ".local/share/PrismLauncher", ".local/share/TelegramDesktop", ".config/keepassxc",
  ".config/Bitwarden", ".config/1Password", ".config/filezilla", ".config/remmina", ".local/share/remmina", ".local/share/klipper",
  ".config/Code", ".config/VSCodium", ".cache/chromium", ".cache/google-chrome", ".cache/BraveSoftware", ".config/syncthing",
  ".local/state/syncthing", ".config/gcloud", ".config/Nextcloud", ".config/Slack", ".config/Signal", ".config/Element", ".local/share/heroic",
];
/** bathys-proto parse.rs HOME_READ_DENIED_NAMES: a segment of one of these names refuses a homeRead path wherever it stands. */
export const HOME_READ_DENIED_NAMES = ["fish_history", "recently-used.xbel"];
/** bathys-proto parse.rs DENYLIST_SUFFIX_CHARS: a denied segment still matches when one of these and anything follow it. */
export const DENYLIST_SUFFIX_CHARS = ["-", "_", ".", "~"];
export const SYSTEM_READ_PREFIXES = ["/etc/", "/usr/share/", "/var/lib/", "/run/"];
/** bathys-proto parse.rs SYSTEM_READ_DENYLIST (whole segments, case-sensitive). */
export const SYSTEM_READ_DENYLIST = [
  "/etc/shadow", "/etc/gshadow", "/etc/sudoers", "/etc/sudoers.d", "/etc/ssh", "/etc/NetworkManager", "/etc/wireguard",
  "/var/lib/polkit-1", "/var/lib/NetworkManager", "/var/lib/iwd", "/var/lib/bluetooth", "/var/lib/systemd", "/run/user", "/etc/machine-id",
  "/var/lib/dbus/machine-id", "/var/lib/AccountsService", "/run/NetworkManager", "/run/media",
];
export const ENV_SECRET_SUBSTRINGS = ["TOKEN", "SECRET", "PASSWORD", "PASSWD", "COOKIE", "CREDENTIAL", "PRIVATE", "APIKEY", "AUTH"];
export const ENV_SECRET_PARTS = ["KEY", "KEYS", "PASS", "PWD", "PIN", "OTP", "SESSION", "SID", "DSN", "CERT", "PROXY"];
export const ENV_DENIED_NAMES = ["SSH_AUTH_SOCK", "GPG_AGENT_INFO", "KRB5CCNAME", "PWD", "OLDPWD"];

// Review-only advisories for scoped reads (not store rules; see the SPEC issues in the README).
const HOME_READ_SENSITIVE: [RegExp, string][] = [
  [/(^|\/)[^/]*_history$|(^|\/)fish_history$/i, "a shell history"],
  [/^\.local\/share\/(recently-used\.xbel|zeitgeist|Trash)(\/|$)/i, "the user's recent-files or trash records"],
  [/^\.(config|local\/share)\/(evolution|Slack|Signal|Element|thunderbird|teams-for-linux)(\/|$)/i, "a mail or chat client's data"],
  [/^\.config\/(syncthing|Nextcloud|gcloud|op|hub|aws|azure|doctl|kube)(\/|$)/i, "a sync or cloud tool's configuration (often holds API keys)"],
  [/^\.(config|local\/share)\/(heroic|bottles|steamtinkerlaunch|itch|minigalaxy|gogdl)(\/|$)/i, "another game launcher's data (accounts, tokens)"],
];
const SYSTEM_READ_SENSITIVE: [RegExp, "high" | "medium", string][] = [
  [/^\/etc\/(hostname|passwd|group)$/, "medium", "a list of user or host names"],
  [/^\/var\/lib\/sddm(\/|$)/, "medium", "user account data (names, e-mail addresses)"],
  [/^\/etc\/(wpa_supplicant|ssl\/private|krb5\.keytab|openvpn)(\/|$)/, "medium", "network or key material"],
  [/^\/run\/systemd\/sessions(\/|$)/, "medium", "session state"],
  [/^\/var\/lib\/flatpak(\/|$)/, "medium", "the installed-software inventory"],
];
const ENV_IDENTIFYING = new Set(["USER", "LOGNAME", "HOME", "HOSTNAME", "MAIL", "XDG_RUNTIME_DIR", "USERNAME"]);

/**
 * Manifest rules that are review advisories, not store rules: bathys-proto (and so the store and
 * hostd) accepts what they flag, however severe. A high one of these sends the package to deep review
 * but never makes `summary.valid` false, and never stands in for a store refusal at the same place.
 */
export const REVIEW_ONLY_RULES: ReadonlySet<string> = new Set([
  "manifest.launch-values-charset", "manifest.launch-values-broad", "manifest.network-when-default",
  "manifest.network-when-label", "manifest.network-nonpublic", "manifest.home-read-sensitive",
  "manifest.system-read-sensitive", "manifest.env-read-identifying", "manifest.events-wakeups",
  "manifest.api-floor", "manifest.instruction-admin-command", "manifest.instruction-runs-code", "manifest.instruction-url",
  "manifest.instruction-unpinned", "manifest.instruction-text-admin", "manifest.credential-prompt", "manifest.login-prompt",
  "manifest.scam-lure", "manifest.main", "manifest.schema-unavailable",
  "manifest.proto-unavailable", "manifest.launch-values-unverified", "permission.network-unused",
]);

/** bathys-proto `matches_denied_segment`: equal, or `denied` followed by one of DENYLIST_SUFFIX_CHARS and anything. */
function matchesDeniedSegment(seg: string, denied: string, caseInsensitive: boolean): boolean {
  const [a, b] = caseInsensitive ? [asciiLower(seg), asciiLower(denied)] : [seg, denied];
  return a === b || (a.startsWith(b) && DENYLIST_SUFFIX_CHARS.includes(a[b.length] ?? ""));
}
const asciiLower = (s: string) => s.replace(/[A-Z]/g, (c) => c.toLowerCase());

/** bathys-proto `below_denied`: whole segments; the entry's last segment also matches with a suffix. */
function belowDenied(p: string, denied: string, caseInsensitive: boolean): boolean {
  const segs = p.split("/");
  const d = denied.split("/");
  const eq = (a: string, b: string) => (caseInsensitive ? asciiLower(a) === asciiLower(b) : a === b);
  return segs.length >= d.length && d.slice(0, -1).every((x, i) => eq(segs[i]!, x)) && matchesDeniedSegment(segs[d.length - 1]!, d[d.length - 1]!, caseInsensitive);
}

/** bathys-proto `check_text`: min..max characters, no control characters (SPEC Conventions), not blank. */
export function textProblem(v: unknown, min: number, max: number): string | null {
  if (typeof v !== "string") return "must be a string";
  const n = [...v].length;
  if (n < min || n > max) return `must be ${min} to ${max} characters (got ${n})`;
  if (hasControl(v)) return "must not contain control characters (Unicode Cc, Cf, Zl, Zp, Co, Cs or Cn)";
  if (min > 0 && v.trim() === "") return "must not be blank";
  return null;
}

/** bathys-proto `is_https_url`: https://HOST[:PORT][/visible ASCII], at most 512 characters. */
export function isHttpsUrl(s: unknown): boolean {
  return typeof s === "string" && s.length <= 512 && /^https:\/\/[A-Za-z0-9.-]+(?::[0-9]{1,5})?(?:\/[\x21-\x7E]*)?$/.test(s);
}

/** bathys-proto `check_rel_path`, plus (for assets) the assets/ prefix and allowed extensions (compared exactly). */
export function pathProblem(s: unknown, assetExts?: readonly string[]): string | null {
  if (typeof s !== "string" || s.length < 1 || Buffer.byteLength(s) > 256) return "must be a path of 1 to 256 characters";
  if (s.startsWith("/")) return "must be relative to the package root, not absolute";
  const segs = s.split("/");
  if (segs.some((x) => x === "." || x === "..")) return "must stay inside the package (no . or .. segments)";
  if (!segs.every((x) => /^[A-Za-z0-9_-][A-Za-z0-9._-]*$/.test(x))) return "segments must match [A-Za-z0-9_-][A-Za-z0-9._-]*";
  if (assetExts) {
    if (!s.startsWith("assets/")) return "must be under assets/";
    const dot = s.lastIndexOf(".");
    if (dot === -1 || !assetExts.includes(s.slice(dot + 1))) return `must end in ${assetExts.map((e) => "." + e).join(", ")} (lowercase)`;
  }
  return null;
}

/** Is `h` an exact public hostname as §3.2 requires (bathys-proto `check_hostname`)? Returns a reason if not. */
export function hostProblem(h: unknown): string | null {
  if (typeof h !== "string") return "not a string";
  if (h.length < 1 || h.length > 253) return "must be 1 to 253 characters";
  if (h.includes("*")) return "wildcards are not allowed; list each exact host";
  if (h.includes(":")) return "ports, schemes and IPv6 literals are not allowed; hosts are always https on port 443";
  if (/[A-Z]/.test(h)) return "must be lowercase";
  if (/[/?#@\s]/.test(h)) return "must be a bare hostname (no scheme, port, path or user)";
  const labels = h.split(".");
  if (labels.length < 2) return "must be a fully qualified hostname with at least two labels (no localhost)";
  if (!labels.every((l) => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(l))) return "each label must be 1 to 63 of [a-z0-9-], not starting or ending with -";
  if (!/^[a-z]/.test(labels[labels.length - 1]!)) return "IP addresses are not allowed; use a hostname (the last label must start with a letter)";
  for (const suf of PRIVATE_HOST_SUFFIXES) if (h === suf || h.endsWith("." + suf)) return "local or private network names are not allowed";
  return null;
}

/** A hostname bathys-proto accepts but that is not public on the Internet (review advisory). */
export function nonPublicHost(h: string): string | null {
  for (const suf of NONPUBLIC_SUFFIXES) if (h.endsWith("." + suf)) return `.${suf} is not a public top-level domain`;
  return null;
}

/** bathys-proto `secret_segment`. */
export function secretSegment(seg: string): boolean {
  const s = seg.toLowerCase();
  if (["token", "secret", "passw", "credential", "cookie", "auth", "session", "wallet", "keyring"].some((w) => s.includes(w))) return true;
  if (s.endsWith(".pem") || s.endsWith(".key")) return true;
  if (/^id_[a-z0-9]/.test(s)) return true;
  const letter = (i: number) => i >= 0 && i < s.length && /[a-z]/.test(s[i]!);
  for (let i = s.indexOf("key"); i !== -1; i = s.indexOf("key", i + 1)) {
    if (i > 0 && letter(i - 1)) continue;
    const j = i + 3;
    if (!letter(j) || (s[j] === "s" && !letter(j + 1))) return true;
  }
  return false;
}

const relSegmentsOk = (rest: string) => rest.length > 0 && rest.split("/").every((x) => x !== "." && x !== ".." && /^[A-Za-z0-9_-][A-Za-z0-9._-]*$/.test(x));

/** bathys-proto `check_home_read_path`: null, or [forbidden?, reason]. */
export function homeReadProblem(p: string): [boolean, string] | null {
  if (p.length < 1 || Buffer.byteLength(p) > 256) return [false, "must be 1 to 256 characters"];
  const prefix = HOME_READ_PREFIXES.find((x) => p.startsWith(x));
  if (!prefix) return [false, "must start with .config/, .cache/ or .local/share/ (relative to $HOME)"];
  if (!relSegmentsOk(p.slice(prefix.length))) return [false, "after the prefix, segments must match [A-Za-z0-9_-][A-Za-z0-9._-]* (no globs, hidden or empty segments)"];
  for (const d of HOME_READ_DENYLIST) if (belowDenied(p, d, true)) return [true, `${d} and everything below it may not be read`];
  for (const n of HOME_READ_DENIED_NAMES) if (p.split("/").some((x) => matchesDeniedSegment(x, n, true))) return [true, `${n} may not be read`];
  const seg = p.split("/").find(secretSegment);
  if (seg !== undefined) return [true, `segment "${seg}" looks like it holds secrets`];
  return null;
}

/** bathys-proto `check_system_read_path`. */
export function systemReadProblem(p: string): [boolean, string] | null {
  if (p.length < 1 || Buffer.byteLength(p) > 256) return [false, "must be 1 to 256 characters"];
  if (p === "/proc/cmdline") return null;
  const prefix = SYSTEM_READ_PREFIXES.find((x) => p.startsWith(x));
  if (!prefix) return [false, "must be /proc/cmdline or start with /etc/, /usr/share/, /var/lib/ or /run/"];
  if (!relSegmentsOk(p.slice(prefix.length))) return [false, "after the prefix, segments must match [A-Za-z0-9_-][A-Za-z0-9._-]* (no globs, hidden or empty segments)"];
  const segs = p.split("/");
  for (const d of SYSTEM_READ_DENYLIST) if (belowDenied(p, d, false)) return [true, `${d} and everything below it may not be read`];
  const seg = segs.find(secretSegment);
  if (seg !== undefined) return [true, `segment "${seg}" looks like it holds secrets`];
  return null;
}

/** bathys-proto `check_env_read_name`. */
export function envReadProblem(n: string): [boolean, string] | null {
  if (!/^[A-Z_][A-Z0-9_]{0,63}$/.test(n)) return [false, "must match ^[A-Z_][A-Z0-9_]{0,63}$"];
  const w = ENV_SECRET_SUBSTRINGS.find((x) => n.includes(x));
  if (w) return [true, `names containing ${w} may not be read`];
  const part = n.split("_").find((x) => ENV_SECRET_PARTS.includes(x));
  if (part) return [true, `names with a ${part} part may not be read`];
  if (n.endsWith("_URL") || n.endsWith("_URI")) return [true, "names ending in _URL or _URI may not be read"];
  if (ENV_DENIED_NAMES.includes(n)) return [true, `${n} may not be read`];
  return null;
}

/** bathys-proto `check_user_unit`. */
export function userUnitProblem(u: string): string | null {
  const dot = u.lastIndexOf(".");
  const stem = dot === -1 ? "" : u.slice(0, dot), ext = dot === -1 ? "" : u.slice(dot + 1);
  const ok = ["service", "socket", "timer", "path", "target", "mount"].includes(ext) && stem.length >= 1 && stem.length <= 240 && /^[A-Za-z0-9:_.@-]+$/.test(stem);
  return ok ? null : "must be a unit name like foo.service (^[A-Za-z0-9:_.@-]{1,240}\\.(service|socket|timer|path|target|mount)$)";
}

const isLaunchArg = (s: string) => /^-[A-Za-z0-9_.=-]{1,32}$/.test(s);

/** bathys-proto `is_route_path`: `^/[A-Za-z0-9/:._-]{1,127}$`, no `.` or `..` segment, a first segment neither `:name` nor `bathysphere`. */
export function isRoutePath(s: unknown): boolean {
  const segs = typeof s === "string" && /^\/[A-Za-z0-9/:._-]{1,127}$/.test(s) ? s.slice(1).split("/") : null;
  return !!segs && !segs[0]!.startsWith(":") && segs[0] !== "bathysphere" && !segs.some((x) => x === "." || x === "..");
}

// ---- reserved names (bathys-proto rules.rs nfkc_casefold / is_reserved_name)
const DEFAULT_IGNORABLE: [number, number][] = [
  [0x00ad, 0x00ad], [0x034f, 0x034f], [0x061c, 0x061c], [0x115f, 0x1160], [0x17b4, 0x17b5], [0x180b, 0x180f], [0x200b, 0x200f],
  [0x202a, 0x202e], [0x2060, 0x206f], [0x3164, 0x3164], [0xfe00, 0xfe0f], [0xfeff, 0xfeff], [0xffa0, 0xffa0], [0xfff0, 0xfff8],
  [0x1bca0, 0x1bca3], [0x1d173, 0x1d17a], [0xe0000, 0xe0fff],
];
const FOLD_EXTRA: Record<string, string> = { "ß": "ss", "ẞ": "ss", "ſ": "s", "ς": "σ", "ϐ": "β", "ϑ": "θ", "ϕ": "φ", "ϖ": "π", "ϰ": "κ", "ϱ": "ρ", "ϵ": "ε" };

/** NFKC, full case folding, NFKC again, default-ignorable code points removed (Unicode NFKC_Casefold). */
export function nfkcCasefold(s: string): string {
  let folded = "";
  for (const c of s.normalize("NFKC")) folded += FOLD_EXTRA[c] ?? c.toLowerCase();
  let out = "";
  for (const c of folded.normalize("NFKC")) {
    const cp = c.codePointAt(0)!;
    if (!DEFAULT_IGNORABLE.some(([lo, hi]) => cp >= lo && cp <= hi)) out += c;
  }
  return out;
}

/** §3.2: after NFKC and case folding the name contains `bathysphere` or `valve`, or is `steam`. */
export function isReservedName(name: string): boolean {
  const f = nfkcCasefold(name);
  return f.includes("bathysphere") || f.includes("valve") || f.trim() === "steam";
}

/**
 * The words of an author's name (bathys-proto rules.rs author_words, without the UTS #39 skeleton,
 * which needs bathys-proto's tables): NFKC, combining marks and default-ignorable code points
 * removed, runs of letters and digits, each split again between letters and digits and before an
 * uppercase letter that follows a lowercase one.
 */
export function authorWords(s: string): string[] {
  let clean = "";
  for (const c of s.normalize("NFKC").normalize("NFD")) {
    const cp = c.codePointAt(0)!;
    if (/\p{M}/u.test(c) || DEFAULT_IGNORABLE.some(([lo, hi]) => cp >= lo && cp <= hi)) continue;
    clean += c;
  }
  const out: string[] = [];
  for (const run of clean.split(/[^\p{Alphabetic}\p{N}]/u).filter((r) => r !== "")) {
    out.push(run);
    let word = "";
    let prev: string | undefined;
    for (const c of run) {
      if (prev !== undefined) {
        const lowerUpper = /\p{Lowercase}/u.test(prev) && /\p{Uppercase}/u.test(c);
        if (lowerUpper || /\p{Alphabetic}/u.test(prev) !== /\p{Alphabetic}/u.test(c)) {
          out.push(word);
          word = "";
        }
      }
      word += c;
      prev = c;
    }
    out.push(word);
  }
  return out;
}

/**
 * §3.2 reserved authors without look-alikes (the fallback when bathys-proto's wasm is missing):
 * after NFKC and case folding the entry contains `bathysphere`, is `steam`, or has a word `valve`.
 */
export function isReservedAuthor(author: string): boolean {
  const f = nfkcCasefold(author);
  return f.includes("bathysphere") || f.trim() === "steam" || authorWords(author).some((w) => nfkcCasefold(w) === "valve");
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

const escPtr = (k: string) => k.replace(/~/g, "~0").replace(/\//g, "~1");

/** JSON Pointer -> line of the value (for object members: the line of the key). The text must be valid JSON. */
export function pointerLines(text: string): Map<string, number> {
  const map = new Map<string, number>();
  let i = 0, line = 1;
  const ws = () => {
    while (i < text.length) {
      const c = text[i];
      if (c === "\n") { line++; i++; } else if (c === " " || c === "\t" || c === "\r" || c === "﻿") i++; else break;
    }
  };
  const str = (): string => {
    const start = i;
    i++;
    while (i < text.length && text[i] !== '"') { if (text[i] === "\\") i++; i++; }
    i++;
    try { return JSON.parse(text.slice(start, i)) as string; } catch { return ""; }
  };
  const value = (ptr: string, at: number, depth: number): void => {
    ws();
    if (!map.has(ptr)) map.set(ptr, at || line);
    if (depth > 200) return;
    const c = text[i];
    if (c === "{") {
      i++;
      ws();
      if (text[i] === "}") { i++; return; }
      while (i < text.length) {
        ws();
        const kl = line;
        const k = str();
        ws();
        i++; // ':'
        value(`${ptr}/${escPtr(k)}`, kl, depth + 1);
        ws();
        if (text[i] === ",") { i++; continue; }
        i++;
        return;
      }
    } else if (c === "[") {
      i++;
      ws();
      if (text[i] === "]") { i++; return; }
      for (let n = 0; i < text.length; n++) {
        value(`${ptr}/${n}`, 0, depth + 1);
        ws();
        if (text[i] === ",") { i++; continue; }
        i++;
        return;
      }
    } else if (c === '"') str();
    else while (i < text.length && !/[,\]}\s]/.test(text[i]!)) i++;
  };
  value("", 1, 0);
  return map;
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

/**
 * Duplicate keys in every object of a JSON document, by the JSON Pointer of the member (`/network/0/host`).
 * `JSON.parse` and serde_json keep the last value; a person reading the file sees the first.
 */
export function duplicateKeys(text: string): { pointer: string; key: string; count: number }[] {
  const out: { pointer: string; key: string; count: number }[] = [];
  let i = 0;
  const ws = () => { while (i < text.length && /[\s\uFEFF]/.test(text[i]!)) i++; };
  const str = (): string => {
    const start = i;
    i++;
    while (i < text.length && text[i] !== '"') { if (text[i] === "\\") i++; i++; }
    i++;
    try { return JSON.parse(text.slice(start, i)) as string; } catch { return ""; }
  };
  const value = (ptr: string, depth: number): void => {
    ws();
    if (depth > 200) return;
    const c = text[i];
    if (c === "{") {
      i++;
      const counts = new Map<string, number>();
      ws();
      if (text[i] === "}") { i++; return; }
      while (i < text.length) {
        ws();
        const k = str();
        counts.set(k, (counts.get(k) ?? 0) + 1);
        ws();
        i++; // ':'
        value(`${ptr}/${escPtr(k)}`, depth + 1);
        ws();
        if (text[i] === ",") { i++; continue; }
        i++;
        break;
      }
      for (const [k, n] of counts) if (n > 1) out.push({ pointer: `${ptr}/${escPtr(k)}`, key: k, count: n });
    } else if (c === "[") {
      i++;
      ws();
      if (text[i] === "]") { i++; return; }
      for (let n = 0; i < text.length; n++) {
        value(`${ptr}/${n}`, depth + 1);
        ws();
        if (text[i] === ",") { i++; continue; }
        i++;
        return;
      }
    } else if (c === '"') str();
    else while (i < text.length && !/[,\]}\s]/.test(text[i]!)) i++;
  };
  value("", 0);
  return out;
}

/** The first string or key of a parsed JSON value that holds a lone surrogate (serde_json refuses those escapes). */
function loneSurrogate(v: unknown, ptr = "", depth = 0): string | null {
  if (depth > 200) return null;
  const bad = (x: string) => /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/.test(x);
  if (typeof v === "string") return bad(v) ? ptr : null;
  if (Array.isArray(v)) { for (let k = 0; k < v.length; k++) { const r = loneSurrogate(v[k], `${ptr}/${k}`, depth + 1); if (r !== null) return r; } return null; }
  if (v && typeof v === "object") {
    for (const [k, x] of Object.entries(v)) {
      if (bad(k)) return `${ptr}/${escPtr(k)}`;
      const r = loneSurrogate(x, `${ptr}/${escPtr(k)}`, depth + 1);
      if (r !== null) return r;
    }
  }
  return null;
}

function isRelInside(p: unknown): boolean {
  if (typeof p !== "string" || p === "") return false;
  if (p.startsWith("/") || p.includes("\\") || /^[A-Za-z]:/.test(p)) return false;
  return !p.split("/").some((s) => s === ".." || s === "");
}

const isObj = (v: unknown): v is Record<string, unknown> => !!v && typeof v === "object" && !Array.isArray(v);
const jsonType = (v: unknown) => (v === null ? "null" : Array.isArray(v) ? "an array" : typeof v === "object" ? "an object" : `a ${typeof v}`);

export function emptySummary(): ManifestSummary {
  return {
    id: null, name: null, version: null, api: null, license: null, permissions: [], network: [], contributes: {},
    background: false, layers: [], robustness: null, valid: false, schemaChecked: false,
    networkEntries: [], media: { images: [], video: [], hosts: [] }, events: [], launchOptions: null, homeRead: [], envRead: [],
    userUnits: [], systemRead: [], actions: [], instructions: [], contactedHosts: [], settings: [], protoChecked: null,
  };
}

type Add = (severity: Severity, rule: string, pointer: string, message: string, evidence?: string) => void;

export function validateManifest(text: string | null, files: ReadonlyMap<string, Buffer>, opts: ValidateOptions = {}): ManifestResult {
  const findings: RawFinding[] = [];
  let lines = new Map<string, number>();
  const lineOf = (ptr: string): number => {
    for (let p = ptr; ; p = p.slice(0, p.lastIndexOf("/"))) {
      const l = lines.get(p);
      if (l !== undefined) return l;
      if (p === "") return 1;
    }
  };
  const add: Add = (severity, rule, pointer, message, evidence = "") =>
    findings.push({ rule, severity, category: "manifest", file: "manifest.json", line: lineOf(pointer), message, evidence: evidence.slice(0, 200), pointer });
  if (text === null) {
    findings.push({ rule: "manifest.missing", severity: "high", category: "manifest", file: "manifest.json", line: 0, message: "manifest.json is missing; the store refuses the package", evidence: "" });
    return { manifest: null, text: "", findings, summary: emptySummary(), lineOf };
  }
  if (Buffer.byteLength(text) > PACKAGE_LIMITS.maxManifestFileBytes) {
    add("high", "manifest.too-large", "", `manifest.json is ${Buffer.byteLength(text)} bytes; the store refuses manifest files over ${PACKAGE_LIMITS.maxManifestFileBytes / 1048576} MiB before parsing them`);
  }
  let m: ManifestV1;
  const bom = text.startsWith("﻿");
  try {
    const parsed: unknown = JSON.parse(bom ? text.slice(1) : text);
    if (!isObj(parsed)) throw new Error("top level is not an object");
    // JSON.parse accepts a lone surrogate escape (\ud800); serde_json refuses the whole document.
    const sur = loneSurrogate(parsed);
    if (sur !== null) throw new Error(`a string or key at ${sur || "(root)"} has a lone UTF-16 surrogate escape; bathys-proto (serde_json) refuses the document`);
    m = parsed as ManifestV1;
  } catch (e) {
    add("high", "manifest.invalid-json", "", `manifest.json is not valid JSON: ${(e as Error).message}`);
    return { manifest: null, text, findings, summary: emptySummary(), lineOf };
  }
  lines = pointerLines(text);
  // bathys-proto compiled to wasm: the review's oracle (src/proto-wasm.ts). Without it the review
  // fails closed: the rules only bathys-proto can check exactly (UTS #39 look-alikes, the Highly
  // Restrictive profile, Rust regex) are missing, so the result needs a person.
  const wasm = opts.protoWasm === undefined ? findProtoWasm() : opts.protoWasm;
  if (opts.protoWasm === undefined && !wasm) {
    add("high", "manifest.proto-unavailable", "", "bathys-proto compiled to wasm was not found (build packages/plugin-cli, or set BATHYS_PROTO_WASM): the reserved-name look-alike and mixed-script rules, Rust regex checks and every other rule only bathys-proto implements were not run");
  }
  let wasmFailed = false;
  const protoTextVerdicts = (name: string | undefined, authors: readonly string[]) => {
    if (!wasm || wasmFailed) return null;
    try {
      return protoText(wasm, name, authors);
    } catch {
      wasmFailed = true;
      return null;
    }
  };
  if (bom) add("high", "manifest.bom", "", "manifest.json starts with a UTF-8 byte order mark; bathys-proto (serde_json) refuses it as invalid JSON. Save the file without a BOM");
  const compact = Buffer.byteLength(JSON.stringify(m));
  if (compact > PACKAGE_LIMITS.maxManifestBytes) add("high", "manifest.too-large", "", `the manifest is ${compact} bytes as compact JSON; at most ${PACKAGE_LIMITS.maxManifestBytes} (256 KiB) are allowed (§3.2)`);

  // Duplicate keys, in any object: JSON.parse and serde_json keep the last one, a person reading the
  // file sees the first (and other parsers may keep it).
  for (const d of duplicateKeys(text)) {
    const where = d.pointer.lastIndexOf("/") === 0 ? "top-level key" : `key at ${d.pointer}`;
    add("high", "manifest.duplicate-key", d.pointer, `${where} "${d.key}" appears ${d.count} times; the store refuses it (SPEC Conventions: an object never repeats a member name)`, d.key);
  }

  if (m.manifestVersion !== 1) add("high", "manifest.version", "/manifestVersion", `manifestVersion must be 1 (got ${JSON.stringify(m.manifestVersion)})`);
  for (const k of Object.keys(m)) if (!TOP_KEYS.has(k)) add("high", "manifest.unknown-key", `/${escPtr(k)}`, `unknown manifest key "${k}"; bathys-proto rejects fields that are not part of manifest v1 (with the v1.1 fields)`, k);
  if (m.$schema !== undefined && typeof m.$schema !== "string") add("high", "manifest.schema-key", "/$schema", `$schema must be a string (got ${jsonType(m.$schema)})`);

  if (typeof m.id !== "string" || !ID_RE.test(m.id) || m.id.length > 128) {
    add("high", "manifest.id", "/id", "id must be reverse-DNS (^[a-z0-9]+(\\.[a-z0-9-]+){2,}$), at most 128 characters", String(m.id));
  }
  else if (m.id === HOST_PLUGIN_ID || m.id.startsWith(`${HOST_PLUGIN_ID}.`)) {
    add("high", "manifest.id-reserved", "/id", `\`${HOST_PLUGIN_ID}\` and the ids under it are reserved for Bathysphere itself (§3.2)`, m.id);
  }
  if (typeof m.version !== "string" || [...m.version].length > 64 || !parseSemver(m.version)) add("high", "manifest.semver", "/version", "version must be SemVer 2.0 (at most 64 characters)", String(m.version));
  if (typeof m.api !== "string" || [...m.api].length > 64 || !parseRange(m.api)) add("high", "manifest.api", "/api", "api must be a SemVer range of at most 64 characters", String(m.api));
  else if (!satisfies(HOST_API_VERSION, m.api)) add("high", "manifest.api-unsatisfied", "/api", `api range "${m.api}" does not include the host API ${HOST_API_VERSION}`, m.api);
  const nameWhy = textProblem(m.name, 1, 64);
  if (nameWhy) add("high", "manifest.name", "/name", `name ${nameWhy}`, String(m.name));
  const authorList = Array.isArray(m.authors) ? m.authors.filter((a): a is string => typeof a === "string") : [];
  const textVerdicts = protoTextVerdicts(nameWhy ? undefined : (m.name as string), authorList);
  if (!nameWhy) {
    const name = m.name as string;
    if (textVerdicts?.name ? textVerdicts.name.reserved : isReservedName(name)) {
      add("high", "manifest.name-reserved", "/name", `name "${name}" is reserved: names that contain Bathysphere or Valve, or are Steam (after NFKC and case folding, look-alikes included), are refused (§3.2)`, name);
    } else if (textVerdicts?.name && !textVerdicts.name.highlyRestrictive) {
      add("high", "manifest.name-scripts", "/name", `name "${name}" mixes scripts: it must meet UTS #39's Highly Restrictive profile (one script, or Latin with Han and kana, Bopomofo or Hangul) (§3.2)`, name);
    }
  }
  const descWhy = textProblem(m.description, 1, 300);
  if (descWhy) add("high", "manifest.description", "/description", `description ${descWhy}`, String(m.description).slice(0, 80));
  // authors, license and source are optional for bathys-proto but the catalog wants them: a missing
  // one is advice (medium), an invalid value is a store rule (high), since bathys-proto refuses it.
  if (m.authors === undefined) add("medium", "manifest.authors", "", "authors should list the plugin's authors (the catalog shows them)");
  else if (!Array.isArray(m.authors)) add("high", "manifest.authors", "/authors", "authors must be an array of names");
  else {
    if (m.authors.length > 16) add("high", "manifest.authors", "/authors", `at most 16 authors (got ${m.authors.length})`);
    if (m.authors.length === 0) add("medium", "manifest.authors", "/authors", "authors is empty; the catalog shows who wrote the plugin");
    let k = 0;
    m.authors.forEach((a, i) => {
      const why = textProblem(a, 1, 64);
      if (why) add("high", "manifest.authors", `/authors/${i}`, `authors[${i}] ${why}`, String(a));
      if (typeof a !== "string") return;
      const v = textVerdicts?.authors[k++];
      if (why) return;
      if (v ? v.reserved : isReservedAuthor(a)) {
        add("high", "manifest.authors-reserved", `/authors/${i}`, `authors[${i}] "${a}" is reserved: authors containing Bathysphere or the word Valve, or equal to Steam (look-alikes included), are refused (§3.2)`, a);
      } else if (v && !v.highlyRestrictive) {
        add("high", "manifest.authors-scripts", `/authors/${i}`, `authors[${i}] "${a}": a word mixes scripts; each word must meet UTS #39's Highly Restrictive profile (§3.2)`, a);
      }
    });
  }
  if (m.license === undefined) add("medium", "manifest.license", "", "license (SPDX expression) is required for the catalog");
  else if (typeof m.license !== "string" || !/^[A-Za-z0-9.+:() -]{1,64}$/.test(m.license) || !/[A-Za-z0-9]/.test(m.license)) add("high", "manifest.license", "/license", "license must be an SPDX expression like MIT (1 to 64 of [A-Za-z0-9.+:() -])", String(m.license));
  if (m.source === undefined) add("medium", "manifest.source", "", "source should be the https URL of the source repository (the store builds from it)");
  else if (!isHttpsUrl(m.source)) add("high", "manifest.source", "/source", "source must be an https:// URL of at most 512 characters", String(m.source));

  if (m.tier !== undefined && m.tier !== "sandboxed") {
    add("high", "manifest.tier", "/tier", `tier is reserved and must be absent or "sandboxed" (got ${JSON.stringify(m.tier)}); v1 has no unrestricted plugins`, String(m.tier));
  }

  // main / icon paths
  const main = m.main === undefined ? "main.js" : m.main;
  const mainWhy = pathProblem(main) ?? (typeof main === "string" && !main.endsWith(".js") ? "must be a .js file" : null);
  if (mainWhy || !isRelInside(main)) add("high", "manifest.path", "/main", `main ${mainWhy ?? "must be a relative path inside the package"}`, String(main));
  else if (!files.has(main as string)) add("high", "manifest.path-missing", "/main", `main "${String(main)}" does not exist in the package`, String(main));
  else if (main !== "main.js") add("info", "manifest.main", "/main", `main is "${String(main)}"; the runtime loads manifest main (§3.1), and review analyses that file as the plugin's code`, String(main));
  if (m.icon !== undefined) {
    const why = pathProblem(m.icon, IMAGE_EXTS);
    if (why || !isRelInside(m.icon)) add("high", "manifest.path", "/icon", `icon ${why ?? "must be a relative path inside the package"}`, String(m.icon));
    else if (!files.has(m.icon as string)) add("high", "manifest.path-missing", "/icon", `icon "${String(m.icon)}" does not exist in the package`, String(m.icon));
  }
  if (m.categories !== undefined) {
    if (!Array.isArray(m.categories)) add("high", "manifest.categories", "/categories", "categories must be an array");
    else {
      if (m.categories.length > 8) add("high", "manifest.categories", "/categories", `at most 8 categories (got ${m.categories.length})`);
      const seen = new Set<unknown>();
      m.categories.forEach((c, i) => {
        if (typeof c !== "string" || !CATEGORY_RE.test(c)) add("high", "manifest.categories", `/categories/${i}`, `category ${JSON.stringify(c)} must match ^[a-z0-9][a-z0-9-]{0,31}$`, String(c));
        else if (seen.has(c)) add("high", "manifest.categories", `/categories/${i}`, `category "${c}" listed twice`, c);
        seen.add(c);
      });
    }
  }

  // permissions
  const perms: string[] = [];
  const rawPerms: string[] = [];
  if (m.permissions !== undefined && !Array.isArray(m.permissions)) add("high", "manifest.permissions", "/permissions", "permissions must be an array");
  (Array.isArray(m.permissions) ? m.permissions : []).forEach((p, i) => {
    if (typeof p === "string") rawPerms.push(p);
    if (typeof p !== "string" || !KNOWN_PERMISSIONS.includes(p)) {
      const later = typeof p === "string" && NOT_IN_V1_1.includes(p);
      add("high", "manifest.unknown-permission", `/permissions/${i}`, later ? `permission "${p}" is not offered in v1.1 (§3.3 "Not in v1.1"); the host refuses unknown permissions` : `unknown permission ${JSON.stringify(p)}; the host refuses unknown permissions`, String(p));
      return;
    }
    if (perms.includes(p)) add("high", "manifest.duplicate-permission", `/permissions/${i}`, `permission "${p}" listed twice`, p);
    else perms.push(p);
  });
  const hasPerm = (p: string) => rawPerms.includes(p);

  // settings (first: the `when` checks need them)
  const settings: ManifestSummary["settings"] = [];
  const rawSettings = Array.isArray(m.settings) ? m.settings : [];
  if (m.settings !== undefined) validateSettings(m.settings, add, settings);

  // network
  const net: string[] = [];
  const netEntries: NetworkEntry[] = [];
  const whens: { ptr: string; key: string; host: string }[] = [];
  if (m.network !== undefined && !Array.isArray(m.network)) add("high", "manifest.network", "/network", "network must be an array of hostnames or {host, reason?, when?} objects");
  const netArr = Array.isArray(m.network) ? m.network : [];
  if (netArr.length > 16) add("high", "manifest.network-count", "/network", `at most 16 network entries (got ${netArr.length})`);
  netArr.forEach((item, i) => {
    const ip = `/network/${i}`;
    let entry: NetworkEntry | null = null;
    let hostPtr = ip;
    if (typeof item === "string") {
      const why = hostProblem(item);
      if (why) add("high", "manifest.network-host", ip, `network entry ${JSON.stringify(item)}: ${why}`, item);
      else entry = { host: item };
    } else if (isObj(item)) {
      hostPtr = `${ip}/host`;
      let ok = true;
      for (const f of Object.keys(item)) if (!["host", "reason", "when"].includes(f)) { add("high", "manifest.network-field", `${ip}/${escPtr(f)}`, `network[${i}]: unknown field "${f}" (an entry is {host, reason?, when?})`, f); ok = false; }
      const why = item.host === undefined ? "host is required" : hostProblem(item.host);
      if (why) { add("high", "manifest.network-host", hostPtr, `network[${i}].host ${JSON.stringify(item.host)}: ${why}`, String(item.host)); ok = false; }
      if (item.reason !== undefined) {
        const rw = textProblem(item.reason, 1, 120);
        if (rw) { add("high", "manifest.network-reason", `${ip}/reason`, `network[${i}].reason ${rw}`, String(item.reason)); ok = false; }
      }
      if (item.when !== undefined && typeof item.when !== "string") { add("high", "manifest.network-when", `${ip}/when`, `network[${i}].when must be a string (the key of a toggle setting)`); ok = false; }
      if (ok) {
        entry = { host: item.host as string, ...(item.reason !== undefined ? { reason: item.reason as string } : {}), ...(item.when !== undefined ? { when: item.when as string } : {}) };
        if (entry.when !== undefined) whens.push({ ptr: `${ip}/when`, key: entry.when, host: entry.host });
      }
    } else {
      add("high", "manifest.network-host", ip, `network[${i}] must be a hostname string or an object {host, reason?, when?} (got ${jsonType(item)})`);
    }
    if (!entry) return;
    if (net.includes(entry.host)) { add("high", "manifest.duplicate-host", hostPtr, `host "${entry.host}" listed twice`, entry.host); return; }
    const np = nonPublicHost(entry.host);
    if (np) add("low", "manifest.network-nonpublic", hostPtr, `network host ${entry.host}: ${np}, so it never resolves to a public server (bathys-proto accepts it)`, entry.host);
    net.push(entry.host);
    netEntries.push(entry);
  });
  if (netArr.length > 0 && !hasPerm("network")) add("high", "manifest.network-permission", "/network", 'a non-empty "network" list requires the "network" permission');
  const advisedToggles = new Set<string>();
  for (const w of whens) {
    const raw = rawSettings.find((s) => isObj(s) && s.key === w.key);
    if (!isObj(raw) || raw.type !== "toggle") { add("high", "manifest.network-when", w.ptr, `"when": "${w.key}" must name a toggle setting of this manifest (${isObj(raw) ? `"${w.key}" is a ${String(raw.type)} setting` : `there is no setting "${w.key}"`})`, w.key); continue; }
    if (advisedToggles.has(w.key)) continue;
    advisedToggles.add(w.key);
    const gated = whens.filter((x) => x.key === w.key).map((x) => x.host);
    const hosts = gated.length > 1 ? `hosts ${gated.join(", ")} are` : `host ${w.host} is`;
    if (raw.default === true) add("medium", "manifest.network-when-default", w.ptr, `${hosts} gated by toggle "${w.key}", which is on by default: users who never open the settings never decide about it`, w.key);
    const label = typeof raw.label === "string" ? raw.label : "";
    const sites = gated.map((h) => h.split(".").slice(-2, -1)[0] ?? "").filter(Boolean);
    if (label && !/\b(sync|online|upload|download|server|cloud|share|network|internet|connect|account|update|fetch|send|remote|web|check|look ?up|search|scrape|metadata|covers?|art(work)?)/i.test(label) && !sites.some((x) => label.toLowerCase().includes(x))) {
      add("low", "manifest.network-when-label", w.ptr, `${hosts} gated by toggle "${label}", whose label does not say that it allows network access`, label);
    }
  }

  // media
  const media = { images: [] as string[], video: [] as string[], hosts: [] as string[] };
  if (m.media !== undefined) {
    let mediaOk = true;
    if (!isObj(m.media)) { add("high", "manifest.media", "/media", `media must be an object {images?, video?} (got ${jsonType(m.media)})`); mediaOk = false; }
    else {
      for (const f of Object.keys(m.media)) if (f !== "images" && f !== "video") add("high", "manifest.media", `/media/${escPtr(f)}`, `media: unknown field "${f}" (only images and video; media hosts cannot be gated with "when")`, f);
      for (const key of ["images", "video"] as const) {
        const list = m.media[key];
        if (list === undefined) continue;
        if (!Array.isArray(list)) { add("high", "manifest.media", `/media/${key}`, `media.${key} must be an array`); mediaOk = false; continue; }
        if (list.length > 16) add("high", "manifest.media", `/media/${key}`, `at most 16 media.${key} entries (got ${list.length})`);
        const seen = new Set<string>();
        list.forEach((s, i) => {
          const ip = `/media/${key}/${i}`;
          if (typeof s !== "string") { add("high", "manifest.media", ip, `media.${key}[${i}] must be a string`); mediaOk = false; return; }
          if (s.startsWith("@")) {
            if (!MEDIA_GROUPS[s]) { add("high", "manifest.media-group", ip, `unknown media group "${s}" (v1.1 has @steam-media)`, s); mediaOk = false; return; }
          } else if (key === "video") {
            add("high", "manifest.media-video", ip, `in v1.1 media.video may contain only @steam-media (got "${s}")`, s); mediaOk = false; return;
          } else {
            const why = hostProblem(s);
            if (why) { add("high", "manifest.media-host", ip, `media.images entry ${JSON.stringify(s)}: ${why}`, s); mediaOk = false; return; }
            if (!hasPerm("network")) add("high", "manifest.media-permission", ip, `media host ${s} requires the "network" permission (only @steam-media needs none)`, s);
          }
          if (seen.has(s)) { add("high", "manifest.media", ip, `"${s}" listed twice in media.${key}`, s); mediaOk = false; return; }
          seen.add(s);
          media[key].push(s);
          if (!s.startsWith("@") && !media.hosts.includes(s)) media.hosts.push(s);
        });
      }
    }
    const total = netArr.length + media.hosts.length;
    if (mediaOk && netArr.length <= 16 && total > 16) add("high", "manifest.network-count", "/media", `network entries plus distinct media hostnames number at most 16 (got ${total})`);
  }
  // The "network" permission with nothing to reach (no network entry, no media hostname; a media
  // group needs no permission): valid, but the consent prompt asks for it for nothing.
  if (hasPerm("network") && netArr.length === 0 && media.hosts.length === 0) {
    add("low", "permission.network-unused", `/permissions/${rawPerms.indexOf("network")}`, 'permission "network" is requested, but there is no network entry and no media hostname for it to reach; remove it (bathys-proto accepts the manifest)', "network");
  }
  // A gated host that is also a media.images hostname is gated there too (bathys-proto
  // image_host_allowed: its images draw the placeholder while the toggle is off). A gated host that
  // a listed media group contains is refused: the group would load it while the toggle is off.
  const usedGroups = [...new Set([...media.images, ...media.video].filter((x) => x.startsWith("@")))];
  for (const w of whens) {
    for (const g of usedGroups) {
      if ((MEDIA_GROUPS[g] ?? []).includes(w.host.toLowerCase())) {
        add("high", "manifest.network-when-media", w.ptr, `\`${w.host}\` is a member of media group \`${g}\`, which would load it while \`${w.key}\` is off`, w.host);
      }
    }
  }

  // events
  const events: string[] = [];
  if (m.events !== undefined) {
    if (!Array.isArray(m.events)) add("high", "manifest.event", "/events", "events must be an array of event names");
    else {
      if (m.events.length > 16) add("high", "manifest.event", "/events", `at most 16 events (got ${m.events.length})`);
      m.events.forEach((e, i) => {
        const ip = `/events/${i}`;
        if (typeof e !== "string") { add("high", "manifest.event", ip, `events[${i}] must be a string`); return; }
        if (!EVENT_PERMISSION.has(e)) { add("high", "manifest.event", ip, HOST_INTERNAL_EVENTS.has(e) ? `"${e}" is a host-internal shim event and is never delivered to plugins` : `unknown event "${e}" (§5.2)`, e); return; }
        const p = EVENT_PERMISSION.get(e);
        if (p && !hasPerm(p)) { add("high", "manifest.event-permission", ip, `event "${e}" requires the "${p}" permission`, e); return; }
        if (events.includes(e)) { add("high", "manifest.event", ip, `event "${e}" listed twice`, e); return; }
        events.push(e);
      });
    }
  }

  // launchOptions
  let launchOptions: ManifestSummary["launchOptions"] = null;
  if (m.launchOptions !== undefined) launchOptions = validateLaunchOptions(m.launchOptions, add);
  if (m.launchOptions !== undefined && !hasPerm("steam.apps.launchOptions")) add("high", "manifest.scoped-dependency", "/launchOptions", 'launchOptions requires the "steam.apps.launchOptions" permission');

  // homeRead, envRead, userUnits, systemRead
  const scoped = (field: string, max: number, check: (s: string) => [boolean, string] | string | null, rule: string): string[] => {
    const v = m[field];
    const out: string[] = [];
    if (v === undefined) return out;
    if (!Array.isArray(v)) { add("high", rule, `/${field}`, `${field} must be an array of strings`); return out; }
    if (v.length > max) add("high", rule, `/${field}`, `at most ${max} ${field} entries (got ${v.length})`);
    v.forEach((s, i) => {
      const ip = `/${field}/${i}`;
      if (typeof s !== "string") { add("high", rule, ip, `${field}[${i}] must be a string`); return; }
      const why = check(s);
      if (why) { add("high", rule, ip, `${field} entry "${s}": ${Array.isArray(why) ? why[1] : why}`, s); return; }
      if (out.includes(s)) { add("high", rule, ip, `${field} entry "${s}" listed twice`, s); return; }
      out.push(s);
    });
    return out;
  };
  const homeRead = scoped("homeRead", 8, homeReadProblem, "manifest.home-read");
  const envRead = scoped("envRead", 16, envReadProblem, "manifest.env-read");
  const userUnits = scoped("userUnits", 16, userUnitProblem, "manifest.user-unit");
  const systemRead = scoped("systemRead", 8, systemReadProblem, "manifest.system-read");
  for (const [field, perm] of [["homeRead", "fs.home.read"], ["envRead", "session.env.read"], ["userUnits", "systemd.user.read"], ["systemRead", "fs.system.read"]] as const) {
    const v = m[field];
    if (Array.isArray(v) && v.length && !hasPerm(perm)) add("high", "manifest.scoped-dependency", `/${field}`, `${field} requires the "${perm}" permission`);
  }
  for (const [perm, field] of [["steam.apps.launchOptions", "launchOptions"], ["fs.home.read", "homeRead"], ["session.env.read", "envRead"], ["systemd.user.read", "userUnits"], ["fs.system.read", "systemRead"]] as const) {
    const v = m[field];
    const present = v === undefined ? false : Array.isArray(v) ? v.length > 0 : true;
    const i = rawPerms.indexOf(perm);
    if (i !== -1 && !present) add("high", "manifest.scoped-dependency", `/permissions/${i}`, `permission "${perm}" requires ${field} (the exact ${field === "launchOptions" ? "variables and arguments it may write" : "entries it may read"})`, perm);
  }
  // Review advisories for scoped reads.
  const idx = (field: string, s: string) => (Array.isArray(m[field]) ? (m[field] as unknown[]).indexOf(s) : 0);
  for (const p of homeRead) {
    const hit = HOME_READ_SENSITIVE.find(([re]) => re.test(p));
    if (hit) add("medium", "manifest.home-read-sensitive", `/homeRead/${idx("homeRead", p)}`, `homeRead "${p}" reaches ${hit[1]}; the store's denylist does not cover it, check the plugin needs it`, p);
  }
  for (const p of systemRead) {
    const hit = SYSTEM_READ_SENSITIVE.find(([re]) => re.test(p));
    if (hit) add(hit[1], "manifest.system-read-sensitive", `/systemRead/${idx("systemRead", p)}`, `systemRead "${p}" is ${hit[2]}; not something a plugin should collect`, p);
  }
  for (const n of envRead) {
    if (ENV_IDENTIFYING.has(n)) add(hasPerm("network") ? "medium" : "low", "manifest.env-read-identifying", `/envRead/${idx("envRead", n)}`, `envRead ${n} identifies the user or the device${hasPerm("network") ? ", and the plugin can contact servers" : ""}`, n);
  }

  // Phase D (§3.2, parse.rs): backend, programs, actions (their shape; their types and params as
  // bathys-helper types.rs `check_params`, but for root ownership), steamWrites and upstream. `contributes.routes` is with the contributions.
  const list = (field: string, max: number, each: (v: unknown, ip: string, i: number) => void) => {
    const v = m[field];
    if (v === undefined) return;
    if (!Array.isArray(v)) return add("high", `manifest.${field}`, `/${field}`, `${field} must be an array`);
    if (v.length > max) add("high", `manifest.${field}`, `/${field}`, `at most ${max} ${field} (got ${v.length})`);
    v.forEach((x, i) => each(x, `/${field}/${i}`, i));
  };
  const dup = (field: string, i: number, key: string | null, s: unknown) =>
    (m[field] as unknown[]).slice(0, i).some((x) => (key === null ? x : isObj(x) ? x[key] : undefined) === s);
  if (m.backend !== undefined) {
    const why = pathProblem(m.backend) ?? (String(m.backend).endsWith(".py") ? null : "must be a .py file");
    if (why) add("high", "manifest.path", "/backend", `backend ${why}`, String(m.backend));
    else if (!files.has(m.backend as string)) add("high", "manifest.path-missing", "/backend", `backend "${String(m.backend)}" does not exist in the package`, String(m.backend));
  }
  list("programs", 16, (p, ip, i) => {
    const rel = typeof p === "string" ? p.replace(/^\/usr\//, "") : "";
    if (typeof p !== "string" || Buffer.byteLength(p) > 256 || !rel.startsWith("bin/") || pathProblem(rel)) add("high", "manifest.programs", ip, "must be a program under /usr/bin/ or the package's bin/", String(p));
    else if (dup("programs", i, null, p)) add("high", "manifest.programs", ip, `program "${p}" listed twice`, p);
    else if (!p.startsWith("/") && !files.has(p)) add("high", "manifest.path-missing", ip, `program "${p}" does not exist in the package`, p);
  });
  if (Array.isArray(m.programs) && m.programs.length && m.backend === undefined) add("high", "manifest.programs", "/programs", "programs requires backend");
  const actions: string[] = [];
  list("actions", 16, (a, ip, i) => {
    if (!isObj(a)) return add("high", "manifest.actions", ip, "actions entries must be objects");
    const before = findings.length;
    const type = typeof a.type === "string" && Object.hasOwn(ACTION_TYPES, a.type) ? ACTION_TYPES[a.type]! : null;
    for (const f of Object.keys(a)) if (!["id", "title", "type", "params"].includes(f)) add("high", "manifest.actions", `${ip}/${escPtr(f)}`, `actions: unknown field "${f}"`, f);
    if (typeof a.id !== "string" || !CONTRIB_ID_RE.test(a.id)) add("high", "manifest.actions", `${ip}/id`, `actions: id ${JSON.stringify(a.id)} must match ^[a-z0-9][a-z0-9-]{0,47}$`, String(a.id));
    else if (dup("actions", i, "id", a.id)) add("high", "manifest.actions", `${ip}/id`, `actions: duplicate id "${a.id}"`, a.id);
    const titleWhy = textProblem(a.title, 1, 64);
    if (titleWhy) add("high", "manifest.actions", `${ip}/title`, `actions[${i}] title ${a.title === undefined ? "is required" : titleWhy}`);
    if (typeof a.type !== "string" || !/^[a-z0-9]+(\.[a-z0-9-]+)+$/.test(a.type)) add("high", "manifest.actions", `${ip}/type`, `actions[${i}] type must be an action type id like time.ntp-on`, String(a.type));
    else if (!type) add("high", "manifest.action-type", `${ip}/type`, `actions[${i}] type "${a.type}" is not a reviewed action type (§12)`, a.type);
    if (!isObj(a.params)) return add("high", "manifest.actions", `${ip}/params`, `actions[${i}] params must be an object of strings and numbers`);
    const params = a.params;
    for (const [k, v] of Object.entries(params)) if (typeof v !== "string" && typeof v !== "number") add("high", "manifest.actions", `${ip}/params/${escPtr(k)}`, `actions[${i}] params.${k} must be a string or a number (got ${jsonType(v)})`);
    if (!type) return;
    const names = Object.keys(type.params);
    if (Object.keys(params).length !== names.length || names.some((n) => !Object.hasOwn(params, n))) add("high", "manifest.action-params", `${ip}/params`, `actions[${i}] params must be exactly the parameters of ${a.type as string}: ${names.join(", ") || "none"}`);
    else for (const [k, v] of Object.entries(params)) {
      const r = type.params[k]!, w = String(v);
      const why = typeof v !== "string" && typeof v !== "number" ? null
        : !("enum" in r ? typeof v === "string" && r.enum.includes(v) : "range" in r ? typeof v === "number" && Number.isInteger(v) && r.range[0] <= v && v <= r.range[1] : typeof v === "string" && new RegExp(`^(?:${r.regex})$`, "u").test(v)) ? "is not allowed"
        : /^[~$]/.test(w) ? "may not start with ~ or $"
        : w.includes("/") && (!w.startsWith("/") || w.split("/").some((s) => s === "." || s === "..")) ? "names a path that is not absolute or has . or .. in it"
        : null;
      if (why) add("high", "manifest.action-params", `${ip}/params/${escPtr(k)}`, `actions[${i}] params.${k} ${JSON.stringify(v)} ${why} (${a.type as string})`, w);
    }
    if (findings.length === before) actions.push(`${String(a.title)} (${type.description.replace(/\{([^{}]*)\}/g, (_, p: string) => String(params[p]))})`);
  });
  list("steamWrites", 32, (w, ip, i) => {
    if (!isObj(w)) return add("high", "manifest.steamWrites", ip, "steamWrites entries must be objects");
    for (const f of Object.keys(w)) if (f !== "method" && f !== "background") add("high", "manifest.steamWrites", `${ip}/${escPtr(f)}`, `steamWrites: unknown field "${f}"`, f);
    if (w.background !== undefined && typeof w.background !== "boolean") add("high", "manifest.steamWrites", `${ip}/background`, "background must be a boolean");
    const s = w.method, name = typeof s === "string" ? s.slice(s.indexOf(".") + 1) : "";
    const why = typeof s !== "string" || !/^[A-Za-z][A-Za-z0-9_]{0,127}\.[A-Za-z_][A-Za-z0-9_]{0,127}$/.test(s) ? "must be a Namespace.Method name"
      : isReadName(name) || name.startsWith("Register") ? `"${s}" is a read or a registration, not a write (§7.2)`
      : neverCallable(s)?.severity === "high" ? `"${s}" is on the §7.2 never-list: ${neverCallable(s)!.why}`
      : callableAllowlist().methods[s]?.kind !== "write" ? `"${s}" is not a reviewed write on the plugin-callable list, so hostd refuses the package (§7.2)`
      : dup("steamWrites", i, "method", s) ? `method "${s}" listed twice` : null;
    if (why) add("high", "manifest.steamWrites", `${ip}/method`, `steamWrites[${i}] method ${why}`, String(s));
  });
  if (Array.isArray(m.steamWrites) && m.steamWrites.length && !hasPerm("steam.shim")) add("high", "manifest.steamWrites", "/steamWrites", 'steamWrites requires the "steam.shim" permission');
  if (m.upstream !== undefined) {
    const u = m.upstream;
    if (!isObj(u)) add("high", "manifest.upstream", "/upstream", "upstream must be an object {repo, commit}");
    else {
      for (const f of Object.keys(u)) if (f !== "repo" && f !== "commit") add("high", "manifest.upstream", `/upstream/${escPtr(f)}`, `upstream: unknown field "${f}"`, f);
      if (!isHttpsUrl(u.repo)) add("high", "manifest.upstream", "/upstream/repo", "upstream.repo must be an https:// URL of at most 512 characters", String(u.repo));
      if (typeof u.commit !== "string" || !/^[0-9a-f]{40}$/.test(u.commit)) add("high", "manifest.upstream", "/upstream/commit", "upstream.commit must be 40 lowercase hex characters", String(u.commit));
    }
  }

  if (m.look !== undefined && m.look !== "bathysphere" && m.look !== "elements") add("high", "manifest.look", "/look", 'look must be "bathysphere" or "elements"', String(m.look));

  // contributes
  const contributes: Record<string, string[]> = {};
  const instructions: InstructionSummary[] = [];
  const instructionIndex = new Map<string, number>();
  let background = false;
  const c = m.contributes;
  if (c !== undefined && !isObj(c)) add("high", "manifest.contributes", "/contributes", "contributes must be an object");
  else if (c) {
    for (const [kind, val] of Object.entries(c)) {
      const kp = `/contributes/${escPtr(kind)}`;
      if (kind === "themes") { add("high", "manifest.themes-reserved", kp, "contributes.themes is reserved and refused in v1.1 (theme tokens wait for their own design)", kind); continue; }
      if (!CONTRIB_KINDS.has(kind)) { add("high", "manifest.contribution-kind", kp, `unknown contribution kind "${kind}"; bathys-proto rejects it`, kind); continue; }
      if (kind === "background") {
        if (typeof val !== "boolean") add("high", "manifest.background", kp, "contributes.background must be a boolean");
        background = val === true;
        continue;
      }
      if (!Array.isArray(val)) { add("high", "manifest.contribution", kp, `contributes.${kind} must be an array`); continue; }
      const max = CONTRIB_MAX[kind] ?? 8;
      if (val.length > max) add("high", "manifest.contribution-count", kp, `at most ${max} ${kind} (got ${val.length})`);
      const ids: string[] = [];
      val.forEach((item, k) => {
        const ip = `${kp}/${k}`;
        if (!isObj(item)) { add("high", "manifest.contribution", ip, `contributes.${kind} entries must be objects`); return; }
        for (const f of Object.keys(item)) if (!CONTRIB_FIELDS[kind]!.includes(f)) add("high", "manifest.contribution-field", `${ip}/${escPtr(f)}`, `contributes.${kind}: unknown field "${f}"`, f);
        const id = item.id;
        let idOk = false;
        if (typeof id !== "string" || !CONTRIB_ID_RE.test(id)) add("high", "manifest.contribution-id", `${ip}/id`, `contributes.${kind}: id ${JSON.stringify(id)} must match ^[a-z0-9][a-z0-9-]{0,47}$`, String(id));
        else if (ids.includes(id)) add("high", "manifest.contribution-id-dup", `${ip}/id`, `contributes.${kind}: duplicate id "${id}"`, id);
        else { ids.push(id); idOk = true; }
        if (kind === "instructions") {
          const ins = validateInstruction(item, ip, String(id), add);
          if (ins && idOk) { instructions.push(ins); instructionIndex.set(ins.id, k); }
          return;
        }
        const labelKey = kind === "libraryContextMenu" ? "label" : "title";
        const labelWhy = textProblem(item[labelKey], 1, 64);
        if (labelWhy) add("high", "manifest.contribution-title", `${ip}/${labelKey}`, `contributes.${kind}["${String(id)}"] ${labelKey} ${item[labelKey] === undefined ? "is required" : labelWhy}`);
        for (const pk of ["icon", "lut"]) {
          if (item[pk] === undefined || !CONTRIB_FIELDS[kind]!.includes(pk)) continue;
          const why = pathProblem(item[pk], pk === "icon" ? IMAGE_EXTS : ["cube"]);
          if (why || !isRelInside(item[pk])) add("high", "manifest.path", `${ip}/${pk}`, `contributes.${kind}["${String(id)}"].${pk} ${why ?? "must be a relative path inside the package"}`, String(item[pk]));
          else if (!files.has(item[pk] as string)) add("high", "manifest.path-missing", `${ip}/${pk}`, `contributes.${kind}["${String(id)}"].${pk} "${String(item[pk])}" does not exist`, String(item[pk]));
        }
        if (kind === "looks" && item.lut === undefined) add("high", "manifest.path", ip, `looks["${String(id)}"] needs "lut"`);
        if (kind === "storePageSections" && item.position !== undefined && !STORE_POSITIONS.includes(item.position as string)) {
          add("high", "manifest.enum", `${ip}/position`, `contributes.storePageSections["${String(id)}"].position must be one of ${STORE_POSITIONS.join(", ")}`, String(item.position));
        }
        if (kind !== "routes") return;
        const why = !isRoutePath(item.path) ? "must match ^/[A-Za-z0-9/:._-]{1,127}$ without . or .. segments, and start with neither a parameter nor /bathysphere"
          : val.slice(0, k).some((x) => isObj(x) && x.path === item.path) ? "is used twice" : null;
        if (why) add("high", "manifest.route-path", `${ip}/path`, `contributes.routes["${String(id)}"].path ${why}`, String(item.path));
      });
      contributes[kind] = ids;
    }
  }

  // Text the host shows at consent or in its own cards: phishing and lure wording.
  const shown: { ptr: string; text: string }[] = [];
  netArr.forEach((e, i) => { if (isObj(e) && typeof e.reason === "string") shown.push({ ptr: `/network/${i}/reason`, text: e.reason }); });
  rawSettings.forEach((s, i) => { if (isObj(s) && typeof s.label === "string") shown.push({ ptr: `/settings/${i}/label`, text: s.label }); });
  for (const ins of instructions) {
    const k = instructionIndex.get(ins.id) ?? 0;
    shown.push({ ptr: `/contributes/instructions/${k}/title`, text: ins.title });
    ins.steps.forEach((s, n) => shown.push({ ptr: `/contributes/instructions/${k}/steps/${n}/text`, text: s.text }));
  }
  for (const s of shown) {
    if (CREDENTIAL_PROMPT_RE.test(s.text)) add("high", "manifest.credential-prompt", s.ptr, `text the host shows asks for Steam credentials or Steam Guard codes ("${s.text.slice(0, 80)}"); the host never needs them`, s.text);
    else if (LOGIN_PROMPT_RE.test(s.text)) add("medium", "manifest.login-prompt", s.ptr, `text the host shows asks for a password or login code ("${s.text.slice(0, 80)}")`, s.text);
    else if (LURE_RE.test(s.text)) add("medium", "manifest.scam-lure", s.ptr, `scam-style lure text in text the host shows ("${s.text.slice(0, 80)}")`, s.text);
  }

  // Manifest events start a stopped sandbox (§5.2, §4 lazy start). Low, on its own merits: events that
  // fire on every game launch or battery change, together with network access or a background plugin,
  // are the capability an activity tracker needs; both are shown at consent, and whether the code really
  // sends app or battery data is for the data-flow rules to say, so this only points the approver there.
  if (events.length) {
    const trackers = events.filter((e) => ["steam.apps.running", "app.started", "app.stopped", "battery.changed"].includes(e));
    if (trackers.length && (hasPerm("network") || background)) add("low", "manifest.events-wakeups", "/events", `events ${trackers.join(", ")} start the plugin on every game launch or battery change${hasPerm("network") ? ", and it can contact servers" : ", and it runs in the background"}: check it is not an activity tracker`);
    else add("info", "manifest.events-wakeups", "/events", `the host starts the plugin's sandbox for ${events.join(", ")} even when no surface is open`);
  }
  // A plugin that uses v1.1 fields should declare ^1.1 (§3.2): a 1.0 host refuses them as unknown.
  const v11Fields = ["media", "events", "launchOptions", "homeRead", "envRead", "userUnits", "systemRead"].filter((f) => m[f] !== undefined);
  if (netArr.some(isObj)) v11Fields.push("network objects");
  if (isObj(c) && c.instructions !== undefined) v11Fields.push("contributes.instructions");
  if (v11Fields.length && typeof m.api === "string" && parseRange(m.api) && satisfies("1.0.0", m.api)) {
    add("low", "manifest.api-floor", "/api", `uses v1.1 fields (${v11Fields.join(", ")}) but api "${m.api}" also admits 1.0 hosts, which refuse them; declare api ^1.1 (§3.2)`, m.api);
  }
  // Phase D fields need `api` `^1.2` (§3.2): a range that includes host API 1.1.0 is refused at each of them,
  // once it includes the host API (bathys-proto checks only such a range).
  if (typeof m.api === "string" && satisfies(HOST_API_VERSION, m.api) && satisfies("1.1.0", m.api)) {
    const phaseD = ["backend", "programs", "actions", "steamWrites", "upstream", "look"].filter((f) => m[f] !== undefined).map((f) => `/${f}`);
    for (const k of ["routes", "storePageSections"]) if (isObj(c) && c[k] !== undefined) phaseD.push(`/contributes/${k}`);
    for (const p of phaseD) add("high", "manifest.phase-d-api", p, `Phase D fields need an api range without host API 1.1.0, such as ^1.2 (api is "${m.api}")`, m.api);
  }

  // JSON Schema (when the repository ships one)
  let schemaChecked = false;
  const schemaPath = opts.schemaPath === undefined ? findManifestSchema() : opts.schemaPath;
  if (schemaPath) {
    const r = validateAgainstSchema(m, schemaPath);
    schemaChecked = r.ok !== null;
    if (r.loadError) add("info", "manifest.schema-unavailable", "", `could not use ${schemaPath}: ${r.loadError}`);
    for (const e of r.errors) {
      // Avoid repeating what the built-in validation already rejected at (or around) the same place.
      if (coveredBy(findings, e.instancePath)) continue;
      add("high", "manifest.schema", e.instancePath, `schema: ${e.instancePath || "(root)"} ${e.message}`, e.instancePath);
    }
  }

  // bathys-proto itself (wasm), when available.
  let protoChecked: boolean | null = null;
  if (wasm) {
    try {
      const r = protoValidate(wasm, text);
      protoChecked = r.ok;
      // The Rust regex reader is a port: where bathys-proto compiles a launch `values` pattern, its
      // verdict wins over the built-in parse and size estimate (review-only advisories stay).
      for (let k = findings.length - 1; k >= 0; k--) {
        const f = findings[k]!;
        if ((f.rule !== "manifest.launch-values" && f.rule !== "manifest.launch-values-too-complex") || !/^\/launchOptions\/vars\/\d+\/values$/.test(f.pointer ?? "")) continue;
        if (r.issues.some((i) => i.pointer === f.pointer || i.pointer.startsWith(f.pointer + "/"))) continue;
        findings[k] = { ...f, severity: "info", rule: "manifest.launch-values-unverified", message: `review's Rust regex reader refuses this pattern (${f.message}), but bathys-proto compiles it; bathys-proto decides` };
      }
      for (const i of r.issues) {
        if (coveredBy(findings, i.pointer)) continue;
        add("high", "manifest.proto", i.pointer, `bathys-proto refuses ${i.path} (${i.kind}): ${i.message}`, i.pointer);
      }
    } catch (e) {
      add("high", "manifest.proto-unavailable", "", `could not run bathys-proto from ${wasm}: ${(e as Error).message}`);
    }
  }

  const layers = permissionsForLayers(perms, contributes, settings, events);
  // The store accepts the manifest: no high store-rule finding (review advisories do not count), and
  // bathys-proto, when it ran, accepts it too.
  const valid = protoChecked !== false && !findings.some((f) => (f.severity === "high" || f.severity === "critical") && !REVIEW_ONLY_RULES.has(f.rule));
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
    networkEntries: netEntries,
    media,
    events,
    launchOptions,
    homeRead,
    envRead,
    userUnits,
    systemRead,
    actions,
    instructions,
    contactedHosts: [...net, ...media.hosts.filter((h) => !net.includes(h))],
    settings,
    protoChecked,
  };
  return { manifest: m, text, findings, summary, lineOf };
}

/** Is a problem at `pointer` already reported as a high store-rule finding at the same place, a parent or a child? */
function coveredBy(findings: readonly RawFinding[], pointer: string): boolean {
  return findings.some((f) => (f.severity === "high" || f.severity === "critical") && !REVIEW_ONLY_RULES.has(f.rule) && f.pointer !== undefined
    && (f.pointer === pointer || (f.pointer !== "" && pointer.startsWith(f.pointer + "/")) || f.pointer.startsWith(pointer + "/")));
}

function validateSettings(v: unknown, add: Add, out: ManifestSummary["settings"]): void {
  if (!Array.isArray(v)) { add("high", "manifest.settings", "/settings", "settings must be an array"); return; }
  if (v.length > 32) add("high", "manifest.settings-count", "/settings", `at most 32 settings (got ${v.length})`);
  const keys: string[] = [];
  v.forEach((s, i) => {
    const sp = `/settings/${i}`;
    const o = isObj(s) ? s : {};
    const key = o.key;
    if (typeof key !== "string" || !SETTING_KEY_RE.test(key)) { add("high", "manifest.setting-key", `${sp}/key`, `setting key ${JSON.stringify(key)} must match ^[a-zA-Z][a-zA-Z0-9_]{0,31}$`, String(key)); return; }
    if (keys.includes(key)) add("high", "manifest.setting-key-dup", `${sp}/key`, `duplicate setting key "${key}"`, key);
    keys.push(key);
    const labelWhy = textProblem(o.label, 1, 64);
    if (labelWhy) add("high", "manifest.setting-label", `${sp}/label`, `setting "${key}" label ${o.label === undefined ? "is required" : labelWhy}`, key);
    const t = o.type;
    if (typeof t === "string" && SETTING_FIELDS[t]) for (const f of Object.keys(o)) if (!SETTING_FIELDS[t]!.includes(f)) add("high", "manifest.setting-field", `${sp}/${escPtr(f)}`, `setting "${key}" (${t}): unknown field "${f}"`, f);
    const dp = `${sp}/default`;
    if (t === "toggle") { if (typeof o.default !== "boolean") add("high", "manifest.setting-default", dp, `toggle "${key}" needs a boolean default`, key); }
    else if (t === "slider") {
      const nums = ["min", "max", "step", "default"].map((k) => o[k]);
      if (!nums.every((n) => typeof n === "number" && Number.isFinite(n))) add("high", "manifest.setting-slider", sp, `slider "${key}" needs numeric min, max, step and default`, key);
      else {
        const [min, max, step, def] = nums as number[];
        if (!(step! > 0)) add("high", "manifest.setting-slider", `${sp}/step`, `slider "${key}": step must be greater than 0`, key);
        if (!(min! < max!)) add("high", "manifest.setting-slider", `${sp}/max`, `slider "${key}": max must be greater than min (need min < max, step > 0 and min <= default <= max)`, key);
        else if (def! < min! || def! > max!) add("high", "manifest.setting-slider", `${sp}/default`, `slider "${key}": default must be within [min, max]`, key);
      }
    } else if (t === "select") {
      const opts = Array.isArray(o.options) ? o.options : [];
      const values = opts.map((x) => (isObj(x) ? x.value : undefined));
      if (!opts.length || opts.length > 64 || values.some((x) => typeof x !== "string")) add("high", "manifest.setting-select", `${sp}/options`, `select "${key}" needs 1 to 64 options [{value, label}]`, key);
      else if (!values.includes(o.default)) add("high", "manifest.setting-select", dp, `select "${key}": default must be one of the option values`, key);
      if (new Set(values).size !== values.length) add("high", "manifest.setting-select", `${sp}/options`, `select "${key}": option values must be unique`, key);
      for (const [k, x] of opts.entries()) {
        const ob = isObj(x) ? x : {};
        const bad = Object.keys(ob).filter((f) => f !== "value" && f !== "label");
        const why = textProblem(ob.value, 1, 64) ?? textProblem(ob.label, 1, 64);
        if (bad.length || why) { add("high", "manifest.setting-select", `${sp}/options/${k}`, `select "${key}": each option is {value, label} of 1 to 64 characters without control characters${bad.length ? ` (unknown field "${bad[0]}")` : ""}`, key); break; }
      }
    } else if (t === "text") {
      if (typeof o.default !== "string") add("high", "manifest.setting-default", dp, `text "${key}" needs a string default`, key);
      else if ([...o.default].length > 1024 || hasControl(o.default)) add("high", "manifest.setting-default", dp, `text "${key}": default must be at most 1024 characters without control characters`, key);
    } else add("high", "manifest.setting-type", `${sp}/type`, `setting "${key}" has unknown type ${JSON.stringify(t)}`, key);
    out.push({ key, type: String(t), label: typeof o.label === "string" ? o.label : "", default: o.default });
  });
}

function validateLaunchOptions(v: unknown, add: Add): ManifestSummary["launchOptions"] {
  const p = "/launchOptions";
  if (!isObj(v)) { add("high", "manifest.launch-options", p, `launchOptions must be an object {vars?, args?} (got ${jsonType(v)})`); return null; }
  for (const f of Object.keys(v)) if (f !== "vars" && f !== "args") add("high", "manifest.launch-options", `${p}/${escPtr(f)}`, `launchOptions: unknown field "${f}"`, f);
  const out = { vars: [] as { name: string; values: string }[], args: [] as string[] };
  let total = 0;
  if (v.vars !== undefined) {
    if (!Array.isArray(v.vars)) add("high", "manifest.launch-options", `${p}/vars`, "launchOptions.vars must be an array");
    else {
      total += v.vars.length;
      if (v.vars.length > 16) add("high", "manifest.launch-options", `${p}/vars`, `at most 16 launch variables (got ${v.vars.length})`);
      const seen = new Set<string>();
      v.vars.forEach((x, i) => {
        const ip = `${p}/vars/${i}`;
        if (!isObj(x)) { add("high", "manifest.launch-options", ip, `launchOptions.vars[${i}] must be an object {name, values}`); return; }
        for (const f of Object.keys(x)) if (f !== "name" && f !== "values") add("high", "manifest.launch-options", `${ip}/${escPtr(f)}`, `launchOptions.vars[${i}]: unknown field "${f}"`, f);
        let name: string | null = null;
        if (typeof x.name !== "string") add("high", "manifest.launch-var", `${ip}/name`, `launchOptions.vars[${i}].name must be a string`);
        else if (!LAUNCH_VARS.includes(x.name)) add("high", "manifest.launch-var", `${ip}/name`, `"${x.name}" is not on the host's launch-variable allowlist (v1.1: ${LAUNCH_VARS.join(", ")}; compared exactly)`, x.name);
        else if (seen.has(x.name)) add("high", "manifest.launch-var", `${ip}/name`, `variable "${x.name}" listed twice`, x.name);
        else { seen.add(x.name); name = x.name; }
        const values = typeof x.values === "string" ? x.values : null;
        const vp = `${ip}/values`;
        if (values === null) { add("high", "manifest.launch-values", vp, `launchOptions.vars[${i}].values must be a string (an anchored Rust regex)`); return; }
        if (values.length > 256) { add("high", "manifest.launch-values", vp, "values must be at most 256 characters", values); return; }
        if (!/^[\x20-\x7e]*$/.test(values)) { add("high", "manifest.launch-values", vp, "values must be printable ASCII", values); return; }
        if (values.length < 2 || !values.startsWith("^") || !values.endsWith("$")) { add("high", "manifest.launch-values", vp, "values must be anchored: start with ^ and end with $", values); return; }
        const a = analyzeValues(values);
        if (a.error) { add("high", "manifest.launch-values", vp, `values does not compile as a Rust regex: ${a.error} (hostd compiles ^(?:values)$ with the regex crate)`, values); return; }
        // The size is an estimate (bathys-proto's verdict replaces it when the wasm runs): keep checking the charset.
        if (a.sizeBytes > VALUES_SIZE_LIMIT) add("high", "manifest.launch-values-too-complex", vp, `values compiles to about ${Math.round(a.sizeBytes / 1024)} KiB, over the 1 MiB regex size limit hostd compiles it with (estimate)`, values);
        if (a.outside) add("high", "manifest.launch-values-charset", vp, `values can match ${a.outside}, outside [A-Za-z0-9_.,:=+@^-]; tools/review rejects such patterns (§3.2), even though hostd also refuses those values at write time`, values);
        else if (a.broad && name && ["WINEDLLOVERRIDES", "DXVK_CONFIG", "MESA"].includes(name)) add("medium", "manifest.launch-values-broad", vp, `values lets the plugin write any long value of the allowed characters into ${name}; a narrow pattern shows what it really sets (check why it needs that)`, values);
        if (name) out.vars.push({ name, values });
      });
    }
  }
  if (v.args !== undefined) {
    if (!Array.isArray(v.args)) add("high", "manifest.launch-options", `${p}/args`, "launchOptions.args must be an array");
    else {
      total += v.args.length;
      if (v.args.length > 8) add("high", "manifest.launch-options", `${p}/args`, `at most 8 launch arguments (got ${v.args.length})`);
      const seen = new Set<string>();
      v.args.forEach((x, i) => {
        const ip = `${p}/args/${i}`;
        if (!isObj(x)) { add("high", "manifest.launch-options", ip, `launchOptions.args[${i}] must be an object {value}`); return; }
        for (const f of Object.keys(x)) if (f !== "value") add("high", "manifest.launch-options", `${ip}/${escPtr(f)}`, `launchOptions.args[${i}]: unknown field "${f}"`, f);
        if (typeof x.value !== "string" || !isLaunchArg(x.value)) add("high", "manifest.launch-arg", `${ip}/value`, `launch argument ${JSON.stringify(x.value)} must match ^-[A-Za-z0-9_.=-]{1,32}$`, String(x.value));
        else if (seen.has(x.value)) add("high", "manifest.launch-arg", `${ip}/value`, `argument "${x.value}" listed twice`, x.value);
        else { seen.add(x.value); out.args.push(x.value); }
      });
    }
  }
  if (total === 0) add("high", "manifest.launch-options", p, "launchOptions must declare at least one variable or argument");
  return out;
}

function validateInstruction(o: Record<string, unknown>, ip: string, id: string, add: Add): InstructionSummary | null {
  let ok = true;
  const bad = (rule: string, ptr: string, msg: string, ev = "") => { add("high", rule, ptr, msg, ev); ok = false; };
  const tw = textProblem(o.title, 1, 64);
  if (tw) bad("manifest.contribution-title", `${ip}/title`, `contributes.instructions["${id}"] title ${o.title === undefined ? "is required" : tw}`);
  if (typeof o.admin !== "boolean") bad("manifest.instruction", `${ip}/admin`, `instruction "${id}": admin is required and must be a boolean`);
  const steps: InstructionSummary["steps"] = [];
  if (!Array.isArray(o.steps)) bad("manifest.instruction", `${ip}/steps`, `instruction "${id}": steps is required and must be an array of 1 to 12 steps`);
  else {
    if (o.steps.length === 0) bad("manifest.instruction", `${ip}/steps`, `instruction "${id}" must have at least 1 step`);
    if (o.steps.length > 12) bad("manifest.instruction", `${ip}/steps`, `instruction "${id}": at most 12 steps (got ${o.steps.length})`);
    o.steps.forEach((s, k) => {
      const sp = `${ip}/steps/${k}`;
      if (!isObj(s)) { bad("manifest.instruction", sp, `instruction "${id}" step ${k} must be an object {text, command?, url?, sha256?}`); return; }
      for (const f of Object.keys(s)) if (!["text", "command", "url", "sha256"].includes(f)) bad("manifest.instruction", `${sp}/${escPtr(f)}`, `instruction "${id}" step ${k}: unknown field "${f}"`, f);
      const xw = textProblem(s.text, 1, 500);
      if (xw) bad("manifest.instruction", `${sp}/text`, `instruction "${id}" step ${k} text ${s.text === undefined ? "is required" : xw}`);
      let command: string | undefined;
      if (s.command !== undefined) {
        const cmd = s.command;
        if (typeof cmd !== "string") bad("manifest.instruction", `${sp}/command`, `instruction "${id}" step ${k}: command must be a string`);
        else if (cmd.length === 0 || Buffer.byteLength(cmd) > 1024) bad("manifest.instruction", `${sp}/command`, `instruction "${id}" step ${k}: command must be 1 to 1024 bytes`, cmd);
        else if (!/^[\x20-\x7e]*$/.test(cmd)) bad("manifest.instruction", `${sp}/command`, `instruction "${id}" step ${k}: command must be printable ASCII (0x20 to 0x7E); the host shows it byte for byte`, cmd);
        else if (!parseable(cmd)) bad("manifest.instruction", `${sp}/command`, `instruction "${id}" step ${k}: command has an unclosed quote or a trailing backslash (hostd refuses commands it cannot split into shell words)`, cmd);
        else command = cmd;
      }
      let url: string | undefined;
      if (s.url !== undefined) {
        if (typeof s.url !== "string" || !isHttpsUrl(s.url)) bad("manifest.instruction", `${sp}/url`, `instruction "${id}" step ${k}: url must be an https:// URL of at most 512 printable ASCII characters (IDNs as punycode)`, String(s.url));
        else url = s.url;
      }
      let sha256: string | undefined;
      if (s.sha256 !== undefined) {
        if (typeof s.sha256 !== "string" || !/^[0-9a-f]{64}$/.test(s.sha256)) bad("manifest.instruction", `${sp}/sha256`, `instruction "${id}" step ${k}: sha256 must be 64 lowercase hex characters`, String(s.sha256));
        else if (s.url === undefined) bad("manifest.instruction", `${sp}/sha256`, `instruction "${id}" step ${k}: sha256 needs url`);
        else sha256 = s.sha256;
      }
      if (typeof s.text === "string") {
        steps.push({
          text: s.text, ...(command !== undefined ? { command } : {}), ...(url !== undefined ? { url } : {}), ...(sha256 !== undefined ? { sha256 } : {}),
          runsCode: command !== undefined && runsCode(command), adminReason: command !== undefined ? adminReason(command) : null,
        });
      }
    });
  }
  const admin = o.admin === true;
  if (o.admin === false) {
    const k = steps.findIndex((s) => s.adminReason);
    if (k !== -1) bad("manifest.instruction-admin", `${ip}/admin`, `instruction "${id}": admin must be true, step ${k}'s command needs it (${steps[k]!.adminReason}); hostd refuses the package`, steps[k]!.command ?? "");
  }
  // Review advisories (hostd accepts these; the approver should see them).
  const rootSteps = admin ? steps.map((s, k) => ({ k, why: s.command !== undefined ? s.adminReason ?? extraAdminReason(s.command) ?? expansionAdminReason(s.command) : null })).filter((x) => x.why) : [];
  if (rootSteps.length) {
    const why = [...new Set(rootSteps.map((x) => x.why!.replace(/^it runs /, "")))].join(", ");
    add("medium", "manifest.instruction-admin-command", `${ip}/steps/${rootSteps[0]!.k}/command`, `instruction "${id}" asks the user to run ${rootSteps.length > 1 ? `${rootSteps.length} root commands` : "a root command"} (${why}); check why the plugin needs ${rootSteps.length > 1 ? "them" : "it"}`, steps[rootSteps[0]!.k]!.command ?? "");
  }
  steps.forEach((s, k) => {
    const sp = `${ip}/steps/${k}`;
    if (s.command !== undefined) {
      const extraAdmin = extraAdminReason(s.command);
      const expansion = s.adminReason ? null : expansionAdminReason(s.command);
      if (!admin && expansion) add("high", "manifest.instruction-admin-command", `${sp}/command`, `instruction "${id}" step ${k}: ${expansion}; the card is not marked admin, so the host shows no Administrator banner (hostd's word check cannot see through expansions)`, s.command);
      else if (!admin && extraAdmin) add("medium", "manifest.instruction-admin-command", `${sp}/command`, `instruction "${id}" step ${k}: ${extraAdmin}, yet the card is not marked admin (hostd does not catch this one)`, s.command);
      if (s.runsCode) add(admin ? "high" : "medium", "manifest.instruction-runs-code", `${sp}/command`, `instruction "${id}" step ${k} downloads or runs code${admin ? " as root" : ""} (the host draws the red "Downloads or runs code" banner); what it runs is not reviewed`, s.command);
      else {
        const extra = extraRunsCode(s.command);
        if (extra) add(admin ? "high" : "medium", "manifest.instruction-runs-code", `${sp}/command`, `instruction "${id}" step ${k} ${extra}; hostd draws no banner for this shape`, s.command);
      }
      const fetches = /\b(curl|wget|git\s+clone|flatpak\b[^|;&]*--from)\b/.test(s.command);
      const verified = /\b(sha256sum|sha512sum|shasum|b2sum|--checksum|gpg\s+--verify|minisign|cosign)\b/.test(s.command);
      for (const pr of commandDownloadProblems(s.command)) add(pr.severity, "manifest.instruction-url", `${sp}/command`, `instruction "${id}" step ${k} ${pr.why}`, s.command);
      for (const u of urlsInCommand(s.command)) {
        if (!/^https?:\/\/|^ftp:\/\//i.test(u) || commandDownloadProblems(s.command).some((p) => u.startsWith("http://") && p.why.includes(u.slice(7)))) continue;
        const pr = urlProblem(u);
        if (pr) add(pr.severity, "manifest.instruction-url", `${sp}/command`, `instruction "${id}" step ${k}: the command's URL ${u} ${pr.why}`, s.command);
        else if (fetches && !verified) {
          const why = unpinnedUrl(u);
          if (why) add("medium", "manifest.instruction-unpinned", `${sp}/command`, `instruction "${id}" step ${k} downloads ${u}, which ${why}, and does not verify a checksum`, s.command);
        }
      }
    }
    if (!admin) {
      const why = textAdminWord(s.text);
      if (why) add(why.disguised ? "medium" : "low", "manifest.instruction-text-admin", `${sp}/text`, `instruction "${id}" step ${k} text tells the user to run ${why.word}${why.disguised ? ` (spelled "${why.raw}" with look-alike characters, NFKC folds it to ${why.word})` : ""}, but the card is not marked admin, so the host shows no Administrator banner`, s.text);
    }
    if (s.url !== undefined) {
      const pr = urlProblem(s.url);
      if (pr) add(pr.severity, "manifest.instruction-url", `${sp}/url`, `instruction "${id}" step ${k}: url ${pr.why}`, s.url);
      else if (s.sha256 === undefined) add("medium", "manifest.instruction-unpinned", `${sp}/url`, `instruction "${id}" step ${k} offers ${s.url} without sha256, so the download can change after review (§3.2 has sha256 for this)`, s.url);
    }
  });
  if (!ok || typeof o.title !== "string" || typeof o.admin !== "boolean") return null;
  return { id, title: o.title, admin, steps };
}

/**
 * An administrator program named in a step's prose (after NFKC case folding, so fullwidth or other
 * compatibility spellings count): the word, how it was written, and whether it was disguised.
 */
export function textAdminWord(text: string): { word: string; raw: string; disguised: boolean } | null {
  const tokens = text.split(/[\s"'`(),;:!?]+/).filter(Boolean);
  for (const raw of tokens) {
    const folded = nfkcCasefold(raw).replace(/[.]+$/, "");
    const b = basename(folded);
    const plain = /^[\x21-\x7e]+$/.test(raw);
    if (ADMIN_WORDS.includes(b)) return { word: `\`${b}\``, raw, disguised: !plain };
  }
  const folded = tokens.map((t) => basename(nfkcCasefold(t)));
  if (folded.includes("systemctl") && !folded.includes("--user")) {
    const raw = tokens[folded.indexOf("systemctl")]!;
    return { word: "`systemctl` without `--user`", raw, disguised: !/^[\x21-\x7e]+$/.test(raw) };
  }
  return null;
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
    const ajv = new AjvCtor({ allErrors: true, strict: false, unicodeRegExp: true });
    const formats = require("ajv-formats");
    (formats.default ?? formats)(ajv);
    const validate = ajv.compile(schema);
    const ok = validate(doc);
    return { ok, errors: (validate.errors ?? []).map((e) => ({ instancePath: e.instancePath, message: e.message ?? "invalid" })) };
  } catch (e) {
    return { ok: null, errors: [], loadError: (e as Error).message };
  }
}
