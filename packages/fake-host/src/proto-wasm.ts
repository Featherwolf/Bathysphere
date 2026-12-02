// SPDX-License-Identifier: MIT
/**
 * bathys-proto compiled to wasm (`@bathysphere/plugin-cli` builds it to `dist/bathys-proto.wasm`)
 * for the string rules JavaScript cannot repeat exactly: the SPEC Conventions control-character
 * set with bathys-proto's own Unicode 15.1 tables (Node's ICU is another Unicode version), and
 * launch-option `values` patterns compiled as Rust `regex` compiles them (JavaScript's RegExp has
 * other syntax and classes). The module is found through `BATHYS_PROTO_WASM` (`off` disables it),
 * the installed `@bathysphere/plugin-cli` package, or a `packages/plugin-cli/dist` above this
 * file. Without it the JavaScript rules are used and a warning is printed once.
 *
 * The module is a `wasm32-wasip1` cdylib needing five WASI functions; they are provided with
 * nothing behind them (no files, clock or environment). One instance is kept for the process.
 */
import { randomFillSync } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

interface WasmMemory {
  readonly buffer: ArrayBuffer;
}
interface WasmApi {
  Module: { new (bytes: Uint8Array): object; imports(m: object): { module: string; name: string; kind: string }[] };
  Instance: new (m: object, imports: Record<string, Record<string, unknown>>) => { exports: Record<string, unknown> };
}
interface Exports {
  memory: WasmMemory;
  bp_alloc(cap: number): number;
  bp_free(ptr: number, cap: number): void;
  bp_run(ptr: number, len: number): bigint;
}

const WA = (globalThis as unknown as { WebAssembly: WasmApi }).WebAssembly;

/** Where the module is, or null (`BATHYS_PROTO_WASM=off`, or not found). */
export function findProtoWasm(env: NodeJS.ProcessEnv = process.env): string | null {
  const e = env.BATHYS_PROTO_WASM;
  if (e === "off" || e === "0") return null;
  if (e) return e;
  try {
    const pkg = createRequire(import.meta.url).resolve("@bathysphere/plugin-cli/package.json");
    const p = join(dirname(pkg), "dist", "bathys-proto.wasm");
    if (existsSync(p)) return p;
  } catch {
    /* not installed next to us */
  }
  let dir = dirname(fileURLToPath(import.meta.url));
  for (let i = 0; i < 8; i++) {
    const p = join(dir, "packages", "plugin-cli", "dist", "bathys-proto.wasm");
    if (existsSync(p)) return p;
    const up = dirname(dir);
    if (up === dir) break;
    dir = up;
  }
  return null;
}

class WasiExit extends Error {}

let loaded: { path: string | null; exports: Exports | null } | undefined;
let warned = false;

function instance(): Exports | null {
  const path = findProtoWasm();
  if (loaded && loaded.path === path) return loaded.exports;
  let exports: Exports | null = null;
  if (path) {
    try {
      const mod = new WA.Module(readFileSync(path));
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
        fd_write(_fd, iovs, iovsLen, nwrittenPtr) {
          let n = 0;
          const dv = view();
          for (let i = 0; i < iovsLen; i++) n += dv.getUint32(iovs + i * 8 + 4, true);
          dv.setUint32(nwrittenPtr, n, true);
          return 0;
        },
        proc_exit(code) {
          throw new WasiExit(`bathys-proto exited with code ${code}`);
        },
      };
      const imports: Record<string, Record<string, unknown>> = { wasi_snapshot_preview1: {} };
      for (const imp of WA.Module.imports(mod)) {
        const fn = imp.module === "wasi_snapshot_preview1" ? wasi[imp.name] : undefined;
        if (!fn) throw new Error(`unexpected import ${imp.module}.${imp.name}`);
        imports.wasi_snapshot_preview1![imp.name] = fn;
      }
      exports = new WA.Instance(mod, imports).exports as unknown as Exports;
      memory = exports.memory;
    } catch (e) {
      exports = null;
      warnOnce(`could not load ${path}: ${(e as Error).message}`);
    }
  } else warnOnce("bathys-proto.wasm was not found (build @bathysphere/plugin-cli, or set BATHYS_PROTO_WASM)");
  loaded = { path, exports };
  return exports;
}

function warnOnce(why: string): void {
  if (warned || process.env.BATHYS_PROTO_WASM === "off") return;
  warned = true;
  console.warn(`fake-host: ${why}; control characters and launch-option patterns use JavaScript's rules, which can differ from hostd's`);
}

function run(request: Record<string, unknown>): Record<string, unknown> | null {
  const ex = instance();
  if (!ex) return null;
  const input = Buffer.from(JSON.stringify(request), "utf8");
  const ptr = ex.bp_alloc(Math.max(input.length, 1));
  new Uint8Array(ex.memory.buffer, ptr, input.length).set(input);
  const packed = ex.bp_run(ptr, input.length);
  const outPtr = Number(packed >> 32n);
  const outLen = Number(packed & 0xffffffffn);
  const text = Buffer.from(ex.memory.buffer, outPtr, outLen).toString("utf8");
  ex.bp_free(outPtr, outLen);
  const res = JSON.parse(text) as Record<string, unknown>;
  return typeof res.error === "string" ? null : res;
}

/** bathys-proto's `has_control`, or undefined without the module (or an older one). */
export function protoHasControl(s: string): boolean | undefined {
  const r = run({ op: "rules", control: [s] });
  const v = Array.isArray(r?.control) ? (r!.control as unknown[])[0] : undefined;
  return typeof v === "boolean" ? v : undefined;
}

/**
 * Does the launch-option `values` pattern match `value` as hostd checks it (`compile_values`,
 * `is_launch_value`)? `null`: the pattern does not compile; undefined: no module.
 */
export function protoPatternMatches(pattern: string, value: string): boolean | null | undefined {
  const r = run({ op: "rules", patterns: [{ pattern, value }] });
  if (!Array.isArray(r?.patterns)) return undefined;
  const v = (r!.patterns as unknown[])[0];
  return typeof v === "boolean" ? v : v === null ? null : undefined;
}

/** Is bathys-proto's module in use? */
export function protoRulesAvailable(): boolean {
  return protoHasControl("") !== undefined;
}
