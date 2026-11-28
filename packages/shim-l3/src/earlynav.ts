// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// Early-navigation replay for the game-page slot (§7.3: "replays early presses within 2.5 s").
// Adapted from EnhancedGV src/earlyNav.ts (BSD-3-Clause, Copyright (c) 2026 Featherwolf; see NOTICE).
//
// The slot is added to a page Steam already owns, so there is always a window between the page
// becoming interactive and the slot existing. A D-pad Down in that window moves the cursor from
// the header straight past the slot to the tabs, and when the slot lands the user has skipped a
// section they never saw. So focus moves on the page are remembered while the slot is missing;
// once it is in place and bridged, a crossing of its position during the grace window (with the
// user still below it) is replayed by focusing the slot's first stop: where the press would have
// landed had the slot been there. Only DOM focus is read (Valve's nav sets real focus on its
// active element, so `focusin` mirrors gamepad navigation); nothing is intercepted or swallowed.

export const EARLY_GRACE_MS = 2500;

interface Move {
  from: Element | null;
  to: Element | null;
  at: number;
}

const isBefore = (el: Element, ref: Element): boolean => {
  if (!el.isConnected || !ref.isConnected) return false;
  const rel = ref.compareDocumentPosition(el);
  return !!(rel & 2) && !(rel & 8); // PRECEDING and not CONTAINS
};
const isAfter = (el: Element, ref: Element): boolean => {
  if (!el.isConnected || !ref.isConnected) return false;
  return !!(ref.compareDocumentPosition(el) & 4); // FOLLOWING (a later sibling and its contents)
};

export class EarlyNav {
  private armedAt = 0;
  private armedKey = "";
  private doc: Document | null = null;
  private lastFocused: Element | null = null;
  private moves: Move[] = [];
  private readonly onFocusIn = (e: Event): void => {
    const to = (e.target as Element | null) ?? null;
    if (this.armedAt) {
      this.moves.push({ from: this.lastFocused, to, at: this.now() });
      if (this.moves.length > 8) this.moves.shift();
    }
    this.lastFocused = to;
  };

  constructor(private readonly now: () => number) {}

  /**
   * Start watching focus moves for a fresh page enter. Steam re-renders a route several times
   * while a page settles; re-arming on each would throw away the press we want, so a repeat of
   * the same `pageKey` is a no-op.
   */
  arm(doc: Document | null, pageKey: string): void {
    try {
      if (!doc || pageKey === this.armedKey) return;
      this.armedKey = pageKey;
      if (this.doc !== doc) {
        this.doc?.removeEventListener("focusin", this.onFocusIn, true);
        doc.addEventListener("focusin", this.onFocusIn, true);
        this.doc = doc;
      }
      this.armedAt = this.now();
      this.moves = [];
      this.lastFocused = doc.activeElement;
    } catch {
      // focus history is an optimisation; never let it break the slot
    }
  }

  /** Stop recording (the slot is in place, or we left the page). */
  disarm(): void {
    this.armedAt = 0;
    this.moves = [];
  }

  /** Forget the page, so returning to the same game later arms again. */
  reset(): void {
    this.armedKey = "";
    this.disarm();
  }

  stop(): void {
    this.reset();
    try {
      this.doc?.removeEventListener("focusin", this.onFocusIn, true);
    } catch {
      // ignore
    }
    this.doc = null;
    this.lastFocused = null;
  }

  /**
   * Did the user navigate across the (not yet existing) slot during the grace window, and are
   * they still below it? Consumes the answer: it fires at most once per page enter.
   */
  consumeCrossing(host: Element | null): boolean {
    try {
      if (!host || !host.isConnected || !this.armedAt) return false;
      if (this.now() - this.armedAt > EARLY_GRACE_MS) {
        this.disarm();
        return false;
      }
      const recent = this.moves.filter((m) => m.at >= this.armedAt && !!m.from && !!m.to);
      const crossed = recent.some(
        (m) => m.from !== m.to && !host.contains(m.from!) && !host.contains(m.to!) && isBefore(m.from!, host) && isAfter(m.to!, host),
      );
      // If they crossed the empty slot and came back up, they are already where they wanted to
      // be: pulling them into the slot would be the hijack this is meant to avoid.
      const last = recent[recent.length - 1]?.to;
      const landedBelow = !!last && !host.contains(last) && isAfter(last, host);
      this.disarm();
      return crossed && landedBelow;
    } catch {
      this.disarm();
      return false;
    }
  }
}
