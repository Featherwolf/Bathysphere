// SPDX-License-Identifier: MIT
/**
 * Source rules: no HTML sinks anywhere (SPEC §6.4), no inline style attributes (the web UI's CSP is
 * `style-src 'self'`), never Element.requestFullscreen, no native video controls, SPDX headers, the
 * EnhancedGV notice kept for adapted code, the package metadata.
 */
import assert from "node:assert/strict";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { test } from "node:test";
import { PKG } from "./paths.js";

function files(dir: string, ext: RegExp): string[] {
  const out: string[] = [];
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) out.push(...files(p, ext));
    else if (ext.test(name)) out.push(p);
  }
  return out;
}

const SRC = files(join(PKG, "src"), /\.(ts|css)$/);
const stripComments = (s: string): string => s.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|[^:"'`])\/\/.*$/gm, "$1");

test("no HTML sink in the renderer", () => {
  for (const f of SRC.filter((p) => p.endsWith(".ts"))) {
    const code = stripComments(readFileSync(f, "utf8"));
    for (const sink of ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "dangerouslySetInnerHTML", "createContextualFragment", "srcdoc", "eval(", "new Function"]) {
      assert.ok(!code.includes(sink), `${relative(PKG, f)} uses ${sink}`);
    }
    // DOMParser only for the DASH manifest, as XML.
    for (const line of code.split("\n").filter((l) => l.includes("parseFromString"))) assert.match(line, /"text\/xml"/, `${relative(PKG, f)}: ${line.trim()}`);
  }
  const bundle = readFileSync(join(PKG, "dist/index.js"), "utf8");
  for (const sink of [".innerHTML", ".outerHTML", "insertAdjacentHTML", "document.write("]) assert.ok(!bundle.includes(sink), `dist/index.js contains ${sink}`);
});

test("no inline style attributes (CSP style-src 'self'); only CSSOM setProperty", () => {
  for (const f of SRC.filter((p) => p.endsWith(".ts"))) {
    const code = stripComments(readFileSync(f, "utf8"));
    assert.ok(!/setAttribute\(\s*["']style["']/.test(code), `${relative(PKG, f)} sets a style attribute`);
    assert.ok(!/\.style\.cssText\s*=/.test(code), `${relative(PKG, f)} sets cssText`);
    assert.ok(!/\{\s*style:/.test(code), `${relative(PKG, f)} passes a style attribute`);
  }
});

test("never requestFullscreen; no native video controls; no <a href> for plugin links", () => {
  for (const f of SRC.filter((p) => p.endsWith(".ts"))) {
    const code = stripComments(readFileSync(f, "utf8"));
    assert.ok(!code.includes("requestFullscreen"), `${relative(PKG, f)}`);
    assert.ok(!/controls\s*=\s*true/.test(code), `${relative(PKG, f)}`);
    assert.ok(!/h\(\s*\w+\s*,\s*"a"/.test(code), `${relative(PKG, f)} creates an <a>`);
    assert.ok(!/window\.open|\.open\(\s*["'`]http/.test(code), `${relative(PKG, f)} opens a URL itself`);
  }
});

test("SPDX MIT header on every source, script and test", () => {
  const all = [...SRC, ...files(join(PKG, "scripts"), /\.mjs$/), ...files(join(PKG, "test"), /\.(ts|mjs)$/)];
  for (const f of all) {
    const first = readFileSync(f, "utf8").split("\n")[0]!;
    assert.match(first, /SPDX-License-Identifier: MIT/, relative(PKG, f));
  }
});

test("adapted EnhancedGV code keeps its notice", () => {
  const notice = readFileSync(join(PKG, "NOTICE"), "utf8");
  assert.match(notice, /BSD 3-Clause License/);
  assert.match(notice, /Copyright \(c\) 2026, Featherwolf/);
  for (const f of ["src/dash.ts", "src/video.ts", "src/media.ts"]) {
    const text = readFileSync(join(PKG, f), "utf8");
    assert.match(text, /EnhancedGV/, f);
    assert.match(text, /NOTICE/, f);
  }
});

test("the vendored QR Code generator keeps its MIT notice", () => {
  const notice = readFileSync(join(PKG, "NOTICE"), "utf8");
  assert.match(notice, /src\/vendor\/qrcodegen\.ts is the QR Code generator library \(TypeScript\) by Project Nayuki/);
  assert.match(notice, /Copyright \(c\) Project Nayuki\. \(MIT License\)/);
  const text = readFileSync(join(PKG, "src/vendor/qrcodegen.ts"), "utf8");
  assert.match(text, /Copyright \(c\) Project Nayuki\. \(MIT License\)/);
  assert.match(text, /NOTICE/);
});

test("package metadata: MIT, Featherwolf, no runtime dependencies", () => {
  const pkg = JSON.parse(readFileSync(join(PKG, "package.json"), "utf8")) as Record<string, unknown>;
  assert.equal(pkg.license, "MIT");
  assert.equal(pkg.author, "Featherwolf");
  assert.equal(pkg.dependencies, undefined);
  assert.ok((pkg.files as string[]).includes("NOTICE"));
});
