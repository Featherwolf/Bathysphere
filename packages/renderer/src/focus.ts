// SPDX-License-Identifier: MIT
/**
 * The focus engine (SPEC §6.6): spatial D-pad/arrow navigation between focus stops, A/B/X/Y and
 * LB/RB dispatch, the legend of the focused stop, centring a focused stop (EnhancedGV focus.ts:
 * an instant `scrollIntoView({block: "center"})`, never smooth, so held navigation keeps up), and
 * focus restore by key (or path) across re-renders: the same stop if it is still there, else the
 * next focusable stop in reading order, else the previous one.
 *
 * Stops are registered by the views with a {@link StopSpec}; the engine never inspects plugin data.
 * Only stops inside the topmost layer (fullscreen viewer, select popup, host dialog, modal, then the
 * surface) can take focus.
 */
import type { Direction, LegendEntry, StopInfo } from "./types.js";

export interface Rect {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

export interface ActionSpec {
  label: string;
  run: () => void;
}

export interface StopSpec {
  /** Restore identity: `k:<key>…` or `p:<path>…`, plus a part suffix for host-owned parts. */
  id: string;
  /** Node type or host part. */
  type: string;
  /** A readable stop: no A action and no A legend (§6.6). */
  readable?: boolean;
  /** Accessible label for introspection (default: the element's text). */
  label?: () => string;
  /** The A legend, or `null` when A does nothing. */
  a?: () => string | null;
  onA?: () => void;
  x?: () => ActionSpec | null;
  y?: () => ActionSpec | null;
  /** Consume a direction (sliders, host-owned galleries). */
  onDir?: (dir: Direction, repeat: boolean) => boolean;
  /** Consume B before the layer closes (e.g. leaving a text field). */
  onB?: () => boolean;
  canFocus?: () => boolean;
  onFocus?: () => void;
  onBlur?: () => void;
  /** Centre horizontally as well (thumbnail strips). */
  scrollInline?: boolean;
  /** `false`: the view handles pointer input itself. */
  pointer?: boolean;
  /** More legend entries (e.g. the D-pad for a slider). */
  extra?: () => LegendEntry[];
}

export interface FocusHost {
  rectOf(el: Element): Rect | null;
  /** The scope root of the topmost layer. */
  scopeRoot(): Element;
  /** The layer label for B. */
  bLabel(): string;
  /** Whether a tabs strip is reachable with LB/RB in the active layer. */
  hasTabs(): boolean;
  pointerEnabled(): boolean;
  /**
   * Whether the renderer moves DOM focus to the focused stop (`tabindex="-1"` and `focus()`).
   * False when the host owns DOM focus (shim-l3 inside a Steam Focusable): focus is then only the
   * renderer's own state and the `bs-focused` class.
   */
  domFocusEnabled(): boolean;
  onPointerActivate(el: Element, spec: StopSpec): void;
  focusChanged(): void;
  strings: { switchTab: string };
  headless: boolean;
}

interface Entry {
  el: Element;
  spec: StopSpec;
  id: string;
  cleanup: () => void;
}

export interface OrderSnapshot {
  ids: string[];
  focusedId: string | null;
}

const isVertical = (d: Direction): boolean => d === "up" || d === "down";

export class FocusEngine {
  private entries = new Map<Element, Entry>();
  private byId = new Map<string, Entry>();
  focused: Element | null = null;
  focusedId: string | null = null;
  /** The x (vertical moves) and y (horizontal moves) the user is travelling along. */
  private anchorX: number | null = null;
  private anchorY: number | null = null;
  private snapshot: OrderSnapshot = { ids: [], focusedId: null };
  private repairQueued = false;
  /** A text field is being edited (keys go to the input). */
  editing: Element | null = null;

  constructor(private host: FocusHost) {}

  /** Whether the renderer moves DOM focus (see {@link FocusHost.domFocusEnabled}). */
  get domFocus(): boolean {
    return this.host.domFocusEnabled();
  }

  register(el: Element, spec: StopSpec): () => void {
    const old = this.entries.get(el);
    if (old) old.cleanup();
    let id = spec.id;
    for (let n = 2; this.byId.has(id) && this.byId.get(id)!.el !== el; n++) id = `${spec.id}#${n}`;
    el.classList.add("bs-stop");
    if (spec.readable) el.classList.add("bs-read");
    if (this.host.domFocusEnabled()) el.setAttribute("tabindex", "-1");
    el.setAttribute("data-bs-stop", id);
    const listeners: (() => void)[] = [];
    if (spec.pointer !== false && this.host.pointerEnabled()) {
      const onClick = (e: Event): void => {
        e.preventDefault();
        this.host.onPointerActivate(el, entry.spec);
      };
      el.addEventListener("click", onClick);
      listeners.push(() => el.removeEventListener("click", onClick));
    }
    const entry: Entry = {
      el,
      spec,
      id,
      cleanup: () => {
        for (const l of listeners) l();
        this.entries.delete(el);
        if (this.byId.get(id) === entry) this.byId.delete(id);
        if (this.focused === el) {
          el.classList.remove("bs-focused");
          this.focused = null;
          this.queueRepair();
        }
      },
    };
    this.entries.set(el, entry);
    this.byId.set(id, entry);
    return () => entry.cleanup();
  }

  spec(el: Element | null): StopSpec | null {
    return el ? (this.entries.get(el)?.spec ?? null) : null;
  }

  idOf(el: Element): string | null {
    return this.entries.get(el)?.id ?? null;
  }

  elById(id: string): Element | null {
    const e = this.byId.get(id);
    return e && e.el.isConnected ? e.el : null;
  }

  private usable(e: Entry, scope: Element): boolean {
    if (!e.el.isConnected || !scope.contains(e.el)) return false;
    if (e.spec.canFocus && !e.spec.canFocus()) return false;
    for (let n: Element | null = e.el; n && n !== scope; n = n.parentElement) if (n.hasAttribute("hidden")) return false;
    if (!this.host.headless) {
      const r = this.host.rectOf(e.el);
      if (!r || (r.right - r.left === 0 && r.bottom - r.top === 0)) return false;
    }
    return true;
  }

  /** Focus stops of the active layer in reading (document) order. */
  stops(scope: Element = this.host.scopeRoot()): Element[] {
    const out: Element[] = [];
    const walk = (n: Element): void => {
      const e = this.entries.get(n);
      if (e && this.usable(e, scope)) out.push(n);
      for (let c = n.firstElementChild; c; c = c.nextElementSibling) walk(c);
    };
    walk(scope);
    return out;
  }

  info(el: Element): StopInfo {
    const e = this.entries.get(el)!;
    const label = e.spec.label ? e.spec.label() : (el.getAttribute("aria-label") ?? (el.textContent ?? "").replace(/\s+/g, " ").trim());
    return { id: e.id, type: e.spec.type, role: el.getAttribute("role"), label, readable: !!e.spec.readable };
  }

  /** Record the reading order of the active layer (before a re-render). */
  takeSnapshot(): OrderSnapshot {
    const ids = this.stops().map((el) => this.entries.get(el)!.id);
    this.snapshot = { ids, focusedId: this.focusedId };
    return this.snapshot;
  }

  private queueRepair(): void {
    if (this.repairQueued) return;
    this.repairQueued = true;
    queueMicrotask(() => {
      this.repairQueued = false;
      this.repair();
    });
  }

  /**
   * After a re-render: keep focus on the same stop, else the stop with the same id, else the next
   * stop (in the old reading order) that still exists, else the previous one, else the first.
   */
  repair(snapshot: OrderSnapshot = this.snapshot, scroll = true): void {
    const scope = this.host.scopeRoot();
    if (this.focused && this.entries.has(this.focused) && this.usable(this.entries.get(this.focused)!, scope)) {
      // Same element: its id may have changed (a key appeared); keep it.
      this.focusedId = this.entries.get(this.focused)!.id;
      this.host.focusChanged();
      return;
    }
    const want = snapshot.focusedId ?? this.focusedId;
    const tryId = (id: string): Element | null => {
      const e = this.byId.get(id);
      return e && this.usable(e, scope) ? e.el : null;
    };
    let target: Element | null = want ? tryId(want) : null;
    if (!target && want) {
      const i = snapshot.ids.indexOf(want);
      if (i >= 0) {
        for (let j = i + 1; j < snapshot.ids.length && !target; j++) target = tryId(snapshot.ids[j]!);
        for (let j = i - 1; j >= 0 && !target; j--) target = tryId(snapshot.ids[j]!);
      }
    }
    if (!target) target = this.stops(scope)[0] ?? null;
    if (target) this.focus(target, { scroll, anchor: true });
    else {
      this.focused = null;
      this.focusedId = null;
      this.host.focusChanged();
    }
  }

  focus(el: Element, opts: { scroll?: boolean; anchor?: boolean; dir?: Direction } = {}): void {
    const entry = this.entries.get(el);
    if (!entry) return;
    const prev = this.focused;
    if (prev && prev !== el) {
      prev.classList.remove("bs-focused");
      this.entries.get(prev)?.spec.onBlur?.();
    }
    this.focused = el;
    this.focusedId = entry.id;
    el.classList.add("bs-focused");
    const html = el as HTMLElement;
    if (this.editing && this.editing !== el) this.editing = null;
    if (typeof html.focus === "function" && !this.editing && this.host.domFocusEnabled()) html.focus({ preventScroll: true });
    if (prev !== el) entry.spec.onFocus?.();
    if (opts.scroll !== false && typeof html.scrollIntoView === "function") {
      html.scrollIntoView({ block: "center", inline: entry.spec.scrollInline ? "center" : "nearest", behavior: "instant" as ScrollBehavior });
    }
    const r = this.host.rectOf(el);
    if (r) {
      const cx = (r.left + r.right) / 2;
      const cy = (r.top + r.bottom) / 2;
      if (opts.anchor || this.anchorX === null || this.anchorY === null) {
        // A direct focus travels from the stop's leading edge (reading order): moving down from a
        // full-width stop into a row lands on the row's first stop, not its middle.
        this.anchorX = r.left + Math.min((r.right - r.left) / 2, 48);
        this.anchorY = r.top + Math.min((r.bottom - r.top) / 2, 24);
      } else if (opts.dir && isVertical(opts.dir)) {
        this.anchorY = cy;
      } else {
        this.anchorX = cx;
      }
    }
    this.takeSnapshotQuiet();
    this.host.focusChanged();
  }

  private takeSnapshotQuiet(): void {
    try {
      this.snapshot = { ids: this.stops().map((e) => this.entries.get(e)!.id), focusedId: this.focusedId };
    } catch {
      /* layout not ready */
    }
  }

  /** Focus the first stop of the active layer if nothing there has focus. */
  ensure(): Element | null {
    const scope = this.host.scopeRoot();
    if (this.focused && this.entries.has(this.focused) && this.usable(this.entries.get(this.focused)!, scope)) return this.focused;
    const first = this.stops(scope)[0];
    if (first) this.focus(first, { anchor: true });
    return first ?? null;
  }

  /** Spatial move; returns whether focus moved. */
  move(dir: Direction): boolean {
    const scope = this.host.scopeRoot();
    const cur = this.focused && this.entries.has(this.focused) && this.usable(this.entries.get(this.focused)!, scope) ? this.focused : null;
    if (!cur) return this.ensure() !== null;
    const from = this.host.rectOf(cur);
    if (!from) return false;
    const cands: { el: Element; r: Rect }[] = [];
    for (const el of this.stops(scope)) {
      if (el === cur || el.contains(cur) || cur.contains(el)) continue;
      const r = this.host.rectOf(el);
      if (r) cands.push({ el, r });
    }
    const target = pick(from, cands, dir, this.anchorX ?? (from.left + from.right) / 2, this.anchorY ?? (from.top + from.bottom) / 2);
    if (!target) return false;
    this.focus(target, { dir });
    return true;
  }

  legend(): LegendEntry[] {
    const out: LegendEntry[] = [];
    const spec = this.spec(this.focused);
    if (spec && !spec.readable) {
      const a = spec.a?.();
      if (a) out.push({ button: "a", label: a });
    }
    if (spec?.extra) out.push(...spec.extra());
    const x = spec?.x?.();
    if (x) out.push({ button: "x", label: x.label });
    const y = spec?.y?.();
    if (y) out.push({ button: "y", label: y.label });
    if (this.host.hasTabs()) out.push({ button: "lb/rb", label: this.host.strings.switchTab });
    out.push({ button: "b", label: this.host.bLabel() });
    return out;
  }
}

/**
 * Pick the stop to move to. A candidate must lie beyond the current stop's edge in the direction
 * of travel. Horizontal moves stay within the current visual line (the candidate overlaps the
 * current stop vertically). Vertical moves take the nearest line (score = gap + 2 × horizontal
 * miss); within that line, the stop closest to the x being travelled along wins, so moving up and
 * down through a list keeps its column (Steam's MAINTAIN_X entry).
 */
export function pick(from: Rect, cands: { el: Element; r: Rect }[], dir: Direction, anchorX: number, anchorY: number): Element | null {
  const vertical = isVertical(dir);
  const tol = 2;
  const beyond = cands.filter(({ r }) => {
    switch (dir) {
      case "down":
        return r.top >= from.bottom - tol || (r.top > from.top + tol && (r.top + r.bottom) / 2 > from.bottom);
      case "up":
        return r.bottom <= from.top + tol || (r.bottom < from.bottom - tol && (r.top + r.bottom) / 2 < from.top);
      case "right":
        return r.left >= from.right - tol;
      case "left":
        return r.right <= from.left + tol;
    }
  });
  const overlap = (a0: number, a1: number, b0: number, b1: number): number => Math.min(a1, b1) - Math.max(a0, b0);
  const scored: { el: Element; r: Rect; score: number }[] = [];
  for (const c of beyond) {
    const { r } = c;
    if (vertical) {
      const gap = dir === "down" ? Math.max(0, r.top - from.bottom) : Math.max(0, from.top - r.bottom);
      const ov = overlap(from.left, from.right, r.left, r.right);
      const miss = ov > 0 ? 0 : -ov;
      scored.push({ ...c, score: gap + 2 * miss });
    } else {
      const ov = overlap(from.top, from.bottom, r.top, r.bottom);
      if (ov <= 0) continue;
      const gap = dir === "right" ? Math.max(0, r.left - from.right) : Math.max(0, from.left - r.right);
      scored.push({ ...c, score: gap });
    }
  }
  if (scored.length === 0) return null;
  scored.sort((a, b) => a.score - b.score);
  const best = scored[0]!;
  // The best candidate's line: candidates overlapping it on the cross axis of travel.
  const line = scored.filter((c) =>
    vertical ? overlap(best.r.top, best.r.bottom, c.r.top, c.r.bottom) > 0 && c.score <= best.score + Math.max(48, (best.r.bottom - best.r.top) * 1.5) : overlap(best.r.left, best.r.right, c.r.left, c.r.right) > 0 && c.score <= best.score + 1,
  );
  const dist = (c: { r: Rect }): number => {
    if (vertical) {
      if (anchorX >= c.r.left && anchorX <= c.r.right) return 0;
      return Math.min(Math.abs(anchorX - c.r.left), Math.abs(anchorX - c.r.right));
    }
    if (anchorY >= c.r.top && anchorY <= c.r.bottom) return 0;
    return Math.min(Math.abs(anchorY - c.r.top), Math.abs(anchorY - c.r.bottom));
  };
  line.sort((a, b) => dist(a) - dist(b) || a.score - b.score);
  return (line[0] ?? best).el;
}
