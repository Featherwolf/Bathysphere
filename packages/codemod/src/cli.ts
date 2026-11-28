#!/usr/bin/env node
// SPDX-License-Identifier: MIT
/**
 * bathys-codemod <decky-plugin-dir> [--out <dir>] [--id <reverse-dns>] [--name <name>] [--qam]
 *                [--check] [--mode vm|native|auto] [--stub-missing-deps] [--force] [--deps auto|registry|checkout] [--json]
 *
 * Exit codes: 0 converted (and, with --check, it validates, builds and renders), 1 conversion or
 * check failed, 2 usage.
 */
import { basename, dirname, join, resolve } from "node:path";
import { checkOutput } from "./check.js";
import { convert, REPORT_MD } from "./convert.js";
import { groupConstructs } from "./report.js";

const USAGE = `usage: bathys-codemod <decky-plugin-dir> [options]

Converts a Decky Loader plugin (plugin.json, package.json, src/, main.py) into a Bathysphere plugin
project and writes a porting report (BATHYSPHERE-PORT.md, bathysphere-port.json) into it. The Decky
plugin is only read.

options:
  --out <dir>           where to write the project (default: <decky-plugin-dir>-bathysphere)
  --id <reverse-dns>    the manifest id (default: from the repository URL, else plugin.json)
  --name <name>         the manifest name (default: plugin.json name)
  --qam                 also contribute a Quick Access tab (L3) with the panel's content
  --check               validate and build the result with bathys-plugin and render every panel in
                        @bathysphere/fake-host; the results go into the report
  --mode vm|native|auto fake-host mode for --check (default vm)
  --stub-missing-deps   stub npm packages that are not installed (so it builds before npm install)
  --force               replace an earlier bathys-codemod output at --out
  --deps auto|registry|checkout
                        how package.json names @bathysphere/sdk, fake-host and plugin-cli:
                        version ranges, or file: paths to the Bathysphere checkout this tool
                        runs from (auto, the default: file: paths when it runs from one)
  --json                print the result as JSON
  -h, --help            this help

exit codes: 0 ok, 1 conversion or check failed, 2 usage`;

interface Args {
  input?: string;
  out?: string;
  id?: string;
  name?: string;
  qam: boolean;
  check: boolean;
  mode: "vm" | "native" | "auto";
  stub: boolean;
  force: boolean;
  json: boolean;
  deps: "auto" | "registry" | "checkout";
}

function parse(argv: string[]): Args | string {
  const a: Args = { qam: false, check: false, mode: "vm", stub: false, force: false, json: false, deps: "auto" };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i]!;
    const value = (): string | undefined => {
      const v = argv[++i];
      return v === undefined || v.startsWith("--") ? undefined : v;
    };
    switch (arg) {
      case "-h":
      case "--help":
        return "help";
      case "--out":
      case "-o": {
        const v = value();
        if (!v) return `${arg} needs a directory`;
        a.out = v;
        break;
      }
      case "--id": {
        const v = value();
        if (!v) return "--id needs a value";
        a.id = v;
        break;
      }
      case "--name": {
        const v = value();
        if (!v) return "--name needs a value";
        a.name = v;
        break;
      }
      case "--mode": {
        const v = value();
        if (v !== "vm" && v !== "native" && v !== "auto") return "--mode is vm, native or auto";
        a.mode = v;
        break;
      }
      case "--deps": {
        const v = value();
        if (v !== "auto" && v !== "registry" && v !== "checkout") return "--deps is auto, registry or checkout";
        a.deps = v;
        break;
      }
      case "--qam":
        a.qam = true;
        break;
      case "--check":
        a.check = true;
        break;
      case "--stub-missing-deps":
        a.stub = true;
        break;
      case "--force":
        a.force = true;
        break;
      case "--json":
        a.json = true;
        break;
      default:
        if (arg.startsWith("-")) return `unknown option ${arg}`;
        if (a.input) return `unexpected argument ${arg}`;
        a.input = arg;
    }
  }
  if (!a.input) return "missing <decky-plugin-dir>";
  return a;
}

async function main(): Promise<number> {
  const args = parse(process.argv.slice(2));
  if (args === "help") {
    console.log(USAGE);
    return 0;
  }
  if (typeof args === "string") {
    console.error(`bathys-codemod: ${args}\n\n${USAGE}`);
    return 2;
  }
  const input = resolve(args.input!);
  const out = resolve(args.out ?? join(dirname(input), `${basename(input)}-bathysphere`));
  let result;
  try {
    result = await convert({
      input,
      output: out,
      ...(args.id ? { id: args.id } : {}),
      ...(args.name ? { name: args.name } : {}),
      qam: args.qam,
      force: args.force,
      stubMissingDeps: args.stub,
      inputName: basename(input),
      deps: args.deps,
    });
  } catch (e) {
    console.error(`bathys-codemod: ${e instanceof Error ? e.message : String(e)}`);
    return 1;
  }
  let ok = result.collector.failures.length === 0;
  let check;
  if (args.check) {
    check = await checkOutput(out, args.mode);
    result.addCheck(check.results);
    ok = ok && check.results.every((r) => r.ok);
  }
  if (args.json) {
    console.log(
      JSON.stringify(
        {
          ok,
          output: out,
          id: result.manifest.id,
          permissions: result.manifest.permissions,
          constructs: groupConstructs(result.collector.constructs).reduce((n, g) => n + g.count, 0),
          todos: result.todos,
          deps: result.deps,
          failures: result.collector.failures,
          ...(check ? { check: check.results } : {}),
        },
        null,
        2,
      ),
    );
  } else {
    const groups = groupConstructs(result.collector.constructs);
    const total = groups.reduce((n, g) => n + g.count, 0);
    console.log(`converted ${basename(input)} → ${out}`);
    console.log(`  ${result.manifest.name} (${result.manifest.id} ${result.manifest.version}), permissions: ${(result.manifest.permissions as string[]).join(", ") || "none"}`);
    console.log(`  ${total} constructs (${groups.length} kinds), ${result.python.methods.length} Python backend methods, ${result.todos} TODO items`);
    for (const f of result.collector.failures) console.log(`  could not convert ${f.file}: ${f.error}`);
    if (check) for (const c of check.results) console.log(`  ${c.step}: ${c.ok ? "ok" : "FAILED"}: ${c.detail}`);
    if (result.deps === "checkout") console.log("  package.json takes @bathysphere/sdk, fake-host and plugin-cli from this Bathysphere checkout (file: paths); switch them to version ranges before you submit to a catalog");
    console.log(`  read ${join(out, REPORT_MD)} next`);
  }
  return ok ? 0 : 1;
}

main().then(
  (code) => {
    process.exitCode = code;
  },
  (e) => {
    console.error(e);
    process.exitCode = 1;
  },
);
