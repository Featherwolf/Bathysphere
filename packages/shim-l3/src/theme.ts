// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// Theme tokens inside Steam: semantic tokens only. The in-Steam renderer is themed through the
// renderer's own `--bs-*` tokens (packages/renderer renderer.css), set from what Steam's page
// looks like around the slot, its text size included. Nothing else is themed: plugins supply no CSS (§3.2 refuses
// `contributes.themes`), no Steam class name is ever handed to a plugin, and the only Steam
// classes read here are the readable ones the pack's `themes` point lists (`DialogButton`,
// `gpfocus`), used to sample colours. Theme tokens are not an L3 point in v1.1 (§7.3): a failed
// theme lookup only means the renderer's defaults are used.

/** The tokens shim-l3 may set (a fixed list; values are checked as CSS colours, font lists or a size). */
import { MOUNT_ATTR } from "./constants";

export const SEMANTIC_TOKENS = ["--bs-bg", "--bs-surface", "--bs-surface-2", "--bs-text", "--bs-text-muted", "--bs-accent", "--bs-focus", "--bs-font", "--bs-lpx"] as const;
export type Token = (typeof SEMANTIC_TOKENS)[number];

function isColour(win: (Window & typeof globalThis) | null, v: string): boolean {
  if (!v || v.length > 64) return false;
  try {
    return !!win?.CSS?.supports?.("color", v);
  } catch {
    return false;
  }
}

const transparent = (v: string): boolean => v === "transparent" || /^rgba\([^)]*,\s*0\)$/.test(v.replace(/\s+/g, " "));

/**
 * Tokens for a renderer drawn at `at` (an element of Steam's page): the page's text colour, font
 * and size, Steam's button surface colour when a `.DialogButton` is on the page, and a transparent
 * background so the slot sits on Steam's own background.
 */
export function steamTokens(at: Element | null, classes: { dialogButton?: string | undefined; gpfocus?: string | undefined }): Partial<Record<Token, string>> {
  const out: Partial<Record<Token, string>> = { "--bs-bg": "transparent" };
  const doc = at?.ownerDocument;
  const win = (doc?.defaultView as (Window & typeof globalThis) | null) ?? null;
  if (!doc || !win || typeof win.getComputedStyle !== "function") return out;
  try {
    const cs = win.getComputedStyle(at!);
    if (isColour(win, cs.color)) out["--bs-text"] = cs.color;
    const font = cs.fontFamily;
    if (font && font.length <= 200 && /^[\w\s,"'-]+$/.test(font)) out["--bs-font"] = font;
    // Steam keeps its text in fixed CSS px (it zooms the whole page for the screen), so body text
    // (20 logical px) takes Steam's own text size, whatever the slot's width.
    const px = parseFloat(cs.fontSize);
    if (px >= 8 && px <= 48) out["--bs-lpx"] = `${px / 20}px`;
    // Steam's own, never a plugin's element in an element-tree mount (§6.8 rule 8 lets it write the names)
    const steams = (cls: string): Element | undefined => [...doc.querySelectorAll(`.${cls}`)].find((e) => !e.closest(`[${MOUNT_ATTR}]`));
    if (classes.dialogButton) {
      const b = steams(classes.dialogButton);
      if (b) {
        const bs = win.getComputedStyle(b);
        if (isColour(win, bs.backgroundColor) && !transparent(bs.backgroundColor)) {
          out["--bs-surface"] = bs.backgroundColor;
          out["--bs-surface-2"] = bs.backgroundColor;
        }
      }
    }
    if (classes.gpfocus) {
      const f = steams(classes.gpfocus);
      if (f) {
        const fs = win.getComputedStyle(f);
        for (const c of [fs.outlineColor, fs.borderTopColor]) {
          if (isColour(win, c) && !transparent(c)) {
            out["--bs-focus"] = c;
            break;
          }
        }
      }
    }
  } catch {
    // keep what we have
  }
  return out;
}
