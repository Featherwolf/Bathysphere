// SPDX-License-Identifier: MIT
// `create` from the template (every variant), its substitutions and refusals, and the whole loop
// on each created project: validate, build, the project's own tests through `test`, pack.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, realpathSync, statSync } from "node:fs";
import { join, resolve } from "node:path";
import { describe, test } from "node:test";
import { analyze, buildProject, checkoutPackages, CliError, createProject, loadProject, packProject, protoValidateManifest, remoteToHttps, runTests, SOURCE_PLACEHOLDER, TEMPLATE_VARIANTS, templateDir, variantDirs } from "@bathysphere/plugin-cli";
import { FakeHost } from "@bathysphere/fake-host";
import { PKG, REPO, runtimeBin, tmp, writeFiles } from "./helpers.js";

function walk(dir: string, rel = ""): string[] {
  return readdirSync(join(dir, rel)).flatMap((n) => (statSync(join(dir, rel, n)).isDirectory() ? walk(dir, rel ? `${rel}/${n}` : n) : [rel ? `${rel}/${n}` : n])).sort();
}

describe("create", () => {
  for (const variant of TEMPLATE_VARIANTS) {
    test(`--template ${variant}: a valid project that builds, passes its own tests and packs`, async () => {
      const t = tmp();
      try {
        const dir = join(t.dir, `my-${variant}`);
        const r = await createProject(dir, { template: variant, author: "Ada Lovelace", year: 2026, deps: "registry" });
        assert.equal(r.id, `io.github.adalovelace.my-${variant}`);
        assert.equal(r.name, variant === "game-page" ? "My Game Page" : `My ${variant[0]!.toUpperCase()}${variant.slice(1)}`);
        const files = walk(dir);
        for (const f of ["manifest.json", "package.json", "tsconfig.json", "test/tsconfig.json", "src/main.tsx", "test/main.test.ts", "assets/icon.png", "README.md", "LICENSE", "CHANGELOG.md", ".gitignore"]) assert.ok(files.includes(f), `${f} in ${files.join(", ")}`);
        assert.equal(statSync(dir).mode & 0o777, 0o755);
        // Every placeholder is filled in.
        for (const f of files.filter((x) => !x.endsWith(".png"))) assert.doesNotMatch(readFileSync(join(dir, f), "utf8"), /\{\{\s*[A-Za-z]+\s*\}\}/, f);
        const m = JSON.parse(readFileSync(join(dir, "manifest.json"), "utf8"));
        assert.deepEqual([m.id, m.authors], [r.id, ["Ada Lovelace"]]);
        // No git remote around the temporary directory: the placeholder source, which validate explains.
        assert.equal(m.source, `${SOURCE_PLACEHOLDER}my-${variant}`);
        assert.equal(protoValidateManifest(readFileSync(join(dir, "manifest.json"), "utf8")).ok, true);
        assert.match(readFileSync(join(dir, "LICENSE"), "utf8"), /Copyright \(c\) 2026 Ada Lovelace/);
        const pj = JSON.parse(readFileSync(join(dir, "package.json"), "utf8"));
        assert.equal(pj.name, `my-${variant}`);
        assert.equal(pj.dependencies["@bathysphere/sdk"], "^0.1.0");
        assert.equal(pj.devDependencies["@bathysphere/plugin-cli"], "^0.1.0");
        assert.equal(r.deps, "registry");

        const project = loadProject(dir);
        const a = await analyze(project, { review: false });
        assert.deepEqual(a.diagnostics.filter((d) => d.severity === "error"), []);
        assert.deepEqual(a.diagnostics.filter((d) => d.code === "manifest.source-placeholder").map((d) => d.pointer), ["/source"]);
        assert.deepEqual(a.diagnostics.filter((d) => d.code.startsWith("permissions.")), [], "the template's permissions match its calls");
        assert.equal(a.summary!.robustness, variant === "game-page" ? "mayPause" : "outsideSteam");

        // The project's own tests, through `bathys-plugin test` (vm, and native when the runtime is built).
        for (const mode of runtimeBin() ? (["vm", "native"] as const) : (["vm"] as const)) {
          const env = runtimeBin() ? { BATHYS_RUNTIME_BIN: runtimeBin()! } : {};
          Object.assign(process.env, env);
          const res = await runTests(project, { mode, stdio: "pipe" });
          assert.equal(res.exitCode, 0, `${mode}: ${res.stdout}\n${res.stderr}`);
          assert.match(res.stdout!, /ℹ fail 0/);
          assert.doesNotMatch(res.stdout!, /ℹ pass 0/);
        }
        const packed = await packProject(project, { review: false });
        assert.ok(packed.out && existsSync(packed.out), JSON.stringify(packed.diagnostics));
      } finally {
        t.cleanup();
      }
    });
  }

  test("names with quotes and backslashes are escaped where they land (JSON, TypeScript)", async () => {
    const t = tmp();
    try {
      const dir = join(t.dir, "quotes");
      const name = 'Say "hi" \\ there';
      await createProject(dir, { name, id: "io.github.x.quotes", author: "Q", description: 'A "quoted" plugin' });
      const m = JSON.parse(readFileSync(join(dir, "manifest.json"), "utf8"));
      assert.equal(m.name, name);
      assert.equal(m.contributes.panels[0].title, name);
      const built = await buildProject(loadProject(dir), { review: false });
      assert.deepEqual(built.diagnostics.filter((d) => d.severity === "error"), []);
      // The plugin itself shows the name as given.
      const host = await FakeHost.start({ pluginDir: join(dir, "dist"), mode: "vm" });
      try {
        assert.equal((await host.render("panel", "main")).tree.title, name);
      } finally {
        await host.stop();
      }
    } finally {
      t.cleanup();
    }
  });

  test("from a source checkout, package.json links the checkout's packages (they are not on npm)", async () => {
    // Found by hand: `npm install` in a new project failed with E404 for @bathysphere/fake-host,
    // because version ranges point at a registry that does not have the packages.
    const pkgs = checkoutPackages();
    assert.ok(pkgs, "these tests run from the repository, so the CLI is in a checkout");
    const real = (p: string) => realpathSync(p);
    assert.deepEqual(pkgs, { sdk: real(join(REPO, "packages", "sdk")), fakeHost: real(join(REPO, "packages", "fake-host")), pluginCli: real(PKG) });
    const t = tmp();
    try {
      const dir = join(t.dir, "nested", "linked");
      const r = await createProject(dir, { author: "Linus", year: 2026 });
      assert.equal(r.deps, "checkout");
      const pj = JSON.parse(readFileSync(join(dir, "package.json"), "utf8"));
      const specs = { sdk: pj.dependencies["@bathysphere/sdk"], fakeHost: pj.devDependencies["@bathysphere/fake-host"], pluginCli: pj.devDependencies["@bathysphere/plugin-cli"] };
      for (const [k, spec] of Object.entries(specs)) {
        assert.match(spec, /^file:\.\.?\//, `${k}: ${spec}`);
        // npm resolves file: specs against the project directory.
        assert.equal(resolve(dir, spec.slice(5)), realpathSync((pkgs as Record<string, string>)[k]!), k);
      }
      // --deps registry keeps version ranges; --deps checkout insists on a checkout.
      const reg = await createProject(join(t.dir, "ranged"), { author: "Linus", deps: "registry" });
      assert.equal(reg.deps, "registry");
      assert.equal(JSON.parse(readFileSync(join(reg.dir, "package.json"), "utf8")).dependencies["@bathysphere/sdk"], "^0.1.0");
      assert.equal((await createProject(join(t.dir, "forced"), { author: "Linus", deps: "checkout" })).deps, "checkout");
    } finally {
      t.cleanup();
    }
  });

  test("refuses a non-empty directory, and an invalid manifest without writing anything", async () => {
    const t = tmp();
    try {
      writeFiles(t.dir, { "taken/file.txt": "x" });
      await assert.rejects(createProject(join(t.dir, "taken")), /not an empty directory/);
      await assert.rejects(createProject(join(t.dir, "bad"), { id: "Not.Valid" }), (e: unknown) => e instanceof CliError && e.diagnostics.some((d) => d.pointer === "/id"));
      await assert.rejects(createProject(join(t.dir, "bad2"), { name: "Valve Tools", id: "io.github.x.y" }), (e: unknown) => e instanceof CliError && e.diagnostics.some((d) => d.code === "manifest.forbidden"));
      assert.deepEqual(readdirSync(t.dir).sort(), ["taken"], "no partial projects or staging directories");
      // An empty directory is fine.
      writeFiles(t.dir, {});
      const { mkdirSync } = await import("node:fs");
      mkdirSync(join(t.dir, "empty"));
      await createProject(join(t.dir, "empty"), { author: "E" });
      assert.ok(existsSync(join(t.dir, "empty", "manifest.json")));
    } finally {
      t.cleanup();
    }
  });

  test("template layouts: template.json, common/ + <variant>/, or one project", async () => {
    const t = tmp();
    try {
      const man = (title: string) => JSON.stringify({ manifestVersion: 1, id: "{{id}}", name: "{{name}}", version: "0.1.0", description: "{{description}}", api: "^1.1", contributes: { panels: [{ id: "main", title }] } });
      // common/ + variant directories without template.json.
      writeFiles(t.dir, { "a/common/README.md": "common {{name}}", "a/common/x.txt": "common", "a/panel/manifest.json": man("Panel"), "a/panel/x.txt": "panel", "a/hardware/manifest.json": man("HW") });
      assert.deepEqual(variantDirs(join(t.dir, "a"), "panel"), [join(t.dir, "a", "common"), join(t.dir, "a", "panel")]);
      assert.throws(() => variantDirs(join(t.dir, "a"), "game-page"), /no "game-page" variant/);
      const r = await createProject(join(t.dir, "out-a"), { templateDir: join(t.dir, "a"), name: "Alpha", author: "A" });
      assert.equal(readFileSync(join(r.dir, "x.txt"), "utf8"), "panel", "the variant overwrites common/");
      assert.equal(readFileSync(join(r.dir, "README.md"), "utf8"), "common Alpha");
      // One project: only the default variant.
      writeFiles(t.dir, { "b/manifest.json": man("Only"), "b/_gitignore": "dist/\n" });
      assert.deepEqual(variantDirs(join(t.dir, "b"), "panel"), [join(t.dir, "b")]);
      assert.throws(() => variantDirs(join(t.dir, "b"), "hardware"), /no variants/);
      const rb = await createProject(join(t.dir, "out-b"), { templateDir: join(t.dir, "b"), author: "B" });
      assert.ok(existsSync(join(rb.dir, ".gitignore")));
      // template.json naming missing directories.
      writeFiles(t.dir, { "c/template.json": JSON.stringify({ variants: { panel: ["nope"] } }) });
      assert.throws(() => variantDirs(join(t.dir, "c"), "panel"), /missing directory/);
      // A manifest a template spells without placeholders still gets the requested values.
      writeFiles(t.dir, { "d/manifest.json": JSON.stringify({ manifestVersion: 1, id: "io.github.someone.else", name: "Else", version: "0.1.0", description: "x", api: "^1.1", authors: ["someone"] }) });
      const rd = await createProject(join(t.dir, "out-d"), { templateDir: join(t.dir, "d"), name: "Delta", id: "io.github.me.delta", author: "Me", description: "Mine" });
      const md = JSON.parse(readFileSync(join(rd.dir, "manifest.json"), "utf8"));
      assert.deepEqual([md.id, md.name, md.description, md.authors], ["io.github.me.delta", "Delta", "Mine", ["Me"]]);
    } finally {
      t.cleanup();
    }
  });

  test("the bundled template is the repository's template/ (there is no built-in copy)", () => {
    const dir = templateDir();
    assert.equal(readFileSync(join(dir, ".source"), "utf8").trim(), "template");
    assert.equal(existsSync(join(PKG, "templates")), false, "packages/plugin-cli/templates was removed");
    for (const v of TEMPLATE_VARIANTS) assert.ok(variantDirs(dir, v).length > 0);
  });

  test("source: --source, else the git origin remote of the enclosing repository (as https), else the placeholder", async () => {
    const t = tmp();
    try {
      const a = await createProject(join(t.dir, "given"), { source: "https://codeberg.org/ada/given", deps: "registry" });
      assert.equal(JSON.parse(readFileSync(join(a.dir, "manifest.json"), "utf8")).source, "https://codeberg.org/ada/given");
      const repo = join(t.dir, "repo");
      writeFiles(repo, { "README.md": "x\n" });
      const git = (...args: string[]) => spawnSync("git", ["-C", repo, ...args], { encoding: "utf8" });
      if (git("init", "-q").status !== 0) return;
      git("remote", "add", "origin", "git@github.com:ada/plugins.git");
      const b = await createProject(join(repo, "notes"), { deps: "registry" });
      assert.equal(JSON.parse(readFileSync(join(b.dir, "manifest.json"), "utf8")).source, "https://github.com/ada/plugins");
      const v = await analyze(loadProject(b.dir), { review: false });
      assert.ok(!v.diagnostics.some((d) => d.code === "manifest.source-placeholder"));
    } finally {
      t.cleanup();
    }
  });

  test("remoteToHttps turns git remotes into https URLs without credentials", () => {
    assert.equal(remoteToHttps("git@github.com:o/r.git"), "https://github.com/o/r");
    assert.equal(remoteToHttps("ssh://git@gitlab.example.org:2222/group/sub/r.git"), "https://gitlab.example.org/group/sub/r");
    assert.equal(remoteToHttps("https://user:tok@github.com/o/r.git\n"), "https://github.com/o/r");
    assert.equal(remoteToHttps("/srv/git/r.git"), undefined);
    assert.equal(remoteToHttps("https://github.com/o/../r"), undefined);
  });
});

describe("the template's TypeScript", () => {
  test("every variant type-checks under its own strict tsconfig (plugin and tests)", async (t) => {
    const { createRequire } = await import("node:module");
    const { spawnSync } = await import("node:child_process");
    const { mkdtempSync, rmSync } = await import("node:fs");
    let tsc: string;
    try {
      tsc = createRequire(import.meta.url).resolve("typescript/bin/tsc");
    } catch {
      return t.skip("typescript is not installed");
    }
    // Inside the repository, so the created projects resolve the workspace's SDK, fake-host and @types/node.
    const base = mkdtempSync(join(PKG, ".test-out", "tsc-"));
    try {
      for (const variant of TEMPLATE_VARIANTS) {
        const dir = join(base, variant);
        await createProject(dir, { template: variant, author: "Type Checker" });
        for (const cfg of ["tsconfig.json", "test/tsconfig.json"]) {
          const r = spawnSync(process.execPath, [tsc, "-p", join(dir, cfg)], { encoding: "utf8" });
          assert.equal(r.status, 0, `${variant} ${cfg}:\n${r.stdout}${r.stderr}`);
        }
      }
    } finally {
      rmSync(base, { recursive: true, force: true });
    }
  });
});
