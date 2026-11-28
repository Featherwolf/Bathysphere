// SPDX-License-Identifier: MIT
import assert from "node:assert/strict";
import { test } from "node:test";
import { Rewriter } from "@bathysphere/codemod";

test("replacements and insertions apply in order and leave the rest byte for byte", () => {
  const src = "const a = 1; // keep\nconst b = 2;\n";
  const rw = new Rewriter(src);
  rw.replace(6, 7, "x");
  rw.insert(0, "/* head */ ");
  rw.insert(0, "/* second */ ");
  rw.replace(src.indexOf("b"), src.indexOf("b") + 1, "y");
  assert.equal(rw.toString(), "/* head */ /* second */ const x = 1; // keep\nconst y = 2;\n");
});

test("an outer replacement built from text() supersedes the edits inside it", () => {
  const src = "f(g(1), h(2))";
  const rw = new Rewriter(src);
  rw.replace(2, 6, "G(1)"); // g(1)
  rw.replace(8, 12, "H(2)"); // h(2)
  assert.equal(rw.text(2, 12), "G(1), H(2)");
  rw.replace(0, src.length, `wrap(${rw.text(2, 12)})`);
  assert.equal(rw.toString(), "wrap(G(1), H(2))");
  assert.equal(rw.edits.length, 1);
});

test("partly overlapping replacements are refused", () => {
  const rw = new Rewriter("abcdef");
  rw.replace(1, 4, "X");
  assert.throws(() => rw.replace(2, 5, "Y"), /partly overlaps/);
  assert.throws(() => rw.replace(5, 9, "Z"), RangeError);
});

test("text() of a range without edits is the original slice", () => {
  const rw = new Rewriter("hello world");
  rw.replace(0, 5, "HELLO");
  assert.equal(rw.text(6, 11), "world");
  assert.equal(rw.text(0, 11), "HELLO world");
  assert.equal(rw.touched(0, 5), true);
  assert.equal(rw.touched(6, 11), false);
});
