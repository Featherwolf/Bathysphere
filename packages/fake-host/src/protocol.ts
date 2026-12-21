// SPDX-License-Identifier: MIT
/**
 * The runtime protocol of SPEC §5.2: newline-delimited JSON, one object per line, ≤ 1 MiB per
 * line. Runtime lines are decoded as strictly as hostd decodes them (`bathys_proto::rpc`): every
 * problem with the envelope is a protocol violation, which kills the sandbox and counts as a
 * crash. Problems inside a call's `p` are not violations (they get an `EINVAL` result).
 */
import { jsonNestingDepth, MAX_JSON_DEPTH } from "./json-depth.js";
import { hasLoneSurrogate, isObject, utf8Length } from "./rules.js";
import { PROTO_TABLES } from "./tables.js";

export { jsonNestingDepth, MAX_JSON_DEPTH };

/** Largest line in either direction, in UTF-8 bytes, without the `\n`. */
export const MAX_LINE_BYTES = 1024 * 1024;
/** Message ids are integers 0..2^53−1. */
export const MAX_MESSAGE_ID = Number.MAX_SAFE_INTEGER;
/** `timer.set` `ms` is 0–2^31−1. */
export const MAX_TIMER_MS = 2 ** 31 - 1;
/** At most this many active timers per plugin. */
export const MAX_ACTIVE_TIMERS = 1000;

export type LogLevel = "debug" | "info" | "warn" | "error";
export type Surface = "panel" | "gamePageSection" | "storePageSection" | "quickAccessTab" | "modal";

export interface WireError {
  code: string;
  message: string;
}

/** Runtime → host messages (§5.2). */
export type RuntimeMessage =
  | { t: "ready" }
  | { t: "call"; id: number; m: string; p: unknown }
  | { t: "reply"; id: number; ok: true; v: unknown }
  | { t: "reply"; id: number; ok: false; e: WireError }
  | { t: "tree"; surface: Surface; id: string; inst?: number; tree: unknown }
  | { t: "timer.set"; id: number; ms: number }
  | { t: "timer.clear"; id: number }
  | { t: "log"; level: LogLevel; msg: string };

/** Host → runtime messages (§5.2; `init.memoryLimitMb` is a v1.1 field). */
export type HostMessage =
  | {
      t: "init";
      manifest: unknown;
      api: string;
      locale: string;
      steamLanguage?: string;
      layers: { l0: boolean; l1: boolean; l2: boolean; l3: boolean };
      settings: Record<string, unknown>;
      memoryLimitMb?: number;
    }
  | { t: "result"; id: number; ok: true; v: unknown }
  | { t: "result"; id: number; ok: false; e: WireError }
  | { t: "invoke"; id: number; m: string; p: unknown }
  | { t: "timer"; id: number }
  | { t: "shutdown" };

/** A runtime line that breaks §5.2. */
export class ProtocolViolation extends Error {
  readonly line: string;
  constructor(message: string, line: string) {
    super(`protocol error: ${message}`);
    this.name = "ProtocolViolation";
    this.line = line.length > 300 ? `${line.slice(0, 300)}…` : line;
  }
}

const SURFACES = new Set<string>(PROTO_TABLES.surfaces);
const LEVELS = new Set(["debug", "info", "warn", "error"]);
const CODES = new Set<string>(PROTO_TABLES.errorCodes);

function only(m: Record<string, unknown>, kind: string, allowed: readonly string[], line: string): void {
  for (const k of Object.keys(m)) {
    if (!allowed.includes(k)) throw new ProtocolViolation(`\`${kind}\` message: unknown field \`${k}\``, line);
  }
}

function id(m: Record<string, unknown>, kind: string, k: string, line: string): number {
  const v = m[k];
  if (!(k in m)) throw new ProtocolViolation(`\`${kind}\` message: missing \`${k}\``, line);
  if (typeof v !== "number" || !Number.isInteger(v) || v < 0 || v > MAX_MESSAGE_ID) {
    throw new ProtocolViolation(`\`${kind}\` message: \`${k}\` must be an integer from 0 to 2^53 - 1`, line);
  }
  return v;
}

function str(m: Record<string, unknown>, kind: string, k: string, line: string): string {
  if (!(k in m)) throw new ProtocolViolation(`\`${kind}\` message: missing \`${k}\``, line);
  const v = m[k];
  if (typeof v !== "string") throw new ProtocolViolation(`\`${kind}\` message: \`${k}\` must be a string`, line);
  return v;
}

/**
 * Decode one runtime line (without its `\n`). `byteLength` is the line's UTF-8 size when the
 * caller already knows it (native pipes), else it is computed. Throws {@link ProtocolViolation}.
 */
export function decodeRuntimeLine(line: string, byteLength?: number): RuntimeMessage {
  const size = byteLength ?? utf8Length(line);
  if (size > MAX_LINE_BYTES) throw new ProtocolViolation(`line exceeds the ${MAX_LINE_BYTES}-byte limit`, line);
  const depth = jsonNestingDepth(line);
  if (depth > MAX_JSON_DEPTH) {
    throw new ProtocolViolation(`line nests ${depth} arrays and objects; at most ${MAX_JSON_DEPTH} allowed`, line);
  }
  let v: unknown;
  try {
    v = JSON.parse(line);
  } catch (e) {
    throw new ProtocolViolation(`invalid message: ${(e as Error).message}`, line);
  }
  if (!isObject(v)) throw new ProtocolViolation("a line must be exactly one JSON object", line);
  if (hasLoneSurrogate(v)) throw new ProtocolViolation("lone UTF-16 surrogate in the line", line);
  if (!("t" in v)) throw new ProtocolViolation("missing `t`", line);
  if (typeof v.t !== "string") throw new ProtocolViolation("`t` must be a string", line);
  const kind = v.t;
  switch (kind) {
    case "ready":
      only(v, kind, ["t"], line);
      return { t: "ready" };
    case "call": {
      only(v, kind, ["t", "id", "m", "p"], line);
      const callId = id(v, kind, "id", line);
      const m = str(v, kind, "m", line);
      return { t: "call", id: callId, m, p: "p" in v ? v.p : {} };
    }
    case "reply": {
      only(v, kind, ["t", "id", "ok", "v", "e"], line);
      const replyId = id(v, kind, "id", line);
      if (!("ok" in v)) throw new ProtocolViolation("missing `ok`", line);
      if (typeof v.ok !== "boolean") throw new ProtocolViolation("`ok` must be a boolean", line);
      const hasV = "v" in v;
      const hasE = "e" in v;
      if (hasV && hasE) throw new ProtocolViolation("an outcome carries both `v` and `e`", line);
      if (!hasV && !hasE) throw new ProtocolViolation("an outcome carries neither `v` nor `e`", line);
      if (v.ok && !hasV) throw new ProtocolViolation("`ok: true` must carry `v`, not `e`", line);
      if (!v.ok && !hasE) throw new ProtocolViolation("`ok: false` must carry `e`, not `v`", line);
      if (v.ok) return { t: "reply", id: replyId, ok: true, v: v.v };
      const e = v.e;
      if (!isObject(e)) throw new ProtocolViolation("invalid `e`: must be an object", line);
      for (const k of Object.keys(e)) {
        if (k !== "code" && k !== "message") throw new ProtocolViolation(`invalid \`e\`: unknown field \`${k}\``, line);
      }
      if (typeof e.code !== "string" || !CODES.has(e.code)) throw new ProtocolViolation("invalid `e`: `code` must be a §5.2 error code", line);
      if (typeof e.message !== "string") throw new ProtocolViolation("invalid `e`: `message` must be a string", line);
      return { t: "reply", id: replyId, ok: false, e: { code: e.code, message: e.message } };
    }
    case "tree": {
      only(v, kind, ["t", "surface", "id", "inst", "tree"], line);
      if (!("surface" in v)) throw new ProtocolViolation("`tree` message: missing `surface`", line);
      if (typeof v.surface !== "string" || !SURFACES.has(v.surface)) {
        throw new ProtocolViolation("`tree` message: invalid `surface`", line);
      }
      const surface = v.surface as Surface;
      const treeId = str(v, kind, "id", line);
      const hasInst = "inst" in v;
      const inst = hasInst ? id(v, kind, "inst", line) : undefined;
      if (surface === "modal" && hasInst) throw new ProtocolViolation("`tree` message: a modal tree has no `inst`", line);
      if (surface !== "modal" && !hasInst) throw new ProtocolViolation("`tree` message: missing `inst`", line);
      if (!("tree" in v)) throw new ProtocolViolation("`tree` message: missing `tree`", line);
      return inst === undefined ? { t: "tree", surface, id: treeId, tree: v.tree } : { t: "tree", surface, id: treeId, inst, tree: v.tree };
    }
    case "timer.set": {
      only(v, kind, ["t", "id", "ms"], line);
      const ms = id(v, kind, "ms", line);
      if (ms > MAX_TIMER_MS) throw new ProtocolViolation("`timer.set` message: `ms` must be at most 2^31 - 1", line);
      return { t: "timer.set", id: id(v, kind, "id", line), ms };
    }
    case "timer.clear":
      only(v, kind, ["t", "id"], line);
      return { t: "timer.clear", id: id(v, kind, "id", line) };
    case "log": {
      only(v, kind, ["t", "level", "msg"], line);
      if (!("level" in v)) throw new ProtocolViolation("`log` message: missing `level`", line);
      if (typeof v.level !== "string" || !LEVELS.has(v.level)) throw new ProtocolViolation("`log` message: invalid `level`", line);
      return { t: "log", level: v.level as LogLevel, msg: str(v, kind, "msg", line) };
    }
    default:
      throw new ProtocolViolation(`unknown message type \`${kind}\``, line);
  }
}

/** Replace lone surrogates with U+FFFD (what every writer does before serialising). */
function wellFormed(v: unknown): unknown {
  if (typeof v === "string") return v.toWellFormed();
  if (Array.isArray(v)) return v.map(wellFormed);
  if (v !== null && typeof v === "object") {
    const out: Record<string, unknown> = {};
    for (const [k, x] of Object.entries(v)) out[k.toWellFormed()] = wellFormed(x);
    return out;
  }
  return v;
}

/** Encode one host message as a line (no `\n`). Throws if it would exceed the line limit. */
export function encodeHostMessage(msg: HostMessage): string {
  const text = JSON.stringify(wellFormed(msg));
  if (utf8Length(text) > MAX_LINE_BYTES) {
    throw new RangeError(`host message ${msg.t} would be over the ${MAX_LINE_BYTES}-byte line limit`);
  }
  return text;
}

/** Invoke timeouts (§5.2): render and activate 5 s, deactivate 2 s, everything else 30 s. */
export function invokeTimeoutMs(method: string): number {
  if (method === "render" || method === "activate") return 5000;
  if (method === "deactivate") return 2000;
  return 30_000;
}

/** Is the invoke's clock paused while a host dialog or modal of the plugin is open? */
export function invokeTimeoutPauses(method: string): boolean {
  return method !== "render" && method !== "activate" && method !== "deactivate";
}
