// SPDX-License-Identifier: MIT
/**
 * The bathys-proto manifest validator, compiled to wasm (`wasm/`, built into
 * `dist/bathys-proto.wasm`). SPEC §3.2: `bathys-plugin validate` runs this validator, not a
 * JavaScript copy, so every rule (Rust `regex` syntax and size limits, NFKC folding, the Unicode
 * tables, cross-field rules) is checked exactly as hostd checks it at install.
 *
 * The module is a `wasm32-wasip1` cdylib that needs five WASI functions (randomness for hash
 * maps, an empty environment, `fd_write` for a panic message, `proc_exit`). They are provided here
 * with nothing behind them: no files, no clock, no environment. Any other import fails closed.
 */
import { randomFillSync } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { CliError } from "./diagnostics.js";

/** One problem bathys-proto found (`Issue` in `bathys_proto::manifest`). */
export interface ProtoIssue {
  /** JSON Pointer into the manifest (`""` for the whole document). */
  pointer: string;
  /** Display path (`contributes.panels[0].id`, `(root)`). */
  path: string;
  /** `IssueKind` in kebab-case (`unknown-field`, `pattern`, `incompatible`, `missing`, …). */
  kind: string;
  message: string;
}

export interface ProtoSummary {
  id: string;
  name: string;
  version: string;
  api: string;
  main: string;
  permissions: string[];
  /** Declared layers (§3.3), lowest first: `l0` … `l3`. */
  layers: string[];
  robustness: "outsideSteam" | "stableApi" | "mayPause";
  /** Package paths the manifest names (`main`, icons, look LUTs), with their JSON Pointer. */
  packagePaths: { pointer: string; path: string }[];
  contactedHosts: string[];
  events: string[];
  instructions: { id: string; admin: boolean; steps: { runsCode: boolean; adminReason: string | null }[] }[];
  settings: string[];
}

export interface ProtoResult {
  ok: boolean;
  issues: ProtoIssue[];
  summary?: ProtoSummary;
  hostApiVersion: string;
  validator: string;
}

export interface ProtoTables {
  hostApiVersion: string;
  permissions: { name: string; layer: string; description: string }[];
  methods: { name: string; permission: string | null; layer: string | null }[];
  events: { name: string; permission: string | null; needsL2: boolean }[];
  /** bathys-proto `caps::WIDENS`: permissions that widen other methods' results (§3.3). */
  widens?: { permission: string; methods: string[]; adds: string }[];
  /** The plugin-callable list hostd compiles in (§7.2). */
  pluginCallable?: { schema: string; methods: Record<string, { permission: string; kind: "read" | "write" | "register" }>; stores: Record<string, Record<string, { permission: string }>> } | null;
  /** Shim events that never reach plugins. */
  hostInternalEvents?: string[];
}

/** The parts of the WebAssembly JS API used here (the DOM lib is not loaded). */
interface WasmMemory {
  readonly buffer: ArrayBuffer;
}
type WasmModule = object;
interface WasmApi {
  Module: { new (bytes: Uint8Array): WasmModule; imports(m: WasmModule): { module: string; name: string; kind: string }[] };
  Instance: new (m: WasmModule, imports: Record<string, Record<string, unknown>>) => { exports: Record<string, unknown> };
}
const WA = (globalThis as unknown as { WebAssembly: WasmApi }).WebAssembly;

interface Exports {
  memory: WasmMemory;
  bp_alloc(cap: number): number;
  bp_free(ptr: number, cap: number): void;
  bp_run(ptr: number, len: number): bigint;
}

class WasiExit extends Error {}

/** Where the built module is looked for: `BATHYS_PROTO_WASM`, then `dist/bathys-proto.wasm`. */
export function protoWasmPath(env: NodeJS.ProcessEnv = process.env): string {
  if (env.BATHYS_PROTO_WASM) return env.BATHYS_PROTO_WASM;
  // This file is dist/proto.js (or src/proto.ts when bundled into tests from source).
  const here = dirname(fileURLToPath(import.meta.url));
  for (const p of [join(here, "bathys-proto.wasm"), join(here, "..", "dist", "bathys-proto.wasm")]) {
    if (existsSync(p)) return p;
  }
  return join(here, "bathys-proto.wasm");
}

let compiled: WasmModule | undefined;
let compiledFrom: string | undefined;

function module(path: string): WasmModule {
  if (compiled && compiledFrom === path) return compiled;
  if (!existsSync(path)) {
    throw new CliError(
      `the bathys-proto validator (${path}) is missing; build it with \`npm run build -w @bathysphere/plugin-cli\` (needs cargo and the wasm32-wasip1 target). Validation fails closed without it.`,
    );
  }
  const m = new WA.Module(readFileSync(path));
  compiled = m;
  compiledFrom = path;
  return m;
}

function instantiate(path: string): { exports: Exports; stderr: string[] } {
  const mod = module(path);
  const stderr: string[] = [];
  let memory: WasmMemory | undefined;
  const view = () => new DataView(memory!.buffer);
  const wasi: Record<string, (...a: number[]) => number> = {
    random_get(ptr, len) {
      randomFillSync(new Uint8Array(memory!.buffer, ptr, len));
      return 0;
    },
    environ_sizes_get(countPtr, sizePtr) {
      view().setUint32(countPtr, 0, true);
      view().setUint32(sizePtr, 0, true);
      return 0;
    },
    environ_get() {
      return 0;
    },
    fd_write(fd, iovs, iovsLen, nwrittenPtr) {
      let n = 0;
      const dv = view();
      for (let i = 0; i < iovsLen; i++) {
        const p = dv.getUint32(iovs + i * 8, true);
        const l = dv.getUint32(iovs + i * 8 + 4, true);
        if (fd === 1 || fd === 2) stderr.push(Buffer.from(memory!.buffer, p, l).toString("utf8"));
        n += l;
      }
      dv.setUint32(nwrittenPtr, n, true);
      return 0;
    },
    proc_exit(code) {
      throw new WasiExit(`the validator exited with code ${code}`);
    },
  };
  const imports: Record<string, Record<string, unknown>> = { wasi_snapshot_preview1: {} };
  for (const imp of WA.Module.imports(mod)) {
    const fn = imp.module === "wasi_snapshot_preview1" ? wasi[imp.name] : undefined;
    if (!fn) throw new CliError(`the bathys-proto validator needs an unexpected import ${imp.module}.${imp.name}; rebuild it`);
    imports.wasi_snapshot_preview1![imp.name] = fn;
  }
  const instance = new WA.Instance(mod, imports);
  const exports = instance.exports as unknown as Exports;
  memory = exports.memory;
  return { exports, stderr };
}

/** Sends one JSON request to a fresh instance (no state survives between calls). */
function run(request: Record<string, unknown>, path = protoWasmPath()): Record<string, unknown> {
  const { exports, stderr } = instantiate(path);
  const input = Buffer.from(JSON.stringify(request), "utf8");
  const cap = Math.max(input.length, 1);
  const ptr = exports.bp_alloc(cap);
  new Uint8Array(exports.memory.buffer, ptr, input.length).set(input);
  let packed: bigint;
  try {
    packed = exports.bp_run(ptr, input.length);
  } catch (e) {
    const why = stderr.join("").trim();
    throw new CliError(`the bathys-proto validator failed (${e instanceof Error ? e.message : String(e)})${why ? `: ${why}` : ""}`);
  }
  const outPtr = Number(packed >> 32n);
  const outLen = Number(packed & 0xffffffffn);
  const text = Buffer.from(exports.memory.buffer, outPtr, outLen).toString("utf8");
  exports.bp_free(outPtr, outLen);
  const res = JSON.parse(text) as Record<string, unknown>;
  if (typeof res.error === "string") throw new CliError(`the bathys-proto validator refused the request: ${res.error}`);
  return res;
}

/** Validates `manifest.json` text with bathys-proto (`Manifest::parse`). */
export function protoValidateManifest(text: string): ProtoResult {
  return run({ op: "manifest", text }) as unknown as ProtoResult;
}

/**
 * Validates `manifest.json` text and checks that every package path it names is one of `files`
 * (`Manifest::check_package_paths`, as at pack and install).
 */
export function protoCheckPackage(text: string, files: Iterable<string>): ProtoResult {
  return run({ op: "package", text, files: [...files] }) as unknown as ProtoResult;
}

/** What one of hostd's element-tree or CSS checks dropped: `[kind, where]`, the first of each kind (§6.8 rule 3). */
export type ProtoDropped = [string, string][];

/**
 * hostd's check of an element tree of `plugin` (§6.8): the tree it delivers, its `style` elements' checked bytes and
 * rules, and what it dropped, or why it draws the error card.
 */
export function protoCheckElements(plugin: string, tree: unknown): { ok: true; tree: unknown; css: [number, number]; dropped: ProtoDropped } | { ok: false; pointer: string; message: string } {
  return run({ op: "elements", plugin, tree }) as never;
}

/** hostd's check of a stylesheet of `plugin` (§6.9): its checked text and what it dropped, or not ok when over §6.9's limits. */
export function protoCheckCss(plugin: string, text: string): { ok: true; text: string; rules: number; dropped: ProtoDropped } | { ok: false } {
  return run({ op: "css", plugin, text }) as never;
}

let tablesCache: ProtoTables | undefined;

/** bathys-proto's permission, broker-method and event tables (§3.3, §5.2, §5.3). */
export function protoTables(): ProtoTables {
  tablesCache ??= run({ op: "tables" }) as unknown as ProtoTables;
  return tablesCache;
}
