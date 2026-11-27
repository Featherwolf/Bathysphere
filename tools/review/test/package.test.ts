// SPDX-License-Identifier: GPL-2.0-or-later
// .bpk reading (§3.1 extraction rules reported as findings), tar round trips, layout checks.

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import zlib from "node:zlib";
import { describe, it } from "node:test";
import { checkPackage } from "../src/check.js";
import { loadPackage, normalizeEntryName, sniff } from "../src/pkg.js";
import { readBpk, readTar, writeBpk, writeTar } from "../src/tar.js";
import { manifestJson, memPackage, pluginFiles, tmpDir } from "./helpers.js";

const MAIN = 'globalThis.__bathys.onInvoke(() => ({ type: "panel", title: "x", children: [] }));\n';

async function bpkFindings(entries: Parameters<typeof writeBpk>[0]) {
  const dir = tmpDir();
  const f = path.join(dir, "p.bpk");
  fs.writeFileSync(f, writeBpk(entries));
  const pkg = await loadPackage(f);
  return { pkg, report: checkPackage(pkg, null, { schemaPath: null }).report };
}

const base = () => Object.entries(pluginFiles(MAIN)).map(([name, data]) => ({ name, data }));

describe("tar", () => {
  it("round-trips files, directories, long names and binary data", () => {
    const long = "assets/" + "a".repeat(90) + "/" + "b".repeat(60) + ".json";
    const bin = Buffer.from([0, 1, 2, 255, 254, 0, 7]);
    const t = writeTar([{ name: "assets/", type: "dir" }, { name: "x.txt", data: "hello" }, { name: long, data: "{}" }, { name: "assets/b.png", data: bin }]);
    const r = readTar(t);
    assert.deepEqual(r.errors, []);
    assert.deepEqual(r.entries.map((e) => [e.name, e.type]), [["assets/", "dir"], ["x.txt", "file"], [long, "file"], ["assets/b.png", "file"]]);
    assert.equal(r.entries[1]!.data.toString(), "hello");
    assert.ok(r.entries[3]!.data.equals(bin));
  });

  it("detects a corrupted header checksum", () => {
    const t = writeTar([{ name: "a", data: "x" }]);
    t[0] = t[0]! ^ 0xff;
    assert.match(readTar(t).errors[0] ?? "", /checksum/);
  });

  it("stops decompressing at the size limit (gzip bomb)", async () => {
    const big = zlib.gzipSync(writeTar([{ name: "big.txt", data: Buffer.alloc(3 * 1024 * 1024, 0x41) }]));
    const r = await readBpk(big, 1024 * 1024);
    assert.equal(r.tooLarge, true);
    assert.ok(r.uncompressedBytes <= 1024 * 1024);
  });

  it("reports a file that is not gzip", async () => {
    const r = await readBpk(Buffer.from("PK\u0003\u0004 not a tarball"), 1024);
    assert.match(r.errors[0] ?? "", /gzip/);
  });
});

describe("package rules (§3.1)", () => {
  it("normalizes names and rejects traversal, absolute paths and odd characters", () => {
    assert.deepEqual(normalizeEntryName("./main.js"), { path: "main.js" });
    assert.ok("error" in normalizeEntryName("../evil"));
    assert.ok("error" in normalizeEntryName("assets/../../evil"));
    assert.ok("error" in normalizeEntryName("/etc/passwd"));
    assert.ok("error" in normalizeEntryName("assets/na me.png"));
    assert.ok("error" in normalizeEntryName("assets\\win.png"));
  });

  it("flags symlinks, hardlinks, traversal and duplicate entries in a .bpk", async () => {
    const { report } = await bpkFindings([
      ...base(),
      { name: "assets/link", type: "symlink", linkName: "/home/user/.ssh/id_rsa" },
      { name: "assets/hard", type: "hardlink", linkName: "main.js" },
      { name: "../escape.txt", data: "x" },
      { name: "main.js", data: "/* second copy */" },
    ]);
    const rules = report.findings.map((f) => `${f.rule}:${f.file}`);
    assert.ok(rules.includes("package.special-entry:assets/link"));
    assert.ok(rules.includes("package.special-entry:assets/hard"));
    assert.ok(report.findings.some((f) => f.rule === "package.bad-path" && f.severity === "high"));
    assert.ok(rules.includes("package.duplicate-entry:main.js"));
  });

  it("accepts the archive root entry that `tar -C dir .` writes", async () => {
    const { report } = await bpkFindings([{ name: "./", type: "dir" }, ...base().map((e) => ({ ...e, name: "./" + e.name }))]);
    assert.deepEqual(report.findings.filter((f) => f.category === "package"), []);
  });

  it("accepts a clean .bpk with ./-prefixed names", async () => {
    const { pkg, report } = await bpkFindings(base().map((e) => ({ ...e, name: "./" + e.name })));
    assert.ok(pkg.files.has("main.js"));
    assert.deepEqual(report.findings.filter((f) => f.category === "package"), []);
  });

  it("checks assets: allowed types, magic bytes, executables, unexpected files", async () => {
    const elf = Buffer.concat([Buffer.from([0x7f, 0x45, 0x4c, 0x46]), Buffer.alloc(64)]);
    const { report } = await bpkFindings([
      ...base(),
      { name: "assets/icon.png", data: "not really a png" },
      { name: "assets/tool.sh", data: "#!/bin/sh\necho hi\n" },
      { name: "assets/helper.txt", data: elf },
      { name: "backend/main.py", data: "print('x')\n" },
    ]);
    const by = (rule: string) => report.findings.filter((f) => f.rule === rule).map((f) => f.file);
    assert.deepEqual(by("package.asset-mismatch").sort(), ["assets/helper.txt", "assets/icon.png"]);
    assert.deepEqual(by("package.asset-type"), ["assets/tool.sh"]);
    assert.deepEqual(by("package.executable"), ["assets/helper.txt"]);
    assert.ok(by("package.unexpected-file").includes("backend/main.py"));
  });

  it("requires README and LICENSE for the catalog", () => {
    const pkg = memPackage({ "manifest.json": manifestJson(), "main.js": MAIN });
    const rules = checkPackage(pkg, null, { schemaPath: null }).report.findings.map((f) => f.rule);
    assert.ok(rules.includes("package.readme-missing") && rules.includes("package.license-missing"));
  });

  it("flags assets over 20 MB", () => {
    const pkg = memPackage({ ...pluginFiles(MAIN), "assets/big.txt": Buffer.alloc(21 * 1024 * 1024, 0x61) });
    assert.ok(checkPackage(pkg, null, { schemaPath: null }).report.findings.some((f) => f.rule === "size.assets" && f.severity === "high"));
  });

  it("directory input: skips node_modules and reports symlinks", async () => {
    const dir = tmpDir();
    for (const [k, v] of Object.entries(pluginFiles(MAIN))) fs.writeFileSync(path.join(dir, k), v);
    fs.mkdirSync(path.join(dir, "node_modules/x"), { recursive: true });
    fs.writeFileSync(path.join(dir, "node_modules/x/index.js"), "eval('1')");
    fs.symlinkSync("/etc/passwd", path.join(dir, "passwd"));
    const pkg = await loadPackage(dir);
    assert.deepEqual(pkg.skipped, ["node_modules/"]);
    assert.ok(!pkg.files.has("node_modules/x/index.js"));
    assert.ok(pkg.problems.some((p) => p.rule === "package.special-entry" && p.file === "passwd"));
  });

  it("sniffs file types", () => {
    assert.equal(sniff(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0])), "png");
    assert.equal(sniff(Buffer.from([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0])), "wasm");
    assert.equal(sniff(Buffer.from("hello\n")), "text");
  });
});
