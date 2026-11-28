// SPDX-License-Identifier: MIT
// Runs runtime.wasm under Node's WASI preview1 with the plugin directory preopened at /plugin,
// as a stand-in for `bathys-sandbox` (wasmtime) in the runtime's wasm smoke tests (tests/wasm.rs).
// stdin/stdout/stderr are this process's; the exit code is the module's.
//
// Usage: node --no-warnings wasm-host.mjs <runtime.wasm> <plugin dir>
import { readFileSync } from "node:fs";
import { WASI } from "node:wasi";

const [wasmPath, pluginDir] = process.argv.slice(2);
const wasi = new WASI({
  version: "preview1",
  args: ["bathys-runtime", "--plugin-dir", "/plugin"],
  env: {},
  preopens: { "/plugin": pluginDir },
  returnOnExit: true,
});
const module = await WebAssembly.compile(readFileSync(wasmPath));
const instance = await WebAssembly.instantiate(module, wasi.getImportObject());
let code;
try {
  code = wasi.start(instance);
} catch (e) {
  // A trap (stack overflow, unreachable): report it the way bathys-sandbox does.
  process.stderr.write(`BATHYS-TRAP ${e && e.message ? e.message : String(e)}\n`);
  code = 70;
}
// Linear memory at exit (the high-water mark: wasm memory never shrinks), for the test reports.
process.stderr.write(`wasm linear memory: ${instance.exports.memory.buffer.byteLength} bytes\n`);
process.exitCode = code;
