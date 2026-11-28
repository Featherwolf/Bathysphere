// SPDX-License-Identifier: GPL-2.0-or-later
// The marker scanner: decoded string values in every quoting and escaping, template text with
// nested `${}`, identifier tokens outside strings, comments and regex literals.
import assert from "node:assert/strict";
import { test } from "node:test";
import { decodeString, holds, markerSet, scan, wantOf } from "../src/tokens";

const want = (strings: string[], props: string[] = [], contains: string[] = []) => wantOf([markerSet({ strings, props, contains })]);
const hits = (src: string, strings: string[], props: string[] = [], contains: string[] = []) => [...scan(src, want(strings, props, contains))].sort();

test("decodeString follows JS escapes (compat-ci jsscan.decode_string)", () => {
  assert.equal(decodeString("Quick\\x41ccess"), "QuickAccess");
  assert.equal(decodeString("\\u0041\\u{1F600}"), "A😀");
  assert.equal(decodeString("a\\\nb"), "ab");
  assert.equal(decodeString("\\n\\t\\q"), "\n\tq");
  assert.equal(decodeString("\\101\\0"), "A\0");
  assert.equal(decodeString("\\u{110000}"), "u{110000}");
  assert.equal(decodeString("\\x4"), "x4");
});

test("the same marker in every quoting is found; raw text inside other tokens is not", () => {
  for (const src of [`"QuickAccess-Menu"`, `'QuickAccess-Menu'`, "`QuickAccess-Menu`", `"Quick\\x41ccess-Menu"`, "`QuickAccess-Menu${x}`".replace("${x}", "")]) {
    assert.deepEqual(hits(src, ["QuickAccess-Menu"]), ["s:QuickAccess-Menu"], src);
  }
  // a substring of a longer string is not an exact value, but it is `contains`
  assert.deepEqual(hits(`"xQuickAccess-Menu"`, ["QuickAccess-Menu"]), []);
  assert.deepEqual(hits(`"xQuickAccess-Menu"`, [], [], ["QuickAccess-Menu"]), ["c:QuickAccess-Menu"]);
  // comments and regexes are not strings
  assert.deepEqual(hits(`// "QuickAccess-Menu"\n/* 'QuickAccess-Menu' */ x = /"QuickAccess-Menu"/g;`, ["QuickAccess-Menu"]), []);
});

test("template literals: text segments around ${} (nested braces and templates) are values", () => {
  const src = "x = `quickaccess_tab_${ {a: `inner${'quickaccess_content_'}`}.a }quickaccess_content_`";
  assert.deepEqual(hits(src, ["quickaccess_tab_", "quickaccess_content_", "inner"]), ["s:inner", "s:quickaccess_content_", "s:quickaccess_tab_"]);
});

test("props are identifier tokens outside strings; regex vs division is decided by the previous token", () => {
  assert.deepEqual(hits(`e.fnOnCancelFromTabHeader`, [], ["fnOnCancelFromTabHeader"]), ["p:fnOnCancelFromTabHeader"]);
  assert.deepEqual(hits(`({fnOnCancelFromTabHeader: 1})`, [], ["fnOnCancelFromTabHeader"]), ["p:fnOnCancelFromTabHeader"]);
  assert.deepEqual(hits(`"fnOnCancelFromTabHeader"`, [], ["fnOnCancelFromTabHeader"]), []);
  assert.deepEqual(hits(`xfnOnCancelFromTabHeader`, [], ["fnOnCancelFromTabHeader"]), []);
  // a / b / c is division, so the marker after it is code
  assert.deepEqual(hits(`a = b / c / d; e.tabs`, [], ["tabs"]), ["p:tabs"]);
  // return /x"/ is a regex: the quote inside does not start a string
  assert.deepEqual(hits(`function f() { return /x"/.test(s) } q = "tabs"; e.activeTab`, ["tabs"], ["activeTab"]), ["p:activeTab", "s:tabs"]);
  // i++ / 2 is division
  assert.deepEqual(hits(`i++ / 2; o.tabs`, [], ["tabs"]), ["p:tabs"]);
});

test("holds: every positive marker and no negative one", () => {
  const m = markerSet({ strings: ["a"], props: ["b"], notStrings: ["c"] });
  const w = wantOf([m]);
  assert.equal(holds(scan(`"a"; x.b`, w), m), true);
  assert.equal(holds(scan(`"a"; x.b; "c"`, w), m), false);
  assert.equal(holds(scan(`"a"`, w), m), false);
});

test("unterminated strings end at their line; huge input is bounded", () => {
  assert.deepEqual(hits(`x = "oops\ny = "tabs"`, ["tabs"]), ["s:tabs"]);
  const big = `"needle"` + " ".repeat(2_000_000) + `"needle2"`;
  assert.deepEqual([...scan(big, want(["needle", "needle2"]), 1000)], ["s:needle"]);
});
