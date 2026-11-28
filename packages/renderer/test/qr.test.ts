// SPDX-License-Identifier: MIT
/**
 * QR codes (src/qr.ts, src/vendor/qrcodegen.ts): the symbols are module for module the ones of the
 * Rust qrcodegen 1.8.0 crate that Home and the overlay draw (error correction M, automatic version
 * and mask); the renderer draws one on the openUrl sheet and on Run-this-yourself step URLs.
 */
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { describe, test } from "node:test";
import { createHeadlessRenderer } from "../src/headless.js";
import { qrModules } from "../src/qr.js";
import type { HElement } from "../src/headless/dom.js";

/** Produced with `qrcodegen::QrCode::encode_text(text, QrCodeEcc::Medium)` (crate 1.8.0). */
const VECTORS: { text: string; version: number; sha256: string }[] = [
  { text: "https://store.steampowered.com/app/570", version: 3, sha256: "8042335f61f3cc0a5b945298c87dcd2dff51e265c0fece4c746237e75a8cb880" },
  { text: "0123456789012345678901234567890", version: 1, sha256: "af78997a3e1a2aef4fa2eb28decae513ff94b2de43e364a25117f963cba17f9e" },
  { text: "HTTPS://EXAMPLE.COM/ABC-123", version: 2, sha256: "016f05142effeb86acecd71edac33b66b21d411e12bc96853d4141200976322d" },
  { text: "https://example.com/café?q=üñïçødé&x=日本", version: 4, sha256: "dacf3e9ea461fba724d9337a3530a3551676742fb0069ccc441de4535a55ed0f" },
  { text: "https://github.com/user/repo/releases/download/v1.2.3/tool-linux-x86_64.tar.gz", version: 5, sha256: "618f4c787ed43972d2f1766ca3310a49773676b1b2dfabc69fc43e9280bf3c5b" },
  { text: `https://a.example.com/${"x".repeat(300)}`, version: 13, sha256: "485a93e0577cf9c0583d5c8f82fc7b5a7b0c5b24f5a5d8a95ca528fec67b14ad" },
  { text: `https://a.example.com/${"y".repeat(2026)}`, version: 38, sha256: "7709dee67e3c69ba2af508c08da2dee1bd90a51679a3ca245dc1ee0c730ee404" },
  { text: "a", version: 1, sha256: "4f0490da33127a09e9f3609c90a1286a58bc972bba91f98929e1110815397656" },
];

describe("QR codes", () => {
  test("every symbol equals the Rust encoder's", () => {
    for (const v of VECTORS) {
      const m = qrModules(v.text);
      assert.ok(m, v.text.slice(0, 40));
      assert.equal(m.size, v.version * 4 + 17, `${v.text.slice(0, 40)}: version`);
      const bits = m.dark.map((d) => (d ? "1" : "0")).join("");
      assert.equal(createHash("sha256").update(bits).digest("hex"), v.sha256, `${v.text.slice(0, 40)}: modules`);
    }
  });

  test("text that fits no QR code has none", () => {
    assert.equal(qrModules("x".repeat(3000)), null);
  });

  const find = (el: HElement, pred: (e: HElement) => boolean): HElement[] => {
    const out: HElement[] = [];
    const walk = (e: HElement): void => {
      if (pred(e)) out.push(e);
      for (const c of e.children) walk(c);
    };
    walk(el);
    return out;
  };

  test("the openUrl sheet and Run-this-yourself step URLs show the URL's QR code", () => {
    const url = "https://store.steampowered.com/news/app/570";
    const r = createHeadlessRenderer({
      pluginName: "Plug",
      instructions: () => ({ title: "Get the tool", admin: false, steps: [{ text: "Download", url: "https://example.com/tool.tar.gz", sha256: "a".repeat(64) }, { text: "No URL" }] }),
    });
    r.render({ type: "panel", children: [{ type: "instructions", id: "get" }] });
    r.openDialog({ dialogId: "d".repeat(32), kind: "openUrl", title: "Open link", url, domain: "steampowered.com", confirm: false });
    let qrs = find(r.root, (e) => e.classList.contains("bs-qr"));
    assert.equal(qrs.length, 1);
    assert.equal(qrs[0]!.getAttribute("aria-label"), `QR code of ${url}`);
    assert.equal(qrs[0]!.getAttribute("role"), "img");
    r.test.press("b");
    r.test.press("a");
    qrs = find(r.root, (e) => e.classList.contains("bs-qr"));
    assert.equal(qrs.length, 1, "one step has a URL");
    assert.equal(qrs[0]!.getAttribute("aria-label"), "QR code of https://example.com/tool.tar.gz");
    const path = find(qrs[0]!, (e) => e.localName === "path")[0]!;
    assert.match(path.getAttribute("d") ?? "", /^(M\d+ \d+h\d+v1h-\d+z)+$/);
    r.destroy();
  });
});
