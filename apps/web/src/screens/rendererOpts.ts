// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * How the web UI sets up @bathysphere/renderer for a browser rather than a handheld screen: on a
 * phone-width page a logical pixel is 0.85 CSS px (17 px body text, 44 px focus stops, the usual
 * touch sizes) instead of the renderer's 1 px minimum, and on touch screens the first stop is not
 * focused (and scrolled to) when a surface opens.
 */
import type { Theme } from "@bathysphere/renderer";
import type { ThemeChoice } from "../app.js";

const NARROW = "(max-width: 599px)";

function matches(q: string): boolean {
  try {
    return window.matchMedia(q).matches;
  } catch {
    return false;
  }
}

export function rendererTheme(choice: ThemeChoice): Theme {
  return matches(NARROW) ? { mode: choice, tokens: { "--bs-lpx": "0.85px" } } : choice;
}

export function autoFocus(): boolean {
  return !matches("(pointer: coarse)");
}

/** Call `fn` when the page crosses the phone-width boundary; returns the unsubscribe. */
export function onWidthClass(fn: () => void): () => void {
  try {
    const mq = window.matchMedia(NARROW);
    mq.addEventListener("change", fn);
    return () => mq.removeEventListener("change", fn);
  } catch {
    return () => undefined;
  }
}
