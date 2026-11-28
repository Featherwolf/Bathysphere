// SPDX-License-Identifier: MIT
// bathys-codemod's command line: usage, where it refuses to write, --force, --json and --check.
import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { test } from "node:test";
import { codemod, FIXTURES, PKG, REPO, run, treeDigest, workDir } from "./helpers";

const input = join(FIXTURES, "mini-decky");

test("usage errors exit 2, --help exits 0", () => {
  assert.equal(codemod([]).status, 2);
  assert.match(codemod([]).stderr, /missing <decky-plugin-dir>/);
  assert.equal(codemod(["--bogus", input]).status, 2);
  assert.equal(codemod(["--mode", "x", input]).status, 2);
  const h = codemod(["--help"]);
  assert.equal(h.status, 0);
  assert.match(h.stdout, /usage: bathys-codemod <decky-plugin-dir>/);
});

test("refuses to write inside the input, or over a directory that is not its own output", () => {
  const before = treeDigest(input);
  const inside = codemod([input, "--out", join(input, "out")]);
  assert.equal(inside.status, 1);
  assert.match(inside.stderr, /must not be inside the Decky plugin directory/);
  const other = workDir("cli-other");
  mkdirSync(other, { recursive: true });
  writeFileSync(join(other, "precious.txt"), "keep me");
  const r = codemod([input, "--out", other, "--force"]);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /not a bathys-codemod output/);
  assert.equal(readFileSync(join(other, "precious.txt"), "utf8"), "keep me");
  assert.equal(treeDigest(input), before);
});

test("--json, then --force replaces an earlier output", () => {
  const out = workDir("cli-json");
  const r = codemod([input, "--out", out, "--json", "--stub-missing-deps", "--id", "org.example.mini"]);
  assert.equal(r.status, 0, r.stderr);
  assert.equal(r.json.ok, true);
  assert.equal(r.json.id, "org.example.mini");
  assert.ok(r.json.constructs > 50);
  assert.ok(existsSync(join(out, "BATHYSPHERE-PORT.md")));
  const again = codemod([input, "--out", out]);
  assert.equal(again.status, 1, "an existing output needs --force");
  writeFileSync(join(out, "stale.txt"), "from the old output");
  const forced = codemod([input, "--out", out, "--force", "--stub-missing-deps", "--qam"]);
  assert.equal(forced.status, 0, forced.stderr);
  assert.equal(existsSync(join(out, "stale.txt")), false);
  const m = JSON.parse(readFileSync(join(out, "manifest.json"), "utf8"));
  assert.deepEqual(m.contributes.quickAccessTabs.map((t: { id: string }) => t.id), ["qam"]);
  assert.match(readFileSync(join(out, "src", "main.tsx"), "utf8"), /quickAccessTabs: \{/);
});

test("--check validates, builds and renders, and puts the result into the report", () => {
  const out = workDir("cli-check");
  const r = codemod([input, "--out", out, "--check", "--stub-missing-deps"]);
  assert.equal(r.status, 0, `${r.stdout}\n${r.stderr}`);
  assert.match(r.stdout, /validate: ok/);
  assert.match(r.stdout, /build: ok/);
  assert.match(r.stdout, /render: ok: panel main: \d+ nodes, panel mini-page: \d+ nodes/);
  const report = readFileSync(join(out, "BATHYSPHERE-PORT.md"), "utf8");
  assert.match(report, /\| render \| ok: panel main/);
  const json = JSON.parse(readFileSync(join(out, "bathysphere-port.json"), "utf8"));
  assert.deepEqual(json.check.map((c: { step: string; ok: boolean }) => [c.step, c.ok]), [["validate", true], ["build", true], ["render", true]]);
});

test("without --stub-missing-deps an uninstalled npm import is kept and listed in package.json", () => {
  const out = workDir("cli-deps");
  const r = codemod([input, "--out", out]);
  assert.equal(r.status, 0, r.stderr);
  assert.match(readFileSync(join(out, "src", "ported", "index.tsx"), "utf8"), /import pad from "left-pad-not-installed";/);
  const pkg = JSON.parse(readFileSync(join(out, "package.json"), "utf8"));
  assert.equal(pkg.dependencies["left-pad-not-installed"], "^1.0.0");
  assert.equal(pkg.author, "Featherwolf");
  // This tool runs from the repository, so the Bathysphere packages are linked from it.
  assert.equal(pkg.dependencies["@bathysphere/sdk"], `file:${relative(out, join(REPO, "packages", "sdk"))}`);
});

test("--deps: file: links to this checkout by default (the packages are not on npm), version ranges with registry", () => {
  // Found by hand: `npm install` in a converted project failed with E404 for @bathysphere/*.
  const out = workDir("cli-deps-modes");
  const r = codemod([input, "--out", out, "--stub-missing-deps", "--json"]);
  assert.equal(r.status, 0, r.stderr);
  assert.equal(r.json.deps, "checkout");
  const pkg = JSON.parse(readFileSync(join(out, "package.json"), "utf8"));
  const specs = [pkg.dependencies["@bathysphere/sdk"], pkg.devDependencies["@bathysphere/fake-host"], pkg.devDependencies["@bathysphere/plugin-cli"]];
  assert.deepEqual(
    specs.map((s: string) => resolve(out, s.replace(/^file:/, ""))),
    ["sdk", "fake-host", "plugin-cli"].map((d) => realpathSync(join(REPO, "packages", d))),
  );
  const human = codemod([input, "--out", out, "--stub-missing-deps", "--force"]);
  assert.match(human.stdout, /from this Bathysphere checkout \(file: paths\)/);
  const reg = codemod([input, "--out", out, "--stub-missing-deps", "--force", "--deps", "registry", "--json"]);
  assert.equal(reg.status, 0, reg.stderr);
  assert.equal(reg.json.deps, "registry");
  const rp = JSON.parse(readFileSync(join(out, "package.json"), "utf8"));
  assert.deepEqual([rp.dependencies["@bathysphere/sdk"], rp.devDependencies["@bathysphere/fake-host"], rp.devDependencies["@bathysphere/plugin-cli"]], ["^0.1.0", "^0.1.0", "^0.1.0"]);
  assert.equal(codemod([input, "--out", out, "--deps", "nope"]).status, 2);
});

test("the bin launcher runs dist/cli.js, and in an unbuilt checkout builds the SDK and the codemod first", () => {
  // Found by hand: after `npm ci` on a clean checkout there was no bathys-codemod to run.
  const bin = join(PKG, "bin", "bathys-codemod.js");
  const h = run(process.execPath, [bin, "--help"]);
  assert.equal(h.status, 0);
  assert.match(h.stdout, /usage: bathys-codemod <decky-plugin-dir>/);
  // A fake checkout whose packages are not built yet: the stubs record the order they ran in.
  const t = workDir("cli-launcher");
  const order = join(t, "order.txt");
  const stub = (dir: string, marker: string, body: string) =>
    `import { appendFileSync, mkdirSync, writeFileSync } from "node:fs";\nappendFileSync(${JSON.stringify(order)}, ${JSON.stringify(`${dir}\n`)});\nmkdirSync("dist", { recursive: true });\nwriteFileSync(${JSON.stringify(marker)}, ${JSON.stringify(body)});\n`;
  const files: Record<string, string> = {
    "packages/sdk/scripts/build.mjs": stub("sdk", "dist/index.js", "export {};\n"),
    "packages/codemod/scripts/build.mjs": stub("codemod", "dist/cli.js", "process.stdout.write(JSON.stringify(process.argv.slice(2)));\n"),
    "packages/codemod/src/cli.ts": "\n",
    "packages/codemod/bin/bathys-codemod.js": readFileSync(bin, "utf8"),
  };
  for (const [p, text] of Object.entries(files)) {
    mkdirSync(dirname(join(t, p)), { recursive: true });
    writeFileSync(join(t, p), text);
  }
  const r = run(process.execPath, [join(t, "packages", "codemod", "bin", "bathys-codemod.js"), "x", "--json"], t);
  assert.equal(r.status, 0, r.stderr);
  assert.equal(r.stdout, '["x","--json"]');
  assert.match(r.stderr, /building @bathysphere\/sdk, @bathysphere\/codemod first/);
  assert.equal(readFileSync(order, "utf8"), "sdk\ncodemod\n");
});
