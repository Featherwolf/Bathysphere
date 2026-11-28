// SPDX-License-Identifier: BSD-3-Clause
// Checks the examples and the plugin template end to end with the real tools:
//
//   node examples/scripts/check.mjs                  # every example and every template variant
//   node examples/scripts/check.mjs hello-panel      # some of them ("template" = all variants)
//   node examples/scripts/check.mjs --mode vm        # fake-host modes: vm, native or both (default)
//
// For each example: `bathys-plugin validate` (tools/review too when it is available), the
// example's own tests through `bathys-plugin test` in vm and native mode (native only when
// bathys-runtime is built), `bathys-plugin pack` into a temporary directory, and tsc for src/ and
// test/. It also checks that the README's `Robustness label: "…"` line names the label validate
// computes from the manifest (SPEC §3.4). For the template: `bathys-plugin create` with each
// variant into a temporary directory inside examples/ (so the workspace's packages resolve), then
// the same steps.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const examplesDir = join(dirname(fileURLToPath(import.meta.url)), "..");
const repo = join(examplesDir, "..");
const require = createRequire(join(repo, "package.json"));
const cli = join(dirname(require.resolve("@bathysphere/plugin-cli/package.json")), "dist", "cli.js");
const tsc = require.resolve("typescript/bin/tsc");
// The newest bathys-runtime build (a stale release build may predate the protocol in SPEC §5.2).
const runtime = process.env.BATHYS_RUNTIME_BIN ?? ["release", "debug"]
  .map((p) => join(repo, "target", p, "bathys-runtime"))
  .filter((p) => existsSync(p))
  .sort((a, b) => statSync(b).mtimeMs - statSync(a).mtimeMs)[0];
if (runtime) console.log(`native mode uses ${relative(repo, runtime)}`);

const args = process.argv.slice(2);
const modeArg = args.includes("--mode") ? args[args.indexOf("--mode") + 1] : "both";
if (!["vm", "native", "both"].includes(modeArg)) usage(`--mode ${modeArg}`);
const names = args.filter((a, i) => !a.startsWith("--") && args[i - 1] !== "--mode");
const examples = readdirSync(examplesDir)
  .filter((n) => existsSync(join(examplesDir, n, "manifest.json")))
  .sort();
const targets = names.length > 0 ? names : [...examples, "template"];
for (const t of targets) if (t !== "template" && !examples.includes(t)) usage(`no example ${t} (have: ${examples.join(", ")}, template)`);

const modes = (modeArg === "both" ? ["vm", "native"] : [modeArg]).filter((m) => {
  if (m === "native" && !runtime) {
    console.log("note: bathys-runtime is not built (cargo build -p bathys-runtime); native mode skipped");
    return false;
  }
  return true;
});

function usage(msg) {
  console.error(`check.mjs: ${msg}\nusage: node examples/scripts/check.mjs [example|template ...] [--mode vm|native|both]`);
  process.exit(2);
}

const scratch = mkdtempSync(join(examplesDir, ".check-"));
const failures = [];
const env = { ...process.env, ...(runtime ? { BATHYS_RUNTIME_BIN: runtime } : {}) };

function run(label, cmd, argv, opts = {}) {
  const t0 = Date.now();
  const r = spawnSync(cmd, argv, { encoding: "utf8", env: { ...env, ...(opts.env ?? {}) }, cwd: opts.cwd ?? repo, maxBuffer: 64 * 1024 * 1024 });
  const out = `${r.stdout ?? ""}${r.stderr ?? ""}`;
  const ok = r.status === 0 && (!opts.expect || opts.expect(out));
  const secs = ((Date.now() - t0) / 1000).toFixed(1);
  const summary = opts.summary?.(out) ?? "";
  console.log(`  ${ok ? "ok  " : "FAIL"} ${label} (${secs} s)${summary ? `: ${summary}` : ""}`);
  if (!ok) {
    failures.push(label);
    console.log(out.split("\n").slice(-60).map((l) => `       ${l}`).join("\n"));
  }
  return { ok, out };
}

const testSummary = (out) => {
  const pass = /ℹ pass (\d+)/.exec(out)?.[1];
  const fail = /ℹ fail (\d+)/.exec(out)?.[1];
  return pass !== undefined ? `${pass} passed, ${fail ?? "?"} failed` : "";
};
const testsPassed = (out) => /ℹ fail 0/.test(out) && !/ℹ pass 0\b/.test(out);

const LABELS = { outsideSteam: "Runs outside Steam", stableApi: "Uses Steam's stable API", mayPause: "May pause after Steam updates" };

function checkProject(name, dir, { readmeLabel }) {
  console.log(`${name} (${relative(repo, dir)})`);
  const v = run(`${name}: validate`, process.execPath, [cli, "validate", dir, "--json"], {
    summary: (out) => {
      try {
        const j = JSON.parse(out.slice(out.indexOf("{")));
        const count = (s) => j.diagnostics.filter((d) => d.severity === s).length;
        return `${LABELS[j.summary?.robustness] ?? j.summary?.robustness}, ${count("error")} errors, ${count("warning")} warnings`;
      } catch {
        return "";
      }
    },
  });
  if (v.ok) {
    try {
      const j = JSON.parse(v.out.slice(v.out.indexOf("{")));
      for (const d of j.diagnostics.filter((x) => x.severity !== "info")) console.log(`       ${d.severity}: ${d.message} [${d.code}]`);
      if (!readmeLabel) throw undefined;
      const label = LABELS[j.summary?.robustness];
      const readme = readFileSync(join(dir, "README.md"), "utf8");
      const named = [...readme.matchAll(/Robustness label: "([^"]+)"/g)].map((m) => m[1]);
      const ok = label !== undefined && named.length > 0 && named.every((l) => l === label);
      console.log(`  ${ok ? "ok  " : "FAIL"} ${name}: README names the label "${label}"`);
      if (!ok) failures.push(`${name}: README label`);
    } catch (e) {
      if (e !== undefined) {
        failures.push(`${name}: validate --json output`);
        console.log(`       ${e}`);
      }
    }
  }
  for (const mode of modes) run(`${name}: tests, ${mode} mode`, process.execPath, [cli, "test", dir, "--mode", mode], { expect: testsPassed, summary: testSummary });
  const bpk = join(scratch, `${name.replace(/[^A-Za-z0-9.-]/g, "-")}.bpk`);
  run(`${name}: pack`, process.execPath, [cli, "pack", dir, "--out", bpk], {
    summary: () => (existsSync(bpk) ? `${statSync(bpk).size} bytes, sha256 ${createHash("sha256").update(readFileSync(bpk)).digest("hex").slice(0, 16)}…` : ""),
    expect: () => existsSync(bpk),
  });
  for (const cfg of ["tsconfig.json", "test/tsconfig.json"]) run(`${name}: tsc -p ${cfg}`, process.execPath, [tsc, "-p", join(dir, cfg)]);
}

try {
  for (const t of targets) {
    if (t !== "template") {
      checkProject(t, join(examplesDir, t), { readmeLabel: true });
      continue;
    }
    const templateDir = join(repo, "template");
    const variants = Object.keys(JSON.parse(readFileSync(join(templateDir, "template.json"), "utf8")).variants);
    for (const variant of variants) {
      const dir = join(scratch, `template-${variant}`);
      const c = run(`template/${variant}: create`, process.execPath, [cli, "create", dir, "--template", variant, "--author", "Template Check"], { env: { BATHYS_TEMPLATE_DIR: templateDir } });
      if (!c.ok) continue;
      const leftover = readdirSync(dir, { recursive: true })
        .filter((f) => !String(f).endsWith(".png") && statSync(join(dir, String(f))).isFile())
        .filter((f) => /\{\{\s*[A-Za-z]+\s*\}\}/.test(readFileSync(join(dir, String(f)), "utf8")));
      console.log(`  ${leftover.length === 0 ? "ok  " : "FAIL"} template/${variant}: every placeholder filled in${leftover.length ? `: ${leftover.join(", ")}` : ""}`);
      if (leftover.length) failures.push(`template/${variant}: placeholders`);
      checkProject(`template/${variant}`, dir, { readmeLabel: false });
    }
  }
} finally {
  rmSync(scratch, { recursive: true, force: true });
}

console.log(failures.length === 0 ? "\nall checks passed" : `\n${failures.length} failed:\n${failures.map((f) => `  ${f}`).join("\n")}`);
process.exit(failures.length === 0 ? 0 : 1);
