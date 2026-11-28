// SPDX-License-Identifier: MIT
/** Theme tokens (`setTheme`): a token value cannot load a resource or break out of its declaration. */
import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { safeTokenValue } from "../src/core.js";

describe("theme token values", () => {
  test("colours, lengths, fonts and arithmetic pass", () => {
    for (const v of ["#123456", "transparent", "rgb(1, 2, 3)", "rgba(255,255,255,0.1)", "oklch(70% 0.1 200)", "color-mix(in srgb, red 20%, blue)", "0.85px", "calc((1px + 2px) * 3)", "var(--bs-bg)", '"Motiva Sans", Arial, sans-serif', "clamp(10px, 2vw, 20px)"]) {
      assert.equal(safeTokenValue(v), true, v);
    }
  });
  test("anything that loads, escapes or ends the declaration is refused", () => {
    for (const v of [
      "url(https://evil.test/x)",
      "URL(https://evil.test/x)",
      "url (https://evil.test/x)",
      "\\75rl(https://evil.test/x)",
      "u\\rl(x)",
      "image-set('https://evil.test/x' 1x)",
      "src(https://evil.test/x)",
      "element(#x)",
      "cross-fade(url(a), url(b))",
      "red; background: url(https://evil.test/x)",
      "red} body{background:red",
      "@import 'x'",
      "red !important",
      "</style><script>1</script>",
      "expression(alert(1))",
      "paint(x)",
      "x".repeat(513),
      42,
      null,
    ]) {
      assert.equal(safeTokenValue(v), false, String(v));
    }
  });
});
