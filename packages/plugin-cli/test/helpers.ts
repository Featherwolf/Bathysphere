// SPDX-License-Identifier: MIT
/** Shared helpers for the plugin-cli tests: temporary projects, paths, optional tools. */
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { locateRuntime } from "@bathysphere/fake-host";

/** packages/plugin-cli (this file is .test-out/<name>.test.mjs once bundled). */
export const PKG = join(dirname(fileURLToPath(import.meta.url)), "..");
export const REPO = join(PKG, "..", "..");
export const FIXTURES = join(REPO, "schemas", "fixtures");
export const CLI = join(PKG, "dist", "cli.js");

export function tmp(prefix = "bathys-plugin-cli-test-"): { dir: string; cleanup: () => void } {
  const dir = mkdtempSync(join(tmpdir(), prefix));
  return { dir, cleanup: () => rmSync(dir, { recursive: true, force: true }) };
}

export type Files = Record<string, string | Uint8Array>;

export function writeFiles(dir: string, files: Files): void {
  for (const [p, data] of Object.entries(files)) {
    const to = join(dir, p);
    mkdirSync(dirname(to), { recursive: true });
    writeFileSync(to, data);
  }
}

export function manifest(over: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    manifestVersion: 1,
    id: "io.github.tester.fixture",
    name: "Fixture",
    version: "1.2.3",
    description: "A test plugin.",
    authors: ["tester"],
    license: "MIT",
    api: "^1.1",
    contributes: { panels: [{ id: "main", title: "Fixture" }] },
    ...over,
  };
}

/** A tiny valid PNG (1x1, RGBA). */
export const PNG = Buffer.from("89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d4944415478da63f8cfc0f01f00050001ff56c72f0d0000000049454e44ae426082", "hex");

/** Plain JavaScript that talks to the bridge directly: no SDK, so its bundle depends on nothing installed. */
export const BRIDGE_MAIN = `// a plugin without the SDK
const b = globalThis.__bathys;
b.onInvoke(async (method, params) => {
  if (method === "render") return { type: "panel", title: "Fixture", children: [{ type: "text", text: "hello" }] };
  return {};
});
`;

/** An SDK plugin with one panel and one button that stores a value. */
export const SDK_MAIN = `import { definePlugin, host, Panel, Button, Text } from "@bathysphere/sdk";
let n = 0;
export default definePlugin({
  panels: {
    main: () => (
      <Panel title="Fixture">
        <Text text={"Count " + n} />
        <Button label="Add" onClick={async () => { n++; await host.storage.set("n", n); }} />
      </Panel>
    ),
  },
});
`;

/** A project in a fresh temporary directory (outside the repository). */
export function project(files: Files, man: Record<string, unknown> | string = manifest()): { dir: string; cleanup: () => void } {
  const t = tmp();
  writeFiles(t.dir, {
    "manifest.json": typeof man === "string" ? man : `${JSON.stringify(man, null, 2)}\n`,
    "README.md": "# Fixture\n",
    LICENSE: "MIT\n",
    ...files,
  });
  return t;
}

let pw: unknown;
/** Playwright, when installed (globally on the test machines), else undefined. */
export function playwright(): typeof import("playwright") | undefined {
  if (pw !== undefined) return (pw || undefined) as typeof import("playwright") | undefined;
  try {
    pw = createRequire(join(PKG, "package.json"))("playwright");
  } catch {
    try {
      pw = createRequire("/opt/node-tools/node_modules/")("playwright");
    } catch {
      pw = false;
    }
  }
  return (pw || undefined) as typeof import("playwright") | undefined;
}

/** The native runtime, when built: fake-host's own choice (`BATHYS_RUNTIME_BIN`, else the newest build). */
export function runtimeBin(): string | undefined {
  return locateRuntime();
}

export function hasCommand(cmd: string, args = ["--version"]): boolean {
  return spawnSync(cmd, args, { stdio: "ignore" }).status === 0;
}

/** Runs the CLI; returns exit code and output. */
export function cli(args: string[], cwd: string, env: NodeJS.ProcessEnv = {}): { code: number; stdout: string; stderr: string } {
  const r = spawnSync(process.execPath, [CLI, ...args], { cwd, encoding: "utf8", env: { ...process.env, ...env }, timeout: 120_000 });
  return { code: r.status ?? -1, stdout: r.stdout, stderr: r.stderr };
}
