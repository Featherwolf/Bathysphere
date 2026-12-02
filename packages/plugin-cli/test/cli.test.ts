// SPDX-License-Identifier: MIT
// The `bathys-plugin` binary: help and usage errors, exit codes, --json output, and `test`
// (the project's own node:test files with @bathysphere/fake-host importable).
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, utimesSync } from "node:fs";
import { join } from "node:path";
import { describe, test } from "node:test";
import { findTestFiles, loadProject, runTests } from "@bathysphere/plugin-cli";
import { BRIDGE_MAIN, CLI, cli, manifest, PKG, project, SDK_MAIN, tmp, writeFiles } from "./helpers.js";

const NO_REVIEW = { BATHYS_REVIEW_CLI: "off" };

describe("bathys-plugin", () => {
  test("help, version and usage errors", () => {
    const t = tmp();
    try {
      const help = cli(["--help"], t.dir);
      assert.equal(help.code, 0);
      for (const c of ["create", "validate", "build", "pack", "dev", "test"]) assert.match(help.stdout, new RegExp(`\\n  ${c} `));
      assert.equal(cli([], t.dir).code, 2);
      assert.equal(cli(["--version"], t.dir).stdout.trim(), "0.1.0");
      const unknown = cli(["frobnicate"], t.dir);
      assert.equal(unknown.code, 2);
      assert.match(unknown.stderr, /unknown command frobnicate/);
      assert.equal(cli(["validate", "--bogus"], t.dir).code, 2);
      assert.equal(cli(["create", "x", "--template", "nope"], t.dir).code, 2);
      assert.equal(cli(["create", "x", "--deps", "nope"], t.dir).code, 2);
      assert.equal(cli(["dev", "--port", "99999"], t.dir).code, 2);
      const noProject = cli(["validate"], t.dir);
      assert.equal(noProject.code, 1);
      assert.match(noProject.stderr, /no manifest\.json/);
    } finally {
      t.cleanup();
    }
  });

  test("create, validate, build and pack from the command line", () => {
    const t = tmp();
    try {
      const c = cli(["create", "hello-world", "--author", "Cli Tester", "--template", "panel"], t.dir);
      assert.equal(c.code, 0, c.stderr);
      assert.match(c.stdout, /created Hello World \(io\.github\.clitester\.hello-world\)/);
      // This CLI runs from the repository, so the project links its packages, and says so.
      assert.match(c.stdout, /from this Bathysphere checkout\n\(file: paths\)/);
      assert.match(c.stdout, /next:\n  cd hello-world\n  npm install\n  npm run dev /);
      const dir = join(t.dir, "hello-world");
      const v = cli(["validate", "--json"], dir, NO_REVIEW);
      assert.equal(v.code, 0, v.stderr);
      const vj = JSON.parse(v.stdout);
      assert.equal(vj.ok, true);
      assert.deepEqual(vj.summary.layers, ["l1"]);
      assert.equal(vj.permissionSource, "source scan");
      const b = cli(["build", dir], t.dir, NO_REVIEW);
      assert.equal(b.code, 0, b.stderr);
      assert.match(b.stdout, /built .*dist\/ \(6 files/);
      assert.match(b.stdout, /main\.js +[\d.]+ KiB \([\d.]+ KiB gzipped\): your code [\d.]+ KiB, dependencies [\d.]+ KiB/);
      assert.match(b.stdout, /src\/main\.tsx/);
      const pk = cli(["pack", "--json"], dir, NO_REVIEW);
      assert.equal(pk.code, 0, pk.stderr);
      const pj = JSON.parse(pk.stdout);
      assert.match(pj.sha256, /^[0-9a-f]{64}$/);
      assert.ok(existsSync(join(dir, "io.github.clitester.hello-world-0.1.0.bpk")));
      const human = cli(["pack"], dir, NO_REVIEW);
      assert.match(human.stdout, new RegExp(`sha256 ${pj.sha256}`), "packing again gives the same bytes");
    } finally {
      t.cleanup();
    }
  });

  test("validate says so when tools/review is in the checkout but not built (no silent fallback)", () => {
    const p = project({ "src/main.js": BRIDGE_MAIN, "tools/review/package.json": '{"name":"@bathysphere/review"}\n' });
    try {
      const v = cli(["validate", "--json"], p.dir, { BATHYS_REVIEW_CLI: join(p.dir, "no-such-cli.js") });
      assert.equal(v.code, 0, v.stderr);
      const r = JSON.parse(v.stdout) as { diagnostics: { code: string; message: string }[]; permissionSource?: string };
      const d = r.diagnostics.find((x) => x.code === "review.unbuilt");
      assert.ok(d, JSON.stringify(r.diagnostics));
      assert.match(d.message, /npm run build -w tools\/review/);
      // Turned off on purpose: no warning.
      const off = JSON.parse(cli(["validate", "--json"], p.dir, NO_REVIEW).stdout) as { diagnostics: { code: string }[] };
      assert.ok(!off.diagnostics.some((x) => x.code === "review.unbuilt"));
    } finally {
      p.cleanup();
    }
  });

  test("validate says so when tools/review in the checkout is built from older sources (no silent stale rules)", () => {
    // Found by verification: after a rule change in tools/review/src, validate kept running the
    // old dist/ without a word, so the author was told the package passes rules that had changed.
    const stub = 'process.stdout.write(JSON.stringify({ schema: "x", findings: [], permissions: [], manifest: { valid: true, schemaChecked: false }, maxSeverity: "info" }));\n';
    const p = project({
      "src/main.js": BRIDGE_MAIN,
      "tools/review/package.json": '{"name":"@bathysphere/review"}\n',
      "tools/review/src/cli.ts": "// source\n",
      "tools/review/dist/src/cli.js": stub,
    });
    try {
      const reviewDir = join(p.dir, "tools", "review");
      const at = (rel: string, secs: number) => {
        const t = new Date(Date.now() + secs * 1000);
        utimesSync(join(reviewDir, rel), t, t);
      };
      const diags = () => {
        const v = cli(["validate", "--json"], p.dir, { BATHYS_REVIEW_CLI: join(reviewDir, "dist", "src", "cli.js") });
        assert.equal(v.code, 0, v.stderr);
        return (JSON.parse(v.stdout) as { diagnostics: { code: string; message: string }[] }).diagnostics;
      };
      at("dist/src/cli.js", 10);
      assert.ok(!diags().some((x) => x.code === "review.build-stale"), "built after its sources: no warning");
      at("src/cli.ts", 20);
      const d = diags().find((x) => x.code === "review.build-stale");
      assert.ok(d, "a source newer than the build is reported");
      assert.match(d.message, /npm run build -w tools\/review/);
      at("dist/src/cli.js", 30);
      assert.ok(!diags().some((x) => x.code === "review.build-stale"), "rebuilt: no warning");
    } finally {
      p.cleanup();
    }
  });

  test("errors exit 1 with file:line diagnostics", () => {
    const p = project({ "src/main.js": 'import fs from "node:fs";\nfs.readFileSync("x");\n' }, manifest({ id: "Bad Id" }));
    try {
      const v = cli(["validate"], p.dir, NO_REVIEW);
      assert.equal(v.code, 1);
      assert.match(v.stderr, /error manifest\.json:\d+:\d+: .* \[manifest\.pattern\]/);
      assert.match(v.stderr, /error src\/main\.js:1:\d+: "node:fs" is a Node\.js built-in module/);
      assert.match(v.stdout, /^invalid: /m);
      const b = cli(["build", "--json"], p.dir, NO_REVIEW);
      assert.equal(b.code, 1);
      assert.equal(JSON.parse(b.stdout).ok, false);
      const pk = cli(["pack"], p.dir, NO_REVIEW);
      assert.equal(pk.code, 1);
      assert.match(pk.stdout, /pack failed/);
    } finally {
      p.cleanup();
    }
  });
});

describe("the bin (bin/bathys-plugin.js)", () => {
  const BIN = join(PKG, "bin", "bathys-plugin.js");
  const run = (bin: string, args: string[], cwd: string) => {
    const r = spawnSync(process.execPath, [bin, ...args], { cwd, encoding: "utf8", env: { ...process.env, ...NO_REVIEW }, timeout: 120_000 });
    return { code: r.status ?? -1, stdout: r.stdout, stderr: r.stderr };
  };

  test("runs dist/cli.js with the same output and exit codes", () => {
    const p = project({ "src/main.js": BRIDGE_MAIN });
    try {
      assert.equal(run(BIN, ["--version"], p.dir).stdout.trim(), "0.1.0");
      assert.equal(run(BIN, ["frobnicate"], p.dir).code, 2);
      const v = run(BIN, ["validate", "--json"], p.dir);
      assert.equal(v.code, 0, v.stderr);
      assert.equal(JSON.parse(v.stdout).ok, true);
      writeFiles(p.dir, { "src/main.js": "nope (" });
      assert.equal(run(BIN, ["build"], p.dir).code, 1);
    } finally {
      p.cleanup();
    }
  });

  test("in a fresh checkout it builds the packages that are not built yet, in order, then runs", () => {
    // Found by hand: after `npm ci` on a clean checkout, `npx bathys-plugin` was a 404, because
    // npm links a bin only when its file exists and dist/ is not committed.
    const t = tmp();
    try {
      const pk = join(t.dir, "packages");
      const order = join(t.dir, "order.txt");
      const stub = (dir: string, marker: string) =>
        `import { appendFileSync, mkdirSync, writeFileSync } from "node:fs";\nappendFileSync(${JSON.stringify(order)}, "${dir}\\n");\nmkdirSync("dist", { recursive: true });\nwriteFileSync(${JSON.stringify(marker)}, ${JSON.stringify(marker === "dist/cli.js" ? 'export function run(argv) { process.stdout.write(JSON.stringify(argv)); process.exit(0); }\n' : "export {};\n")});\n`;
      writeFiles(pk, {
        "sdk/scripts/build.mjs": 'process.exit(9); // already built: must not run\n',
        "sdk/dist/index.js": "export {};\n",
        "renderer/scripts/build.mjs": stub("renderer", "dist/index.js"),
        "fake-host/scripts/build.mjs": stub("fake-host", "dist/index.js"),
        "plugin-cli/scripts/build.mjs": stub("plugin-cli", "dist/cli.js"),
        "plugin-cli/src/cli.ts": "// the source checkout\n",
        "plugin-cli/bin/bathys-plugin.js": readFileSync(BIN),
      });
      const r = run(join(pk, "plugin-cli", "bin", "bathys-plugin.js"), ["validate", "--json"], t.dir);
      assert.equal(r.code, 0, r.stderr);
      assert.equal(r.stdout, '["validate","--json"]', "stdout carries only the command's output");
      assert.match(r.stderr, /building @bathysphere\/renderer \(not built yet\), @bathysphere\/fake-host \(not built yet\), @bathysphere\/plugin-cli \(not built yet\) first/);
      assert.equal(readFileSync(order, "utf8"), "renderer\nfake-host\nplugin-cli\n");
      // Built now: the next run builds nothing.
      assert.equal(run(join(pk, "plugin-cli", "bin", "bathys-plugin.js"), ["x"], t.dir).stdout, '["x"]');
      assert.equal(readFileSync(order, "utf8"), "renderer\nfake-host\nplugin-cli\n");
      // A source change after the last build rebuilds that package and the ones after it, not the ones before.
      const later = new Date(Date.now() + 5000);
      writeFiles(pk, { "fake-host/src/host.ts": "// changed\n" });
      utimesSync(join(pk, "fake-host", "src", "host.ts"), later, later);
      const s2 = run(join(pk, "plugin-cli", "bin", "bathys-plugin.js"), ["y"], t.dir);
      assert.equal(s2.stdout, '["y"]');
      assert.match(s2.stderr, /building @bathysphere\/fake-host \(sources changed since its last build\), @bathysphere\/plugin-cli \(a package it uses was rebuilt\) first/);
      assert.equal(readFileSync(order, "utf8"), "renderer\nfake-host\nplugin-cli\nfake-host\nplugin-cli\n");
    } finally {
      t.cleanup();
    }
  });

  test("a change to bathys-proto or the validator crate rebuilds plugin-cli, so validate never runs a stale bathys-proto.wasm", () => {
    // Found by verification: after bathys-proto's admin rule changed, validate kept using the old
    // rules until someone rebuilt plugin-cli by hand, because only packages/*/src was compared.
    const t = tmp();
    try {
      const pk = join(t.dir, "packages");
      const order = join(t.dir, "order.txt");
      const stub = (dir: string, marker: string) =>
        `import { appendFileSync, mkdirSync, writeFileSync } from "node:fs";\nappendFileSync(${JSON.stringify(order)}, "${dir}\\n");\nmkdirSync("dist", { recursive: true });\nwriteFileSync(${JSON.stringify(marker)}, ${JSON.stringify(marker === "dist/cli.js" ? 'export function run(argv) { process.stdout.write(JSON.stringify(argv)); process.exit(0); }\n' : "export {};\n")});\n`;
      writeFiles(t.dir, {
        "crates/bathys-proto/src/lib.rs": "// proto\n",
        "crates/bathys-steam/plugin-callable.json": "{}\n",
      });
      writeFiles(pk, {
        "sdk/scripts/build.mjs": stub("sdk", "dist/index.js"),
        "renderer/scripts/build.mjs": stub("renderer", "dist/index.js"),
        "fake-host/scripts/build.mjs": stub("fake-host", "dist/index.js"),
        "plugin-cli/scripts/build.mjs": stub("plugin-cli", "dist/cli.js"),
        "plugin-cli/src/cli.ts": "// the source checkout\n",
        "plugin-cli/wasm/src/lib.rs": "// validator\n",
        "plugin-cli/wasm/Cargo.toml": "[package]\n",
        "plugin-cli/bin/bathys-plugin.js": readFileSync(BIN),
      });
      const bin = join(pk, "plugin-cli", "bin", "bathys-plugin.js");
      assert.equal(run(bin, ["a"], t.dir).stdout, '["a"]');
      assert.equal(readFileSync(order, "utf8"), "sdk\nrenderer\nfake-host\nplugin-cli\n");
      let n = 1;
      for (const changed of ["crates/bathys-proto/src/lib.rs", "crates/bathys-steam/plugin-callable.json", "packages/plugin-cli/wasm/src/lib.rs", "packages/plugin-cli/wasm/Cargo.toml"]) {
        const later = new Date(Date.now() + 5000 * n++);
        utimesSync(join(t.dir, changed), later, later);
        const r = run(bin, ["b"], t.dir);
        assert.equal(r.stdout, '["b"]', changed);
        assert.match(r.stderr, /building @bathysphere\/plugin-cli \(the bathys-proto validator's sources changed since its last build\) first/, changed);
        assert.ok(readFileSync(order, "utf8").endsWith("fake-host\nplugin-cli\nplugin-cli\n"), `${changed}: only plugin-cli is rebuilt`);
        writeFiles(t.dir, { "order.txt": "sdk\nrenderer\nfake-host\nplugin-cli\n" });
        // The rebuild refreshed dist/: the next run builds nothing, even when cargo kept the old module.
        const later2 = new Date(Date.now() + 5000 * n++);
        utimesSync(join(pk, "plugin-cli", "dist", "cli.js"), later2, later2);
        assert.equal(run(bin, ["c"], t.dir).stderr, "", changed);
      }
    } finally {
      t.cleanup();
    }
  });

  test("a failed first build stops with the package and the command to run; an install without dist/ says reinstall", () => {
    const t = tmp();
    try {
      const pk = join(t.dir, "packages");
      writeFiles(pk, {
        "sdk/scripts/build.mjs": "process.exit(3);\n",
        "renderer/scripts/build.mjs": "process.exit(0);\n",
        "fake-host/scripts/build.mjs": "process.exit(0);\n",
        "plugin-cli/scripts/build.mjs": "process.exit(0);\n",
        "plugin-cli/src/cli.ts": "\n",
        "plugin-cli/bin/bathys-plugin.js": readFileSync(BIN),
        "installed/node_modules/@bathysphere/plugin-cli/bin/bathys-plugin.js": readFileSync(BIN),
      });
      const r = run(join(pk, "plugin-cli", "bin", "bathys-plugin.js"), ["--version"], t.dir);
      assert.equal(r.code, 1);
      assert.match(r.stderr, /building @bathysphere\/sdk failed .*npm run build -w @bathysphere\/sdk/);
      const i = run(join(pk, "installed", "node_modules", "@bathysphere", "plugin-cli", "bin", "bathys-plugin.js"), ["--version"], t.dir);
      assert.equal(i.code, 1);
      assert.match(i.stderr, /dist\/cli\.js is missing; reinstall @bathysphere\/plugin-cli/);
    } finally {
      t.cleanup();
    }
  });
});

describe("bathys-plugin test", () => {
  test("runs the project's tests against the fresh build, with fake-host provided", async () => {
    // The project is outside the repository and installs nothing: fake-host and the SDK come from the CLI.
    const p = project(
      {
        "src/main.tsx": SDK_MAIN,
        "test/panel.test.ts": `import assert from "node:assert/strict";
import { test } from "node:test";
import { FakeHost, textContent } from "@bathysphere/fake-host";
test("add", async () => {
  assert.ok(process.env.BATHYS_PLUGIN_DIR?.endsWith("dist"));
  assert.equal(process.env.BATHYS_FAKE_HOST_MODE, "vm");
  const host = await FakeHost.start({ pluginDir: process.env.BATHYS_PLUGIN_DIR!, mode: "vm" });
  try {
    const panel = await host.render("panel", "main");
    await host.click("Add");
    await host.settle();
    assert.match(textContent(panel.tree), /Count 1/);
    assert.equal(host.state.storage.get("n"), 1);
  } finally {
    await host.stop();
  }
});
test("skipped by the name pattern", () => { throw new Error("should not run"); });
`,
        "src/helper.test.js": `import { test } from "node:test"; test("src tests run too", () => {});`,
      },
      manifest({ permissions: ["storage"] }),
    );
    try {
      const pr = loadProject(p.dir);
      assert.deepEqual(findTestFiles(pr).map((f) => f.slice(p.dir.length + 1)).sort(), ["src/helper.test.js", "test/panel.test.ts"]);
      const r = await runTests(pr, { mode: "vm", stdio: "pipe", args: ["--test-name-pattern=add|src tests"] });
      assert.equal(r.exitCode, 0, `${r.stdout}\n${r.stderr}`);
      assert.match(r.stdout!, /✔ add/);
      assert.match(r.stdout!, /✔ src tests run too/);
      assert.doesNotMatch(r.stdout!, /should not run/);
      assert.ok(existsSync(join(p.dir, "dist", "main.js")), "built first");
    } finally {
      p.cleanup();
    }
  });

  test("a failing test fails the command (exit 1) with the source location", async () => {
    const p = project({ "src/main.js": BRIDGE_MAIN, "test/fail.test.ts": 'import { test } from "node:test";\nimport assert from "node:assert";\ntest("fails", () => {\n  assert.equal(1 + 1, 3);\n});\n' });
    try {
      const r = cli(["test"], p.dir, NO_REVIEW);
      assert.equal(r.code, 1);
      assert.match(r.stdout, /✖ fails/);
      assert.match(r.stdout, /test\/fail\.test\.ts:4/, "source maps point at the test's own source");
    } finally {
      p.cleanup();
    }
  });

  test("no tests is a warning; a build error stops before running anything", async () => {
    const p = project({ "src/main.js": BRIDGE_MAIN });
    try {
      const r = await runTests(loadProject(p.dir), { stdio: "pipe" });
      assert.equal(r.exitCode, 0);
      assert.ok(r.diagnostics.some((d) => d.code === "test.none"));
      writeFiles(p.dir, { "src/main.js": "syntax error (", "test/x.test.ts": 'import { test } from "node:test"; test("x", () => {});' });
      const bad = await runTests(loadProject(p.dir), { stdio: "pipe" });
      assert.equal(bad.exitCode, 1);
      assert.equal(bad.stdout, undefined);
      assert.ok(bad.diagnostics.some((d) => d.code === "build.esbuild"));
      writeFiles(p.dir, { "src/main.js": BRIDGE_MAIN, "test/x.test.ts": 'import { nope } from "./missing.js"; nope();' });
      const tb = await runTests(loadProject(p.dir), { stdio: "pipe" });
      assert.equal(tb.exitCode, 1);
      assert.ok(tb.diagnostics.some((d) => d.code === "test.build"));
      assert.ok(readFileSync(join(p.dir, "dist", "main.js"), "utf8").includes("__bathys"));
    } finally {
      p.cleanup();
    }
  });
});

describe("bathys-plugin dev", () => {
  test("prints the preview URL, serves it, and exits 0 on SIGINT", async () => {
    const { spawn } = await import("node:child_process");
    const p = project({ "src/main.js": BRIDGE_MAIN });
    try {
      const child = spawn(process.execPath, [CLI, "dev", "--port", "0", "--mode", "vm"], { cwd: p.dir, env: { ...process.env, ...NO_REVIEW }, stdio: ["ignore", "pipe", "pipe"] });
      let out = "";
      child.stdout.on("data", (c: Buffer) => (out += c.toString()));
      const url = await new Promise<string>((resolve, reject) => {
        const t = setTimeout(() => reject(new Error(`no URL in: ${out}`)), 20_000);
        const check = () => {
          const m = /preview: (http:\/\/127\.0\.0\.1:\d+\/)/.exec(out);
          if (m && /started Fixture/.test(out)) {
            clearTimeout(t);
            resolve(m[1]!);
          } else setTimeout(check, 50);
        };
        check();
      });
      const status = (await (await fetch(`${url}dev/status`)).json()) as { running: boolean; plugin: { mode: string } };
      assert.deepEqual([status.running, status.plugin.mode], [true, "vm"]);
      const code = await new Promise<number | null>((resolve) => {
        child.on("exit", (c) => resolve(c));
        child.kill("SIGINT");
      });
      assert.equal(code, 0);
    } finally {
      p.cleanup();
    }
  });
});
