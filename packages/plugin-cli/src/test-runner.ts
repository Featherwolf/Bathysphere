// SPDX-License-Identifier: MIT
/**
 * `bathys-plugin test`: builds the plugin, then runs its own `node:test` files with
 * `@bathysphere/fake-host` importable.
 *
 * Test files are `test/**` and `src/**` files named `*.test.{ts,tsx,mts,js,jsx,mjs}`. Each is
 * bundled with esbuild into `.bathys/test/` (TypeScript and JSX through `@bathysphere/sdk`),
 * keeping packages external; `@bathysphere/fake-host` and `@bathysphere/sdk` come from the project
 * when it installs them, else from this CLI's own dependencies. Then
 * `node --test --enable-source-maps` runs them in the project directory with:
 *
 * - `BATHYS_PLUGIN_DIR`: the freshly built package directory (`FakeHost.start({ pluginDir })`);
 * - `BATHYS_PLUGIN_ROOT`: the project directory;
 * - `BATHYS_FAKE_HOST_MODE`: `--mode`, when given (`FakeHost.start({ mode })`);
 * - `BATHYS_FAKE_HOST_STRICT=1` (unless already set): fake-host's strict mode, in which an event
 *   listener the SDK left out of `events.subscribe` (missing permission) fails the test.
 */
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, rmSync, statSync } from "node:fs";
import { createRequire } from "node:module";
import { join, relative } from "node:path";
import { pathToFileURL } from "node:url";
import { build, type BuildFailure, type Plugin } from "esbuild";
import { buildProject } from "./build.js";
import type { Diagnostic } from "./diagnostics.js";
import type { Project } from "./project.js";

export interface TestOptions {
  /** Extra arguments for `node --test`. */
  args?: string[];
  mode?: "auto" | "native" | "vm";
  verbose?: boolean;
  /** Where test output goes (default: inherited). */
  stdio?: "inherit" | "pipe";
}

export interface TestResult {
  exitCode: number;
  diagnostics: Diagnostic[];
  files: string[];
  stdout?: string;
  stderr?: string;
}

const TEST_RE = /\.test\.(tsx?|mts|jsx?|mjs)$/;
const PROVIDED = /^@bathysphere\/(fake-host|sdk)(\/.*)?$/;

export function findTestFiles(project: Project): string[] {
  const out: string[] = [];
  const visit = (dir: string) => {
    if (!existsSync(dir)) return;
    for (const name of readdirSync(dir).sort()) {
      if (name.startsWith(".") || name === "node_modules") continue;
      const p = join(dir, name);
      if (p === project.outDir || p === project.workDir) continue;
      if (statSync(p).isDirectory()) visit(p);
      else if (TEST_RE.test(name)) out.push(p);
    }
  };
  visit(join(project.root, "test"));
  visit(join(project.root, "src"));
  return out;
}

/**
 * Keeps every package import external (Node resolves it from the project at run time), except
 * that `@bathysphere/fake-host` and `@bathysphere/sdk` resolve to this CLI's own copies when the
 * project does not install them.
 */
function packagesExternal(): Plugin {
  return {
    name: "bathysphere-test-packages",
    setup(b) {
      b.onResolve({ filter: /^[^./]/ }, async (args) => {
        if (args.pluginData?.bathysSkip || args.kind === "entry-point") return undefined;
        if (PROVIDED.test(args.path)) {
          const r = await b.resolve(args.path, { kind: args.kind, resolveDir: args.resolveDir, importer: args.importer, pluginData: { bathysSkip: true } });
          if (r.errors.length === 0) return { path: args.path, external: true };
          try {
            return { path: pathToFileURL(createRequire(import.meta.url).resolve(args.path)).href, external: true };
          } catch {
            return { path: args.path, external: true };
          }
        }
        return { path: args.path, external: true };
      });
    },
  };
}

export async function runTests(project: Project, opts: TestOptions = {}): Promise<TestResult> {
  const built = await buildProject(project, { review: false, ...(opts.verbose !== undefined ? { verbose: opts.verbose } : {}) });
  const diagnostics = built.diagnostics;
  if (!built.written) return { exitCode: 1, diagnostics, files: [] };
  const files = findTestFiles(project);
  if (files.length === 0) {
    diagnostics.push({ severity: "warning", code: "test.none", message: "no test files (test/**/*.test.ts and the like); nothing to run" });
    return { exitCode: 0, diagnostics, files: [] };
  }
  const outDir = join(project.workDir, "test");
  rmSync(outDir, { recursive: true, force: true });
  mkdirSync(outDir, { recursive: true });
  try {
    await build({
      entryPoints: Object.fromEntries(files.map((f) => [relative(project.root, f).replace(/\.(tsx?|mts|jsx?|mjs)$/, "").split(/[\\/]/).join("__"), f])),
      absWorkingDir: project.root,
      outdir: outDir,
      outExtension: { ".js": ".mjs" },
      bundle: true,
      format: "esm",
      platform: "node",
      target: "node22",
      jsx: "automatic",
      jsxImportSource: "@bathysphere/sdk",
      sourcemap: "inline",
      logLevel: "silent",
      plugins: [packagesExternal()],
    });
  } catch (e) {
    for (const m of (e as BuildFailure).errors ?? []) {
      diagnostics.push({ severity: "error", code: "test.build", message: m.text, ...(m.location ? { file: m.location.file, line: m.location.line, column: m.location.column + 1 } : {}) });
    }
    if (!(e as BuildFailure).errors) diagnostics.push({ severity: "error", code: "test.build", message: e instanceof Error ? e.message : String(e) });
    return { exitCode: 1, diagnostics, files };
  }
  const bundles = readdirSync(outDir).filter((f) => f.endsWith(".mjs")).sort().map((f) => join(outDir, f));
  const args = ["--enable-source-maps", "--test"];
  if (!(opts.args ?? []).some((a) => a.startsWith("--test-reporter"))) args.push("--test-reporter=spec");
  args.push(...(opts.args ?? []), ...bundles);
  const env: NodeJS.ProcessEnv = { ...process.env, BATHYS_PLUGIN_DIR: project.outDir, BATHYS_PLUGIN_ROOT: project.root };
  // Run as a top-level test run even when started from inside another node:test run (which would
  // otherwise make the child report to it in its internal format).
  delete env.NODE_TEST_CONTEXT;
  if (opts.mode) env.BATHYS_FAKE_HOST_MODE = opts.mode;
  // fake-host's strict mode: an event listener the SDK left out of events.subscribe fails the test.
  env.BATHYS_FAKE_HOST_STRICT ??= "1";
  const pipe = opts.stdio === "pipe";
  return new Promise((resolve) => {
    const child = spawn(process.execPath, args, { cwd: project.root, env, stdio: pipe ? ["ignore", "pipe", "pipe"] : "inherit" });
    const out: Buffer[] = [];
    const err: Buffer[] = [];
    child.stdout?.on("data", (c: Buffer) => out.push(c));
    child.stderr?.on("data", (c: Buffer) => err.push(c));
    child.on("close", (code, signal) => {
      resolve({
        exitCode: code ?? (signal ? 1 : 0),
        diagnostics,
        files: files.map((f) => relative(project.root, f)),
        ...(pipe ? { stdout: Buffer.concat(out).toString("utf8"), stderr: Buffer.concat(err).toString("utf8") } : {}),
      });
    });
  });
}
