// SPDX-License-Identifier: MIT
/** Pure helpers: slider stepping, richText splitting, DASH templates, the gate's delivered rules. */
import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { DashError, fillTemplate, parseDurationSec } from "../src/dash.js";
import { checkDeliveredTree } from "../src/gate.js";
import { blockLen, groupBlocks, splitBlock } from "../src/richtext.js";
import type { Block } from "../src/nodes.js";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import {
  ADMIN_WORDS, COMMAND_STRING_PROGRAMS, FLATPAK_SYSTEM_SUBCOMMANDS, MACHINECTL_SHELLS, MAX_COMMAND_NESTING, PIPE_SHELLS, PIPE_WRAPPERS,
  RESERVED_COMMAND_PREFIXES, SYSTEM_BUS_OPTIONS, SYSTEM_BUS_PROGRAMS, USER_FLAG_PROGRAMS, WRAPPERS, adminReason, codeBanners,
} from "../src/shell.js";
import { REPO } from "./paths.js";
import { charLength, utf8Length } from "../src/text.js";
import { stepValue } from "../src/views.js";

describe("stepValue", () => {
  test("integer and fractional steps stay on the grid and in range", () => {
    assert.equal(stepValue({ min: 3, max: 15, step: 1 }, 10, 1), 11);
    assert.equal(stepValue({ min: 3, max: 15, step: 1 }, 15, 1), 15);
    assert.equal(stepValue({ min: 3, max: 15, step: 1 }, 3, -1), 3);
    let v = 0;
    for (let i = 0; i < 7; i++) v = stepValue({ min: 0, max: 1, step: 0.1 }, v, 1);
    assert.equal(v, 0.7);
    assert.equal(stepValue({ min: 0, max: 10, step: 3 }, 9, 1), 10, "the max is reachable off-grid");
    assert.equal(stepValue({ min: -1, max: 1, step: 0.25 }, 0.3, 0), 0.25, "snaps to the grid");
  });
});

describe("richText splitting", () => {
  const words = (n: number): string => Array.from({ length: n }, (_, i) => `w${i}`).join(" ");
  test("a long paragraph splits at the last space before the limit", () => {
    const b: Block = { t: "p", inl: [{ t: "text", s: words(100), b: true }] };
    const pieces = splitBlock(b, 50);
    assert.ok(pieces.length > 1);
    for (const p of pieces) assert.ok(blockLen(p) <= 50, `piece of ${blockLen(p)}`);
    const text = pieces.map((p) => (p.t === "p" ? p.inl.map((x) => (x.t === "text" ? x.s : "")).join("") : "")).join(" ");
    assert.equal(text, words(100), "no text lost or duplicated");
    for (const p of pieces) assert.equal((p as { inl: { b?: boolean }[] }).inl[0]!.b, true, "formatting kept");
  });
  test("a long paragraph with line breaks splits at a blank line, else a line break, not within a sentence", () => {
    const br = { t: "br" } as const;
    const text = (n: number) => ({ t: "text", s: words(n) }) as const;
    const cuts = (...inl: (typeof br | ReturnType<typeof text>)[]): number[] => splitBlock({ t: "p", inl }, 100).map((p) => (p as { inl: unknown[] }).inl.length);
    // 49 chars, a blank line, a heading on its own line, then more than fits: the heading stays with its text
    assert.deepEqual(cuts(text(15), br, br, text(3), br, text(20)), [3, 3]);
    assert.deepEqual(cuts(text(18), br, text(20)), [2, 1], "no blank line: at the line break");
    assert.deepEqual(cuts(text(2), br, text(40)), [3, 1], "a break in the first half is too early: at a space");
  });
  test("lists split at items, tables at rows, links are kept whole when they fit", () => {
    const list: Block = { t: "ol", items: Array.from({ length: 10 }, (_, i) => [{ t: "p", inl: [{ t: "text", s: `item number ${i}` }] } as Block]) };
    const lp = splitBlock(list, 40);
    assert.ok(lp.length > 1 && lp.every((p) => p.t === "ol" && blockLen(p) <= 40));
    const groups = groupBlocks(
      [
        { t: "p", inl: [{ t: "text", s: "See " }, { t: "a", href: "https://a.example.com/", inl: [{ t: "text", s: "the notes" }] }] },
        { t: "img", src: "https://a.example.com/i.png", alt: "" },
        { t: "p", inl: [{ t: "text", s: words(30) }] },
      ],
      60,
    );
    assert.equal(groups[0]!.length, 2, "the image joins the text before it");
  });
  test("chars count scalar values", () => {
    assert.equal(blockLen({ t: "pre", text: "😀😀" }), 2);
    assert.equal(charLength("😀"), 1);
    assert.equal(utf8Length("😀"), 4);
  });
});

describe("DASH templates", () => {
  test("$Number%0Nd$ width ≤ 12, $RepresentationID$, $Bandwidth$, no $Time$", () => {
    assert.equal(fillTemplate("seg-$RepresentationID$-$Number%05d$.m4s", "v1", 0, 7), "seg-v1-00007.m4s");
    assert.equal(fillTemplate("$Bandwidth$/$Number$", "x", 900, 12), "900/12");
    assert.throws(() => fillTemplate("$Number%013d$", "x", 0, 1), DashError);
    assert.throws(() => fillTemplate("$Time$", "x", 0, 1), DashError);
  });
  test("durations", () => {
    assert.equal(parseDurationSec("PT1M0.4S"), 60.4);
    assert.equal(parseDurationSec("PT1H2M3S"), 3723);
    assert.equal(parseDurationSec("P0DT0H0M58.3S"), 58.3);
    assert.ok(Number.isNaN(parseDurationSec("garbage")));
  });
});

describe("gate: delivered-only rules", () => {
  const p = (...children: unknown[]): unknown => ({ type: "panel", children });
  test("formatted props are gone, text is required", () => {
    assert.equal(checkDeliveredTree(p({ type: "text", text: "Nov 27, 2026", date: 1 }))?.code, "unknown-prop");
    assert.equal(checkDeliveredTree(p({ type: "text", number: 3 }))?.code, "unknown-prop");
    assert.deepEqual(checkDeliveredTree(p({ type: "text" })), { pointer: "/children/0", code: "missing-prop", message: "missing prop `text`" });
    assert.equal(checkDeliveredTree(p({ type: "field", label: "x", value: "1", dateStyle: "long" }))?.code, "unknown-prop");
  });
  test("data: URLs are references; a data: URL is invalid; references are 64 lowercase hex", () => {
    const ref = `data-sha256:${"ab".repeat(32)}`;
    assert.equal(checkDeliveredTree(p({ type: "image", src: ref, alt: "" })), null);
    assert.equal(checkDeliveredTree(p({ type: "image", src: "data:image/png;base64,AAAA", alt: "" }))?.pointer, "/children/0/src");
    assert.equal(checkDeliveredTree(p({ type: "image", src: `data-sha256:${"AB".repeat(32)}`, alt: "" }))?.code, "invalid-prop");
    assert.equal(checkDeliveredTree(p({ type: "mediaGallery", key: "g", items: [{ kind: "image", key: "a", thumb: ref, full: "data:image/png;base64,AAAA" }] }))?.pointer, "/children/0/items/0/full");
  });
  test("richText carries doc and chunk, never html", () => {
    const doc = { v: 1, blocks: [] };
    assert.equal(checkDeliveredTree(p({ type: "richText", chunk: 1100, doc })), null);
    assert.equal(checkDeliveredTree(p({ type: "richText", chunk: 1100, doc, html: "<b>x</b>" }))?.code, "unknown-prop");
    assert.equal(checkDeliveredTree(p({ type: "richText", doc }))?.code, "missing-prop");
    assert.equal(checkDeliveredTree(p({ type: "richText", chunk: 50, doc }))?.code, "invalid-prop", "chunk 0 or 80..2000");
    assert.equal(checkDeliveredTree(p({ type: "richText", chunk: 1100, doc: { v: 1, blocks: [{ t: "p", inl: [{ t: "a", href: "http://x.example.com/", inl: [] }] }] } }))?.pointer, "/children/0/doc/blocks/0/inl/0/href");
  });
  test("setting: the expanded node follows its control's rules; the bare node stays valid", () => {
    const toggle = { type: "setting", key: "sync", label: "Sync", control: "toggle", value: true, homeOnly: true };
    const slider = { type: "setting", key: "size", label: "Size", control: "slider", value: 14, min: 10, max: 24, step: 1 };
    const select = { type: "setting", key: "mode", label: "Mode", control: "select", value: "b", options: [{ value: "a", label: "A" }, { value: "b", label: "B" }] };
    const text = { type: "setting", key: "name", label: "Name", control: "text", value: "Deck" };
    assert.equal(checkDeliveredTree(p(toggle, slider, select, text, { type: "setting", key: "old" })), null);
    const at = (n: object): { pointer: string; code: string } | null => {
      const e = checkDeliveredTree(p(n));
      return e && { pointer: e.pointer, code: e.code };
    };
    assert.deepEqual(at({ ...toggle, value: "yes" }), { pointer: "/children/0/value", code: "invalid-prop" });
    assert.deepEqual(at({ ...slider, value: 30 }), { pointer: "/children/0/value", code: "invalid-prop" });
    assert.deepEqual(at({ ...slider, max: 10 }), { pointer: "/children/0/max", code: "invalid-prop" });
    assert.deepEqual(at({ ...select, value: "c" }), { pointer: "/children/0/value", code: "invalid-prop" });
    assert.deepEqual(at({ ...text, control: "color" }), { pointer: "/children/0/control", code: "invalid-prop" });
    assert.deepEqual(at({ ...text, label: "" }), { pointer: "/children/0/label", code: "invalid-prop" });
    assert.deepEqual(at({ ...toggle, min: 0 }), { pointer: "/children/0/min", code: "invalid-prop" });
    assert.deepEqual(at({ ...slider, homeOnly: true }), { pointer: "/children/0/homeOnly", code: "invalid-prop" });
    assert.deepEqual(at({ ...select, options: [{ value: "b", label: "B" }, { value: "b", label: "C" }] }), { pointer: "/children/0/options/1/value", code: "invalid-prop" });
    const { control: _c, ...noControl } = toggle;
    assert.deepEqual(at(noControl), { pointer: "/children/0/homeOnly", code: "invalid-prop" });
    const { label: _l, ...noLabel } = text;
    assert.deepEqual(at(noLabel), { pointer: "/children/0", code: "missing-prop" });
    const { step: _s, ...noStep } = slider;
    assert.deepEqual(at(noStep), { pointer: "/children/0", code: "missing-prop" });
    assert.deepEqual(at({ ...text, secret: true }), { pointer: "/children/0/secret", code: "unknown-prop" });
  });
  test("only formatted props get the 128-byte band; doc images count toward the 200 remote images", () => {
    const band = "a".repeat(4096 + 128);
    assert.equal(checkDeliveredTree(p({ type: "text", text: band }), ), null);
    assert.equal(checkDeliveredTree(p({ type: "listItem", label: "l", description: band })), null);
    assert.equal(checkDeliveredTree(p({ type: "field", label: "l", value: band })), null);
    assert.deepEqual(checkDeliveredTree(p({ type: "text", text: band + "a" }))?.code, "string-too-long");
    const over = "a".repeat(4097);
    for (const [n, ptr] of [
      [{ type: "button", label: over, onClick: "h:1" }, "/children/0/label"],
      [{ type: "section", title: over }, "/children/0/title"],
      [{ type: "select", label: "s", value: "a", onChange: "h:1", options: [{ value: "a", label: over }] }, "/children/0/options/0/label"],
      [{ type: "setting", key: "t", label: "T", control: "text", value: over }, "/children/0/value"],
    ] as const) {
      const e = checkDeliveredTree(p(n));
      assert.deepEqual(e && { pointer: e.pointer, code: e.code }, { pointer: ptr, code: "string-too-long" }, JSON.stringify(n).slice(0, 60));
    }
    const img = (i: number): object => ({ type: "image", src: `https://img.example.com/${i}.png`, alt: "" });
    const doc = (srcs: string[]): object => ({
      type: "richText",
      chunk: 1100,
      doc: {
        v: 1,
        blocks: [
          ...srcs.map((src) => ({ t: "img", src, alt: "" })),
          { t: "p", inl: [{ t: "img", src: "https://img.example.com/inline.png", alt: "" }] },
          { t: "clip", sources: [{ url: "https://video.example.com/c.webm" }], poster: "https://img.example.com/poster.png" },
        ],
      },
    });
    const kids: object[] = Array.from({ length: 197 }, (_, i) => img(i));
    assert.equal(checkDeliveredTree(p(...kids, doc(["https://img.example.com/block.png", "https://img.example.com/0.png"]))), null, "200 distinct");
    const e = checkDeliveredTree(p(...kids, doc(["https://img.example.com/block.png", "https://img.example.com/new.png"])));
    assert.deepEqual(e && { pointer: e.pointer, code: e.code }, { pointer: "/children/197/doc/blocks/3/poster", code: "too-many-remote-images" });
  });
  test("an own __proto__ key is an unknown prop, not a prototype", () => {
    const tree = JSON.parse('{"type":"panel","children":[{"type":"spacer","__proto__":{"onClick":"h:1"}}]}');
    assert.deepEqual(checkDeliveredTree(tree)?.pointer, "/children/0/__proto__");
  });
  test("cycles and non-JSON are refused", () => {
    const a: Record<string, unknown> = { type: "panel" };
    a.children = [a];
    assert.equal(checkDeliveredTree(a)?.code, "not-an-object");
    assert.equal(checkDeliveredTree(undefined)?.code, "not-an-object");
  });
  test("the delivered size limit is 2 MiB", () => {
    const text = "x".repeat(4000);
    const big = p(...Array.from({ length: 600 }, () => ({ type: "text", text })));
    assert.equal(checkDeliveredTree(big)?.code, "tree-too-large");
    const ok = p(...Array.from({ length: 300 }, () => ({ type: "text", text })));
    assert.equal(checkDeliveredTree(ok), null, "1.2 MB is fine for a delivered tree");
  });
});

describe("code banners", () => {
  test("each line is checked", () => {
    assert.deepEqual(codeBanners("systemctl --user restart x\nsystemctl restart y"), { admin: true, runsCode: false });
    assert.deepEqual(codeBanners("echo 'unclosed"), { admin: true, runsCode: true });
    assert.deepEqual(codeBanners("upower --dump"), { admin: false, runsCode: false });
  });

  // bathys_proto::manifest::instructions tests the same cases beyond the shared fixture.
  test("command words built by expansion, and what is only an argument or a redirect target", () => {
    for (const [cmd, admin] of [
      ["$X", true],
      ["FOO=1 \"$CMD\" x", true],
      ["FOO=$HOME env", false],
      ["FOO=1 `x`", true],
      ["echo `id` `date`", false],
      ["echo x >$HOME/.profile", false],
      ["cat < $HOME/x | grep y", false],
      ["echo x > $HOME/a; $HOME/bin/tool", true],
      ["flatpak info org.x.App", false],
      ["flatpak remote-modify --no-gpg-verify x", true],
      ["machinectl list", false],
    ] as const) {
      assert.equal(adminReason(cmd) !== undefined, admin, cmd);
    }
    assert.equal(adminReason("flatpak install -y flathub org.x.App"), "it runs `flatpak install` without `--user`");
    assert.equal(adminReason("X=su; ${X}do true"), "it runs `su`", "the part of `X=su` after `=` is an admin word");
    assert.equal(adminReason("X=s; ${X}udo true"), "its command word `${X}udo` is built by expansion");
  });

  // The port's tables are bathys-proto's (crates/bathys-proto/src/manifest/instructions.rs), in order.
  const RS = join(REPO, "crates", "bathys-proto", "src", "manifest", "instructions.rs");
  test("the tables equal bathys-proto's instructions.rs", { skip: existsSync(RS) ? false : "instructions.rs not present" }, () => {
    const src = readFileSync(RS, "utf8");
    const strings = (body: string) => [...body.matchAll(/"((?:[^"\\]|\\.)*)"/g)].map((m) => JSON.parse(`"${m[1]}"`) as string);
    const list = (name: string) => {
      const m = new RegExp(`const ${name}: &\\[&str\\] = &\\[([\\s\\S]*?)\\];`).exec(src);
      assert.ok(m, name);
      return strings(m[1]!);
    };
    const tables: Record<string, readonly string[]> = {
      ADMIN_WORDS, FLATPAK_SYSTEM_SUBCOMMANDS, USER_FLAG_PROGRAMS, SYSTEM_BUS_PROGRAMS, SYSTEM_BUS_OPTIONS, MACHINECTL_SHELLS, PIPE_SHELLS,
      RESERVED_COMMAND_PREFIXES, COMMAND_STRING_PROGRAMS, PIPE_WRAPPERS,
    };
    for (const [name, value] of Object.entries(tables)) assert.deepEqual([...value], list(name), name);
    assert.equal(MAX_COMMAND_NESTING, Number(/MAX_COMMAND_NESTING: usize = (\d+);/.exec(src)![1]));
    const body = /pub const WRAPPERS: &\[Wrapper\] = &\[([\s\S]*?)\n\];/.exec(src)![1]!;
    const rows = [...body.matchAll(/wrapper\(\s*"([^"]+)",\s*&\[([\s\S]*?)\],\s*(\d+),?\s*\)/g)].map((m) => ({ name: m[1]!, argOptions: strings(m[2]!), operands: Number(m[3]) }));
    assert.deepEqual(WRAPPERS.map((w) => ({ name: w.name, argOptions: [...w.argOptions], operands: w.operands })), rows);
  });
});
