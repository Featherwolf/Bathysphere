// SPDX-License-Identifier: MIT
/**
 * `host.*`: typed wrappers for every broker method (SPEC §5.3, host API 1.2.0, Phases A, B, D and H).
 * Every method returns
 * a promise that rejects with a {@link HostError} (`code` from §5.2) on failure. Which permission
 * each needs is listed in §3.3; calls without it reject with `EPERM`.
 *
 * The wrappers check argument types before calling (`EINVAL`, nothing sent) and the §5.2 inline
 * payload rule for bytes they send (`EQUOTA`, nothing sent). Everything else (paths, ranges, rate
 * limits, user activation) is the host's to check.
 */
import { getBridge } from "./bridge.js";
import { decodeBase64, encodeBase64, isBinary, toBytes } from "./encoding.js";
import { HostError, toHostError } from "./errors.js";
import { LEASED_KNOBS, SURFACE_KINDS } from "./types.js";
import { on, once, subscribe } from "./events.js";
import { buildFetchParams, FetchResponse, type FetchInit } from "./fetch.js";
import { charLength, inlineBytes, isRecord, jsonProblem, MAX_INLINE_BYTES, utf8Length } from "./internal/json.js";
import { openModal, type ModalHandle, type ModalRender, type SurfaceRef } from "./plugin.js";
import type { Element } from "./ui/nodes.js";
import type {
  ActionResult,
  AppDetails,
  AppStorage,
  AppSummary,
  ArtworkKind,
  BluetoothState,
  BoostInfo,
  BoostSettings,
  ChargeBehaviourInfo,
  ChargeLimitInfo,
  CpuBoostInfo,
  CpuLimitsChange,
  CpuLimitsInfo,
  EnergyInfo,
  EnvSource,
  EppInfo,
  FanInfo,
  FileVersion,
  FsEncoding,
  FsEntry,
  FsStat,
  GameFilesFindResult,
  GameFilesReadResult,
  GameFilesRoot,
  GovernorInfo,
  GpuInfo,
  GpuPowerProfileInfo,
  GpuRangeInfo,
  GpuRangeSettings,
  HardwareProfiles,
  HardwareRule,
  HardwareState,
  Json,
  LaunchOptions,
  LaunchOptionsChange,
  LeasedKnob,
  LibraryPage,
  PerformanceProfileInfo,
  PluginInfo,
  PowerConflict,
  RefArgs,
  RefOp,
  RunningApp,
  SensorReadings,
  Settings,
  SocBalanceInfo,
  SocBalanceSettings,
  SteamMovie,
  SteamUser,
  StorageKind,
  SurfaceKind,
  SystemInfo,
  TdpInfo,
  UserUnit,
} from "./types.js";

/**
 * Raw broker call. Prefer the typed wrappers; this exists for methods newer than this SDK.
 * `params` defaults to `{}`.
 */
export async function call<T = unknown>(method: string, params: Record<string, unknown> = {}): Promise<T> {
  if (typeof method !== "string" || method === "") throw new HostError("EINVAL", "method must be a non-empty string");
  const bridge = getBridge();
  try {
    return (await bridge.call(method, params)) as T;
  } catch (err) {
    throw toHostError(err, method);
  }
}

async function callVoid(method: string, params: Record<string, unknown> = {}): Promise<void> {
  await call<unknown>(method, params);
}

// --- argument checks ------------------------------------------------------------------------

function einval(method: string, message: string): HostError {
  return new HostError("EINVAL", `${method}: ${message}`, { method });
}

function requireString(method: string, name: string, value: unknown): string {
  if (typeof value !== "string") throw einval(method, `${name} must be a string`);
  return value;
}

function requireNumber(method: string, name: string, value: unknown): number {
  if (typeof value !== "number" || !Number.isFinite(value)) throw einval(method, `${name} must be a finite number`);
  return value;
}

function requireInteger(method: string, name: string, value: unknown, min: number, max = Number.MAX_SAFE_INTEGER): number {
  if (typeof value !== "number" || !Number.isInteger(value) || value < min || value > max) {
    throw einval(method, `${name} must be an integer from ${min} to ${max}`);
  }
  return value;
}

function requireBool(method: string, name: string, value: unknown): boolean {
  if (typeof value !== "boolean") throw einval(method, `${name} must be a boolean`);
  return value;
}

/** §5.3: appid is an integer 1..4294967295. */
function requireAppid(method: string, value: unknown): number {
  return requireInteger(method, "appid", value, 1, 4294967295);
}

function requireEncoding(method: string, value: unknown): FsEncoding {
  if (value !== "utf8" && value !== "base64") throw einval(method, 'encoding must be "utf8" or "base64"');
  return value;
}

function requireOneOf<T extends string>(method: string, name: string, value: unknown, allowed: readonly T[]): T {
  if (typeof value !== "string" || !(allowed as readonly string[]).includes(value)) {
    throw einval(method, `${name} must be one of ${allowed.map((a) => `"${a}"`).join(", ")}`);
  }
  return value as T;
}

function requireStringArray(method: string, name: string, value: unknown): string[] {
  if (!Array.isArray(value) || !value.every((v) => typeof v === "string")) throw einval(method, `${name} must be an array of strings`);
  return [...(value as string[])];
}

function optionsObject(method: string, value: unknown): Record<string, unknown> {
  if (value === undefined) return {};
  if (!isRecord(value)) throw einval(method, "options must be an object");
  return value;
}

/** Strings ≤ `max` chars (scalar values, §Conventions), at least `min`. */
function requireChars(method: string, name: string, value: unknown, min: number, max: number): string {
  const s = requireString(method, name, value);
  const n = charLength(s);
  if (n < min || n > max) throw einval(method, `${name} must be ${min}–${max} characters (got ${n})`);
  return s;
}

/** §5.2 inline payload rule for bytes this SDK sends. */
function checkInline(method: string, what: string, s: string): void {
  if (inlineBytes(s) > MAX_INLINE_BYTES) {
    throw new HostError("EQUOTA", `${method}: ${what} is over ${MAX_INLINE_BYTES} bytes encoded (SPEC §5.2 inline rule); nothing was sent`, {
      method,
    });
  }
}

function base64Bytes(method: string, data: string): Uint8Array {
  try {
    return decodeBase64(data);
  } catch (err) {
    throw new HostError("EINTERNAL", `${method}: host returned invalid base64`, { method, cause: err });
  }
}

/** A string result, or the `{data, encoding}` form some hosts use. */
function stringResult(method: string, raw: unknown): string {
  if (typeof raw === "string") return raw;
  if (isRecord(raw) && typeof raw.data === "string") return raw.data;
  throw new HostError("EINTERNAL", `${method}: malformed result`, { method });
}

function statResult(method: string, r: unknown): FsStat {
  if (isRecord(r) && typeof r.dir === "boolean" && typeof r.size === "number" && typeof r.modifiedMs === "number") {
    return { dir: r.dir, size: r.size, modifiedMs: r.modifiedMs };
  }
  throw new HostError("EINTERNAL", `${method}: malformed result`, { method });
}

// --- toasts ---------------------------------------------------------------------------------

export interface Toast {
  /** 1–64 chars. */
  title: string;
  /** ≤ 300 chars. */
  body?: string;
  /** 1,000–10,000 (default 4,000). */
  durationMs?: number;
}

function showToast(toast: Toast): Promise<void>;
function showToast(title: string, body?: string): Promise<void>;
async function showToast(first: Toast | string, body?: string): Promise<void> {
  const t: Toast = typeof first === "string" ? { title: first, ...(body === undefined ? {} : { body }) } : first;
  if (!isRecord(t)) throw einval("toasts.show", "expected a title or {title, body?, durationMs?}");
  requireString("toasts.show", "title", t.title);
  const params: Record<string, unknown> = { title: t.title };
  if (t.body !== undefined) params.body = requireString("toasts.show", "body", t.body);
  if (t.durationMs !== undefined) params.durationMs = requireNumber("toasts.show", "durationMs", t.durationMs);
  await callVoid("toasts.show", params);
}

// --- plugin assets --------------------------------------------------------------------------

async function assetRead(path: string, encoding: FsEncoding = "utf8"): Promise<string> {
  const m = "plugin.asset.read";
  requireString(m, "path", path);
  return stringResult(m, await call<unknown>(m, { path, encoding: requireEncoding(m, encoding) }));
}

async function assetReadBytes(path: string): Promise<Uint8Array> {
  const m = "plugin.asset.read";
  requireString(m, "path", path);
  return base64Bytes(m, stringResult(m, await call<unknown>(m, { path, encoding: "base64" })));
}

async function assetJson<T = unknown>(path: string): Promise<T> {
  const text = await assetRead(path, "utf8");
  try {
    return JSON.parse(text) as T;
  } catch (err) {
    throw new HostError("EINVAL", `plugin.asset.read: ${path} is not valid JSON`, { method: "plugin.asset.read", cause: err });
  }
}

// --- fs -------------------------------------------------------------------------------------

/** `fs.read` options (§5.3). */
export interface FsReadOptions {
  /** Default `utf8` (invalid sequences become U+FFFD). */
  encoding?: FsEncoding;
  /** Byte offset ≥ 0 (default 0); at or past the end reads `""`. */
  offset?: number;
  /** Bytes ≥ 1 (default: to the end). The result must fit the 768 KiB inline rule (else `EQUOTA`). */
  length?: number;
}

/** `fs.write` options (§5.3). */
export interface FsWriteOptions {
  /** For string data: `utf8` (default) or already-`base64`. Bytes are always sent as base64. */
  encoding?: FsEncoding;
  /** Append to the file (creating it) instead of replacing it atomically. */
  append?: boolean;
}

export type FsData = string | Uint8Array | ArrayBuffer | ArrayBufferView;

function rangeParams(method: string, o: Record<string, unknown>, params: Record<string, unknown>): void {
  if (o.offset !== undefined) params.offset = requireInteger(method, "offset", o.offset, 0);
  if (o.length !== undefined) params.length = requireInteger(method, "length", o.length, 1);
}

async function fsRead(path: string, options?: FsEncoding | FsReadOptions): Promise<string> {
  const m = "fs.read";
  requireString(m, "path", path);
  const o = typeof options === "string" ? { encoding: options } : optionsObject(m, options);
  const params: Record<string, unknown> = { path, encoding: requireEncoding(m, o.encoding ?? "utf8") };
  rangeParams(m, o, params);
  return stringResult(m, await call<unknown>(m, params));
}

async function fsReadBytes(path: string, options?: Omit<FsReadOptions, "encoding">): Promise<Uint8Array> {
  const m = "fs.read";
  requireString(m, "path", path);
  const o = optionsObject(m, options);
  const params: Record<string, unknown> = { path, encoding: "base64" };
  rangeParams(m, o, params);
  return base64Bytes(m, stringResult(m, await call<unknown>(m, params)));
}

async function fsWrite(path: string, data: FsData, options?: FsEncoding | FsWriteOptions): Promise<void> {
  const m = "fs.write";
  requireString(m, "path", path);
  const o = typeof options === "string" ? { encoding: options } : optionsObject(m, options);
  let payload: string;
  let enc: FsEncoding;
  if (typeof data === "string") {
    payload = data;
    enc = requireEncoding(m, o.encoding ?? "utf8");
  } else if (isBinary(data)) {
    payload = encodeBase64(toBytes(data));
    enc = "base64";
  } else {
    throw einval(m, "data must be a string or bytes");
  }
  checkInline(m, "data", payload);
  const params: Record<string, unknown> = { path, data: payload, encoding: enc };
  if (o.append !== undefined && requireBool(m, "append", o.append)) params.append = true;
  await callVoid(m, params);
}

async function fsList(path?: string): Promise<FsEntry[]> {
  const params: Record<string, unknown> = {};
  if (path !== undefined) params.path = requireString("fs.list", "path", path);
  const raw = await call<unknown>("fs.list", params);
  if (!Array.isArray(raw)) throw new HostError("EINTERNAL", "fs.list: malformed result", { method: "fs.list" });
  return raw.map((e: unknown): FsEntry => {
    if (isRecord(e) && typeof e.name === "string" && typeof e.dir === "boolean" && typeof e.size === "number") {
      return { name: e.name, dir: e.dir, size: e.size };
    }
    throw new HostError("EINTERNAL", "fs.list: malformed entry", { method: "fs.list" });
  });
}

async function fsStat(path: string): Promise<FsStat> {
  requireString("fs.stat", "path", path);
  return statResult("fs.stat", await call<unknown>("fs.stat", { path }));
}

/** `fs.home.read` options. */
export interface HomeReadOptions {
  encoding?: FsEncoding;
  /** Read only the first `maxBytes` bytes (1–524,288; default the whole file, which must be ≤ 512 KiB). */
  maxBytes?: number;
}

async function homeRead(path: string, options?: FsEncoding | HomeReadOptions): Promise<string> {
  const m = "fs.home.read";
  requireString(m, "path", path);
  const o = typeof options === "string" ? { encoding: options } : optionsObject(m, options);
  const params: Record<string, unknown> = { path, encoding: requireEncoding(m, o.encoding ?? "utf8") };
  if (o.maxBytes !== undefined) params.maxBytes = requireInteger(m, "maxBytes", o.maxBytes, 1, 524288);
  return stringResult(m, await call<unknown>(m, params));
}

async function homeReadBytes(path: string, options?: Omit<HomeReadOptions, "encoding">): Promise<Uint8Array> {
  const m = "fs.home.read";
  requireString(m, "path", path);
  const o = optionsObject(m, options);
  const params: Record<string, unknown> = { path, encoding: "base64" };
  if (o.maxBytes !== undefined) params.maxBytes = requireInteger(m, "maxBytes", o.maxBytes, 1, 524288);
  return base64Bytes(m, stringResult(m, await call<unknown>(m, params)));
}

async function systemRead(path: string, options?: FsEncoding | HomeReadOptions): Promise<string> {
  const m = "fs.system.read";
  requireString(m, "path", path);
  const o = typeof options === "string" ? { encoding: options } : optionsObject(m, options);
  const params: Record<string, unknown> = { path, encoding: requireEncoding(m, o.encoding ?? "utf8") };
  if (o.maxBytes !== undefined) params.maxBytes = requireInteger(m, "maxBytes", o.maxBytes, 1, 524288);
  return stringResult(m, await call<unknown>(m, params));
}

async function systemReadBytes(path: string, options?: Omit<HomeReadOptions, "encoding">): Promise<Uint8Array> {
  const m = "fs.system.read";
  requireString(m, "path", path);
  const o = optionsObject(m, options);
  const params: Record<string, unknown> = { path, encoding: "base64" };
  if (o.maxBytes !== undefined) params.maxBytes = requireInteger(m, "maxBytes", o.maxBytes, 1, 524288);
  return base64Bytes(m, stringResult(m, await call<unknown>(m, params)));
}

// --- hardware (Phase H) ---------------------------------------------------------------------

function requireNumberRecord(method: string, name: string, value: unknown): Record<string, number> {
  if (!isRecord(value)) throw einval(method, `${name} must be an object of numbers`);
  const out: Record<string, number> = {};
  for (const [k, v] of Object.entries(value)) out[k] = requireNumber(method, `${name}.${k}`, v);
  return out;
}

function requireStringRecord(method: string, name: string, value: unknown): Record<string, string> {
  if (!isRecord(value)) throw einval(method, `${name} must be an object of strings`);
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(value)) out[k] = requireString(method, `${name}.${k}`, v);
  return out;
}

function onlyKeys(method: string, value: Record<string, unknown>, keys: readonly string[]): void {
  for (const k of Object.keys(value)) if (!keys.includes(k)) throw einval(method, `unknown field "${k}"`);
}

function boostParams(m: string, b: BoostSettings): Record<string, unknown> {
  if (!isRecord(b)) throw einval(m, "expected {mode, watts?, offsetW?}");
  onlyKeys(m, b, ["mode", "watts", "offsetW"]);
  const params: Record<string, unknown> = { mode: requireString(m, "mode", b.mode) };
  if (b.watts !== undefined) params.watts = requireNumber(m, "watts", b.watts);
  if (b.offsetW !== undefined) params.offsetW = requireNumber(m, "offsetW", b.offsetW);
  return params;
}

function cpuLimitsParams(m: string, c: CpuLimitsChange): Record<string, unknown> {
  if (!isRecord(c)) throw einval(m, "expected {maxPerfPct?, minPerfPct?, coreTypeMaxMhz?}");
  onlyKeys(m, c, ["maxPerfPct", "minPerfPct", "coreTypeMaxMhz"]);
  const params: Record<string, unknown> = {};
  if (c.maxPerfPct !== undefined) params.maxPerfPct = requireInteger(m, "maxPerfPct", c.maxPerfPct, 0, 100);
  if (c.minPerfPct !== undefined) params.minPerfPct = requireInteger(m, "minPerfPct", c.minPerfPct, 0, 100);
  if (c.coreTypeMaxMhz !== undefined) params.coreTypeMaxMhz = requireNumberRecord(m, "coreTypeMaxMhz", c.coreTypeMaxMhz);
  if (Object.keys(params).length === 0) throw einval(m, "set at least one of maxPerfPct, minPerfPct, coreTypeMaxMhz");
  return params;
}

function socBalanceParams(m: string, b: SocBalanceSettings): Record<string, unknown> {
  if (!isRecord(b)) throw einval(m, "expected {balance, offset}");
  onlyKeys(m, b, ["balance", "offset"]);
  return { balance: requireNumber(m, "balance", b.balance), offset: requireNumber(m, "offset", b.offset) };
}

function gpuRangeParams(m: string, r: GpuRangeSettings): Record<string, unknown> {
  if (!isRecord(r)) throw einval(m, "expected {minMhz, maxMhz}");
  onlyKeys(m, r, ["minMhz", "maxMhz"]);
  return { minMhz: requireInteger(m, "minMhz", r.minMhz, 0), maxMhz: requireInteger(m, "maxMhz", r.maxMhz, 0) };
}

/** Checks the shape of `system.profiles.set` rules (values are the host's to check). */
function ruleParams(m: string, rule: HardwareRule, i: number): Record<string, unknown> {
  const at = `rules[${i}]`;
  if (!isRecord(rule)) throw einval(m, `${at} must be {id, when, set}`);
  onlyKeys(m, rule, ["id", "when", "set"]);
  const when = rule.when;
  if (!isRecord(when)) throw einval(m, `${at}.when must be an object`);
  onlyKeys(m, when, ["app", "power", "batteryBelow"]);
  const w: Record<string, unknown> = {};
  if (when.app !== undefined) w.app = requireAppid(m, when.app);
  if (when.power !== undefined) w.power = requireOneOf(m, `${at}.when.power`, when.power, ["ac", "battery"] as const);
  if (when.batteryBelow !== undefined) w.batteryBelow = requireInteger(m, `${at}.when.batteryBelow`, when.batteryBelow, 5, 50);
  const set = rule.set;
  if (!isRecord(set)) throw einval(m, `${at}.set must be an object`);
  onlyKeys(m, set, ["boost", "energy", "epp", "cpuLimits", "socBalance", "gpuRange", "fan", "chargeBehaviour"]);
  const out: Record<string, unknown> = {};
  if (set.boost !== undefined) out.boost = boostParams(m, set.boost as BoostSettings);
  if (set.energy !== undefined) out.energy = requireString(m, `${at}.set.energy`, set.energy);
  if (set.epp !== undefined) out.epp = requireStringRecord(m, `${at}.set.epp`, set.epp);
  if (set.cpuLimits !== undefined) out.cpuLimits = cpuLimitsParams(m, set.cpuLimits as CpuLimitsChange);
  if (set.socBalance !== undefined) out.socBalance = socBalanceParams(m, set.socBalance as SocBalanceSettings);
  if (set.gpuRange !== undefined) out.gpuRange = gpuRangeParams(m, set.gpuRange as GpuRangeSettings);
  if (set.fan !== undefined) out.fan = requireString(m, `${at}.set.fan`, set.fan);
  if (set.chargeBehaviour !== undefined) out.chargeBehaviour = requireString(m, `${at}.set.chargeBehaviour`, set.chargeBehaviour);
  if (Object.keys(out).length === 0) throw einval(m, `${at}.set must set at least one knob`);
  return { id: requireString(m, `${at}.id`, rule.id), when: w, set: out };
}

async function profilesSet(rules: readonly HardwareRule[]): Promise<void> {
  const m = "system.profiles.set";
  if (!Array.isArray(rules)) throw einval(m, "rules must be an array");
  if (rules.length > 64) throw einval(m, `at most 64 rules (got ${rules.length})`);
  await callVoid(m, { rules: rules.map((r, i) => ruleParams(m, r, i)) });
}

// --- Steam: launch options and game files -----------------------------------------------------

async function launchOptionsSet(appid: number, change: LaunchOptionsChange): Promise<{ text: string }> {
  const m = "steam.apps.launchOptions.set";
  const params: Record<string, unknown> = { appid: requireAppid(m, appid) };
  if (!isRecord(change)) throw einval(m, "expected {vars?, args?}");
  for (const k of Object.keys(change)) if (k !== "vars" && k !== "args") throw einval(m, `unknown field "${k}"`);
  if (change.vars !== undefined) {
    if (!isRecord(change.vars)) throw einval(m, "vars must be an object of NAME → value or null");
    const vars: Record<string, string | null> = {};
    for (const [name, v] of Object.entries(change.vars)) {
      if (v !== null && typeof v !== "string") throw einval(m, `vars.${name} must be a string or null (remove)`);
      vars[name] = v;
    }
    params.vars = vars;
  }
  if (change.args !== undefined) {
    if (!isRecord(change.args)) throw einval(m, "args must be {add?, remove?}");
    const args: Record<string, string[]> = {};
    for (const k of Object.keys(change.args)) if (k !== "add" && k !== "remove") throw einval(m, `unknown field "args.${k}"`);
    if (change.args.add !== undefined) args.add = requireStringArray(m, "args.add", change.args.add);
    if (change.args.remove !== undefined) args.remove = requireStringArray(m, "args.remove", change.args.remove);
    params.args = args;
  }
  return call<{ text: string }>(m, params);
}

const ROOTS: readonly GameFilesRoot[] = ["install", "prefix"];

/** `steam.gamefiles.find` options. */
export interface GameFilesFindOptions {
  /** Levels below the root, 1–10 (default 10). */
  depth?: number;
  /** Directory entries visited, 1–20,000 (default 20,000). */
  max?: number;
}

/** `steam.gamefiles.read` options. */
export interface GameFilesReadOptions {
  encoding?: FsEncoding;
  /** Default 0; ignored with `fromEnd`. */
  offset?: number;
  /** 1–262,144 (default 262,144). */
  maxBytes?: number;
  /** Read the last min(size, maxBytes) bytes. */
  fromEnd?: boolean;
}

function gameFileParams(m: string, appid: number, root: GameFilesRoot, path: string): Record<string, unknown> {
  return { appid: requireAppid(m, appid), root: requireOneOf(m, "root", root, ROOTS), path: requireString(m, "path", path) };
}

async function gameFilesFind(appid: number, root: GameFilesRoot, names: string | readonly string[], options?: GameFilesFindOptions): Promise<GameFilesFindResult> {
  const m = "steam.gamefiles.find";
  const params: Record<string, unknown> = {
    appid: requireAppid(m, appid),
    root: requireOneOf(m, "root", root, ROOTS),
    names: typeof names === "string" ? [names] : requireStringArray(m, "names", names),
  };
  const o = optionsObject(m, options);
  if (o.depth !== undefined) params.depth = requireInteger(m, "depth", o.depth, 1, 10);
  if (o.max !== undefined) params.max = requireInteger(m, "max", o.max, 1, 20000);
  return call<GameFilesFindResult>(m, params);
}

function gameReadParams(m: string, appid: number, root: GameFilesRoot, path: string, o: Record<string, unknown>, encoding: FsEncoding): Record<string, unknown> {
  const params = gameFileParams(m, appid, root, path);
  if (o.offset !== undefined) params.offset = requireInteger(m, "offset", o.offset, 0);
  if (o.maxBytes !== undefined) params.maxBytes = requireInteger(m, "maxBytes", o.maxBytes, 1, 262144);
  if (o.fromEnd !== undefined && requireBool(m, "fromEnd", o.fromEnd)) params.fromEnd = true;
  params.encoding = encoding;
  return params;
}

function gameReadResult(m: string, raw: unknown): GameFilesReadResult {
  if (isRecord(raw) && typeof raw.data === "string" && (raw.encoding === "utf8" || raw.encoding === "base64") && typeof raw.offset === "number" && typeof raw.size === "number") {
    return { data: raw.data, encoding: raw.encoding, offset: raw.offset, size: raw.size };
  }
  throw new HostError("EINTERNAL", `${m}: malformed result`, { method: m });
}

async function gameFilesRead(appid: number, root: GameFilesRoot, path: string, options?: GameFilesReadOptions): Promise<GameFilesReadResult> {
  const m = "steam.gamefiles.read";
  const o = optionsObject(m, options);
  const params = gameReadParams(m, appid, root, path, o, requireEncoding(m, o.encoding ?? "utf8"));
  return gameReadResult(m, await call<unknown>(m, params));
}

async function gameFilesReadBytes(
  appid: number,
  root: GameFilesRoot,
  path: string,
  options?: Omit<GameFilesReadOptions, "encoding">,
): Promise<GameFilesReadResult<Uint8Array>> {
  const m = "steam.gamefiles.read";
  const params = gameReadParams(m, appid, root, path, optionsObject(m, options), "base64");
  const r = gameReadResult(m, await call<unknown>(m, params));
  return { data: base64Bytes(m, r.data), encoding: "base64", offset: r.offset, size: r.size };
}

// --- ui: dialogs, modals, openUrl -------------------------------------------------------------

/** Text of a host dialog (§5.3 limits). */
export interface DialogText {
  /** 1–80 chars. */
  title: string;
  /** 1 B–4 KiB. */
  body: string;
  /** ≤ 32 lines of ≤ 200 chars each, drawn as a list under the body. */
  lines?: string[];
}

export interface ConfirmOptions extends DialogText {
  /** The OK button, 1–32 chars. */
  ok: string;
  /** The Cancel button, 1–32 chars (default: the host's "Cancel"). */
  cancel?: string;
  /** Draw OK as danger and put the initial focus on Cancel. */
  destructive?: boolean;
}

function dialogParams(m: string, d: DialogText): Record<string, unknown> {
  if (!isRecord(d)) throw einval(m, "expected {title, body, lines?}");
  const params: Record<string, unknown> = {
    title: requireChars(m, "title", d.title, 1, 80),
    body: requireString(m, "body", d.body),
  };
  const bodyBytes = utf8Length(d.body);
  if (bodyBytes < 1 || bodyBytes > 4096) throw einval(m, `body must be 1–4096 bytes (got ${bodyBytes})`);
  if (d.lines !== undefined) {
    const lines = requireStringArray(m, "lines", d.lines);
    if (lines.length > 32) throw einval(m, `at most 32 lines (got ${lines.length})`);
    lines.forEach((l, i) => requireChars(m, `lines[${i}]`, l, 0, 200));
    params.lines = lines;
  }
  return params;
}

async function confirm(options: ConfirmOptions): Promise<boolean> {
  const m = "ui.confirm";
  const params = dialogParams(m, options);
  for (const k of Object.keys(options)) {
    if (!["title", "body", "lines", "ok", "cancel", "destructive"].includes(k)) throw einval(m, `unknown field "${k}"`);
  }
  params.ok = requireChars(m, "ok", options.ok, 1, 32);
  if (options.cancel !== undefined) params.cancel = requireChars(m, "cancel", options.cancel, 1, 32);
  if (options.destructive !== undefined && requireBool(m, "destructive", options.destructive)) params.destructive = true;
  const r = await call<unknown>(m, params);
  if (typeof r !== "boolean") throw new HostError("EINTERNAL", `${m}: malformed result`, { method: m });
  return r;
}

async function details(options: DialogText): Promise<void> {
  const m = "ui.details";
  const params = dialogParams(m, options);
  for (const k of Object.keys(options)) if (!["title", "body", "lines"].includes(k)) throw einval(m, `unknown field "${k}"`);
  await callVoid(m, params);
}

function surfaceRefParams(m: string, ref: SurfaceRef): Record<string, unknown> {
  if (!isRecord(ref)) throw einval(m, "expected the surface ({surface, id, inst}, e.g. the render ctx)");
  const surface = requireOneOf(m, "surface", ref.surface, SURFACE_KINDS);
  return { surface, id: requireString(m, "id", ref.id), inst: requireInteger(m, "inst", ref.inst, 0) };
}

function uiRefresh(ref: SurfaceRef): Promise<void>;
function uiRefresh(surface: SurfaceKind, id: string, inst: number): Promise<void>;
async function uiRefresh(first: SurfaceRef | SurfaceKind, id?: string, inst?: number): Promise<void> {
  const ref: SurfaceRef = typeof first === "string" ? ({ surface: first, id, inst } as SurfaceRef) : first;
  await callVoid("ui.refresh", surfaceRefParams("ui.refresh", ref));
}

async function openUrl(url: string): Promise<boolean> {
  const m = "ui.openUrl";
  requireString(m, "url", url);
  const r = await call<unknown>(m, { url });
  if (!isRecord(r) || typeof r.opened !== "boolean") throw new HostError("EINTERNAL", `${m}: malformed result`, { method: m });
  return r.opened;
}

// --- the host object --------------------------------------------------------------------------

export const host = {
  /** Raw broker call (see {@link call}). */
  call,

  plugin: {
    /** `plugin.info`: id, version, `dataDir: "(virtual)"`, the layers on for this plugin now. */
    info: async (): Promise<PluginInfo> => call<PluginInfo>("plugin.info"),
    /**
     * `plugin.asset.read`: files of the plugin's own package under `assets/` and `i18n/`, plus
     * `README.md`, `CHANGELOG.md` and `LICENSE` (others `EPERM`; files over 512 KiB `EQUOTA`).
     * No permission needed.
     */
    asset: {
      /** Contents as a string in `encoding` (default `utf8`). */
      read: assetRead,
      /** Contents as bytes. */
      readBytes: assetReadBytes,
      /** Contents parsed as JSON (e.g. `i18n/de.json`). */
      json: assetJson,
    },
  },

  settings: {
    /** `settings.get`: current values of the manifest's `settings` (defaults filled in). No permission needed. */
    get: async (): Promise<Settings> => call<Settings>("settings.get"),
  },

  events: {
    /** Listen for an event (§5.2). Subscribes lazily; returns a function that removes the listener. */
    on,
    /** Like `on`, for one delivery. */
    once,
    /** Raw `events.subscribe` (keeps `names` subscribed and sends the whole set). */
    subscribe,
  },

  /** Permission `storage`: JSON values, one value ≤ 512 KiB, 1 MiB per plugin. */
  storage: {
    /** Stored value, or `null` if the key is absent. */
    get: async <T extends Json = Json>(key: string): Promise<T | null> =>
      call<T | null>("storage.get", { key: requireString("storage.get", "key", key) }),
    async set(key: string, value: Json): Promise<void> {
      requireString("storage.set", "key", key);
      const problem = jsonProblem(value, "value");
      if (problem) throw einval("storage.set", problem);
      await callVoid("storage.set", { key, value });
    },
    delete: async (key: string): Promise<void> => callVoid("storage.delete", { key: requireString("storage.delete", "key", key) }),
    /** Keys sorted by code point. */
    keys: async (): Promise<string[]> => call<string[]>("storage.keys"),
  },

  /** Permission `secrets`: strings (≤ 64 KiB) encrypted at rest. */
  secrets: {
    get: async (key: string): Promise<string | null> =>
      call<string | null>("secrets.get", { key: requireString("secrets.get", "key", key) }),
    set: async (key: string, value: string): Promise<void> =>
      callVoid("secrets.set", { key: requireString("secrets.set", "key", key), value: requireString("secrets.set", "value", value) }),
    delete: async (key: string): Promise<void> => callVoid("secrets.delete", { key: requireString("secrets.delete", "key", key) }),
  },

  /** Permission `files.plugin`: files under the plugin's own `files/` directory (50 MiB quota). */
  fs: {
    /** File contents as a string (`encoding`, or `{encoding?, offset?, length?}`). */
    read: fsRead,
    /** File contents (or the `{offset?, length?}` range) as bytes. */
    readBytes: fsReadBytes,
    /**
     * Writes a string (`utf8`, or already-`base64` with `encoding: "base64"`) or bytes, atomically
     * (replacing the file), or appends with `{append: true}`. ≤ 768 KiB encoded per call.
     */
    write: fsWrite,
    /** `write(path, data, {encoding, append: true})`. */
    append: (path: string, data: FsData, encoding?: FsEncoding): Promise<void> =>
      fsWrite(path, data, encoding === undefined ? { append: true } : { encoding, append: true }),
    /** Entries of a directory (default: the root of `files/`), sorted by name. */
    list: fsList,
    /** A file or an empty directory. */
    delete: async (path: string): Promise<void> => callVoid("fs.delete", { path: requireString("fs.delete", "path", path) }),
    /** `{dir, size, modifiedMs}` of a file or directory. */
    stat: fsStat,
    /**
     * Permission `fs.home.read`: read-only access to the exact `homeRead` paths of the manifest
     * (relative to `$HOME`, e.g. `.config/environment.d/50-xess.conf`). Files ≤ 512 KiB, no symlinks.
     */
    home: {
      read: homeRead,
      readBytes: homeReadBytes,
      stat: async (path: string): Promise<FsStat> =>
        statResult("fs.home.stat", await call<unknown>("fs.home.stat", { path: requireString("fs.home.stat", "path", path) })),
    },
    /**
     * Permission `fs.system.read` (Phase H): read-only access to the exact `systemRead` paths of the
     * manifest (absolute, e.g. `/proc/cmdline`). World-readable regular files ≤ 512 KiB, no symlinks.
     */
    system: {
      read: systemRead,
      readBytes: systemReadBytes,
      stat: async (path: string): Promise<FsStat> =>
        statResult("fs.system.stat", await call<unknown>("fs.system.stat", { path: requireString("fs.system.stat", "path", path) })),
    },
  },

  /** Permission `notifications` (1/s, 10/min). Drawn with the plugin's name and icon. */
  toasts: {
    show: showToast,
  },

  /** Permission `network`. */
  net: {
    /**
     * `fetch`-like HTTPS request to a host in the manifest's `network` list. Non-2xx statuses
     * resolve (check `ok`); failures reject with `HostError` (`ENET`, `ETIMEDOUT`, `EPERM`,
     * `EQUOTA`, `ERATE`).
     */
    async fetch(url: string, init?: FetchInit): Promise<FetchResponse> {
      const params = buildFetchParams(url, init);
      const raw = await call<unknown>("net.fetch", params);
      return FetchResponse.fromResult(raw, url);
    },
  },

  steam: {
    /** Permission `steam.home`: one game of the library first on Steam's home screen (drawn while L3 runs). */
    home: {
      /** Makes `appid` the home suggestion, with `text` (1 to 80 characters) as its line; the last one set wins. */
      suggest: async (appid: number, text: string): Promise<void> =>
        callVoid("steam.home.suggest", { appid: requireAppid("steam.home.suggest", appid), text: requireString("steam.home.suggest", "text", text) }),
      /** Removes this plugin's suggestion. */
      clear: async (): Promise<void> => callVoid("steam.home.clear"),
    },
    /** Permission `steam.apps.read` (list/library/details/current), `steam.apps.launch` (launch). */
    apps: {
      /** Sorted by appid. Non-Steam shortcuts appear only with `steam.shortcuts.read`. */
      list: async (options: { installedOnly?: boolean } = {}): Promise<AppSummary[]> => {
        const params: Record<string, unknown> = {};
        if (options.installedOnly !== undefined) params.installedOnly = requireBool("steam.apps.list", "installedOnly", options.installedOnly);
        return call<AppSummary[]>("steam.apps.list", params);
      },
      /**
       * The user's games as Steam's client holds them, with their store tags, 500 a page by appid: pass `next` as
       * `after` for the next page. Read in Steam (L2): `ENOTSUP` when Bathysphere cannot reach it.
       */
      library: async (after?: number): Promise<LibraryPage> =>
        call<LibraryPage>("steam.apps.library", after === undefined ? {} : { after: requireAppid("steam.apps.library", after) }),
      /** `shortcut` is present only for shortcuts and only with `steam.shortcuts.read`. Unknown appid → `ENOENT`. */
      details: async (appid: number): Promise<AppDetails> =>
        call<AppDetails>("steam.apps.details", { appid: requireAppid("steam.apps.details", appid) }),
      /** The running game, or `null`. Never Bathysphere Home. */
      current: async (): Promise<RunningApp | null> => call<RunningApp | null>("steam.apps.current"),
      /**
       * Starts a Steam game (`steam://rungameid/`). Needs a user action of this plugin within the
       * last 5 s (a button press, command or menu entry), else `EPERM`; 1 per 30 s; never shortcuts.
       */
      launch: async (appid: number): Promise<void> => callVoid("steam.apps.launch", { appid: requireAppid("steam.apps.launch", appid) }),
      /**
       * Permission `steam.apps.launchOptions` (L2; `get` falls back to Steam's files). `set` changes
       * only the vars and args the manifest declares in `launchOptions`; the host parses and
       * rewrites the string itself, refuses while the game runs (`EBUSY`) and reads it back.
       */
      launchOptions: {
        get: async (appid: number): Promise<LaunchOptions> =>
          call<LaunchOptions>("steam.apps.launchOptions.get", { appid: requireAppid("steam.apps.launchOptions.get", appid) }),
        /** Resolves with the new launch-options text. */
        set: launchOptionsSet,
      },
    },
    /**
     * Permission `steam.gamefiles.read`: read-only access to a game's install dir (`"install"`) or
     * its Proton prefix (`"prefix"`, without `drive_c/users/` and the registry files).
     */
    gamefiles: {
      /** Regular files whose base name matches one of 1–16 globs (`*`, `?`; case-insensitive). 1/s. */
      find: gameFilesFind,
      stat: async (appid: number, root: GameFilesRoot, path: string): Promise<FsStat> =>
        statResult("steam.gamefiles.stat", await call<unknown>("steam.gamefiles.stat", gameFileParams("steam.gamefiles.stat", appid, root, path))),
      /** Up to 256 KiB of a file, as a string; `{data, encoding, offset, size}`. */
      read: gameFilesRead,
      /** Like `read`, with `data` as bytes. */
      readBytes: gameFilesReadBytes,
      /** PE file and product version (`"a.b.c.d"`), or `null` for files without one. */
      fileVersion: async (appid: number, root: GameFilesRoot, path: string): Promise<FileVersion | null> =>
        call<FileVersion | null>("steam.gamefiles.fileVersion", gameFileParams("steam.gamefiles.fileVersion", appid, root, path)),
    },
    /** Steam's own UI texts by key, in Steam's language, else English; keys Steam has no text for are left out. */
    texts: {
      get: async (keys: string[]): Promise<Record<string, string>> => (await call<{ texts: Record<string, string> }>("steam.texts.get", { keys })).texts,
    },
    /** Permission `steam.user.read`. */
    user: {
      /** Logged-in user, or `null`. */
      current: async (): Promise<SteamUser | null> => call<SteamUser | null>("steam.user.current"),
    },
    /** Permission `steam.artwork`: png/jpg ≤ 10 MiB, re-encoded to PNG by the host. */
    artwork: {
      /**
       * `path` is `asset("assets/hero.png")` (a package file) or a path under the plugin's `files/`
       * (needs `files.plugin`). The host backs up what was there before the plugin's first `set`.
       */
      set: async (appid: number, kind: ArtworkKind, path: string): Promise<void> =>
        callVoid("steam.artwork.set", {
          appid: requireAppid("steam.artwork.set", appid),
          kind: requireOneOf("steam.artwork.set", "kind", kind, ["grid", "hero", "logo", "icon", "wide"] as const),
          path: requireString("steam.artwork.set", "path", path),
        }),
      /** Restores the artwork that was there before (or removes the file). */
      reset: async (appid: number, kind: ArtworkKind): Promise<void> =>
        callVoid("steam.artwork.reset", {
          appid: requireAppid("steam.artwork.reset", appid),
          kind: requireOneOf("steam.artwork.reset", "kind", kind, ["grid", "hero", "logo", "icon", "wide"] as const),
        }),
    },
    /** Permission `steam.storage`: Steam's shader cache and compatibility (Proton) data, per app. */
    storage: {
      /** The apps with a folder of `kind`, with their bytes, most first. */
      usage: async (kind: StorageKind): Promise<AppStorage[]> =>
        (await call<{ apps: AppStorage[] }>("steam.storage.usage", { kind: requireOneOf("steam.storage.usage", "kind", kind, ["shaderCache", "compatData"] as const) })).apps,
      /**
       * Deletes the apps' folders of `kind` after a user action and the user's yes in a host dialog that names the
       * games and sizes; the apps cleared (none when the user says no) and the bytes freed.
       */
      clear: async (kind: StorageKind, appids: number[]): Promise<{ appids: number[]; bytes: number }> =>
        call("steam.storage.clear", {
          kind: requireOneOf("steam.storage.clear", "kind", kind, ["shaderCache", "compatData"] as const),
          appids: appids.map((a) => requireAppid("steam.storage.clear", a)),
        }),
    },
    /** Permission `steam.movies`: Steam's boot and suspend animations, webm ≤ 50 MiB, not re-encoded. */
    movies: {
      /**
       * `path` is `asset("assets/boot.webm")`, a path under `files/` (needs `files.plugin`) or, for a Decky backend,
       * under `decky/runtime/`. The host saves the user's own movie before the plugin's first `set`.
       */
      set: async (movie: SteamMovie, path: string): Promise<void> =>
        callVoid("steam.movies.set", {
          movie: requireOneOf("steam.movies.set", "movie", movie, ["boot", "suspend", "throbber"] as const),
          path: requireString("steam.movies.set", "path", path),
        }),
      /** Puts the user's own movie back (or removes the plugin's). */
      reset: async (movie: SteamMovie): Promise<void> =>
        callVoid("steam.movies.reset", { movie: requireOneOf("steam.movies.reset", "movie", movie, ["boot", "suspend", "throbber"] as const) }),
    },
    /**
     * Permission `steam.shim` (L2) plus the entry's own permission:
     * `SteamClient.<Namespace>.<Method>(...args)` for methods on the host's plugin-callable
     * allowlist (§7.2). A write must be in the manifest's `steamWrites` and, unless declared
     * `background`, runs only after a user action or from an open surface; a `Register*` method
     * (pass no callback) returns `{ handle }`, and its calls arrive as `steam.callback` invokes, which
     * only the Decky stand-ins handle so far (`definePlugin` has no hook for them yet).
     * 10/s and 2 in flight with `store.get`; 5 s timeout.
     */
    call: async <T = unknown>(method: string, ...args: Json[]): Promise<T> =>
      call<T>("steam.call", { method: requireString("steam.call", "method", method), args }),
    /** Ends a registration `call` made (a handle the plugin does not hold is no error). */
    unregister: async (handle: number): Promise<void> =>
      callVoid("steam.unregister", { handle: requireInteger("steam.unregister", "handle", handle, 1) }),
    /** Permission `steam.shim` (L2): read an allowlisted store member, e.g. `get("appStore", "allApps.length")`. */
    store: {
      get: async <T = unknown>(store: string, path: string): Promise<T> =>
        call<T>("steam.store.get", {
          store: requireString("steam.store.get", "store", store),
          path: requireString("steam.store.get", "path", path),
        }),
    },
  },

  /**
   * Hardware (§11). Set methods need an open surface of the plugin (`EPERM`), are never clamped
   * (`EINVAL` outside the backend's range), are read back by the host (`EBUSY` naming the owner on a
   * mismatch), and fail with `EBUSY` while another plugin holds the knob's lease. Steam-owned knobs
   * (`tdp`, `gpu`, `gpuPowerProfile`, `profile`, `cpuBoost`, `chargeLimit`) have no lease; the others are
   * leased by a successful set until `hardware.release`. Some first writes need a host confirm in Home.
   */
  system: {
    /** Permission `system.info`: DMI strings, OS, kernel, a per-plugin boot id, battery. */
    info: async (): Promise<SystemInfo> => call<SystemInfo>("system.info"),
    /** Phase H. */
    hardware: {
      /** Permission `system.info`: the provider and each knob's backend, owner, lease and read-back state. */
      get: async (): Promise<HardwareState> => call<HardwareState>("system.hardware.get"),
      /** No permission: ends this plugin's leases on `knobs` (default: all it holds); the host restores them. */
      release: async (knobs?: readonly LeasedKnob[]): Promise<void> => {
        const m = "system.hardware.release";
        if (knobs === undefined) return callVoid(m);
        return callVoid(m, { knobs: requireStringArray(m, "knobs", knobs).map((k) => requireOneOf(m, "knob", k, LEASED_KNOBS)) });
      },
    },
    /** Permission `system.sensors` (2/s): temperatures, GPU load, throttling, fan, battery draw. */
    sensors: {
      /** `gpuClocks: true` also reads GPU clocks (only while a surface of the plugin is open). */
      read: async (options: { gpuClocks?: boolean } = {}): Promise<SensorReadings> => {
        const params: Record<string, unknown> = {};
        const o = optionsObject("system.sensors.read", options);
        if (o.gpuClocks !== undefined && requireBool("system.sensors.read", "gpuClocks", o.gpuClocks)) params.gpuClocks = true;
        return call<SensorReadings>("system.sensors.read", params);
      },
    },
    /** Permission `system.performance`. `get` rejects with `ENOTSUP` where TDP control is unavailable. */
    tdp: {
      get: async (): Promise<TdpInfo> => call<TdpInfo>("system.tdp.get"),
      /** Rejects with `EINVAL` outside `[min, max]` (never clamped). */
      set: async (watts: number): Promise<void> => callVoid("system.tdp.set", { watts: requireNumber("system.tdp.set", "watts", watts) }),
    },
    /** Permission `system.performance`. */
    gpu: {
      get: async (): Promise<GpuInfo> => call<GpuInfo>("system.gpu.get"),
      set: async (level: string, clockMhz?: number): Promise<void> => {
        const params: Record<string, unknown> = { level: requireString("system.gpu.set", "level", level) };
        if (clockMhz !== undefined) params.clockMhz = requireNumber("system.gpu.set", "clockMhz", clockMhz);
        return callVoid("system.gpu.set", params);
      },
      /** Permission `system.performance` (Phase H): steamos-manager's GPU power profile. */
      powerProfile: {
        get: async (): Promise<GpuPowerProfileInfo> => call<GpuPowerProfileInfo>("system.gpu.powerProfile.get"),
        set: async (profile: string): Promise<void> =>
          callVoid("system.gpu.powerProfile.set", { profile: requireString("system.gpu.powerProfile.set", "profile", profile) }),
      },
      /** Permission `system.power.advanced` (Phase H, leased): the clock range used while the GPU level is `auto`. */
      range: {
        get: async (): Promise<GpuRangeInfo> => call<GpuRangeInfo>("system.gpu.range.get"),
        set: async (range: GpuRangeSettings): Promise<void> => callVoid("system.gpu.range.set", gpuRangeParams("system.gpu.range.set", range)),
      },
    },
    /** Permission `system.performance`. */
    profile: {
      get: async (): Promise<PerformanceProfileInfo> => call<PerformanceProfileInfo>("system.profile.get"),
      set: async (profile: string): Promise<void> =>
        callVoid("system.profile.set", { profile: requireString("system.profile.set", "profile", profile) }),
    },
    /** Permission `system.performance`: CPU boost through steamos-manager's CpuBoost1. */
    cpuBoost: {
      get: async (): Promise<CpuBoostInfo> => call<CpuBoostInfo>("system.cpuBoost.get"),
      set: async (enabled: boolean): Promise<void> =>
        callVoid("system.cpuBoost.set", { enabled: requireBool("system.cpuBoost.set", "enabled", enabled) }),
    },
    /** Permission `system.performance` (Phase H, leased): steamos-manager's CPU scaling governor. */
    cpuGovernor: {
      get: async (): Promise<GovernorInfo> => call<GovernorInfo>("system.cpuGovernor.get"),
      set: async (governor: string): Promise<void> =>
        callVoid("system.cpuGovernor.set", { governor: requireString("system.cpuGovernor.set", "governor", governor) }),
    },
    /**
     * Permission `system.performance` (Phase H, leased): power-profiles-daemon holds. `power-saver` and
     * `performance` take a hold for this plugin; `balanced` releases it.
     */
    energy: {
      get: async (): Promise<EnergyInfo> => call<EnergyInfo>("system.energy.get"),
      set: async (profile: string): Promise<void> => callVoid("system.energy.set", { profile: requireString("system.energy.set", "profile", profile) }),
    },
    /** Permission `system.performance` (Phase H, leased): PL2 boost through the Hw1 provider. */
    boost: {
      get: async (): Promise<BoostInfo> => call<BoostInfo>("system.boost.get"),
      set: async (settings: BoostSettings): Promise<void> => callVoid("system.boost.set", boostParams("system.boost.set", settings)),
    },
    /** Permission `system.power.advanced` (Phase H, leased): energy performance preference per core type. */
    epp: {
      get: async (): Promise<EppInfo> => call<EppInfo>("system.epp.get"),
      set: async (byType: Record<string, string>): Promise<void> =>
        callVoid("system.epp.set", { byType: requireStringRecord("system.epp.set", "byType", byType) }),
    },
    /** Permission `system.power.advanced` (Phase H, leased): CPU performance limits. */
    cpuLimits: {
      get: async (): Promise<CpuLimitsInfo> => call<CpuLimitsInfo>("system.cpuLimits.get"),
      set: async (change: CpuLimitsChange): Promise<void> => callVoid("system.cpuLimits.set", cpuLimitsParams("system.cpuLimits.set", change)),
    },
    /** Permission `system.power.advanced` (Phase H, leased): CPU/GPU power balance of the SoC. */
    socBalance: {
      get: async (): Promise<SocBalanceInfo> => call<SocBalanceInfo>("system.socBalance.get"),
      set: async (settings: SocBalanceSettings): Promise<void> =>
        callVoid("system.socBalance.set", socBalanceParams("system.socBalance.set", settings)),
    },
    /**
     * Permission `system.fan` (Phase H, leased): fan modes from the backend (`auto`, `quiet`, `max`, or
     * steamos-manager's `os` and `firmware`). The first non-default mode needs a host confirm in Home.
     * `get().mode` may also read `"manual"`: a Hw1 provider's fan at a manual duty that is neither its
     * quiet nor its full one (another writer's). It is never in `modes`, and `set("manual")` is refused
     * with `EINVAL`.
     */
    fan: {
      get: async (): Promise<FanInfo> => call<FanInfo>("system.fan.get"),
      set: async (mode: string): Promise<void> => callVoid("system.fan.set", { mode: requireString("system.fan.set", "mode", mode) }),
    },
    /**
     * Permission `system.profiles` (Phase H): rules the host applies when a game starts or stops, the
     * charger is plugged or unplugged, the battery falls below a level, or the device wakes (§11.8),
     * also while the sandbox is stopped. Only knobs whose own permission is granted.
     */
    profiles: {
      get: async (): Promise<HardwareProfiles> => call<HardwareProfiles>("system.profiles.get"),
      /** Replaces the rules (0–64; 1/s). Values are checked and leases taken now. */
      set: profilesSet,
      /** Removes the rules and releases every knob they held. */
      clear: async (): Promise<void> => callVoid("system.profiles.clear"),
    },
    /** Permission `system.bluetooth`: the paired devices and the adapter's power, through BlueZ. Changes need an open surface. */
    bluetooth: {
      /** Whether there is an adapter and it is on, and the paired devices. */
      get: async (): Promise<BluetoothState> => call<BluetoothState>("system.bluetooth.get"),
      /** Turns the adapter on or off. */
      set: async (powered: boolean): Promise<void> =>
        callVoid("system.bluetooth.set", { powered: requireBool("system.bluetooth.set", "powered", powered) }),
      /** Connects or disconnects the paired device at `address` (`AA:BB:CC:DD:EE:FF`). */
      connect: async (address: string, connected: boolean): Promise<void> =>
        callVoid("system.bluetooth.connect", {
          address: requireString("system.bluetooth.connect", "address", address),
          connected: requireBool("system.bluetooth.connect", "connected", connected),
        }),
    },
    /** Permission `system.performance`. */
    power: {
      /** Other power managers on this device that would fight power limits or change CPU policy. */
      conflicts: async (): Promise<PowerConflict[]> => call<PowerConflict[]>("system.power.conflicts"),
    },
    /**
     * Permission `system.battery` (set ≤ 1 per 10 s): `100` means no limit; the first limit below 80
     * needs a host confirm in Home.
     */
    chargeLimit: {
      get: async (): Promise<ChargeLimitInfo> => call<ChargeLimitInfo>("system.chargeLimit.get"),
      set: async (percent: number): Promise<void> =>
        callVoid("system.chargeLimit.set", { percent: requireNumber("system.chargeLimit.set", "percent", percent) }),
    },
    /**
     * Permission `system.battery` (Phase H, leased; set ≤ 1 per 10 s): `auto` or `inhibit-charge-awake`
     * (the first non-`auto` value needs a host confirm in Home).
     */
    chargeBehaviour: {
      get: async (): Promise<ChargeBehaviourInfo> => call<ChargeBehaviourInfo>("system.chargeBehaviour.get"),
      set: async (value: string): Promise<void> =>
        callVoid("system.chargeBehaviour.set", { value: requireString("system.chargeBehaviour.set", "value", value) }),
    },
  },

  /** Permission `display.looks`: only the plugin's own `looks` (suspended while host UI is shown). */
  display: {
    look: {
      set: async (id: string): Promise<void> => callVoid("display.look.set", { id: requireString("display.look.set", "id", id) }),
      clear: async (): Promise<void> => callVoid("display.look.clear"),
    },
  },

  /** Permission `session.env.read`: the manifest's `envRead` names only. */
  session: {
    env: {
      /**
       * `"session"`: the systemd user manager's environment; `"steam"`: the running Steam client's
       * (`ENOENT` when Steam is not running). Only declared names that are set; values over 4 KiB
       * are left out.
       */
      read: async (source: EnvSource): Promise<Record<string, string>> =>
        call<Record<string, string>>("session.env.read", {
          source: requireOneOf("session.env.read", "source", source, ["session", "steam"] as const),
        }),
    },
  },

  /** Permission `systemd.user.read`: the manifest's `userUnits` only, read-only. */
  systemd: {
    user: {
      /** One entry per declared unit, in manifest order. */
      units: async (): Promise<UserUnit[]> => call<UserUnit[]>("systemd.user.units"),
    },
  },

  /**
   * Permission `clipboard.write`: text ≤ 64 KiB, only within 2 s of a user action of this plugin
   * (one write per action), else `EPERM`.
   */
  clipboard: {
    write: async (text: string): Promise<void> => callVoid("clipboard.write", { text: requireString("clipboard.write", "text", text) }),
  },

  ui: {
    /**
     * `ui.refresh`: asks the host to call `render` again for that surface instance and push the
     * result (4/s per instance). Usually you want the SDK's `ctx.refresh()`, which renders locally.
     */
    refresh: uiRefresh,
    /**
     * A host-drawn confirm dialog (no permission). Resolves `true` for OK, `false` for Cancel, B or
     * the surface closing. One dialog per plugin at a time (`EBUSY`); needs an open surface.
     */
    confirm,
    /** A host-drawn details dialog; resolves when the user closes it. */
    details,
    modal: {
      /**
       * Opens a modal over `parent` (an open surface; pass the render ctx). `render` draws the
       * modal's tree (root `panel`), now and whenever it is refreshed (the SDK re-renders it like a
       * surface). One modal per plugin (`EBUSY`). B, `close()` or closing the parent closes it.
       */
      open: (parent: SurfaceRef, render: ModalRender | Element): Promise<ModalHandle> => openModal(parent, render),
      /** `ui.modal.close`: closes a modal by id (already closed → no error). */
      close: async (modalId: string): Promise<void> => callVoid("ui.modal.close", { modalId: requireString("ui.modal.close", "modalId", modalId) }),
    },
    /**
     * Permission `ui.openUrl`: shows the host's open-URL sheet for an `https://` URL (QR code, and a
     * button the user must press to open it in Steam's browser or a new tab). Needs a user action
     * of this plugin within 2 s. Resolves `true` when the user opened it.
     */
    openUrl,
    /**
     * `ui.navigate` (Phase D, §5.6): a declared route's `path` opens that route (needs a user action
     * of this plugin within 2 s); a Steam page on the host's reviewed list opens; any other path does
     * nothing.
     */
    navigate: async (path: string): Promise<void> => callVoid("ui.navigate", { path: requireString("ui.navigate", "path", path) }),
    /**
     * `ui.styles` (Phase D, §6.9): replaces the stylesheets this plugin adds to its page (at most 64, 2 calls a
     * second), which hostd checks and applies to its element-tree mounts in Steam.
     */
    styles: async (sheets: string[]): Promise<void> => callVoid("ui.styles", { sheets: requireStringArray("ui.styles", "sheets", sheets) }),
    /**
     * `ui.ref` (Phase D, §6.8 rule 11): `op` on node `key` of the newest element tree of `target`, an open
     * `elements` instance (pass the render ctx).
     */
    ref: async (target: SurfaceRef, key: string, op: RefOp, args?: RefArgs): Promise<void> =>
      callVoid("ui.ref", { ...surfaceRefParams("ui.ref", target), key: requireString("ui.ref", "key", key), op, ...(args ? { args } : {}) }),
  },

  /** Needs manifest `backend` (Phase D, §5.5; else `EPERM`). */
  backend: {
    /** `backend.call`: calls `method` of the plugin's Python backend with `args`; resolves its result. */
    call: async <T = unknown>(method: string, ...args: Json[]): Promise<T> =>
      call<T>("backend.call", { method: requireString("backend.call", "method", method), args }),
  },

  /** Root actions (Phase D, §12). */
  actions: {
    /**
     * `actions.run`: runs a manifest action once the user approved it in Home (else `EPERM`); at
     * most once per 10 s per action (`ERATE`) and one at a time (`EBUSY`).
     */
    run: async (id: string): Promise<ActionResult> => call<ActionResult>("actions.run", { id: requireString("actions.run", "id", id) }),
  },
} as const;

export type Host = typeof host;
