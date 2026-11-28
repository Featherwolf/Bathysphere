#!/usr/bin/env node
// SPDX-License-Identifier: MIT
/**
 * `bathys-fake-host <plugin-dir>`: the dev loop behind `bathys-plugin dev`. Runs a built plugin
 * (`manifest.json` + its `main`) in a FakeHost and opens the preview page; with `--watch` the
 * plugin is restarted when files in the directory change (rebuild it with your own watcher).
 *
 *   bathys-fake-host dist/ [--mode auto|native|vm] [--port 5175] [--fixtures fixtures.json]
 *                          [--renderer auto|builtin] [--watch] [--locale en]
 */
import { readFileSync, watch } from "node:fs";
import { resolve } from "node:path";
import { parseArgs } from "node:util";
import { FakeHost } from "../host.js";
import type { Fixtures } from "../fixtures.js";
import type { Mode } from "../transport/types.js";
import { startPreview } from "./preview.js";

const USAGE = "usage: bathys-fake-host <plugin-dir> [--mode auto|native|vm] [--port N] [--fixtures file.json] [--renderer auto|builtin] [--watch] [--locale tag]";

async function main(argv: string[]): Promise<number> {
  const { values, positionals } = parseArgs({
    args: argv,
    allowPositionals: true,
    options: {
      mode: { type: "string", default: "auto" },
      port: { type: "string", default: "5175" },
      fixtures: { type: "string" },
      renderer: { type: "string", default: "auto" },
      watch: { type: "boolean", default: false },
      locale: { type: "string" },
      help: { type: "boolean", short: "h", default: false },
    },
  });
  if (values.help || positionals.length !== 1) {
    process.stderr.write(USAGE + "\n");
    return values.help ? 0 : 2;
  }
  const mode = values.mode as Mode | "auto";
  if (!["auto", "native", "vm"].includes(mode)) throw new Error(`--mode must be auto, native or vm`);
  if (values.renderer !== "auto" && values.renderer !== "builtin") throw new Error(`--renderer must be auto or builtin`);
  const port = Number(values.port);
  if (!Number.isInteger(port) || port < 0 || port > 65535) throw new Error(`--port must be a port number`);
  const pluginDir = resolve(positionals[0]!);
  const fixtures = values.fixtures ? (JSON.parse(readFileSync(values.fixtures, "utf8")) as Fixtures) : undefined;

  const host = await FakeHost.start({
    pluginDir,
    mode,
    unscriptedDialogs: "wait",
    echoLogs: true,
    ...(fixtures ? { fixtures } : {}),
    ...(values.locale ? { locale: values.locale } : {}),
  });
  const preview = await startPreview(host, { port, renderer: values.renderer });
  process.stdout.write(`${host.manifest.name} (${host.manifest.id}) in ${host.mode} mode\npreview: ${preview.url} (${preview.renderer === "renderer" ? "@bathysphere/renderer" : "built-in fallback renderer"})\n`);

  let timer: NodeJS.Timeout | undefined;
  const watcher = values.watch
    ? watch(pluginDir, { recursive: true }, () => {
        clearTimeout(timer);
        timer = setTimeout(() => {
          process.stdout.write("change detected: restarting the plugin\n");
          host.restart().catch((e: unknown) => process.stderr.write(`restart failed: ${e instanceof Error ? e.message : String(e)}\n`));
        }, 200);
      })
    : undefined;

  await new Promise<void>((done) => {
    process.once("SIGINT", done);
    process.once("SIGTERM", done);
  });
  watcher?.close();
  await preview.close();
  await host.stop();
  return 0;
}

main(process.argv.slice(2)).then(
  (code) => process.exit(code),
  (e: unknown) => {
    process.stderr.write(`bathys-fake-host: ${e instanceof Error ? e.message : String(e)}\n`);
    process.exit(1);
  },
);
