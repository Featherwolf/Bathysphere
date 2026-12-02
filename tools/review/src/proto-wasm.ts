// SPDX-License-Identifier: GPL-2.0-or-later
// bathys-proto itself: the manifest validator compiled to wasm (packages/plugin-cli builds it to
// dist/bathys-proto.wasm). SPEC §3.2 makes `bathys-plugin validate` use that module because Rust
// `regex` compilation with a size limit, NFKC case folding and the Unicode tables cannot be
// reproduced exactly in JavaScript. The review uses it as its oracle: every problem bathys-proto
// reports that the built-in rules missed becomes a `manifest.proto` finding, the reserved-name and
// Highly Restrictive verdicts for `name` and `authors` come from it (`text`), and the review's
// tables of plugin-callable entries and widening permissions can be read from it (`tables`).
// Without the module the review fails closed (a high `manifest.proto-unavailable` finding).
//
// The module is only read, never built or changed. It is a wasm32-wasip1 cdylib needing five WASI
// imports (random_get, environ_sizes_get, environ_get, fd_write, proc_exit); they are provided with
// nothing behind them (no files, clock or environment). Any other import fails closed.

import { randomFillSync } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

export interface ProtoIssue { pointer: string; path: string; kind: string; message: string }
export interface ProtoResult { ok: boolean; issues: ProtoIssue[]; hostApiVersion?: string; summary?: Record<string, unknown> }

interface WasmMemory { readonly buffer: ArrayBuffer }
interface WasmApi {
  Module: { new (bytes: Uint8Array): object; imports(m: object): { module: string; name: string; kind: string }[] };
  Instance: new (m: object, imports: Record<string, Record<string, unknown>>) => { exports: Record<string, unknown> };
}
const WA = (globalThis as unknown as { WebAssembly: WasmApi }).WebAssembly;

/** Where the module is: BATHYS_PROTO_WASM ("off" disables), else packages/plugin-cli/dist/bathys-proto.wasm above this file. */
export function findProtoWasm(env: NodeJS.ProcessEnv = process.env): string | null {
  const e = env.BATHYS_PROTO_WASM;
  if (e === "off" || e === "0") return null;
  if (e) return e;
  let dir = path.dirname(fileURLToPath(import.meta.url));
  for (let i = 0; i < 8; i++) {
    const cand = path.join(dir, "packages", "plugin-cli", "dist", "bathys-proto.wasm");
    if (fs.existsSync(cand)) return cand;
    const parent = path.dirname(dir);
    if (parent === dir) break;
    dir = parent;
  }
  return null;
}

const modules = new Map<string, object>();

class WasiExit extends Error {}

function run(wasmPath: string, request: Record<string, unknown>): Record<string, unknown> {
  let mod = modules.get(wasmPath);
  if (!mod) {
    mod = new WA.Module(fs.readFileSync(wasmPath));
    modules.set(wasmPath, mod);
  }
  let memory: WasmMemory | undefined;
  const view = () => new DataView(memory!.buffer);
  const wasi: Record<string, (...a: number[]) => number> = {
    random_get(ptr, len) { randomFillSync(new Uint8Array(memory!.buffer, ptr, len)); return 0; },
    environ_sizes_get(countPtr, sizePtr) { view().setUint32(countPtr, 0, true); view().setUint32(sizePtr, 0, true); return 0; },
    environ_get() { return 0; },
    fd_write(_fd, iovs, iovsLen, nwrittenPtr) {
      let n = 0;
      const dv = view();
      for (let i = 0; i < iovsLen; i++) n += dv.getUint32(iovs + i * 8 + 4, true);
      dv.setUint32(nwrittenPtr, n, true);
      return 0;
    },
    proc_exit(code) { throw new WasiExit(`the validator exited with code ${code}`); },
  };
  const imports: Record<string, Record<string, unknown>> = { wasi_snapshot_preview1: {} };
  for (const imp of WA.Module.imports(mod)) {
    const fn = imp.module === "wasi_snapshot_preview1" ? wasi[imp.name] : undefined;
    if (!fn) throw new Error(`unexpected import ${imp.module}.${imp.name}`);
    imports.wasi_snapshot_preview1![imp.name] = fn;
  }
  const exports = new WA.Instance(mod, imports).exports as unknown as {
    memory: WasmMemory; bp_alloc(cap: number): number; bp_free(ptr: number, cap: number): void; bp_run(ptr: number, len: number): bigint;
  };
  memory = exports.memory;
  const input = Buffer.from(JSON.stringify(request), "utf8");
  const ptr = exports.bp_alloc(Math.max(input.length, 1));
  new Uint8Array(exports.memory.buffer, ptr, input.length).set(input);
  const packed = exports.bp_run(ptr, input.length);
  const outPtr = Number(packed >> 32n);
  const outLen = Number(packed & 0xffffffffn);
  const text = Buffer.from(exports.memory.buffer, outPtr, outLen).toString("utf8");
  exports.bp_free(outPtr, outLen);
  const res = JSON.parse(text) as Record<string, unknown>;
  if (typeof res.error === "string") throw new Error(res.error);
  return res;
}

/** Validate manifest text with bathys-proto (`Manifest::parse`). Throws when the module cannot run. */
export function protoValidate(wasmPath: string, text: string): ProtoResult {
  return run(wasmPath, { op: "manifest", text }) as unknown as ProtoResult;
}

export interface TextVerdict { reserved: boolean; highlyRestrictive: boolean }

/** bathys-proto's reserved-name (UTS #39 look-alikes included) and Highly Restrictive verdicts for a name and authors (§3.2). */
export function protoText(wasmPath: string, name: string | undefined, authors: readonly string[]): { name?: TextVerdict; authors: TextVerdict[] } {
  return run(wasmPath, { op: "text", ...(name === undefined ? {} : { name }), authors }) as unknown as { name?: TextVerdict; authors: TextVerdict[] };
}

export interface InstructionVerdict { adminReason: string | null; unparseable: boolean; runsCode: boolean }

/** bathys-proto's instruction command verdicts (`admin_reason`, `runs_code`). */
export function protoInstructions(wasmPath: string, commands: readonly string[]): InstructionVerdict[] {
  return (run(wasmPath, { op: "instructions", commands }) as unknown as { results: InstructionVerdict[] }).results;
}

export interface ProtoTables {
  permissions: { name: string; layer: string }[];
  methods: { name: string; permission: string | null }[];
  events: { name: string; permission: string | null; needsL2: boolean }[];
  /** caps::WIDENS: permissions that widen other methods' results (§3.3). Absent from an older module. */
  widens?: { permission: string; methods: string[]; adds: string }[];
  /** The plugin-callable allowlist hostd compiles in (§7.2). Absent from an older module. */
  pluginCallable?: { schema: string; methods: Record<string, { permission: string }>; stores: Record<string, Record<string, { permission: string }>> } | null;
  hostInternalEvents?: string[];
}

/** bathys-proto's exported tables. */
export function protoTables(wasmPath: string): ProtoTables {
  return run(wasmPath, { op: "tables" }) as unknown as ProtoTables;
}
