#!/usr/bin/env node
// SPDX-License-Identifier: MIT
/**
 * `bathys-plugin`: the Bathysphere plugin author's tool.
 *
 *   bathys-plugin create <dir> [--template panel|game-page|hardware] [--id ..] [--name ..] [--author ..] [--description ..] [--source <https url>] [--deps auto|registry|checkout]
 *   bathys-plugin validate [dir] [--no-review] [--json] [--verbose]
 *   bathys-plugin build [dir] [--decky] [--review] [--json] [--verbose]
 *   bathys-plugin pack [dir] [--decky] [--out file.bpk] [--no-build] [--no-review] [--json] [--verbose]
 *   bathys-plugin dev [dir] [--port N] [--mode auto|native|vm] [--fixtures f.json] [--locale tag] [--renderer auto|builtin]
 *   bathys-plugin test [dir] [--mode auto|native|vm] [-- node --test options]
 *
 * Exit codes: 0 ok, 1 errors (or failed tests), 2 usage.
 */
import { realpathSync } from "node:fs";
import { relative } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { analyze } from "./analyze.js";
import { buildProject } from "./build.js";
import { createProject, TEMPLATE_VARIANTS } from "./create.js";
import { startDev } from "./dev/server.js";
import { CliError, countLine, formatBytes, formatDiagnostics, hasErrors, UsageError, type Diagnostic } from "./diagnostics.js";
import { packProject } from "./pack.js";
import { loadProject } from "./project.js";
import { runTests } from "./test-runner.js";

export const USAGE = `usage: bathys-plugin <command> [options]

commands:
  create <dir>     a new plugin project from the template
                   --template panel|game-page|hardware (default panel), --id <reverse-dns>,
                   --name <name>, --author <name>, --description <text>,
                   --source <https url> (default: the git origin remote, else a placeholder),
                   --deps auto|registry|checkout (auto: file: links to this Bathysphere
                   checkout when bathys-plugin runs from one, else version ranges)
  validate [dir]   check the manifest (bathys-proto's own rules, compiled to wasm, and the JSON
                   schema), the package files, the bundle and permissions vs host.* calls
  build [dir]      validate, then write the package directory (dist/) with the bundled main module
                   --decky: a Decky fork's frontend (src/index.tsx) with @bathysphere/decky
  pack [dir]       build, then write <id>-<version>.bpk (deterministic; read back and checked)
                   --out <file>, --no-build (pack dist/ as it is), --decky (as for build)
  dev [dir]        watch, rebuild and run the plugin in @bathysphere/fake-host with a browser
                   preview (1280x800, gamepad and keyboard), reloading on every change
                   --port <n> (default 5175), --mode auto|native|vm, --fixtures <file.json>,
                   --locale <tag>, --renderer auto|builtin
  test [dir]       build, then run the plugin's test/**/*.test.{ts,tsx,js,mjs} with node:test;
                   @bathysphere/fake-host is importable and BATHYS_PLUGIN_DIR names the build
                   --mode auto|native|vm (BATHYS_FAKE_HOST_MODE); arguments after -- go to node --test

options:
  --json           machine-readable output (validate, build, pack)
  --verbose        also show info diagnostics and low-severity review findings
  --review / --no-review   run tools/review's deterministic checks when it is available
                   (default: on for validate and pack, off for build)
  -h, --help       this help

exit codes: 0 ok, 1 errors or failed tests, 2 usage`;

function print(s: string): void {
  process.stdout.write(s.endsWith("\n") ? s : `${s}\n`);
}

function report(diags: Diagnostic[], verbose: boolean): void {
  const shown = verbose ? diags : diags.filter((d) => d.severity !== "info");
  if (shown.length) process.stderr.write(`${formatDiagnostics(shown)}\n`);
}

function reviewFlag(v: Values, dflt: boolean): boolean {
  if (v["no-review"]) return false;
  if (v.review) return true;
  return dflt;
}

const COMMON = {
  json: { type: "boolean", default: false },
  verbose: { type: "boolean", default: false },
  review: { type: "boolean" },
  "no-review": { type: "boolean" },
  help: { type: "boolean", short: "h", default: false },
} as const;

type OptionSpec = Record<string, { type: "string" | "boolean"; short?: string; default?: string | boolean }>;
type Values = Record<string, string | boolean | undefined>;

function parse(args: string[], options: OptionSpec, maxPositionals: number): { values: Values; positionals: string[] } {
  let r;
  try {
    r = parseArgs({ args, options: { ...COMMON, ...options }, allowPositionals: true, strict: true });
  } catch (e) {
    throw new UsageError(e instanceof Error ? e.message : String(e));
  }
  if (r.positionals.length > maxPositionals) throw new UsageError(`unexpected argument ${r.positionals[maxPositionals]}`);
  return { values: r.values as Values, positionals: r.positionals };
}

export async function main(argv: string[]): Promise<number> {
  const [cmd, ...rest] = argv;
  if (!cmd || cmd === "-h" || cmd === "--help" || cmd === "help") {
    print(USAGE);
    return cmd ? 0 : 2;
  }
  if (cmd === "--version" || cmd === "-v") {
    print("0.1.0");
    return 0;
  }
  switch (cmd) {
    case "create": {
      const { values, positionals } = parse(rest, { template: { type: "string", default: "panel" }, id: { type: "string" }, name: { type: "string" }, author: { type: "string" }, description: { type: "string" }, source: { type: "string" }, deps: { type: "string", default: "auto" } }, 1);
      if (values.help) return print(USAGE), 0;
      if (positionals.length !== 1) throw new UsageError("create needs a directory: bathys-plugin create <dir>");
      const t = values.template as string;
      if (!(TEMPLATE_VARIANTS as readonly string[]).includes(t)) throw new UsageError(`--template must be one of ${TEMPLATE_VARIANTS.join(", ")}`);
      const deps = values.deps as string;
      if (!["auto", "registry", "checkout"].includes(deps)) throw new UsageError("--deps must be auto, registry or checkout");
      const r = await createProject(positionals[0]!, {
        template: t as (typeof TEMPLATE_VARIANTS)[number],
        ...(values.id ? { id: values.id as string } : {}),
        ...(values.name ? { name: values.name as string } : {}),
        ...(values.author ? { author: values.author as string } : {}),
        ...(values.description ? { description: values.description as string } : {}),
        ...(values.source ? { source: values.source as string } : {}),
        deps: deps as "auto" | "registry" | "checkout",
      });
      if (values.json) return print(JSON.stringify(r, null, 2)), 0;
      const rel = relative(process.cwd(), r.dir) || ".";
      const linked =
        r.deps === "checkout"
          ? "\n\npackage.json takes @bathysphere/sdk, fake-host and plugin-cli from this Bathysphere checkout\n(file: paths), because this bathys-plugin runs from one. Switch them to version ranges before you\nsubmit to a catalog, which installs from the public registry (or create with --deps registry)."
          : "";
      print(`created ${r.name} (${r.id}) in ${rel} from the ${r.template} template (${r.files.length} files)${linked}\n\nnext:\n  cd ${rel}\n  npm install\n  npm run dev        # preview with hot reload\n  npm test\n  npm run package    # ${r.id}-0.1.0.bpk`);
      return 0;
    }
    case "validate": {
      const { values, positionals } = parse(rest, {}, 1);
      if (values.help) return print(USAGE), 0;
      const project = loadProject(positionals[0] ?? ".");
      const a = await analyze(project, { review: reviewFlag(values, true), verbose: values.verbose as boolean });
      if (values.json) {
        print(JSON.stringify({ ok: !hasErrors(a.diagnostics), diagnostics: a.diagnostics, summary: a.summary ?? null, permissions: a.permissions ?? null, permissionSource: a.permissionSource ?? null }, null, 2));
      } else {
        report(a.diagnostics, values.verbose as boolean);
        const s = a.summary;
        const label = s ? { outsideSteam: "Runs outside Steam", stableApi: "Uses Steam's stable API", mayPause: "May pause after Steam updates" }[s.robustness] : undefined;
        print(`${hasErrors(a.diagnostics) ? "invalid" : "valid"}: ${s ? `${s.name} ${s.version} (${s.id}), layers ${s.layers.join(", ") || "none"}, "${label}"` : "manifest.json"}; ${countLine(a.diagnostics)}${a.permissionSource ? ` (permissions checked by ${a.permissionSource})` : ""}`);
      }
      return hasErrors(a.diagnostics) ? 1 : 0;
    }
    case "build": {
      const { values, positionals } = parse(rest, { decky: { type: "boolean", default: false } }, 1);
      if (values.help) return print(USAGE), 0;
      const project = loadProject(positionals[0] ?? ".", { decky: values.decky as boolean });
      const r = await buildProject(project, { review: reviewFlag(values, false), verbose: values.verbose as boolean });
      if (values.json) {
        print(JSON.stringify({ ok: r.written, outDir: relative(project.root, project.outDir), sourceMap: r.sourceMap ?? null, size: r.size ?? null, diagnostics: r.diagnostics }, null, 2));
        return r.written ? 0 : 1;
      }
      report(r.diagnostics, values.verbose as boolean);
      if (!r.written || !r.size) {
        print(`build failed: ${countLine(r.diagnostics)}`);
        return 1;
      }
      const z = r.size;
      const lines = [`built ${relative(process.cwd(), project.outDir) || "."}/ (${z.files} files, ${formatBytes(z.packageBytes)}); source map in ${r.sourceMap}`, `  ${z.main.path}  ${formatBytes(z.main.bytes)} (${formatBytes(z.main.gzipBytes)} gzipped): your code ${formatBytes(z.ownBytes)}, dependencies ${formatBytes(z.dependencyBytes)}`];
      for (const i of z.inputs) lines.push(`    ${formatBytes(i.bytes).padStart(10)}  ${i.path}`);
      if (z.assetsBytes) lines.push(`  assets/  ${formatBytes(z.assetsBytes)} of 20 MiB`);
      lines.push(countLine(r.diagnostics));
      print(lines.join("\n"));
      return 0;
    }
    case "pack": {
      const { values, positionals } = parse(rest, { out: { type: "string" }, "no-build": { type: "boolean", default: false }, decky: { type: "boolean", default: false } }, 1);
      if (values.help) return print(USAGE), 0;
      const project = loadProject(positionals[0] ?? ".", { decky: values.decky as boolean });
      const r = await packProject(project, {
        review: reviewFlag(values, true),
        noBuild: values["no-build"] as boolean,
        verbose: values.verbose as boolean,
        ...(values.out ? { out: values.out as string } : {}),
      });
      if (values.json) {
        print(JSON.stringify({ ok: !!r.out, out: r.out ?? null, bytes: r.bytes ?? null, sha256: r.sha256 ?? null, files: r.files ?? null, permissionSource: r.permissionSource ?? null, diagnostics: r.diagnostics }, null, 2));
        return r.out ? 0 : 1;
      }
      report(r.diagnostics, values.verbose as boolean);
      if (!r.out) {
        print(`pack failed: ${countLine(r.diagnostics)}`);
        return 1;
      }
      print(`packed ${relative(process.cwd(), r.out)} (${formatBytes(r.bytes!)}, ${r.files!.length} entries)\nsha256 ${r.sha256}\n${countLine(r.diagnostics)}${r.permissionSource ? `; permissions checked by ${r.permissionSource}` : ""}`);
      return 0;
    }
    case "dev": {
      const { values, positionals } = parse(rest, { port: { type: "string", default: "5175" }, mode: { type: "string", default: "auto" }, fixtures: { type: "string" }, locale: { type: "string" }, renderer: { type: "string", default: "auto" } }, 1);
      if (values.help) return print(USAGE), 0;
      const port = Number(values.port);
      if (!Number.isInteger(port) || port < 0 || port > 65535) throw new UsageError("--port must be a port number");
      const mode = values.mode as string;
      if (!["auto", "native", "vm"].includes(mode)) throw new UsageError("--mode must be auto, native or vm");
      if (values.renderer !== "auto" && values.renderer !== "builtin") throw new UsageError("--renderer must be auto or builtin");
      const project = loadProject(positionals[0] ?? ".");
      const dev = await startDev(project, {
        port,
        portExplicit: rest.some((a) => a === "--port" || a.startsWith("--port=")),
        mode: mode as "auto" | "native" | "vm",
        renderer: values.renderer as "auto" | "builtin",
        log: (line) => process.stdout.write(`${line}\n`),
        ...(values.fixtures ? { fixtures: values.fixtures as string } : {}),
        ...(values.locale ? { locale: values.locale as string } : {}),
      });
      await new Promise<void>((done) => {
        process.once("SIGINT", done);
        process.once("SIGTERM", done);
      });
      await dev.close();
      return 0;
    }
    case "test": {
      const dash = rest.indexOf("--");
      const own = dash >= 0 ? rest.slice(0, dash) : rest;
      const passthrough = dash >= 0 ? rest.slice(dash + 1) : [];
      const { values, positionals } = parse(own, { mode: { type: "string" } }, 1);
      if (values.help) return print(USAGE), 0;
      const mode = values.mode as string | undefined;
      if (mode !== undefined && !["auto", "native", "vm"].includes(mode)) throw new UsageError("--mode must be auto, native or vm");
      const project = loadProject(positionals[0] ?? ".");
      const r = await runTests(project, { args: passthrough, ...(mode ? { mode: mode as "auto" | "native" | "vm" } : {}), verbose: values.verbose as boolean });
      if (r.diagnostics.length) report(r.diagnostics, values.verbose as boolean);
      return r.exitCode;
    }
    default:
      throw new UsageError(`unknown command ${cmd}\n\n${USAGE}`);
  }
}

function isMain(): boolean {
  try {
    return !!process.argv[1] && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url));
  } catch {
    return false;
  }
}

/** Runs `main(argv)`, prints a CliError's diagnostics and message, and exits with the code. */
export function run(argv: string[]): Promise<never> {
  return main(argv).then(
    (code) => process.exit(code),
    (e: unknown) => {
      if (e instanceof CliError) {
        if (e.diagnostics.length) process.stderr.write(`${formatDiagnostics(e.diagnostics)}\n`);
        process.stderr.write(`bathys-plugin: ${e.message}\n`);
        process.exit(e.exitCode);
      }
      process.stderr.write(`bathys-plugin: ${e instanceof Error ? (e.stack ?? e.message) : String(e)}\n`);
      process.exit(1);
    },
  );
}

// `node dist/cli.js …` (the package's bin, bin/bathys-plugin.js, calls run() itself).
if (isMain()) void run(process.argv.slice(2));
