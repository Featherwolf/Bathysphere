// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// Focus helpers. Adapted from EnhancedGV src/focus.ts (BSD-3-Clause, Copyright (c) 2026 Featherwolf; see NOTICE).

/**
 * Move gamepad focus to the first focus stop inside `root` (Valve's nav reacts to real DOM focus,
 * which is how decky-ui's own autoFocus works). Used when a placeholder the user stands on is
 * replaced by content, and when replaying a press that landed before the slot existed.
 */
export function focusFirstStop(root: Element | null | undefined, selector = '[tabindex]:not([tabindex="-1"])'): boolean {
  try {
    if (!root || !root.isConnected) return false;
    const all = Array.from(root.querySelectorAll<HTMLElement>(selector));
    // Prefer a laid-out stop, but never give up because the measurement is unavailable.
    const visible = all.filter((el) => el.offsetParent !== null || (el.getClientRects?.().length ?? 0) > 0);
    const target = visible[0] ?? all[0] ?? ((root as HTMLElement).hasAttribute?.("tabindex") ? (root as HTMLElement) : null);
    if (!target) return false;
    target.focus();
    return root.ownerDocument.activeElement === target;
  } catch {
    return false;
  }
}

/**
 * Centre an element in the viewport with an instant scroll (never smooth: held navigation moves
 * focus faster than a smooth scroll animates, which made the page look frozen in EnhancedGV).
 * Valve's nav scroller consults a focused node's own `fnScrollIntoViewHandler` first; a non-false
 * return means handled.
 */
export function centerInView(el: Element | null | undefined): boolean {
  try {
    if (!el || typeof (el as HTMLElement).scrollIntoView !== "function") return false;
    (el as HTMLElement).scrollIntoView({ block: "center", behavior: "auto" });
    return true;
  } catch {
    return false;
  }
}
