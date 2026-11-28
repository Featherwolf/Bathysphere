// SPDX-License-Identifier: MIT
// `validate` and `build`: the package files, the bundle rules (one ES2023 module, no imports, no
// import(), no Node built-ins), the size report, the source map kept out of the package, and
// deterministic output.
import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync, statSync, symlinkSync } from "node:fs";
import { join } from "node:path";
import { describe, test } from "node:test";
import { analyze, archiveLimits, buildProject, checkBundle, loadProject, prettyInput, type Diagnostic } from "@bathysphere/plugin-cli";
import { BRIDGE_MAIN, manifest, PNG, project, SDK_MAIN, writeFiles } from "./helpers.js";

const errors = (d: Diagnostic[]) => d.filter((x) => x.severity === "error");
const codes = (d: Diagnostic[]) => d.map((x) => x.code);
const noReview = { review: false } as const;

function walk(dir: string, rel = ""): string[] {
  return readdirSync(join(dir, rel)).flatMap((n) => (statSync(join(dir, rel, n)).isDirectory() ? walk(dir, rel ? `${rel}/${n}` : n) : [rel ? `${rel}/${n}` : n])).sort();
}

describe("build", () => {
  test("writes exactly the package's files; the source map stays outside", async () => {
    const p = project(
      { "src/main.tsx": SDK_MAIN, "assets/icon.png": PNG, "assets/.DS_Store": "junk", "i18n/de.json": '{"hello":"Hallo"}', "i18n/notes.txt": "x", "CHANGELOG.md": "# 1.2.3\n", "notes.md": "not packed", "src/util.test.ts": "" },
      manifest({ icon: "assets/icon.png", permissions: ["storage"] }),
    );
    try {
      const r = await buildProject(loadProject(p.dir), noReview);
      assert.deepEqual(errors(r.diagnostics), []);
      assert.equal(r.written, true);
      assert.deepEqual(walk(join(p.dir, "dist")), ["CHANGELOG.md", "LICENSE", "README.md", "assets/icon.png", "i18n/de.json", "main.js", "manifest.json"]);
      assert.ok(r.diagnostics.some((d) => d.code === "package.unexpected-file" && d.file === "i18n/notes.txt"));
      assert.equal(readFileSync(join(p.dir, "dist", "manifest.json"), "utf8"), readFileSync(join(p.dir, "manifest.json"), "utf8"), "the manifest is copied byte for byte");
      const main = readFileSync(join(p.dir, "dist", "main.js"), "utf8");
      assert.doesNotMatch(main, /sourceMappingURL/);
      assert.doesNotMatch(main, /^import |^\s*import\s*\(/m);
      assert.equal(r.sourceMap, join(".bathys", "main.js.map"));
      const map = JSON.parse(readFileSync(join(p.dir, ".bathys", "main.js.map"), "utf8")) as { sources: string[] };
      assert.ok(map.sources.some((s) => s.endsWith("src/main.tsx")));
      // The size report.
      assert.equal(r.size!.main.bytes, Buffer.byteLength(main));
      assert.ok(r.size!.main.gzipBytes < r.size!.main.bytes);
      assert.ok(r.bundle!.inputs.some((i) => i.path === "src/main.tsx"));
      assert.ok(r.size!.inputs.length <= 10);
      assert.ok(r.size!.inputs.some((i) => i.path.startsWith("@bathysphere/sdk/")), JSON.stringify(r.size!.inputs));
      assert.equal(r.size!.ownBytes, r.bundle!.inputs.find((i) => i.path === "src/main.tsx")!.bytesInOutput);
      assert.equal(r.size!.ownBytes + r.size!.dependencyBytes, r.bundle!.inputs.reduce((s, i) => s + i.bytesInOutput, 0));
      assert.equal(r.size!.assetsBytes, PNG.length);
      assert.equal(r.size!.files, 7);
    } finally {
      p.cleanup();
    }
  });

  test("the bundle is deterministic and keeps the manifest's main path", async () => {
    const p = project({ "src/main.ts": BRIDGE_MAIN }, manifest({ main: "lib/plugin.js" }));
    try {
      const a = await buildProject(loadProject(p.dir), noReview);
      assert.equal(a.written, true, JSON.stringify(a.diagnostics));
      const first = readFileSync(join(p.dir, "dist", "lib", "plugin.js"));
      const b = await buildProject(loadProject(p.dir), noReview);
      assert.equal(b.written, true);
      assert.deepEqual(readFileSync(join(p.dir, "dist", "lib", "plugin.js")), first);
      assert.ok(existsSync(join(p.dir, ".bathys", "lib", "plugin.js.map")));
    } finally {
      p.cleanup();
    }
  });

  test("Node built-ins, dynamic import() and URL imports fail the build", async () => {
    const cases: [string, RegExp][] = [
      ['import { readFileSync } from "node:fs"; readFileSync("x");', /Node\.js built-in module/],
      ['import path from "path"; console.log(path.sep);', /Node\.js built-in module/],
      ['const m = await import("./other.js"); console.log(m);', /dynamic import\(\)/],
      ['import x from "https://example.com/x.js"; console.log(x);', /URL imports/],
    ];
    for (const [code, re] of cases) {
      const p = project({ "src/main.js": code, "src/other.js": "export const x = 1;" });
      try {
        const r = await buildProject(loadProject(p.dir), noReview);
        assert.equal(r.written, false, code);
        assert.ok(errors(r.diagnostics).some((d) => re.test(d.message) && d.file === "src/main.js" && typeof d.line === "number"), `${code}: ${JSON.stringify(r.diagnostics)}`);
        assert.equal(existsSync(join(p.dir, "dist")), false, "nothing is written");
      } finally {
        p.cleanup();
      }
    }
  });

  test("a failed build leaves the previous package in place", async () => {
    const p = project({ "src/main.js": BRIDGE_MAIN });
    try {
      assert.equal((await buildProject(loadProject(p.dir), noReview)).written, true);
      const before = readFileSync(join(p.dir, "dist", "main.js"));
      writeFiles(p.dir, { "src/main.js": "this is not javascript (" });
      const r = await buildProject(loadProject(p.dir), noReview);
      assert.equal(r.written, false);
      assert.ok(codes(r.diagnostics).includes("build.esbuild"));
      assert.deepEqual(readFileSync(join(p.dir, "dist", "main.js")), before);
    } finally {
      p.cleanup();
    }
  });

  test("a syntax error is reported once, without follow-on errors about main.js or permissions", async () => {
    // Found by hand: one typo gave 2 errors and 3 warnings ("main.js does not exist", "could
    // not scan", and every permission "unused" although the code uses them).
    const broken = SDK_MAIN.replace('label="Add"', 'label="Add" (((');
    const p = project({ "src/main.tsx": broken }, manifest({ permissions: ["storage"] }));
    try {
      const a = await analyze(loadProject(p.dir), noReview);
      assert.deepEqual(codes(a.diagnostics), ["build.esbuild"], JSON.stringify(a.diagnostics));
      assert.equal(a.diagnostics[0]!.file, "src/main.tsx");
      // A file the bundle compiles but the scan cannot read still warns, and then no permission
      // is called unused on a guess.
      writeFiles(p.dir, { "src/main.tsx": SDK_MAIN, "src/extra.ts": "export const x = (;" });
      const b = await analyze(loadProject(p.dir), noReview);
      assert.deepEqual(errors(b.diagnostics), []);
      assert.ok(codes(b.diagnostics).includes("permissions.scan-failed"), JSON.stringify(b.diagnostics));
      assert.ok(!codes(b.diagnostics).includes("permissions.unused"), JSON.stringify(b.diagnostics));
    } finally {
      p.cleanup();
    }
  });
});

describe("checkBundle", () => {
  test("ES2023 module without imports passes; leftovers are errors", () => {
    assert.deepEqual(checkBundle("const a = 1; export { a as default };", "main.js"), []);
    assert.deepEqual(codes(checkBundle('import x from "y";', "main.js")), ["build.import"]);
    assert.deepEqual(codes(checkBundle('export * from "y";', "main.js")), ["build.import"]);
    assert.deepEqual(codes(checkBundle('export { a } from "y";', "main.js")), ["build.import"]);
    assert.deepEqual(codes(checkBundle('import("x");', "main.js")), ["build.dynamic-import"]);
    assert.deepEqual(codes(checkBundle("let x = a?.b ?? c;", "main.js")), []);
    // ES2024+ syntax (a regexp v flag) is not ES2023.
    assert.deepEqual(codes(checkBundle("const r = /[\\p{L}--[a-z]]/v;", "main.js")), ["build.not-es2023"]);
    assert.ok(codes(checkBundle('var __require = () => { throw Error(\'Dynamic require of "fs" is not supported\'); };', "main.js")).includes("build.require"));
  });

  test("unavailable globals are warnings; typeof guards and local bindings are not", () => {
    const d = checkBundle("const n = new Intl.NumberFormat(); process.exit(1); if (typeof window !== 'undefined') {} eval('1'); new Function('x');", "main.js");
    assert.deepEqual(d.map((x) => `${x.severity}:${/"?(\w+)"?/.exec(x.message)![1]}`).sort(), ["warning:Function", "warning:Intl", "warning:eval", "warning:process"]);
    assert.ok(d.every((x) => x.code === "build.unavailable-global" && x.line === 1));
    assert.deepEqual(checkBundle("function f(document) { return document.x; } const location = 1; console.log(location, f, x.window, { process: 1 }); class A { navigator() {} }", "main.js"), []);
    assert.deepEqual(checkBundle("if (x instanceof Function) {}", "main.js"), [], "Function as a value is fine; only calling it is disabled");
  });
});

describe("validate: package files", () => {
  test("asset types and magic bytes, i18n tables, symlinks, case clashes, missing icon", async () => {
    const p = project(
      {
        "src/main.js": BRIDGE_MAIN,
        "assets/logo.svg": "<svg/>",
        "assets/fake.png": "not a png",
        "assets/data.json": "{oops",
        "assets/bin.txt": Uint8Array.of(0, 1, 2),
        "assets/tool.png": Buffer.concat([Buffer.from([0x7f]), Buffer.from("ELF"), Buffer.alloc(10)]),
        "assets/Same.png": PNG,
        "assets/same.png": PNG,
        "assets/bad name.png": PNG,
        "i18n/fr.json": "[]",
      },
      manifest({ icon: "assets/missing.png" }),
    );
    try {
      symlinkSync("/etc/hostname", join(p.dir, "assets", "link.txt"));
      const a = await analyze(loadProject(p.dir), noReview);
      const by = (file: string) => a.diagnostics.filter((d) => d.file === file).map((d) => d.code);
      assert.deepEqual(by("assets/logo.svg"), ["package.asset-type"]);
      assert.deepEqual(by("assets/fake.png"), ["package.asset-mismatch"]);
      assert.deepEqual(by("assets/data.json"), ["package.json"]);
      assert.deepEqual(by("assets/bin.txt"), ["package.asset-mismatch"]);
      assert.deepEqual(by("assets/tool.png"), ["package.executable"]);
      assert.deepEqual(by("assets/same.png"), ["package.case-clash"]);
      assert.deepEqual(by("assets/bad name.png"), ["package.bad-path"]);
      assert.deepEqual(by("assets/link.txt"), ["package.symlink"]);
      assert.deepEqual(by("i18n/fr.json"), ["package.json"]);
      const icon = a.diagnostics.find((d) => d.code === "manifest.missing");
      assert.equal(icon?.pointer, "/icon");
      assert.equal(a.files, undefined, "no package with errors");
    } finally {
      p.cleanup();
    }
  });

  test("no entry, no README or LICENSE, and a main that clashes with a project file", async () => {
    const p = project({ "README.md": "" }, manifest({ main: "assets/main.js" }));
    try {
      writeFiles(p.dir, { "assets/main.js": "x" });
      const a = await analyze(loadProject(p.dir), noReview);
      const c = codes(a.diagnostics);
      assert.ok(c.includes("build.no-entry"));
      assert.ok(c.includes("package.main-clash"));
    } finally {
      p.cleanup();
    }
    const q = project({ "src/main.js": BRIDGE_MAIN });
    try {
      writeFiles(q.dir, {});
      const { rmSync } = await import("node:fs");
      rmSync(join(q.dir, "README.md"));
      rmSync(join(q.dir, "LICENSE"));
      writeFiles(q.dir, { "LICENSE.md": "MIT" });
      const a = await analyze(loadProject(q.dir), noReview);
      const lic = a.diagnostics.find((d) => d.code === "package.license-missing");
      assert.equal(lic?.severity, "warning");
      assert.match(lic!.message, /rename LICENSE\.md/);
      assert.ok(codes(a.diagnostics).includes("package.readme-missing"));
      assert.ok(a.files, "warnings do not block the package");
    } finally {
      q.cleanup();
    }
  });

  test("project options: entry and outDir from package.json, and unsafe outDirs refused", async () => {
    const p = project({ "lib/entry.js": BRIDGE_MAIN, "package.json": JSON.stringify({ bathysphere: { entry: "lib/entry.js", outDir: "out/pkg" } }) });
    try {
      const pr = loadProject(p.dir);
      assert.equal(pr.entry, join(p.dir, "lib", "entry.js"));
      assert.equal(pr.outDir, join(p.dir, "out", "pkg"));
      assert.equal((await buildProject(pr, noReview)).written, true);
      assert.ok(existsSync(join(p.dir, "out", "pkg", "main.js")));
      for (const outDir of [".", "..", "src", "assets/x", "/tmp"]) assert.throws(() => loadProject(p.dir, { outDir }), /output directory/, outDir);
      assert.throws(() => loadProject(join(p.dir, "lib")), /no manifest\.json/);
    } finally {
      p.cleanup();
    }
  });

  test("archive limits: 2,000 entries with directories, 50 MiB of tar", () => {
    const many = new Map<string, Uint8Array>();
    for (let i = 0; i < 1979; i++) many.set(`assets/d${i % 20}/f${i}.txt`, Uint8Array.of(1));
    assert.deepEqual(archiveLimits(many), [], "1,979 files and 21 directories: 2,000 entries fit");
    many.set("assets/one-more.txt", Uint8Array.of(1));
    assert.deepEqual(archiveLimits(many).map((d) => d.code), ["package.too-many-entries"]);
    const big = new Map<string, Uint8Array>([["assets/a.txt", new Uint8Array(30 * 1024 * 1024)], ["assets/b.txt", new Uint8Array(21 * 1024 * 1024)]]);
    assert.deepEqual(archiveLimits(big).map((d) => d.code), ["package.too-large"]);
  });

  test("prettyInput shortens dependency paths", () => {
    assert.equal(prettyInput("node_modules/@bathysphere/sdk/dist/host.js"), "@bathysphere/sdk/dist/host.js");
    assert.equal(prettyInput("../../node_modules/a/node_modules/b/x.js"), "b/x.js");
    assert.equal(prettyInput("../../../home/u/bathysphere/packages/sdk/dist/plugin.js"), "@bathysphere/sdk/dist/plugin.js");
    assert.equal(prettyInput("src/main.tsx"), "src/main.tsx");
  });
});
