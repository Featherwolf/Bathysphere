// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// Remote rich text fitted to one richText node (SPEC §6.2, §6.3): 256 KiB, about 2,000 parsed
// nodes, 50 images and 10 clips. hostd refuses a document past any of them for the whole tree.
import assert from "node:assert/strict";
import { test } from "node:test";
import { fitHtml, fitMarkup, MAX_RICH_TEXT_BYTES } from "../../src/util/richText.js";
import { utf8Length } from "../../src/util/text.js";

const count = (s: string, re: RegExp) => (s.match(re) ?? []).length;
/** Elements and text runs: an upper bound of the document nodes the markup gives. */
const nodeCount = (html: string) => count(html, /<[a-z][^>]*>/gi) + html.split(/<[^>]*>/).filter((t) => t.trim()).length;

test("html within every limit is passed on as it is", () => {
  const html = '<h2>Title</h2><p>Some <b>bold</b> text<br>and a <a href="https://example.com/">link</a>.</p><!-- note --><img src="https://x.example/a.png">';
  assert.equal(fitHtml(html), html);
  assert.equal(fitHtml(""), "");
});

test("past 50 images and 10 clips the extra media goes and the text around it stays", () => {
  const html =
    Array.from({ length: 70 }, (_, i) => `<p>before ${i}</p><img alt="a>b" src="https://x.example/${i}.png">`).join("") +
    Array.from({ length: 14 }, (_, i) => `<video poster="https://x.example/${i}.jpg"><source src="https://x.example/${i}.webm"></video><p>after ${i}</p>`).join("");
  const out = fitHtml(html);
  assert.equal(count(out, /<img\b/g), 50);
  assert.equal(count(out, /<video\b/g), 10);
  assert.equal(count(out, /<\/video>/g), 10, "a dropped clip goes with its sources");
  assert.ok(out.includes("<p>before 69</p>") && out.includes("<p>after 13</p>"), "no text was lost");
  assert.ok(out.includes('<img alt="a>b" src="https://x.example/0.png">'), "a > inside a quoted attribute does not end the tag");
});

test("past the node budget the html is cut at a tag boundary, and says it was cut", () => {
  const html = Array.from({ length: 5000 }, (_, i) => `<p>line ${i}</p>`).join("");
  const out = fitHtml(html);
  assert.ok(nodeCount(out) <= 2000, `${nodeCount(out)} nodes`);
  assert.ok(out.startsWith("<p>line 0</p><p>line 1</p>"));
  assert.ok(out.endsWith("</p><p>…</p>"));
  const breaks = fitHtml(Array.from({ length: 3000 }, (_, i) => `fix ${i}`).join("<br>"));
  assert.ok(nodeCount(breaks) <= 2000, `${nodeCount(breaks)} nodes`);
});

test("past 256 KiB the html is cut within the limit, inside one long text run too", () => {
  const out = fitHtml(`<p>${"é".repeat(200_000)}</p><p>tail</p>`);
  assert.ok(utf8Length(out) <= MAX_RICH_TEXT_BYTES);
  assert.ok(out.startsWith("<p>éé") && out.endsWith("<p>…</p>"));
  const tags = fitHtml("<p>abc</p>".repeat(40_000), { maxBytes: 1000 });
  assert.ok(utf8Length(tags) <= 1000 && tags.endsWith("</p><p>…</p>"));
});

test("BBCode and Markdown are cut at a line end within the node, image and byte budgets", () => {
  const lines = fitMarkup(Array.from({ length: 3000 }, (_, i) => `line ${i}`).join("\n"));
  assert.ok(2 * lines.split("\n").length <= 2000, `${lines.split("\n").length} lines`);
  assert.ok(lines.startsWith("line 0\nline 1\n") && lines.endsWith("\n…"));
  const tags = fitMarkup(Array.from({ length: 900 }, (_, i) => `[b]${i}[/b] [i]x[/i]`).join("\n"));
  assert.ok(2 * tags.split("\n").length + count(tags, /\[/g) <= 2000);
  const images = fitMarkup(Array.from({ length: 80 }, (_, i) => `[img]https://x.example/${i}.png[/img]`).join("\n"));
  assert.equal(count(images, /\[img\]/g), 50);
  const md = fitMarkup(Array.from({ length: 80 }, (_, i) => `![shot](https://x.example/${i}.png)`).join("\n"));
  assert.equal(count(md, /!\[/g), 50);
  assert.ok(utf8Length(fitMarkup("x".repeat(300_000))) <= MAX_RICH_TEXT_BYTES);
  assert.equal(fitMarkup("Short review.\nTwo lines."), "Short review.\nTwo lines.");
});

test("hostile markup is scanned in linear time", () => {
  for (const html of ["<".repeat(2_000_000), "<p ".repeat(700_000), `<img alt="${"x".repeat(2_000_000)}`, "<!--".repeat(500_000), `<video>${"<p>x</p>".repeat(200_000)}`.repeat(12)]) {
    const started = Date.now();
    const out = fitHtml(html);
    assert.ok(utf8Length(out) <= MAX_RICH_TEXT_BYTES);
    assert.ok(Date.now() - started < 1500, `${html.slice(0, 12)}… took ${Date.now() - started} ms`);
  }
});
