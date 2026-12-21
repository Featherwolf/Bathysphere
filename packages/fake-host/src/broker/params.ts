// SPDX-License-Identifier: MIT
/**
 * Strict params of every broker method (§5.3), ported from `bathys_proto::rpc::broker`
 * (`normalize_params`): params are an object, unknown fields, wrong types and `null` (except
 * where §5.3 writes it) are `EINVAL`, and every static limit holds (lengths, ranges, URL, header,
 * path and glob syntax are `EINVAL`; inline payloads over 768 KiB and oversized storage or secret
 * values are `EQUOTA`). Checks that need host state are the method implementations'.
 */
import { BrokerError, type ErrorCode } from "../errors.js";
import { isLeasedKnob } from "./knobs.js";
import { checkStorePathSyntax, isJsIdent } from "../callable.js";
import {
  charLength,
  hasControl,
  isBase64,
  isEnvName,
  isObject,
  jsonBytes,
  MAX_INLINE_BYTES,
  parseWebUrl,
  relPathProblem,
  utf8Length,
} from "../rules.js";
import { PROTO_TABLES } from "../tables.js";

type Check = (v: unknown, at: string) => unknown;

class ParamError extends Error {
  constructor(
    readonly code: ErrorCode,
    message: string,
  ) {
    super(message);
  }
}

const fail = (msg: string): never => {
  throw new ParamError("EINVAL", msg);
};
const quota = (msg: string): never => {
  throw new ParamError("EQUOTA", msg);
};

const OPT = Symbol("optional");
type Field = Check & { [OPT]?: true };

function opt(c: Check): Field {
  const f = ((v: unknown, at: string) => c(v, at)) as Field;
  f[OPT] = true;
  return f;
}

const str: Check = (v, at) => (typeof v === "string" ? v : fail(`\`${at}\` must be a string`));
const bool: Check = (v, at) => (typeof v === "boolean" ? v : fail(`\`${at}\` must be a boolean`));
const any: Check = (v) => v;
const f64: Check = (v, at) => (typeof v === "number" && Number.isFinite(v) ? v : fail(`\`${at}\` must be a number`));

function uint(max: number): Check {
  return (v, at) =>
    typeof v === "number" && Number.isInteger(v) && v >= 0 && v <= max ? v : fail(`\`${at}\` must be an integer from 0 to ${max}`);
}
const u8 = uint(255);
const u32 = uint(4294967295);
const u64 = uint(Number.MAX_SAFE_INTEGER);
const appid: Check = (v, at) =>
  typeof v === "number" && Number.isInteger(v) && v >= 1 && v <= 4294967295 ? v : fail(`\`${at}\` must be an appid (an integer from 1 to 4294967295)`);

function oneOf(values: readonly string[]): Check {
  return (v, at) => (typeof v === "string" && values.includes(v) ? v : fail(`\`${at}\` must be one of ${values.join(", ")}`));
}
function arrayOf(c: Check): Check {
  return (v, at) => (Array.isArray(v) ? v.map((x, i) => c(x, `${at}[${i}]`)) : fail(`\`${at}\` must be an array`));
}
function mapOf(c: Check): Check {
  return (v, at) => {
    if (!isObject(v)) return fail(`\`${at}\` must be an object`);
    const out: Record<string, unknown> = {};
    for (const [k, x] of Object.entries(v)) out[k] = c(x, `${at}.${k}`);
    return out;
  };
}
function nullable(c: Check): Check {
  return (v, at) => (v === null ? null : c(v, at));
}
function record(fields: Record<string, Field>): Check {
  return (v, at) => {
    if (!isObject(v)) return fail(`\`${at}\` must be an object`);
    return fieldsOf(v, fields, at);
  };
}
function tuple2(c: Check): Check {
  return (v, at) => (Array.isArray(v) && v.length === 2 ? [c(v[0], `${at}[0]`), c(v[1], `${at}[1]`)] : fail(`\`${at}\` must be [min, max]`));
}

function fieldsOf(v: Record<string, unknown>, fields: Record<string, Field>, at: string): Record<string, unknown> {
  for (const k of Object.keys(v)) {
    if (!Object.prototype.hasOwnProperty.call(fields, k)) fail(`unknown field \`${at ? `${at}.` : ""}${k}\``);
  }
  const out: Record<string, unknown> = {};
  for (const [k, c] of Object.entries(fields)) {
    const name = at ? `${at}.${k}` : k;
    if (!(k in v)) {
      if (c[OPT]) continue;
      fail(`missing field \`${name}\``);
    }
    out[k] = c(v[k], name);
  }
  return out;
}

/**
 * Where `null` may appear in params (SPEC Conventions): anywhere below `storage.set` `value`, as
 * a value of `steam.apps.launchOptions.set` `vars`, inside a `ui.modal.open` tree (where the
 * tree rules allow only `progress.value`), and inside `backend.call` `args` and `kwargs`. Anywhere
 * else it is `EINVAL`.
 */
function checkNulls(method: string, v: unknown, path: string[]): void {
  if (v === null) {
    const at = path.join("/");
    const ok =
      (method === "storage.set" && path[0] === "value") ||
      (method === "steam.apps.launchOptions.set" && path.length === 2 && path[0] === "vars") ||
      (method === "ui.modal.open" && path[0] === "tree" && path.length > 1) ||
      (method === "backend.call" && (path[0] === "args" || path[0] === "kwargs") && path.length > 1);
    if (!ok) fail(`\`${at || "(root)"}\` must not be null`);
    return;
  }
  if (Array.isArray(v)) v.forEach((x, i) => checkNulls(method, x, [...path, String(i)]));
  else if (typeof v === "object") for (const [k, x] of Object.entries(v as object)) checkNulls(method, x, [...path, k]);
}

// ---------------------------------------------------------------------------------------------
// Static rules
// ---------------------------------------------------------------------------------------------

const encoding = opt(oneOf(["utf8", "base64"]));

function path(field: string, p: string): void {
  const e = relPathProblem(p);
  if (e) fail(`\`${field}\` ${e}`);
}

function charsBetween(field: string, s: string, min: number, max: number): void {
  const n = charLength(s);
  if (n < min || n > max) fail(`\`${field}\` must be ${min} to ${max} characters`);
}

function inRange(field: string, v: unknown, lo: number, hi: number): void {
  if (typeof v === "number" && (v < lo || v > hi)) fail(`\`${field}\` must be from ${lo} to ${hi}`);
}

function encoded(field: string, data: string, enc: unknown): void {
  if (utf8Length(JSON.stringify(data)) - 2 > MAX_INLINE_BYTES) quota(`\`${field}\` is over the 768 KiB inline limit`);
  if (enc === "base64" && data !== "" && !isBase64(data)) fail(`\`${field}\` is not padded standard base64`);
}

/** `storage`/`secrets` keys: 1–256 bytes, no control characters. */
export function keyProblem(key: string): string | undefined {
  const n = utf8Length(key);
  if (n === 0 || n > 256) return "keys are 1 to 256 bytes";
  if (hasControl(key)) return "keys must not contain control characters";
  return undefined;
}

function key(p: Record<string, unknown>): void {
  const e = keyProblem(p.key as string);
  if (e) fail(e);
}

function nameOk(field: string, s: string): void {
  if (s.length === 0 || s.length > 64 || !/^[A-Za-z0-9_.-]+$/.test(s)) fail(`\`${field}\` must be a backend name (1–64 of [A-Za-z0-9_.-])`);
}

/** Is `p` a valid `steam.gamefiles.*` path (relative, `/`-separated, no `.`/`..`, NUL or control, ≤ 1,024 bytes)? */
export function isGamefilesPath(p: string): boolean {
  return p.length > 0 && utf8Length(p) <= 1024 && p.split("/").every((s) => s !== "" && s !== "." && s !== ".." && !hasControl(s));
}

/** `net.fetch` / `ui.openUrl` URL: `https://`, ≤ 2,048 bytes, no userinfo, port 443 only. Returns the host. */
export function webUrlHost(url: string, what: string): string {
  const u = parseWebUrl(url, 2048);
  if (typeof u === "string") return fail(`\`url\`: ${u}`);
  if (u.port !== undefined && u.port !== 443) fail(`\`url\`: ${what}`);
  return u.host;
}

function isRuleId(s: string): boolean {
  return /^[a-z0-9][a-z0-9-]{0,47}$/.test(s);
}

function isModalId(s: string): boolean {
  const d = s.startsWith("m:") ? s.slice(2) : undefined;
  return d !== undefined && /^(0|[1-9][0-9]{0,15})$/.test(d) && Number(d) <= Number.MAX_SAFE_INTEGER;
}

/** `Namespace.Method` with identifier parts (`bathys_proto::rpc::broker::is_steam_method_name`). */
export function isSteamMethodName(s: string): boolean {
  const dot = s.indexOf(".");
  if (dot < 0) return false;
  const ns = s.slice(0, dot);
  const m = s.slice(dot + 1);
  const ident = (p: string, nsPart: boolean): boolean =>
    p.length > 0 && p.length <= 128 && (/^[A-Za-z]/.test(p) || (!nsPart && p[0] === "_")) && /^[A-Za-z0-9_]+$/.test(p);
  return ident(ns, true) && ident(m, false) && !m.includes(".");
}

const FETCH_METHODS = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"];
const SURFACE_KINDS = PROTO_TABLES.surfaceKinds;
const SCROLL_ALIGN = ["start", "center", "end", "nearest"];
const KNOB_NAMES = PROTO_TABLES.knobs.map((k) => k.name);

function dialogCommon(p: Record<string, unknown>): void {
  charsBetween("title", p.title as string, 1, 80);
  const body = utf8Length(p.body as string);
  if (body < 1 || body > 4096) fail("`body` must be 1 byte to 4 KiB");
  const lines = p.lines as string[] | undefined;
  if (lines) {
    if (lines.length > 32) fail("at most 32 `lines`");
    for (const l of lines) charsBetween("lines[]", l, 0, 200);
  }
}

const boostSet = record({ mode: str, watts: opt(f64), offsetW: opt(f64) });
function boostRules(b: Record<string, unknown>): void {
  nameOk("mode", b.mode as string);
  if (b.watts !== undefined && b.mode !== "manual") fail("`watts` only with mode `manual`");
  if (b.offsetW !== undefined && b.mode !== "follow") fail("`offsetW` only with mode `follow`");
  if ((b.watts !== undefined && !((b.watts as number) > 0)) || (b.offsetW !== undefined && !((b.offsetW as number) >= 0))) {
    fail("`watts` > 0 and `offsetW` ≥ 0");
  }
}
const eppMap = mapOf(str);
function eppRules(byType: Record<string, unknown>): void {
  if (Object.keys(byType).length === 0) fail("`byType` has at least one core type");
  for (const [k, v] of Object.entries(byType)) {
    nameOk("byType key", k);
    nameOk("byType value", v as string);
  }
}
const cpuLimitsSet = record({ maxPerfPct: opt(u32), minPerfPct: opt(u32), coreTypeMaxMhz: opt(mapOf(u32)) });
function cpuLimitsRules(c: Record<string, unknown>): void {
  if (c.maxPerfPct === undefined && c.minPerfPct === undefined && c.coreTypeMaxMhz === undefined) fail("at least one field");
  inRange("maxPerfPct", c.maxPerfPct, 30, 100);
  inRange("minPerfPct", c.minPerfPct, 0, Math.min(50, (c.maxPerfPct as number | undefined) ?? 100));
  const m = c.coreTypeMaxMhz as Record<string, number> | undefined;
  if (m) {
    if (Object.keys(m).length === 0) fail("`coreTypeMaxMhz` has at least one core type");
    for (const k of Object.keys(m)) nameOk("coreTypeMaxMhz key", k);
  }
}
const socSet = record({ balance: f64, offset: f64 });
function socRules(s: Record<string, unknown>): void {
  if (!((s.offset as number) >= 0)) fail("`balance` is a number and `offset` ≥ 0");
}
const gpuRangeSet = record({ minMhz: u32, maxMhz: u32 });
function gpuRangeRules(g: Record<string, unknown>): void {
  if ((g.minMhz as number) > (g.maxMhz as number)) fail("`minMhz` ≤ `maxMhz`");
}
const FAN_MODES = PROTO_TABLES.fanModes;
const CHARGE_BEHAVIOURS = PROTO_TABLES.chargeBehaviours;

interface MethodParams {
  fields: Record<string, Field>;
  rules?: (p: Record<string, unknown>) => void;
}

const M = (fields: Record<string, Field>, rules?: (p: Record<string, unknown>) => void): MethodParams => ({ fields, rules });
const EMPTY = M({});

const SPECS: Record<string, MethodParams> = {
  "plugin.info": EMPTY,
  "plugin.asset.read": M({ path: str, encoding }, (p) => path("path", p.path as string)),
  "settings.get": EMPTY,
  "events.subscribe": M({ names: arrayOf(str) }, (p) => {
    for (const n of p.names as string[]) {
      if (!PROTO_TABLES.events.some((e) => e[0] === n)) fail(`unknown event \`${n}\``);
    }
  }),
  "storage.get": M({ key: str }, key),
  "storage.set": M({ key: str, value: any }, (p) => {
    key(p);
    if (jsonBytes(p.value) > 512 * 1024) quota("one value is at most 512 KiB as compact JSON");
  }),
  "storage.delete": M({ key: str }, key),
  "storage.keys": EMPTY,
  "secrets.get": M({ key: str }, key),
  "secrets.set": M({ key: str, value: str }, (p) => {
    key(p);
    if (utf8Length(p.value as string) > 64 * 1024) quota("secret values are at most 64 KiB");
  }),
  "secrets.delete": M({ key: str }, key),
  "fs.read": M({ path: str, encoding, offset: opt(u64), length: opt(u64) }, (p) => {
    path("path", p.path as string);
    inRange("length", p.length, 1, Number.MAX_SAFE_INTEGER);
  }),
  "fs.write": M({ path: str, data: str, encoding, append: opt(bool) }, (p) => {
    path("path", p.path as string);
    encoded("data", p.data as string, p.encoding);
  }),
  "fs.list": M({ path: opt(str) }, (p) => {
    if (p.path !== undefined) path("path", p.path as string);
  }),
  "fs.delete": M({ path: str }, (p) => path("path", p.path as string)),
  "fs.stat": M({ path: str }, (p) => path("path", p.path as string)),
  "fs.home.read": M({ path: str, maxBytes: opt(u64), encoding }, (p) => inRange("maxBytes", p.maxBytes, 1, 512 * 1024)),
  "fs.home.stat": M({ path: str }),
  "fs.system.read": M({ path: str, maxBytes: opt(u64), encoding }, (p) => {
    const s = p.path as string;
    if (!s.startsWith("/") || utf8Length(s) > 256) fail("`path` is an absolute path of at most 256 bytes");
    inRange("maxBytes", p.maxBytes, 1, 512 * 1024);
  }),
  "fs.system.stat": M({ path: str }, (p) => {
    const s = p.path as string;
    if (!s.startsWith("/") || utf8Length(s) > 256) fail("`path` is an absolute path of at most 256 bytes");
  }),
  "toasts.show": M({ title: str, body: opt(str), durationMs: opt(u32) }, (p) => {
    charsBetween("title", p.title as string, 1, 64);
    if (p.body !== undefined) charsBetween("body", p.body as string, 0, 300);
    inRange("durationMs", p.durationMs, 1000, 10_000);
  }),
  "net.fetch": M(
    { url: str, method: opt(str), headers: opt(mapOf(str)), body: opt(str), bodyEncoding: encoding, timeoutMs: opt(u32), saveTo: opt(str) },
    (p) => {
      webUrlHost(p.url as string, "only port 443");
      if (p.method !== undefined && !FETCH_METHODS.includes(p.method as string)) fail("`method` must be GET, HEAD, POST, PUT, PATCH or DELETE");
      const h = p.headers as Record<string, string> | undefined;
      if (h) {
        const names = Object.keys(h);
        if (names.length > 64) fail("at most 64 headers");
        const total = names.reduce((n, k) => n + utf8Length(k) + utf8Length(h[k]!), 0);
        if (total > 16 * 1024) fail("headers are at most 16 KiB");
        const seen = new Set<string>();
        for (const k of names) {
          if (k.startsWith(":")) fail("pseudo-headers come only from the URL");
          if (!/^[!#$%&'*+.^_`|~0-9A-Za-z-]{1,256}$/.test(k)) fail(`header name \`${k}\` is not an RFC 9110 token`);
          if (!/^[\x20-\x7e\t]*$/.test(h[k]!)) fail(`header \`${k}\` has a value with CR, LF, NUL or non-ASCII`);
          if (seen.has(k.toLowerCase())) fail(`header \`${k}\` given twice`);
          seen.add(k.toLowerCase());
        }
      }
      if (p.body !== undefined) encoded("body", p.body as string, p.bodyEncoding);
      inRange("timeoutMs", p.timeoutMs, 1, 30_000);
      if (p.saveTo !== undefined) path("saveTo", p.saveTo as string);
    },
  ),
  "steam.apps.list": M({ installedOnly: opt(bool) }),
  "steam.apps.library": M({ after: opt(appid) }),
  "steam.apps.details": M({ appid }),
  "steam.apps.current": EMPTY,
  "steam.apps.launch": M({ appid }),
  "steam.apps.launchOptions.get": M({ appid }),
  "steam.apps.launchOptions.set": M(
    { appid, vars: opt(mapOf(nullable(str))), args: opt(record({ add: opt(arrayOf(str)), remove: opt(arrayOf(str)) })) },
    (p) => {
      for (const name of Object.keys((p.vars as Record<string, unknown> | undefined) ?? {})) {
        if (!isEnvName(name)) fail(`\`${name}\` is not a variable name`);
      }
    },
  ),
  "steam.gamefiles.find": M(
    { appid, root: oneOf(["install", "prefix"]), names: arrayOf(str), depth: opt(u32), max: opt(u32) },
    (p) => {
      const names = p.names as string[];
      if (names.length === 0 || names.length > 16) fail("`names` must have 1 to 16 globs");
      for (const g of names) {
        const n = utf8Length(g);
        if (n === 0 || n > 64 || /[/[\]\\\0]/.test(g) || hasControl(g)) fail(`\`${g}\` is not a glob of 1 to 64 bytes with \`*\` and \`?\` only`);
      }
      inRange("depth", p.depth, 1, 10);
      inRange("max", p.max, 1, 20_000);
    },
  ),
  "steam.gamefiles.stat": M({ appid, root: oneOf(["install", "prefix"]), path: str }, (p) => {
    if (!isGamefilesPath(p.path as string)) fail("`path` must be relative, without `.`/`..`, NUL or control characters, ≤ 1024 bytes");
  }),
  "steam.gamefiles.read": M(
    { appid, root: oneOf(["install", "prefix"]), path: str, offset: opt(u64), maxBytes: opt(u64), fromEnd: opt(bool), encoding },
    (p) => {
      if (!isGamefilesPath(p.path as string)) fail("`path` must be relative, without `.`/`..`, NUL or control characters, ≤ 1024 bytes");
      inRange("maxBytes", p.maxBytes, 1, 256 * 1024);
    },
  ),
  "steam.gamefiles.fileVersion": M({ appid, root: oneOf(["install", "prefix"]), path: str }, (p) => {
    if (!isGamefilesPath(p.path as string)) fail("`path` must be relative, without `.`/`..`, NUL or control characters, ≤ 1024 bytes");
  }),
  "steam.user.current": EMPTY,
  "steam.texts.get": M({ keys: arrayOf(str) }, (p) => {
    const keys = p.keys as string[];
    if (keys.length < 1 || keys.length > 64 || !keys.every((k) => /^[A-Za-z0-9_.-]{1,128}$/.test(k))) fail("`keys`: 1 to 64 keys of 1 to 128 ASCII letters, digits, `_`, `-` and `.`");
  }),
  "steam.artwork.set": M({ appid, kind: oneOf(["grid", "hero", "logo", "icon", "wide"]), path: str }, (p) => {
    const s = p.path as string;
    const rel = s.startsWith("asset:") ? s.slice("asset:".length) : s;
    path("path", rel);
    const dot = rel.lastIndexOf(".");
    const ext = dot < 0 ? "" : rel.slice(dot + 1).toLowerCase();
    if (!["png", "jpg", "jpeg"].includes(ext)) fail("`path` must be a png or jpg file");
  }),
  "steam.artwork.reset": M({ appid, kind: oneOf(["grid", "hero", "logo", "icon", "wide"]) }),
  "steam.storage.usage": M({ kind: oneOf(["shaderCache", "compatData"]) }),
  "steam.storage.clear": M({ kind: oneOf(["shaderCache", "compatData"]), appids: arrayOf(appid) }, (p) => {
    const ids = p.appids as number[];
    if (ids.length < 1 || ids.length > 256 || new Set(ids).size !== ids.length) fail("`appids`: 1 to 256 different apps");
  }),
  "steam.movies.set": M({ movie: oneOf(["boot", "suspend", "throbber"]), path: str }, (p) => {
    const s = p.path as string;
    const rel = s.startsWith("asset:") ? s.slice("asset:".length) : s.startsWith("decky/runtime/") ? s.slice("decky/runtime/".length) : s;
    path("path", rel);
    if (!rel.toLowerCase().endsWith(".webm")) fail("`path` must be a webm file");
  }),
  "steam.movies.reset": M({ movie: oneOf(["boot", "suspend", "throbber"]) }),
  "system.info": EMPTY,
  "system.hardware.get": EMPTY,
  "system.hardware.release": M({ knobs: opt(arrayOf(oneOf(KNOB_NAMES))) }, (p) => {
    for (const k of (p.knobs as string[] | undefined) ?? []) if (!isLeasedKnob(k)) fail(`\`${k}\` is not a leased knob`);
  }),
  "system.sensors.read": M({ gpuClocks: opt(bool) }),
  "system.tdp.get": EMPTY,
  "system.tdp.set": M({ watts: u32 }),
  "system.gpu.get": EMPTY,
  "system.gpu.set": M({ level: str, clockMhz: opt(u32) }),
  "system.gpu.powerProfile.get": EMPTY,
  "system.gpu.powerProfile.set": M({ profile: str }),
  "system.gpu.range.get": EMPTY,
  "system.gpu.range.set": M(gpuRangeSetFields(), gpuRangeRules),
  "system.profile.get": EMPTY,
  "system.profile.set": M({ profile: str }),
  "system.cpuBoost.get": EMPTY,
  "system.cpuBoost.set": M({ enabled: bool }),
  "system.cpuGovernor.get": EMPTY,
  "system.cpuGovernor.set": M({ governor: str }, (p) => nameOk("governor", p.governor as string)),
  "system.energy.get": EMPTY,
  "system.energy.set": M({ profile: str }),
  "system.boost.get": EMPTY,
  "system.boost.set": M({ mode: str, watts: opt(f64), offsetW: opt(f64) }, boostRules),
  "system.epp.get": EMPTY,
  "system.epp.set": M({ byType: eppMap }, (p) => eppRules(p.byType as Record<string, unknown>)),
  "system.cpuLimits.get": EMPTY,
  "system.cpuLimits.set": M({ maxPerfPct: opt(u32), minPerfPct: opt(u32), coreTypeMaxMhz: opt(mapOf(u32)) }, cpuLimitsRules),
  "system.socBalance.get": EMPTY,
  "system.socBalance.set": M({ balance: f64, offset: f64 }, socRules),
  "system.power.conflicts": EMPTY,
  "system.chargeLimit.get": EMPTY,
  "system.chargeLimit.set": M({ percent: u8 }, (p) => inRange("percent", p.percent, 0, 100)),
  "system.chargeBehaviour.get": EMPTY,
  "system.chargeBehaviour.set": M({ value: str }, (p) => {
    if (!CHARGE_BEHAVIOURS.includes(p.value as never)) fail("`value` is `auto` or `inhibit-charge-awake`");
  }),
  "system.fan.get": EMPTY,
  "system.fan.set": M({ mode: str }, (p) => {
    if (!FAN_MODES.includes(p.mode as never)) fail("`mode` is `auto`, `quiet`, `max`, `os` or `firmware`");
  }),
  "system.profiles.get": EMPTY,
  "system.profiles.set": M(
    {
      rules: arrayOf(
        record({
          id: str,
          when: record({ app: opt(appid), power: opt(oneOf(["ac", "battery"])), batteryBelow: opt(u32) }),
          set: record({
            boost: opt(boostSet),
            energy: opt(str),
            epp: opt(eppMap),
            cpuLimits: opt(cpuLimitsSet),
            socBalance: opt(socSet),
            gpuRange: opt(gpuRangeSet),
            fan: opt(str),
            chargeBehaviour: opt(str),
          }),
        }),
      ),
    },
    (p) => {
      const rules = p.rules as Array<{ id: string; when: Record<string, unknown>; set: Record<string, unknown> }>;
      if (rules.length > 64) fail("at most 64 rules");
      if (jsonBytes(rules) > 64 * 1024) quota("rules are at most 64 KiB");
      const ids = new Set<string>();
      const whens = new Set<string>();
      rules.forEach((r, i) => {
        if (!isRuleId(r.id) || ids.has(r.id)) fail(`rules[${i}].id must be a unique \`^[a-z0-9][a-z0-9-]{0,47}$\``);
        ids.add(r.id);
        inRange("batteryBelow", r.when.batteryBelow, 5, 50);
        const w = JSON.stringify([r.when.app ?? null, r.when.power ?? null, r.when.batteryBelow ?? null]);
        if (whens.has(w)) fail(`rules[${i}].when is the same as another rule's`);
        whens.add(w);
        try {
          ruleSet(r.set);
        } catch (e) {
          if (e instanceof ParamError) fail(`rules[${i}].set: ${e.message}`);
          throw e;
        }
      });
    },
  ),
  "system.profiles.clear": EMPTY,
  "steam.home.suggest": M({ appid, text: str }, (p) => {
    const t = p.text as string;
    if (![...t].length || [...t].length > 80 || !t.trim() || /[\p{Cc}\u200b-\u200f\u202a-\u202e\u2066-\u2069\ufeff]/u.test(t)) fail("`text`: 1 to 80 characters on one line, not only spaces");
  }),
  "steam.home.clear": EMPTY,
  "system.bluetooth.get": EMPTY,
  "system.bluetooth.set": M({ powered: bool }),
  "system.bluetooth.connect": M({ address: str, connected: bool }, (p) => {
    if (!/^[0-9A-Fa-f]{2}(:[0-9A-Fa-f]{2}){5}$/.test(p.address as string)) fail("`address`: a Bluetooth address, AA:BB:CC:DD:EE:FF");
  }),
  "display.look.set": M({ id: str }),
  "display.look.clear": EMPTY,
  "session.env.read": M({ source: oneOf(["session", "steam"]) }),
  "systemd.user.units": EMPTY,
  "clipboard.write": M({ text: str }, (p) => {
    if (utf8Length(p.text as string) > 64 * 1024) fail("`text` is at most 64 KiB");
  }),
  "steam.call": M({ method: str, args: opt(arrayOf(any)) }, (p) => {
    if (!isSteamMethodName(p.method as string)) fail("`method` must be `Namespace.Method`");
    if (((p.args as unknown[] | undefined) ?? []).length > 16) fail("at most 16 args");
  }),
  "steam.unregister": M({ handle: u64 }),
  "steam.store.get": M({ store: str, path: str }, (p) => {
    const e = checkStorePathSyntax(p.path as string);
    if (e) fail(e);
    if (!isJsIdent(p.store as string)) fail("`store` must be an identifier");
  }),
  "ui.refresh": M({ surface: oneOf(SURFACE_KINDS), id: str, inst: u64 }),
  "ui.confirm": M({ title: str, body: str, lines: opt(arrayOf(str)), ok: str, cancel: opt(str), destructive: opt(bool) }, (p) => {
    dialogCommon(p);
    charsBetween("ok", p.ok as string, 1, 32);
    if (p.cancel !== undefined) charsBetween("cancel", p.cancel as string, 1, 32);
  }),
  "ui.details": M({ title: str, body: str, lines: opt(arrayOf(str)) }, dialogCommon),
  "ui.modal.open": M({ surface: oneOf(SURFACE_KINDS), id: str, inst: u64, tree: any }, (p) => {
    if (p.tree === null) fail("`tree` must not be null");
  }),
  "ui.modal.close": M({ modalId: str }, (p) => {
    if (!isModalId(p.modalId as string)) fail("`modalId` must be `m:<n>`");
  }),
  "ui.openUrl": M({ url: str }, (p) => webUrlHost(p.url as string, "no port other than 443")),
  "ui.navigate": M({ path: opt(str), back: opt(bool), closeSideMenus: opt(bool) }, (p) => {
    const set = [p.path !== undefined, p.back === true, p.closeSideMenus === true];
    if (set.filter(Boolean).length !== 1 || Object.keys(p).length !== 1) fail("exactly one of `path`, `back: true` and `closeSideMenus: true`");
  }),
  "ui.styles": M({ sheets: arrayOf(str) }, (p) => {
    const sheets = p.sheets as string[];
    if (sheets.length > 64 || sheets.some((t) => utf8Length(t) > 256 * 1024)) quota("at most 64 sheets of at most 256 KiB each");
  }),
  "ui.ref": M(
    {
      surface: oneOf([...SURFACE_KINDS, "modal"]),
      id: str,
      inst: opt(u64),
      key: str,
      op: oneOf(["focus", "blur", "scrollIntoView", "scrollTo", "scrollBy", "play", "pause", "showPopover", "hidePopover", "requestFullscreen", "exitFullscreen"]),
      args: opt(record({ block: opt(oneOf(SCROLL_ALIGN)), inline: opt(oneOf(SCROLL_ALIGN)), behavior: opt(oneOf(["auto", "instant", "smooth"])), left: opt(f64), top: opt(f64) })),
    },
    (p) => {
      if ((p.surface === "modal") !== (p.inst === undefined)) fail(p.surface === "modal" ? "a modal has no `inst`" : "missing `inst`");
      const key = utf8Length(p.key as string);
      if (key < 1 || key > 64) fail("`key` must be 1 to 64 bytes");
      const a = p.args as Record<string, unknown> | undefined;
      const fits =
        a === undefined ||
        (p.op === "scrollIntoView" && a.left === undefined && a.top === undefined) ||
        ((p.op === "scrollTo" || p.op === "scrollBy") && a.block === undefined && a.inline === undefined);
      if (!fits) fail("these `args` do not fit this `op`");
    },
  ),
  "backend.call": M({ method: str, args: opt(arrayOf(any)), kwargs: opt(mapOf(any)) }, (p) => {
    if (p.args !== undefined && p.kwargs !== undefined) fail("`args` and `kwargs` exclude each other");
    if (jsonBytes(p) > MAX_INLINE_BYTES) quota("the params are over the 768 KiB inline limit");
  }),
  "actions.run": M({ id: str }, (p) => {
    if (!isRuleId(p.id as string)) fail("`id` must be an action id (^[a-z0-9][a-z0-9-]{0,47}$)");
  }),
};

function gpuRangeSetFields(): Record<string, Field> {
  return { minMhz: u32, maxMhz: u32 };
}

function ruleSet(set: Record<string, unknown>): void {
  const knobs = ["boost", "energy", "epp", "cpuLimits", "socBalance", "gpuRange", "fan", "chargeBehaviour"].filter((k) => set[k] !== undefined);
  if (knobs.length === 0) fail("`set` sets at least one knob");
  if (set.boost) boostRules(set.boost as Record<string, unknown>);
  if (set.energy !== undefined) nameOk("energy", set.energy as string);
  if (set.epp) eppRules(set.epp as Record<string, unknown>);
  if (set.cpuLimits) cpuLimitsRules(set.cpuLimits as Record<string, unknown>);
  if (set.socBalance) socRules(set.socBalance as Record<string, unknown>);
  if (set.gpuRange) gpuRangeRules(set.gpuRange as Record<string, unknown>);
  if (set.fan !== undefined && !FAN_MODES.includes(set.fan as never)) fail("`mode` is `auto`, `quiet`, `max`, `os` or `firmware`");
  if (set.chargeBehaviour !== undefined && !CHARGE_BEHAVIOURS.includes(set.chargeBehaviour as never)) {
    fail("`value` is `auto` or `inhibit-charge-awake`");
  }
}

/** Every method name the params table knows (= §5.3). */
export const PARAM_METHODS: readonly string[] = Object.keys(SPECS);

/**
 * Validate `p` (the call's params) for `method`. Returns the params (unchanged values). Throws a
 * {@link BrokerError} (`EINVAL` or `EQUOTA`) with hostd's message format.
 */
export function normalizeParams(method: string, p: unknown): Record<string, unknown> {
  const spec = SPECS[method];
  if (!spec) throw new BrokerError("EINVAL", `unknown method \`${method}\``);
  try {
    if (!isObject(p)) fail("params must be an object");
    checkNulls(method, p, []);
    const out = fieldsOf(p as Record<string, unknown>, spec.fields, "");
    spec.rules?.(out);
    return out;
  } catch (e) {
    if (e instanceof ParamError) throw new BrokerError(e.code, `invalid params for \`${method}\`: ${e.message}`);
    throw e;
  }
}

/** For records nested inside `rules`, the per-field type checks also reject `null`. */
export const _internal = { record, tuple2 };
