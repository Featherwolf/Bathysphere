// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// Element trees in Steam (SPEC §6.8, §6.9): a plugin with the element look is drawn from its own
// HTML and SVG elements, Steam's components by name and its CSS, through Steam's own React.
//
// - Elements are made with createElement from the props hostd checked: attributes as React takes
//   them, inline styles as an object (React sets each property; never text), handler ids as
//   functions that send `ui.event`. No HTML or script sink, no `on*` string, no URL that runs code:
//   an `img` loads only host media, a `video` only `@steam-media`, an `a` has no `href` (a click
//   sends `link.open`), a `form` submits nothing. An element's `html` arrives as hostd's sanitised
//   `doc`, drawn inside it as plain elements with richText's readable stops.
// - Components are Steam's (elements.ts), or host-written from Steam's components and class names
//   to Decky's public props (PanelSection, PanelSectionRow, ButtonItem, Button, SimpleModal). A slot
//   (React content in a component prop) is drawn in a mount of its own, wherever Steam puts it; a
//   main-window tree's slots only in that window (hostd counts them there).
// - Every mount is a host element with `contain: layout paint` and `isolation: isolate`, inline with
//   `!important`, around the element carrying `data-bs-plugin`, which plugin CSS is scoped to.
// - Events carry the `rev` of the tree their handler was drawn from (§8.2): the innermost element
//   or component with a handler sends one `ui.event` (the stand-ins bubble it; the DOM event goes on
//   to Steam's own listeners), cut down as rule 6 says; moves, wheels, scrolls and video time
//   updates at most 10 a second per element.
// - What the user types in an `input`, `textarea` or `TextField` stays while it has focus.
// - Refs: the boxes of nodes with `ref` and their element children (a component's first host
//   node) go to hostd with `ui.layout` (at most 10 reports a second, 2,000 boxes a report, the rest
//   in the next), and hostd's `ref` pushes run on them; a `focus` without a user activation only
//   once after a gamepad or keyboard move brought Steam's focus into the mount; none while a host
//   dialog of the instance is open.
// - Modals open through Steam's modal manager with a host bar first, which the plugin can neither
//   cover nor style; B and a tap outside close one at once through hostd, whatever its props say,
//   and so does an error in it. A slot has an error boundary of its own (Steam may draw it in a
//   root of its own).
import type { Elements } from "../elements";
import { confine, MODALS, pause } from "../elements";
import { GAMEPAD, MOUNT_ATTR } from "../constants";
import { child, hostNode, TAG, walk, type Fiber } from "../fiber";
import { focusFirstStop } from "../focusutil";
import { isSteamMedia } from "../media";
import { Notices, useNotices, type El, type SteamReact } from "../react";
import { get, isBag, isObject } from "../util";
import { groupBlocks, linksOf, playDashInto, type Block, type DashHandle, type Inline } from "@bathysphere/renderer";
import { HOST_LINE_SECRET } from "./preprocess";
import { budget } from "./budget";

import { errorBoundary } from "./slot";

/** Is `u`, a checked `@steam-media` URL, a DASH manifest (a `.mpd` path)? */
const isManifest = (u: unknown): u is string => typeof u === "string" && /\.mpd$/i.test(new URL(u).pathname);

export interface Node {
  key: string;
  text?: string;
  slot?: string;
  tag?: string;
  props?: Record<string, unknown>;
  children?: Node[];
  ref?: true;
  doc?: { blocks?: Block[] };
}

const MOUNT = MOUNT_ATTR;
const MAX_BOXES = 2000;
/** `ui.layout` reports at most 10 a second (rule 11). */
const LAYOUT_MS = 100;
const MAX_VALUE = 1024;
/** richText's readable stops (§6.4's default chunk). */
const CHUNK = 600;
const COALESCED = /^on(PointerMove|MouseMove|Wheel|Scroll|TimeUpdate)$/;
/** Attributes React takes as booleans, by their HTML names. */
const BOOL: Record<string, string> = { hidden: "hidden", disabled: "disabled", checked: "checked", selected: "selected", readonly: "readOnly", multiple: "multiple", open: "open", muted: "muted", loop: "loop", autoplay: "autoPlay", playsinline: "playsInline" };
const NAMES: Record<string, string> = { class: "className", for: "htmlFor", tabindex: "tabIndex", maxlength: "maxLength", colspan: "colSpan", rowspan: "rowSpan" };
/** Component props the host keeps (B, the D-pad and a modal's closing are the host's, §6.8 rules 9 and 12). */
const HOSTS = new Set(["onCancelButton", "onGamepadDirection", "onEscKeypress", "bCancelDisabled", "bDisableBackgroundDismiss"]);
const CLASS_PROPS = new Set(["className", "focusClassName", "focusWithinClassName", "modalClassName"]);
/** The elements an `html` may be on, drawn as blocks (rule 2; hostd keeps it to these). */
const FLOW = new Set(["article", "aside", "blockquote", "caption", "dd", "details", "dialog", "div", "fieldset", "figcaption", "figure", "footer", "form", "header", "li", "main", "nav", "section", "td", "th"]);
/** Void elements: React throws for one with children (hostd drops them first). */
const VOID = new Set(["area", "br", "col", "hr", "img", "input", "source", "track", "wbr"]);
/** Readable-class dialog parts that Steam's components draw as headings. */
const HEADINGS: Record<string, number> = { DialogSubHeader: 3, DialogControlsSectionHeader: 3 };
const EVENT_FIELDS = ["key", "code", "repeat", "shiftKey", "ctrlKey", "altKey", "button", "clientX", "clientY", "deltaX", "deltaY", "newState"];
const TARGET_FIELDS = ["scrollLeft", "scrollTop", "currentTime", "duration", "paused"];

/**
 * Never made, whatever a tree holds (hostd drops them first, rule 4): elements that load or run
 * code, and props that are an HTML sink, an `on*` string or a URL that could run code.
 */
const BLOCKED = new Set(["script", "iframe", "frame", "frameset", "object", "embed", "link", "meta", "base", "template", "noscript", "portal", "math", "html", "head", "body", "title", "foreignObject", "image"]);
const UNSAFE = /^(on|dangerously|formaction$|action$|srcset$|srcdoc$|xlink|data-bathysphere)/i;
const isHandler = (k: string, v: unknown): v is string => /^on[A-Z]/.test(k) && !/Description$/.test(k) && typeof v === "string" && /^h:\d+$/.test(v);
const prim = (v: unknown): boolean => ["string", "number", "boolean"].includes(typeof v);

/** Its JSON's length in UTF-8 bytes, as hostd counts it. */
export const jsonBytes = (v: unknown): number => new TextEncoder().encode(JSON.stringify(v)).length;

/** An object `value` within 1 KiB (rule 6): a long `target.value` is shortened, else the value is left out. */
function fit(v: Record<string, unknown>): Record<string, unknown> | undefined {
  if (jsonBytes(v) <= MAX_VALUE) return v;
  const t = v["target"] as Record<string, unknown> | undefined;
  const s = t?.["value"];
  if (typeof s !== "string") return undefined;
  // the longest start of it that fits, as hostd counts it (escapes included); it never ends inside a pair,
  // since a lone half is a six-byte escape and the whole pair four bytes
  let [lo, hi] = [0, s.length];
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    t!["value"] = s.slice(0, mid);
    if (jsonBytes(v) <= MAX_VALUE) lo = mid;
    else hi = mid - 1;
  }
  t!["value"] = s.slice(0, lo);
  return jsonBytes(v) <= MAX_VALUE ? v : undefined;
}

/** Native events a handler sent already: only the innermost handler of an event sends it (rule 6). */
const sentEvents = new WeakSet<object>();
/**
 * True the first time a handler sees this event (or for a value that is no event). React gives one
 * native event's enter and leave to each element entered or left: those all go.
 */
function first(a: unknown, prop: string): boolean {
  if (/^on(Mouse|Pointer)(Enter|Leave)$/.test(prop)) return true;
  const ne = isBag(a) ? (get(a, "nativeEvent") ?? a) : null;
  if (!isBag(ne) || typeof get(ne, "type") !== "string" || typeof get(ne, "stopPropagation") !== "function") return true;
  if (sentEvents.has(ne)) return false;
  sentEvents.add(ne);
  return true;
}

/** An event cut down to `type`, `target.value`/`checked`, the rule's fields and five of its target's (rule 6). */
export function eventValue(e: unknown): Record<string, unknown> | undefined {
  if (!isBag(e)) return undefined;
  const out: Record<string, unknown> = {};
  const ne = get(e, "nativeEvent");
  const type = get(e, "type");
  if (typeof type === "string") out["type"] = type;
  const tg = get(e, "target");
  const tv: Record<string, unknown> = {};
  if (typeof get(tg, "value") === "string") tv["value"] = get(tg, "value");
  if (typeof get(tg, "checked") === "boolean") tv["checked"] = get(tg, "checked");
  if (Object.keys(tv).length) out["target"] = tv;
  for (const k of EVENT_FIELDS) {
    const v = get(e, k) ?? get(ne, k);
    if (prim(v)) out[k] = v;
  }
  for (const k of TARGET_FIELDS) {
    const v = get(tg, k);
    if (typeof v === "number" ? Number.isFinite(v) : typeof v === "boolean") out[k] = v;
  }
  return fit(out);
}

/** A component handler's first argument as its `value` (rule 6). */
export function componentValue(name: string, prop: string, a: unknown): unknown {
  if (a === undefined || a === null) return undefined;
  if (prim(a)) return typeof a === "number" && !Number.isFinite(a) ? undefined : a;
  if (!isBag(a)) return undefined;
  if (/^Dropdown/.test(name) && prop === "onChange") return prim(get(a, "data")) ? { data: get(a, "data") } : undefined;
  const d = get(a, "detail");
  if (isBag(d) && typeof get(d, "button") === "number") return { detail: { button: get(d, "button") } };
  if (typeof get(a, "type") === "string" || isBag(get(a, "target")) || isBag(get(a, "nativeEvent"))) return eventValue(a);
  return undefined;
}

/** Set `v` at a slot's path (`label`, `rgOptions/2/label`) in a copy of `props`. */
function setPath(props: Record<string, unknown>, path: string[], v: unknown): void {
  let o: Record<string, unknown> = props;
  for (let i = 0; i < path.length - 1; i++) {
    const k = path[i]!;
    const next = o[k];
    const copy = Array.isArray(next) ? [...next] : isObject(next) ? { ...next } : /^\d+$/.test(path[i + 1]!) ? [] : {};
    o[k] = copy;
    o = copy as Record<string, unknown>;
  }
  o[path[path.length - 1]!] = v;
}

/**
 * User moves of Steam's focus, per document: did a gamepad button or a key (never a DOM focus
 * event or the pointer) bring the focus where it is? A focus within a second of one counts.
 */
interface Moves {
  at: number;
  byMove: boolean;
  /** When the focus last moved. */
  focusAt: number;
  /** When each plugin last committed one of its trees in the document. */
  commits: Map<string, number>;
  /** When the window was last hidden or shown (its frames' clock): a frame across it is no frame. */
  visAt: number;
}
const moves = new Map<Document, { st: Moves; off: () => void }>();
function moveTracker(doc: Document): Moves {
  let m = moves.get(doc);
  if (!m) {
    // a window that went (a Quick Access menu made again) keeps no tracker
    for (const [d, x] of moves) if (!d.defaultView) (x.off(), moves.delete(d));
    const st: Moves = { at: -Infinity, byMove: false, focusAt: -Infinity, commits: new Map(), visAt: -Infinity };
    const on: [string, () => void][] = [
      ["keydown", () => void (st.at = Date.now())],
      ["vgp_onbuttondown", () => void (st.at = Date.now())],
      ["pointerdown", () => void (st.at = -Infinity)],
      ["focusin", () => void ((st.byMove = Date.now() - st.at < 1000), (st.focusAt = Date.now()))],
      ["visibilitychange", () => void (st.visAt = doc.defaultView?.performance.now() ?? Infinity)],
    ];
    for (const [t, f] of on) doc.addEventListener(t, f, true);
    moves.set(doc, (m = { st, off: () => on.forEach(([t, f]) => doc.removeEventListener(t, f, true)) }));
  }
  return m.st;
}

/** Teardown: the move trackers' listeners go. */
export function untrackMoves(): void {
  for (const m of moves.values()) m.off();
  moves.clear();
}

export type Send = (op: "ui.event" | "link.open" | "ui.layout" | "ui.paint", p: Record<string, unknown>) => void;

/** The frame backstop (rule 15): 10 frames averaging over 60 ms (16 frames a second) are slow; one frame over 1 s is a stall. */
const MEAN_FRAMES = 10;
const SLOW_MEAN = 60;
const STALL_MS = 1000;
/** Trials that found the frames the plugin's (faster with its mounts hidden): 3 within 30 s turn its look off. */
const STRIKES = 3;
const STRIKE_MS = 30_000;
/** Frames sampled one by one after a draw or a slow sample; then a probe a second (the main thread's delay and one frame). */
const EVERY_FRAMES = 60;
const PROBE_MS = 1000;

/**
 * Does the frame backstop act (try a plugin by hiding its mounts, then turn its look off)? Not until it is tuned on
 * a device: until then, when frames get slow while a plugin's mount shows, it reports the plugin once a window
 * (`ui.paint` `slowMs`, which hostd logs), hides nothing, and samples it there no more. Device tuning and the tests turn it on
 * with `globalThis.__bsBackstop` (a plugin's code never runs in Steam).
 */
const acts = (): boolean => (globalThis as { __bsBackstop?: unknown }).__bsBackstop === true;

/** Plugins whose element look the frame backstop turned off (the frame, ms), and each plugin's live targets (rule 15 acts on all its mounts). */
const slowPlugins = new Map<string, number>();
/** The plugins the backstop reported in each window. */
const reported = new WeakMap<Document, Set<string>>();
const targetsOf = new Map<string, Set<Target>>();
/** The host layer's element (rule 10). */
export const LAYER_ATTR = "data-bathysphere-l3-layer";
/** Its look: the whole window, on an opaque host background, set inline with `!important`. */
const LAYER_STYLE: [string, string][] = [
  ["position", "fixed"], ["inset", "0"], ["width", "100%"], ["height", "100%"], ["max-width", "none"], ["max-height", "none"],
  ["margin", "0"], ["padding", "16px"], ["border", "0"], ["box-sizing", "border-box"], ["overflow", "hidden"],
  ["flex-direction", "column"], ["background", "#0e141b"], ["color", "#fff"],
];
/** Targets with a host layer open. */
const openLayers = new Set<Target>();

/** Close every host layer open in `win` (a host dialog or a modal is about to open there); none is ever under it. */
export function closeLayersIn(win: Window | null | undefined): void {
  if (!win) return;
  for (const t of [...openLayers]) if (t.layer?.el.ownerDocument.defaultView === win) t.closeLayer(true);
}

/** Close `plugin`'s host layer, wherever it is (a host dialog of the plugin opens). */
export function closeLayersOf(plugin: string): void {
  for (const t of [...openLayers]) if (t.plugin === plugin) t.closeLayer(true);
}

/** Each document's elements a host layer made `inert`, with how many open layers hold each. */
const inertHeld = new WeakMap<Document, Map<Element, number>>();

/** Make `doc`'s top-level elements but `keep` inert; returns the release (an element stays inert while any layer holds it). */
function holdInert(doc: Document, keep: Element): () => void {
  const held = inertHeld.get(doc) ?? new Map<Element, number>();
  inertHeld.set(doc, held);
  const mine: Element[] = [];
  for (const c of Array.from(doc.body.children)) {
    if (c === keep) continue;
    const n = held.get(c);
    // inert already, and not by a layer: left as it is
    if (n === undefined && c.hasAttribute("inert")) continue;
    held.set(c, (n ?? 0) + 1);
    c.setAttribute("inert", "");
    mine.push(c);
  }
  // the layer's own element is never inert, even when another layer holds it
  if (held.has(keep)) keep.removeAttribute("inert");
  let done = false;
  return () => {
    if (done) return;
    done = true;
    for (const c of mine) {
      const n = (held.get(c) ?? 1) - 1;
      if (n > 0) held.set(c, n);
      else {
        held.delete(c);
        c.removeAttribute("inert");
      }
    }
  };
}
/** Each plugin's strikes (performance time). */
const strikesOf = new Map<string, number[]>();
/** The backstop's sampler of each plugin in each window, by what wakes it to sample every frame. */
const sampled = new WeakMap<Document, Map<string, () => void>>();

/** One element-tree instance or modal: its tree, its mounts and refs, and what it says to hostd. */
export class Target {
  tree: Node[] = [];
  rev: unknown = undefined;
  readonly els = new Map<string, Element>();
  readonly mounts = new Set<HTMLElement>();
  /** Keys whose box a report holds, in tree order (nodes with ref and their element children). */
  order: string[] = [];
  readonly notices = new Notices();
  private readonly sent = new Map<string, string>();
  private readonly refs = new Map<string, (el: unknown) => void>();
  private viewSent = "";
  private frame: number | null = null;
  /** When the boxes may be measured again. */
  private nextLayout = 0;
  private readonly timers = new Map<string, { at: number; t: unknown; v: () => void }>();
  private ro: ResizeObserver | null = null;
  /** Steam's own frames, as a trial found them (as slow with the mounts hidden): a trial needs frames over twice these, until 10 frames are fast. */
  private base = 0;
  /** A trial hides the mounts: the newest tree waits in `held`. */
  private holding = false;
  private held: [unknown, unknown] | null = null;
  /** Ends a trial this target started (it closed, or its window was hidden). */
  private untrial: (() => void) | null = null;
  /** The plugin's icon and name, for the host layer's bar. */
  bar: { name: string; icon: () => string | null } = { name: "", icon: () => null };
  /**
   * The host layer (rule 10): the node it shows, its element in that node's window, and what undoes
   * its open (the rest of the window inert again, its listeners gone).
   */
  layer: { key: string; el: HTMLElement; undo: (() => void) | null; owner: object | null; before: Element | null } | null = null;
  /** A host dialog or a modal is open in a document (set by the surfaces): no layer opens over it. */
  static blockedIn: (doc: Document) => boolean = () => false;
  /** The layer `layout` last reported. */
  private layerSent: string | null = null;
  /** The last draw found the layer's node (else it left the tree, and the layer closes). */
  layerDrawn = false;
  /** In a context menu: an item's `onSelected` was sent (its menu hides for it; the stand-ins close the modal). */
  menuSelected: (() => void) | null = null;
  /** In the layer: each component's element (its key), and each key's plugin `onCancelButton`. */
  readonly layerEls = new WeakMap<Element, string>();
  readonly cancelHandlers = new Map<string, string>();
  private readonly layerNodes = new Map<string, (el: unknown) => void>();

  /** The node callback of a component drawn in the layer: its element, and its box when watched (one function per key). */
  layerNode(key: string, box: boolean): (el: unknown) => void {
    const id = `${box ? "b" : ""}:${key}`;
    let f = this.layerNodes.get(id);
    if (!f) {
      f = (el: unknown) => {
        if (box) this.refOf(key)(el);
        if (el && typeof el === "object" && "nodeType" in el) this.layerEls.set(el as Element, key);
      };
      this.layerNodes.set(id, f);
    }
    return f;
  }

  /** The key of the layer's component whose element `el` is. */
  layerKeyOf(el: unknown): string | undefined {
    return el && typeof el === "object" && "nodeType" in el ? this.layerEls.get(el as Element) : undefined;
  }

  /** A trial hides (or shows again) this target's mounts; a tree that came meanwhile is drawn when they show. */
  hold(on: boolean): void {
    this.holding = on;
    const h = this.held;
    this.held = null;
    if (!on && h) this.set(h[0], h[1]);
  }
  closed = false;

  constructor(
    readonly plugin: string,
    readonly doc: Document,
    /** Draw slots only in `doc` (a main-window tree, §6.8 rule 3). */
    readonly mainOnly: boolean,
    readonly media: (ref: string) => string | null,
    readonly send: Send,
    /** A host dialog of the instance is open (its focus and scrolls are the host's; the plugin's events wait). */
    readonly layered: () => boolean = () => false,
    /** Its mounts are hidden: a host dialog is drawn in this modal, or Quick Access is hidden for the instance's modals. */
    readonly hidden: () => boolean = () => false,
  ) {
    moveTracker(doc);
    targetsOf.set(plugin, (targetsOf.get(plugin) ?? new Set()).add(this));
  }

  /** The frame (ms) that tripped the backstop for the plugin: its mounts draw nothing (hostd turned its look off). */
  get slow(): number | null {
    return slowPlugins.get(this.plugin) ?? null;
  }

  /** A tree arrived; false when it is not an element tree (a §6 one). */
  set(tree: unknown, rev: unknown): boolean {
    if (!isObject(tree) || tree["type"] !== "elements") return false;
    // while a trial hides the mounts, the newest tree waits (drawing it would make the hidden frames the plugin's)
    if (this.holding) {
      this.held = [tree, rev];
      return true;
    }
    this.tree = Array.isArray(tree["children"]) ? (tree["children"] as Node[]) : [];
    this.rev = rev;
    moveTracker(this.doc).commits.set(this.plugin, Date.now());
    this.notify();
    return true;
  }

  notify(): void {
    this.notices.notify();
  }

  event(handler: string, value: unknown, rev: unknown): void {
    if (this.closed || this.layered()) return;
    this.send("ui.event", { handler, ...(value !== undefined ? { value } : {}), ...(rev !== undefined ? { rev } : {}) });
  }

  /** Moves, wheels, scrolls and time updates: at most 10 a second per element and handler, the latest wins. */
  coalesce(id: string, run: () => void): void {
    const win = this.doc.defaultView;
    const now = Date.now();
    const c = this.timers.get(id);
    if (!win || !c || now - c.at >= 100) {
      if (c?.t) win?.clearTimeout(c.t as number);
      this.timers.set(id, { at: now, t: null, v: run });
      return run();
    }
    c.v = run;
    c.t ??= win.setTimeout(() => {
      c.t = null;
      c.at = Date.now();
      c.v();
    }, 100 - (now - c.at));
  }

  /** A link the user activated (`link.open`), not while a host dialog is open. */
  link(href: unknown): void {
    if (!this.closed && !this.layered() && typeof href === "string") this.send("link.open", { href });
  }

  /** The ref callback of a node whose box a report holds (one per key, so a redraw keeps it). */
  refOf(key: string): (el: unknown) => void {
    let f = this.refs.get(key);
    if (!f) {
      f = (el) => {
        if (el instanceof (this.doc.defaultView?.Element ?? Element)) {
          if (this.els.get(key) === el) return;
          this.els.set(key, el);
          this.sent.delete(key);
          this.ro?.observe(el);
        } else if (el === null && (this.refs.get(key) ?? f) === f) {
          // (not when another callback is the key's: React calls a replaced one with null after the new one is made)
          this.els.delete(key);
          this.sent.delete(key);
          this.refs.delete(key);
        }
      };
      this.refs.set(key, f);
    }
    return f;
  }

  /** What the paint budget turned off in a mount (rule 15). */
  drops(drops: { kind: string; n: number }[]): void {
    if (!this.closed && drops.length) this.send("ui.paint", { drops });
    this.frames();
  }

  /** The plugin's open targets in this window. */
  private siblings(): Target[] {
    return [...(targetsOf.get(this.plugin) ?? [])].filter((t) => t.doc === this.doc && !t.closed);
  }

  /** Sample on from a target of the plugin here that has a mount (one shown again, or this one closed). */
  private readonly resume = (): void => void this.siblings().find((t) => t.mounts.size)?.frames();

  /**
   * The frame backstop (rule 15), while one of the plugin's mounts is in this window and it is shown (a hidden window
   * draws no frames; the gap across one is no frame). After a draw, every frame is sampled; once 60 in a row are fast,
   * a probe a second (how late a timer ran, and one frame) until one is slow. 10 frames averaging over 60 ms, or one
   * over 1 s, are tried: the plugin's mounts in this window are hidden (`content-visibility`, their size kept, focus
   * given back; trees wait) for 10 frames. If those average more than half as much, the frames are Steam's own, and
   * until 10 frames are fast a trial needs frames twice as slow (a slow machine does not flicker). Else that is a
   * strike, and the mounts are shown again: 10 frames averaging (the slowest left out) over 60 ms and twice the hidden
   * ones turn the look off at once, and a frame over 1 s and twice them is another strike. 3 strikes within 30 s turn
   * it off too. So a cost that starts late or comes back between trials is caught, and a one-off one (a first draw, a
   * stall of Steam's) is nothing. A trial ends when its window is hidden.
   */
  frames(): void {
    const win = this.doc.defaultView;
    const on = sampled.get(this.doc) ?? sampled.set(this.doc, new Map()).get(this.doc)!;
    if (this.closed || this.slow !== null || reported.get(this.doc)?.has(this.plugin) || !win) return;
    const awake = on.get(this.plugin);
    if (awake) return awake();
    if (this.doc.hidden) return void this.doc.addEventListener("visibilitychange", this.resume, { once: true });
    // frames still sampled one by one (0: probing), the last one's time, the probe's timer
    let every = 0;
    let last = NaN;
    let timer = 0;
    // the frames of the phase: watching (shown), hidden for the trial, shown again for it
    let phase: "watch" | "hidden" | "shown" = "watch";
    let ds: number[] = [];
    let shownMean = 0;
    let hiddenMean = 0;
    const sum = (): number => ds.reduce((x, y) => x + y, 0);
    // the plugin's targets in this window (another window draws its own frames), and the focus a trial took from them
    let tried: Target[] = [];
    let focused: HTMLElement | null = null;
    const hide = (hidden: boolean): void => {
      if (hidden) tried = [...(targetsOf.get(this.plugin) ?? [])].filter((t) => t.doc === this.doc);
      const ms = tried.flatMap((t) => [...t.mounts]);
      const sizes = ms.map((m) => `${m.offsetWidth}px ${m.offsetHeight}px`);
      const active = this.doc.activeElement as HTMLElement | null;
      if (hidden) focused = ms.some((m) => m.contains(active)) ? active : null;
      ms.forEach((m, i) => {
        m.style.setProperty("contain-intrinsic-size", hidden ? sizes[i]! : "");
        m.style.setProperty("content-visibility", hidden ? "hidden" : "");
      });
      for (const t of tried) t.hold(hidden);
      if (hidden) {
        const gone = (): void => void (this.doc.hidden && end());
        this.doc.addEventListener("visibilitychange", gone);
        this.untrial = () => (this.doc.removeEventListener("visibilitychange", gone), hide(false));
      } else {
        if (focused?.isConnected && (!active || active === this.doc.body)) focused.focus({ preventScroll: true });
        [tried, focused] = [[], null];
      }
    };
    const end = (): void => {
      const u = this.untrial;
      this.untrial = null;
      u?.();
    };
    const stop = (): void => void (on.delete(this.plugin), win.clearTimeout(timer), end());
    const trip = (ms: number): true => {
      stop();
      this.send("ui.paint", { drops: [], slowMs: Math.round(ms) });
      (reported.get(this.doc) ?? reported.set(this.doc, new Set()).get(this.doc)!).add(this.plugin);
      if (acts()) {
        slowPlugins.set(this.plugin, Math.round(ms));
        for (const t of targetsOf.get(this.plugin) ?? []) t.notify();
      }
      return true;
    };
    const strike = (now: number, ms: number): boolean => {
      const s = [...(strikesOf.get(this.plugin) ?? []).filter((t) => now - t < STRIKE_MS), now];
      strikesOf.set(this.plugin, s);
      return s.length >= STRIKES && trip(ms);
    };
    // one frame of `d` ms; true when it turned the look off
    const feed = (d: number, now: number): boolean => {
      if (phase === "shown" && d > STALL_MS && d > 2 * hiddenMean) return ((phase = "watch"), (ds = []), strike(now, d));
      ds.push(d);
      if (phase === "watch") {
        if (ds.length > MEAN_FRAMES) ds.shift();
        const full = ds.length === MEAN_FRAMES;
        if (full && sum() <= SLOW_MEAN * MEAN_FRAMES) this.base = 0;
        const m = d > STALL_MS ? d : full ? sum() / MEAN_FRAMES : 0;
        // slow: tried (or, while the backstop only reports, reported)
        if (m > SLOW_MEAN && m > 2 * this.base) return acts() ? ((shownMean = m), (phase = "hidden"), (ds = []), hide(true), false) : trip(m);
        return false;
      }
      if (ds.length < MEAN_FRAMES) return false;
      const [s, max] = [sum(), Math.max(...ds)];
      ds = [];
      if (phase === "hidden") {
        end();
        hiddenMean = s / MEAN_FRAMES;
        if (hiddenMean > shownMean / 2) return ((this.base = hiddenMean), (phase = "watch"), false);
        phase = "shown";
        return strike(now, shownMean);
      }
      phase = "watch";
      const rest = (s - max) / (MEAN_FRAMES - 1);
      return rest > SLOW_MEAN && rest > 2 * hiddenMean && trip(max);
    };
    // on while the plugin's look is on and it has a mount here, this target is open (or another samples on) and the
    // window is shown (sampling again when it shows)
    const live = (): boolean => {
      if (this.slow !== null || !this.siblings().some((t) => t.mounts.size)) return (stop(), false);
      if (this.closed) return (stop(), this.resume(), false);
      if (this.doc.hidden) return (stop(), this.doc.addEventListener("visibilitychange", this.resume, { once: true }), false);
      return true;
    };
    const step = (now: number): void => {
      if (!live()) return;
      const d = now - last;
      last = now;
      // across a hidden window, or its trial ended as it was hidden: no frame, and the watch starts over
      if (moveTracker(this.doc).visAt > now - d || (phase === "hidden" && !this.untrial)) ((phase = "watch"), (ds = []), end());
      else if (d >= 0 && feed(d, now)) return;
      every = phase !== "watch" || d > SLOW_MEAN ? EVERY_FRAMES : every - 1;
      if (every > 0) win.requestAnimationFrame(step);
      else probe();
    };
    const probe = (): void => {
      const at = win.performance.now();
      timer = win.setTimeout(() => {
        // how late the timer ran (the main thread held up), then one frame
        const late = win.performance.now() - at - PROBE_MS;
        win.requestAnimationFrame((a) =>
          win.requestAnimationFrame((b) => {
            if (!live() || every) return;
            const d = moveTracker(this.doc).visAt > at ? 0 : Math.max(late, b - a);
            if (d <= SLOW_MEAN) return probe();
            ds = [];
            if (!feed(d, b)) wake(b);
          }),
        );
      }, PROBE_MS);
    };
    const wake = (now = NaN): void => {
      if (!every) ((last = now), win.clearTimeout(timer), win.requestAnimationFrame(step));
      every = EVERY_FRAMES;
    };
    on.set(this.plugin, () => wake());
    wake();
  }

  /** A mount was drawn or updated: report the boxes that changed, at most 10 times a second, less often when measuring is slow. */
  laid(): void {
    const win = this.doc.defaultView;
    if (this.closed || this.frame !== null || !win) return;
    if (!this.ro && typeof win.ResizeObserver === "function") {
      this.ro = new win.ResizeObserver(() => this.laid());
      for (const el of [...this.mounts, ...this.els.values()]) this.ro.observe(el);
    }
    this.frame = win.setTimeout(() => {
      this.frame = null;
      this.measure();
    }, Math.max(16, this.nextLayout - performance.now()));
  }

  private measure(): void {
    const win = this.doc.defaultView;
    if (this.closed || !win) return;
    const t0 = performance.now();
    const boxes: Record<string, number[]> = {};
    let n = 0;
    let more = false;
    for (const key of this.order) {
      const el = this.els.get(key);
      const m = el?.isConnected ? el.closest(`[${MOUNT}]`) : null;
      if (!el || !m) continue;
      const r = el.getBoundingClientRect();
      const o = m.getBoundingClientRect();
      const b = [r.left - o.left, r.top - o.top, r.width, r.height, el.scrollLeft, el.scrollTop, el.scrollWidth, el.scrollHeight].map((x) => Math.round(x * 100) / 100);
      const s = b.join();
      if (this.sent.get(key) === s) continue;
      // past 2,000 the box waits for the next report
      if (n >= MAX_BOXES) {
        more = true;
        continue;
      }
      boxes[key] = b;
      this.sent.set(key, s);
      n++;
    }
    const view = { w: win.innerWidth, h: win.innerHeight };
    const vs = `${view.w}x${view.h}`;
    const layer = this.layer?.key ?? null;
    const changed = n || vs !== this.viewSent || layer !== this.layerSent;
    if (changed) this.send("ui.layout", { view, boxes, layer });
    // a second at most: a slow layout may be Steam's own, and the plugin waits for its boxes
    this.nextLayout = performance.now() + Math.min(1000, pause(performance.now() - t0, changed ? LAYOUT_MS : 0));
    this.viewSent = vs;
    this.layerSent = layer;
    if (more) this.laid();
  }

  /** Is Steam's focus inside one of this target's mounts? */
  focused(): boolean {
    const a = this.doc.activeElement;
    return !!a && [...this.mounts].some((m) => m.contains(a));
  }

  /** hostd's `ref` push (§5.3 `ui.ref`). */
  ref(p: Record<string, unknown>): string | null {
    const key = String(p["key"]);
    const el = this.els.get(key) as HTMLElement | undefined;
    if (!el?.isConnected) return "its node is not drawn";
    const op = p["op"];
    const args = isObject(p["args"]) ? p["args"] : undefined;
    if (/^(focus|scroll|showPopover|requestFullscreen)/.test(String(op)) && this.layered()) return "a host dialog of the instance is open";
    switch (op) {
      case "focus": {
        const mv = moveTracker(this.doc);
        // a focus that followed a commit of the plugin's in the document with no key since (Steam's, after a focused
        // node went, in that tree or another of the plugin's) is no user move
        const committed = mv.commits.get(this.plugin) ?? -Infinity;
        const afterCommit = mv.at <= committed && committed <= mv.focusAt;
        if (p["noActivation"] === true && (!mv.byMove || afterCommit || !this.focused())) return "a focus without a user activation that no user move of Steam's focus into the mount allows";
        // the focus this moves is the plugin's, never the user's move
        mv.at = -Infinity;
        mv.byMove = false;
        const own = el.getAttribute("tabindex");
        if (own !== null && own !== "-1") el.focus();
        else if (!focusFirstStop(el)) return "nothing to focus";
        return null;
      }
      case "blur":
        el.blur();
        return null;
      case "scrollIntoView":
        el.scrollIntoView(args as ScrollIntoViewOptions);
        return null;
      case "scrollTo":
      case "scrollBy":
        el[op](args as ScrollToOptions);
        return null;
      case "play":
      case "pause": {
        const r = (el as HTMLVideoElement)[op]?.();
        if (r && typeof (r as Promise<void>).catch === "function") (r as Promise<void>).catch(() => undefined);
        return null;
      }
      // hostd spent the user activation these need (§5.3)
      case "showPopover":
      case "requestFullscreen":
        return this.openLayer(key, el);
      case "hidePopover":
      case "exitFullscreen":
        if (this.layer?.key === key) this.closeLayer(false);
        return null;
      default:
        return `${String(op)} is not a ref operation`;
    }
  }

  /**
   * Show `key`'s subtree in a host layer over the window `el` is in (rule 10): drawn there by the
   * kit through a portal, in a mount of its own under a host bar. A plugin has one layer: another of
   * its layers closes first.
   */
  openLayer(key: string, el: HTMLElement): string | null {
    const doc = el.ownerDocument;
    if (!doc.body || typeof (doc.body as HTMLElement & { showPopover?: unknown }).showPopover !== "function") return "the host layer needs the Popover API";
    if (this.layer?.key === key) return null;
    if (Target.blockedIn(doc)) return "a host dialog or a modal is open in its window";
    for (const t of targetsOf.get(this.plugin) ?? []) t.closeLayer(false);
    const host = doc.createElement("div");
    host.setAttribute(LAYER_ATTR, this.plugin);
    host.setAttribute("popover", "manual");
    for (const [k, v] of LAYER_STYLE) host.style.setProperty(k, v, "important");
    // drawn only once it is shown in the top layer, with its view in it
    host.style.setProperty("display", "none", "important");
    doc.body.appendChild(host);
    this.layer = { key, el: host, undo: null, owner: null, before: doc.activeElement };
    openLayers.add(this);
    this.notify();
    return null;
  }

  /**
   * Close the host layer: B, a host dialog, a modal or Steam's side menus (`byHost`: the focused
   * Focusable's `onCancelButton` in it runs, or the nearest one's around it, rule 12), or the plugin's
   * `hidePopover`/`exitFullscreen` and its node leaving the tree.
   */
  closeLayer(byHost: boolean): void {
    const l = this.layer;
    if (!l) return;
    if (byHost) {
      const doc = l.el.ownerDocument;
      for (let e: Element | null = doc.activeElement; e && l.el.contains(e); e = e.parentElement) {
        const k = this.layerEls.get(e);
        const handler = k === undefined ? undefined : this.cancelHandlers.get(k);
        if (handler) {
          this.event(handler, undefined, this.rev);
          break;
        }
      }
    }
    this.layer = null;
    openLayers.delete(this);
    l.undo?.();
    try {
      (l.el as HTMLElement & { hidePopover?: () => void }).hidePopover?.();
    } catch {
      // not shown yet
    }
    l.el.remove();
    this.layerNodes.clear();
    this.notify();
    this.laid();
    // Steam's focus goes back where it was, else to the first stop of the target's mounts once drawn again
    const back = l.before;
    const win = l.el.ownerDocument.defaultView;
    if (back?.isConnected && back !== l.el.ownerDocument.body) (back as HTMLElement).focus?.();
    else
      win?.requestAnimationFrame(() => {
        const m = [...this.mounts].find((x) => x.isConnected);
        if (m && !this.focused()) focusFirstStop(m);
      });
  }

  close(): void {
    this.closeLayer(false);
    this.closed = true;
    this.untrial?.();
    targetsOf.get(this.plugin)?.delete(this);
    this.ro?.disconnect();
    const win = this.doc.defaultView;
    if (this.frame !== null) win?.clearTimeout(this.frame);
    for (const c of this.timers.values()) if (c.t) win?.clearTimeout(c.t as number);
    this.notices.subs.clear();
  }
}

export interface ElementKit {
  /** The element view of a surface instance (its mount). */
  View: unknown;
  /** Open an element-tree modal through Steam's modal manager in `win`; returns its close. */
  openModal(win: Window, t: Target, bar: { name: string; icon: () => string | null }, dismiss: () => void): (() => void) | null;
}

export function elementKit(R: SteamReact, E: Elements): ElementKit {
  const useState = R.hook<(i: unknown) => [unknown, (f: unknown) => void]>("useState");
  const useLayoutEffect = R.hook<(f: () => unknown, d?: unknown[]) => void>("useLayoutEffect");
  const useRef = R.hook<(i: unknown) => { current: unknown }>("useRef");
  const steam = (n: string): unknown => E.steam.get(n);
  const h = (type: unknown, props: Record<string, unknown> | null, ...kids: El[]): El => R.h(type, props, ...kids);
  const Boundary = errorBoundary(R);

  /**
   * A component's box (rule 11): its first host node, found through React's fibers once it is
   * drawn, so a class component or one that keeps its `ref` reports one too.
   */
  const Base = R.Component as unknown as new (props: Record<string, unknown>) => { props: Record<string, unknown> };
  // Every component is in one (the element type never changes as its `ref` mark comes and goes); it
  // reports only while the node is watched.
  type OnNode = ((el: unknown) => void) | undefined;
  class HostOf extends Base {
    componentDidMount(): void {
      this.report();
    }
    componentDidUpdate(prev: Record<string, unknown>): void {
      // a watch that ended (the mark went, or another key's): its node is forgotten, so a new one reports again
      const was = prev["onNode"] as OnNode;
      if (was && was !== this.props["onNode"]) was(null);
      this.report();
    }
    componentWillUnmount(): void {
      (this.props["onNode"] as OnNode)?.(null);
    }
    report(): void {
      const on = this.props["onNode"] as OnNode;
      if (!on) return;
      const f = get(this, "_reactInternals") as Fiber | undefined;
      // the fiber React kept on the instance may be the alternate: a node still in the page wins; never past a portal
      const found = [f, get(f, "alternate") as Fiber | undefined].map((x) => {
        let el: Element | null = null;
        walk(child(x ?? null), (n) => (el || get(n, "tag") === TAG.HostPortal ? false : ((el = hostNode(n)), !el)), 2000);
        return el as Element | null;
      });
      on(found.find((e) => e?.isConnected) ?? found[0] ?? null);
    }
    render(): unknown {
      return this.props["children"] ?? null;
    }
  }

  /** A mount (§6.8 rule 10): a host element, confined, around the element plugin CSS is scoped to. */
  function Mount(p: { t: Target; slot?: boolean; cap?: string; fill?: boolean; children?: El }): El {
    const { t } = p;
    const ref = useRef(null);
    const [shown, setShown] = useState(!p.slot || !t.mainOnly) as [boolean, (v: boolean) => void];
    useLayoutEffect(() => {
      const el = ref.current as HTMLElement;
      confine(el);
      t.mounts.add(el);
      const off = E.styles.attach(t.plugin, el.ownerDocument);
      // the paint budget (rule 15), measured before the mount is shown and again on every change it can see
      // (a slot drawn inside another mount counts toward that mount's: only one drawn outside every mount has its own)
      const stop = el.parentElement?.closest(`[${MOUNT}]`) ? () => undefined : budget(el, () => E.styles.sheetsIn(t.plugin, el.ownerDocument), (d) => t.drops(d));
      // a main-window tree's slot is drawn only in that window (hostd counts it there)
      setShown(!p.slot || !t.mainOnly || el.ownerDocument === t.doc);
      const scrolled = (): void => t.laid();
      el.addEventListener("scroll", scrolled, true);
      t.laid();
      return () => {
        stop();
        off();
        el.removeEventListener("scroll", scrolled, true);
        t.mounts.delete(el);
      };
    }, [t]);
    // the frame backstop samples while the plugin has a mount shown here (rule 15)
    useLayoutEffect(() => t.frames());
    // a slot may be drawn in a root of Steam's own, outside the point's boundary: one of its own; nothing once the
    // backstop turned the plugin's look off
    const kids = shown && t.slow === null ? (p.children ?? null) : null;
    // in a modal: no taller than its share of Steam's dialog, which so never scrolls the bar away; hidden under a host dialog
    // in the host layer: the rest of the layer, scrolling in itself
    const style = { ...(p.cap ? { maxHeight: p.cap, overflowY: "auto" } : {}), ...(p.fill ? { flex: "1 1 auto", minHeight: 0, overflow: "auto" } : {}), ...(t.hidden() ? { display: "none" } : {}) };
    return h("div", { ref, [MOUNT]: "", style }, h("div", { "data-bs-plugin": t.plugin, ...(p.fill ? { style: { height: "100%" } } : {}) }, p.slot ? h(Boundary, null, kids) : kids));
  }

  /** An `input`, `textarea` or `TextField`: what the user types stays while it has focus. */
  function Typed(p: Record<string, unknown>): El {
    const { __type: type, ...rest } = p;
    const [local, setLocal] = useState(null) as [string | null, (v: string | null) => void];
    const call = (k: string, e: unknown): void => void (typeof rest[k] === "function" && (rest[k] as (e: unknown) => void)(e));
    return h(type, {
      ...rest,
      value: local ?? rest["value"] ?? "",
      onChange: (e: unknown) => {
        setLocal(String(get(get(e, "target"), "value") ?? ""));
        call("onChange", e);
      },
      onBlur: (e: unknown) => {
        setLocal(null);
        call("onBlur", e);
      },
    });
  }

  /** The view of a target: its tree in a mount, drawn again when a tree or media arrives. */
  function View(p: { t: Target }): El {
    const { t } = p;
    useNotices(R, t.notices);
    useLayoutEffect(() => t.laid());
    useLayoutEffect(() => void (t.layer && !t.layerDrawn && t.closeLayer(false)));
    return h(Mount, { t }, ...draw(t).els);
  }

  /**
   * The nodes of a target's tree as React elements, with the `rev` they were drawn from. For a modal
   * (`modal`), its first modal component is not drawn: its props and its children come back apart.
   */
  function draw(t: Target, modal = false): { els: El[]; root: { name: string; props: Record<string, unknown> } | null } {
    const rev = t.rev;
    const order: string[] = [];
    const media = (ref: unknown): string | undefined => (typeof ref === "string" ? (t.media(ref) ?? undefined) : undefined);
    const fire = (handler: string, value: unknown): void => t.event(handler, value, rev);
    const css = (v: unknown): Record<string, string> | undefined => {
      if (!isObject(v)) return undefined;
      const out: Record<string, string> = {};
      for (const [k, x] of Object.entries(v)) if (typeof x === "string") out[k] = x.includes('"') ? E.css(x, t.media) : x;
      return out;
    };
    const watch = (n: Node, props: Record<string, unknown>, within: boolean): boolean => {
      if (!n.ref && !within) return false;
      order.push(n.key);
      props["ref"] = t.refOf(n.key);
      return true;
    };
    const kids = (ns: Node[] | undefined, cx: Cx): El[] => (ns ?? []).filter((c) => c.slot === undefined).map((c) => node(c, cx));

    interface Cx {
      svg: boolean;
      /** The parent has `ref`: element children's boxes are reported too. */
      within: boolean;
      /** Drawn in the host layer (rule 12's mappings apply). */
      layer?: boolean;
    }

    /** A node, or the layer's: drawn through a portal into the host layer, under its bar (rule 10). */
    function node(n: Node, cx: Cx): El {
      const l = t.layer;
      if (!l || l.key !== n.key || cx.layer || n.text !== undefined) return drawNode(n, cx);
      const el = drawNode(n, { ...cx, layer: true });
      const portal = R.portal(h(LayerView, { t, key: `layer:${n.key}` }, el), l.el);
      if (portal === null) return el;
      t.layerDrawn = true;
      return portal;
    }

    /** A `video` that plays a DASH manifest with the renderer's player, stopped when it goes or its manifest changes. */
    let dashType: unknown = null;
    const dashVideo = () =>
      (dashType ??= function BathysphereDashVideo({ v, url, children }: { v: Record<string, unknown>; url: string; children?: unknown }) {
        const box = R.hook<(i: null) => { current: HTMLVideoElement | null }>("useRef")(null);
        const outer = v["ref"];
        const ref = R.hook<(f: (el: HTMLVideoElement | null) => void, d: unknown[]) => (el: HTMLVideoElement | null) => void>("useCallback")(
          (el) => {
            box.current = el;
            if (typeof outer === "function") outer(el);
          },
          [outer],
        );
        // Started once at least half of it shows, paused while less does (§6.4); a failure leaves the poster.
        R.hook<(f: () => (() => void) | undefined, d: unknown[]) => void>("useEffect")(() => {
          const el = box.current;
          const IO = (el?.ownerDocument.defaultView as (Window & typeof globalThis) | null)?.IntersectionObserver;
          if (!el || !IO) return undefined;
          const stop = new AbortController();
          const fail = () => {
            if (stop.signal.aborted) return;
            el.removeAttribute("src");
            el.load();
          };
          let started = false;
          let resume = false;
          const seen = new IO(([e]) => {
            if ((e?.intersectionRatio ?? 0) < 0.5) {
              resume = started && !el.paused;
              el.pause();
            } else if (!started) {
              started = true;
              void playDashInto(el, url, undefined, stop.signal).then((h: DashHandle) => stop.signal.addEventListener("abort", () => h.stop()), fail);
            } else if (resume) void el.play().catch(() => undefined);
          }, { threshold: [0, 0.5] });
          seen.observe(el);
          el.addEventListener("bs-dash-error", fail);
          return () => {
            stop.abort();
            seen.disconnect();
            el.removeEventListener("bs-dash-error", fail);
          };
        }, [url]);
        return h("video", { ...v, ref }, children as El);
      });

    function drawNode(n: Node, cx: Cx): El {
      if (n.text !== undefined) return n.text;
      const tag = n.tag ?? "div";
      if (/^[A-Z]/.test(tag) && !cx.svg) return component(n, tag, cx);
      if (BLOCKED.has(tag)) return null;
      const svg = cx.svg || tag === "svg";
      const p = n.props ?? {};
      const props: Record<string, unknown> = { key: n.key };
      for (const [k, v] of Object.entries(p)) {
        if ((UNSAFE.test(k) && !isHandler(k, v)) || (k === "href" && !(svg && typeof v === "string" && v.startsWith("#")) && tag !== "a") || k === "src" || k === "poster") continue;
        if (k === "style") props["style"] = css(v);
        else if (k === "class") props["className"] = E.classes(v);
        else if (isHandler(k, v)) props[k] = elementHandler(n.key, k, v);
        else if (k in BOOL) props[BOOL[k]!] = true;
        else props[NAMES[k] ?? k] = v;
      }
      watch(n, props, cx.within);
      if (tag === "img") props["src"] = media(p["src"]);
      if (tag === "video") props["poster"] = media(p["poster"]);
      if (tag === "video" || tag === "source") props["src"] = typeof p["src"] === "string" && isSteamMedia(p["src"]) ? p["src"] : undefined;
      // A DASH manifest (Steam's newest trailers have only that): the host's player plays it (§6.4 video rules).
      if (tag === "video" && isManifest(props["src"])) {
        const url = props["src"];
        delete props["src"];
        return h(dashVideo(), { key: n.key, v: props, url }, ...kids(n.children, cx));
      }
      if (tag === "a") {
        delete props["href"];
        const click = props["onClick"] as ((e: unknown) => void) | undefined;
        const href = p["href"];
        props["onClick"] = (e: unknown) => {
          click?.(e);
          t.link(href);
        };
      }
      if (tag === "form") {
        const submit = props["onSubmit"] as ((e: unknown) => void) | undefined;
        props["onSubmit"] = (e: { preventDefault(): void }) => {
          e.preventDefault();
          submit?.(e);
        };
      }
      if (tag === "input" && String(p["type"]).toLowerCase() === "password") return h("span", { key: n.key, role: "note" }, HOST_LINE_SECRET);
      if (tag === "style") return h("style", { key: n.key }, E.css((n.children ?? []).map((c) => c.text ?? "").join(""), t.media));
      const inner = n.doc && FLOW.has(tag)
        ? docBlocks(n.doc.blocks ?? [])
        : VOID.has(tag) && !svg
          ? []
          : // a textarea's text, split over 4 KiB by the stand-ins, as its one child (React takes no more)
            tag === "textarea"
            ? [(n.children ?? []).map((c) => c.text ?? "").join("")].filter(Boolean)
            : kids(n.children, { svg, within: !!n.ref, layer: cx.layer });
      if ((tag === "input" || tag === "textarea") && "value" in p) return h(Typed, { ...props, __type: tag });
      return h(tag, props, ...inner);
    }

    function elementHandler(key: string, prop: string, handler: string): (e: unknown) => void {
      return (e) => {
        // the innermost handler sends the event and the stand-ins bubble it (rule 6); the DOM event goes on
        if (!first(e, prop)) return;
        const value = eventValue(e);
        if (COALESCED.test(prop)) t.coalesce(`${key}:${prop}`, () => fire(handler, value));
        else fire(handler, value);
      };
    }

    /** A component's props: its own, class tokens mapped, handlers, slots in mounts of their own. */
    function componentProps(n: Node, name: string, layer = false): Record<string, unknown> {
      const props: Record<string, unknown> = { key: n.key };
      for (const [k, v] of Object.entries(n.props ?? {})) {
        // in the host layer, left and right on a focused Focusable go to its onGamepadDirection; up and down are
        // the layer's (rule 12)
        if (layer && k === "onGamepadDirection" && isHandler(k, v)) {
          props[k] = (a: unknown) => {
            const b = Number(get(get(a, "detail"), "button"));
            // the focused Focusable's own: one around it does not take it
            if ((b !== GAMEPAD.DIR_LEFT && b !== GAMEPAD.DIR_RIGHT) || t.layerKeyOf(get(a, "target")) !== n.key) return false;
            fire(v, componentValue(name, k, a));
            return true;
          };
          continue;
        }
        if (HOSTS.has(k) || (/^dangerously/i.test(k))) continue;
        if (k === "style") props[k] = css(v);
        else if (CLASS_PROPS.has(k)) props[k] = E.classes(v);
        else if (isHandler(k, v))
          props[k] = (a: unknown) => {
            if (!first(a, k)) return;
            if (name === "MenuItem" && k === "onSelected") t.menuSelected?.();
            fire(v, componentValue(name, k, a));
          };
        else props[k] = v;
      }
      for (const c of n.children ?? []) if (c.slot !== undefined) setPath(props, c.slot.split("/"), h(Mount, { t, slot: true }, ...kids(c.children, { svg: false, within: false, layer })));
      return props;
    }

    function component(n: Node, name: string, cx: Cx): El {
      const props = componentProps(n, name, cx.layer);
      const box = watch(n, props, cx.within);
      delete props["ref"];
      const children = kids(n.children, { svg: false, within: !!n.ref, layer: cx.layer });
      const el = drawn(n, name, props, children);
      // in the host layer, the plugin's onCancelButton runs when the host closes it from inside this component (rule 12)
      const cancel = cx.layer ? n.props?.["onCancelButton"] : undefined;
      if (isHandler("onCancelButton", cancel)) t.cancelHandlers.set(n.key, cancel);
      const onNode = cx.layer ? t.layerNode(n.key, box) : box ? t.refOf(n.key) : undefined;
      return h(HostOf, { key: n.key, onNode }, el);
    }

    function drawn(n: Node, name: string, props: Record<string, unknown>, children: El[]): El {
      const C = steam(name);
      if (typeof C === "string") {
        const lv = HEADINGS[name];
        return h("div", { ...pick(props, "key", "style"), className: [C, props["className"]].filter(Boolean).join(" "), ...(lv ? { role: "heading", "aria-level": lv } : {}) }, ...children);
      }
      if (name === "TextField" && C) {
        if (props["bIsPassword"] === true) return h("span", { key: n.key, role: "note" }, HOST_LINE_SECRET);
        if ("value" in props) return h(Typed, { ...props, __type: C }, ...children);
      }
      if (name === "Tabs") {
        // Steam's Tabs fails without a tab or an onShowTab, and translates a title (a string only) not marked as translated
        const tabs = Array.isArray(props["tabs"]) ? props["tabs"].filter(isObject) : [];
        if (C && tabs.length) return h(C, { onShowTab: () => undefined, ...props, tabs: tabs.map((x) => ({ ...x, bTitleAlreadyLocalized: true })) }, ...children);
        return h("div", pick(props, "key"), ...children);
      }
      const own = HOST_WRITTEN[name];
      if (own) return own(props, children);
      // Steam's MenuItem reads its menu's context, so outside Steam's context menu it is Steam's DialogButton
      if (name === "MenuItem" && !t.menuSelected) return drawn(n, "DialogButton", { ...pick(props, "key", "disabled"), onClick: props["onSelected"] }, children);
      if (C && !MODALS.has(name)) return h(C, props, ...children);
      // not drawn by Steam here (a lookup that did not resolve, a modal component outside a modal, a menu): its children
      return h("div", pick(props, "key"), ...children);
    }

    /** hostd's sanitised `doc` drawn as plain elements in richText's readable stops (Steam Focusables). */
    function docBlocks(blocks: Block[]): El[] {
      const F = steam("Focusable");
      return groupBlocks(blocks, CHUNK).map((g, i) => {
        const links = linksOf(g);
        const els = g.map((b, j) => block(b, `${j}`));
        if (!F) return h("div", { key: i }, ...els);
        return h(F, { key: i, focusable: true, noFocusRing: false, ...(links.length ? { onActivate: () => t.link(links[0]!.href) } : {}) }, ...els);
      });
    }

    /** An image or clip of a block that had an alignment (a clip in a centred heading): in a line aligned so, as in HTML. */
    const aligned = (align: string | undefined, key: string, el: El): El => (align ? h("div", { key, style: { "text-align": align } }, el) : el);

    function block(b: Block, key: string): El {
      const blocks = (bs: Block[]): El[] => bs.map((x, i) => block(x, `${i}`));
      switch (b.t) {
        case "p":
          return h("p", { key, style: b.align ? { "text-align": b.align } : undefined }, ...inlines(b.inl));
        case "h":
          return h(`h${b.level}`, { key, style: b.align ? { "text-align": b.align } : undefined }, ...inlines(b.inl));
        case "ul":
        case "ol":
          // an item that is one paragraph is its text, as `<li>text</li>` was: a `p` in it starts below the marker in Steam's CSS
          return h(b.t, { key }, ...b.items.map((it, i) => h("li", { key: i }, ...(it.length === 1 && it[0]!.t === "p" ? inlines(it[0]!.inl) : blocks(it)))));
        case "quote":
          return h("blockquote", { key }, ...blocks(b.blocks));
        case "pre":
          return h("pre", { key }, b.text);
        case "hr":
          return h("hr", { key });
        case "table":
          return h("table", { key }, h("tbody", null, ...b.rows.map((r, i) => h("tr", { key: i }, ...r.cells.map((c, j) => h(c.th ? "th" : "td", { key: j }, ...inlines(c.inl)))))));
        case "img":
          return aligned(b.align, key, h("img", { key, src: media(b.src), alt: b.alt, width: b.w, height: b.h }));
        case "clip": {
          const src = b.sources.find((s) => isSteamMedia(s.url))?.url;
          const poster = b.poster ? media(b.poster) : undefined;
          const el = src ? h("video", { key, src, poster, muted: true, autoPlay: true, loop: true, playsInline: true }) : poster ? h("img", { key, src: poster, alt: "" }) : null;
          return el && aligned(b.align, key, el);
        }
      }
      return null;
    }

    function inlines(xs: Inline[]): El[] {
      return xs.map((x, i) => {
        switch (x.t) {
          case "text": {
            let el: El = x.s;
            for (const [on, tag] of [[x.code, "code"], [x.sub, "sub"], [x.sup, "sup"], [x.strike, "s"], [x.u, "u"], [x.i, "i"], [x.b, "b"]] as const) if (on) el = h(tag, null, el);
            return h(R.Fragment, { key: i }, el);
          }
          case "br":
            return h("br", { key: i });
          case "a":
            // never an <a href>: a click sends link.open and hostd runs the openUrl flow
            return h("a", { key: i, role: "link", onClick: () => t.link(x.href) }, ...inlines(x.inl));
          case "img":
            return h("img", { key: i, src: media(x.src), alt: x.alt });
        }
        return null;
      });
    }

    const top = modal ? t.tree.find((n) => n.text === undefined && MODALS.has(n.tag ?? "")) : undefined;
    let root: { name: string; props: Record<string, unknown> } | null = null;
    const els: El[] = [];
    t.layerDrawn = false;
    t.cancelHandlers.clear();
    for (const n of t.tree) {
      if (n !== top) els.push(node(n, { svg: false, within: false }));
      else {
        root = { name: n.tag!, props: componentProps(n, n.tag!) };
        els.push(...kids(n.children, { svg: false, within: !!n.ref }));
      }
    }
    t.order = order;
    return { els, root };
  }

  const pick = (o: Record<string, unknown>, ...ks: string[]): Record<string, unknown> => Object.fromEntries(ks.filter((k) => o[k] !== undefined).map((k) => [k, o[k]]));
  const cls = (map: string, key: string): string | undefined => E.variants(`bs-${map}-${key}`).join(" ") || undefined;
  const join = (...c: unknown[]): string => c.filter((x) => typeof x === "string" && x).join(" ");

  /** Decky's own components, host-written from Steam's components and class names to their public props (rule 9). */
  const HOST_WRITTEN: Record<string, (p: Record<string, unknown>, children: El[]) => El> = {
    PanelSection: ({ key, title, spinner }, children) => {
      const S = steam("Spinner");
      return h(
        "div",
        { key, className: cls("quickAccessControlsClasses", "PanelSection") },
        typeof title === "string" && title ? h("div", { className: cls("quickAccessControlsClasses", "PanelSectionTitle") }, title, spinner === true && S && typeof S !== "string" ? h(S, null) : null) : null,
        ...children,
      );
    },
    // Steam exports no submenu item: a group is its label, then its items
    MenuGroup: ({ key, label }, children) => h(R.Fragment, { key }, menuLabel(label), ...children),
    PanelSectionRow: ({ key, className, style }, children) => h("div", { key, style, className: join(cls("quickAccessControlsClasses", "PanelSectionRow"), className) }, ...children),
    ButtonItem: (p, children) => {
      const { onClick, disabled, layout, childrenLayout, ...field } = p;
      const Field = steam("Field");
      const Button = steam("DialogButton");
      const button = Button ? h(Button, { onClick, disabled }, ...children) : h("div", null, ...children);
      return Field && typeof Field !== "string" ? h(Field, { ...field, childrenLayout: layout === "below" ? "below" : childrenLayout }, button) : h("div", pick(field, "key"), button);
    },
    // a focus stop that A presses, as Steam's button is
    Button: ({ onClick, ...p }, children) => {
      const F = steam("Focusable");
      const on = p["disabled"] !== true;
      return F ? h(F, { ...p, focusable: on, ...(onClick && on ? { onClick, onActivate: onClick } : {}) }, ...children) : h("div", pick(p, "key"), ...children);
    },
  };

  /** A modal's host bar: the plugin's icon and name, outside its mount (§6.8 rule 10). */
  function Bar(p: { name: string; icon: () => string | null }): El {
    const src = p.icon();
    return h(
      "div",
      { className: "bathysphere-l3-modal-bar", style: { display: "flex", alignItems: "center", gap: "8px", padding: "0 0 8px", fontSize: "14px", opacity: 0.85 } },
      src ? h("img", { src, alt: "", width: 20, height: 20 }) : null,
      h("span", null, p.name),
    );
  }

  /**
   * The host layer's content (rule 10), drawn by a portal into the layer's element: the host bar, then the
   * node's subtree in a mount of its own. Shown in the window's top layer, it takes Steam's focus and makes
   * the rest of the window inert. B is the host's and closes it; so do a host dialog of the instance, Steam's
   * focus going outside it (a modal of Steam's, in a part the inert left out), a new element at the top of
   * the page (a modal's), and the window losing focus (Steam's Quick Access or Steam menu, in their own
   * windows). Up and down are the layer's; left and right move between its stops and never leave it.
   */
  function LayerView(p: { t: Target; children?: El }): El {
    const { t } = p;
    const l = t.layer;
    const me = useRef(null) as { current: object | null };
    me.current ??= {};
    // one view per layer: a second place that draws the node (Steam drawing a slot twice) draws nothing of it
    const mine = !!l && (l.owner === null || l.owner === me.current);
    if (l && mine) l.owner = me.current;
    useLayoutEffect(() => {
      const host = l?.el;
      const doc = host?.ownerDocument;
      const win = doc?.defaultView;
      // closed before this ran: nothing to show
      if (!l || t.layer !== l || l.owner !== me.current || !host || !doc?.body || !win) return undefined;
      host.style.setProperty("display", "flex", "important");
      try {
        (host as HTMLElement & { showPopover(): void }).showPopover();
      } catch {
        // shown already
      }
      const release = holdInert(doc, host);
      const byHost = (): void => t.closeLayer(true);
      const out = (e: Event): void => {
        const n = e.target as Element | null;
        if (n && !host.contains(n)) byHost();
      };
      // B and Escape are the host's, and up and down the layer's, before anything in it sees them
      const cancel = (e: Event): void => {
        if (e.type === "keydown" && (e as KeyboardEvent).key !== "Escape") return;
        e.stopPropagation();
        e.preventDefault();
        byHost();
      };
      const dir = (e: Event): void => {
        const b = Number(get(get(e, "detail"), "button"));
        if (b !== GAMEPAD.DIR_UP && b !== GAMEPAD.DIR_DOWN) return;
        e.stopPropagation();
        e.preventDefault();
      };
      const mo = new win.MutationObserver((records) => {
        const added = records.some((r) => Array.from(r.addedNodes).some((n) => n.nodeType === 1 && n !== host && !["STYLE", "SCRIPT", "LINK"].includes((n as Element).tagName) && !(n as Element).hasAttribute(LAYER_ATTR)));
        if (added) byHost();
      });
      mo.observe(doc.body, { childList: true });
      host.addEventListener("vgp_oncancel", cancel, true);
      host.addEventListener("keydown", cancel, true);
      host.addEventListener("vgp_ondirection", dir, true);
      doc.addEventListener("focusin", out, true);
      win.addEventListener("blur", byHost);
      const frame = win.requestAnimationFrame(() => focusFirstStop(host));
      let undone = false;
      l.undo = () => {
        if (undone) return;
        undone = true;
        win.cancelAnimationFrame(frame);
        mo.disconnect();
        host.removeEventListener("vgp_oncancel", cancel, true);
        host.removeEventListener("keydown", cancel, true);
        host.removeEventListener("vgp_ondirection", dir, true);
        doc.removeEventListener("focusin", out, true);
        win.removeEventListener("blur", byHost);
        release();
      };
      t.laid();
      // its view went (the node no longer drawn, an error, the look off): the layer goes with it, and only a new
      // ref call, with a new press, shows it again
      return () => {
        if (t.layer === l) t.closeLayer(false);
        else l.undo?.();
      };
    }, [l]);
    // a host dialog of the instance opens over it: closed first, so it is never under the layer
    useLayoutEffect(() => void (mine && t.layered() && t.closeLayer(true)));
    if (!mine) return null;
    const F = steam("Focusable");
    const column = { display: "flex", flexDirection: "column", flex: "1 1 auto", minHeight: 0 };
    const body = h(Mount, { t, fill: true }, p.children ?? null);
    const bar = h(Bar, { ...t.bar });
    if (!F || typeof F === "string") return h("div", { style: column }, bar, body);
    // directions never leave it: what its stops do not take, it keeps
    return h(F, { className: "bathysphere-l3-layer", "flow-children": "column", style: column, onCancelButton: () => (t.closeLayer(true), true), onGamepadDirection: () => true }, bar, h(F, { "flow-children": "row", style: column }, body));
  }

  /**
   * A modal's share of Steam's dialog: a ConfirmModal's title, description and content each scroll in
   * their own; a ModalRoot's content, alone, takes what the three share.
   */
  const CAPS = { title: "8vh", description: "16vh", content: "40vh", root: "64vh" };
  /** A plugin text kept to one line. */
  const line = (x: unknown): El => (typeof x === "string" ? h("span", { style: { display: "inline-block", maxWidth: "100%", whiteSpace: "nowrap", overflow: "hidden", textOverflow: "ellipsis", verticalAlign: "bottom" } }, x) : undefined);
  /** A menu's or menu group's label: host text on one line, never a Steam menu item. */
  const menuLabel = (x: unknown): El => (typeof x === "string" && x ? h("div", { key: "label", className: "bathysphere-l3-menu-label", style: { padding: "4px 0", fontSize: "14px", opacity: 0.7 } }, line(x)) : null);

  /**
   * An element-tree modal (§6.8 rule 9): a ConfirmModal or ModalRoot first in its tree drawn by
   * Steam with its props (another tree, a SimpleModal or a ModalPosition, in Steam's ModalRoot), but
   * never its `className` or `modalClassName` (Steam's containers are outside the plugin's mounts),
   * given the host's closing (B, a tap outside, Escape, Cancel: `dismiss`, at once through hostd)
   * and never the plugin's `onEscKeypress`, `bCancelDisabled` or `bDisableBackgroundDismiss`; a
   * ConfirmModal's `closeModal` does nothing, as the stand-ins close it after its OK or middle
   * button's handler. The host bar comes first (a ConfirmModal's before its title), then the
   * plugin's parts, each capped so Steam's dialog never scrolls the bar away; button texts stay
   * on one line. A host dialog over it is a sheet of its own on top (surfaces.ts).
   */
  function ModalView(p: { t: Target; bar: { name: string; icon: () => string | null }; dismiss: () => void }): El {
    const { t, dismiss } = p;
    useNotices(R, t.notices);
    useLayoutEffect(() => t.laid());
    useLayoutEffect(() => void (t.layer && !t.layerDrawn && t.closeLayer(false)));
    const { els, root } = draw(t, true);
    const bar = h(Bar, { key: "bar", ...p.bar });
    const C = root?.name === "ConfirmModal" ? steam("ConfirmModal") : undefined;
    const mount = h(Mount, { key: "mount", t, cap: C && typeof C !== "string" ? CAPS.content : CAPS.root }, ...els);
    const { key: _key, ref: _ref, className: _c, modalClassName: _m, ...own } = root?.props ?? {};
    if (!C || typeof C === "string") return h(steam("ModalRoot"), { ...(root?.name === "ModalRoot" ? own : {}), onCancel: dismiss, closeModal: dismiss }, bar, mount);
    const cap = (x: unknown, max: string): El => (x === undefined || x === null ? undefined : h("div", { className: "bathysphere-l3-cap", style: { maxHeight: max, overflowY: "auto" } }, x as El));
    const texts = Object.fromEntries(["strOKButtonText", "strCancelButtonText", "strMiddleButtonText"].filter((k) => own[k] !== undefined).map((k) => [k, line(own[k])]));
    return h(
      C,
      { ...own, ...texts, strTitle: h(R.Fragment, null, bar, cap(own["strTitle"], CAPS.title)), strDescription: cap(own["strDescription"], CAPS.description), onCancel: dismiss, closeModal: () => undefined },
      mount,
    );
  }

  /**
   * An element-tree modal whose tree is one `Menu` (§6.8 rule 9, §5.6 `showContextMenu`): drawn by Steam's context
   * menu in `win`: the host bar first, then the plugin's `label`, on one line, then its items in a capped mount, then
   * its `cancelText`, on one line, drawn by Steam. Steam hides it when an item is chosen: the stand-ins then close the
   * modal through hostd, and if it is still open a second later the host closes it. Hidden any other way (B, a tap
   * outside, its cancel), it closes at once through hostd (`dismiss`), whose `surface.closed` runs the Menu's `onCancel`.
   */
  function openMenu(win: Window, t: Target, bar: { name: string; icon: () => string | null }, dismiss: () => void): (() => void) | null {
    const show = E.showContextMenu;
    const M = steam("Menu");
    if (typeof show !== "function" || !M || typeof M === "string") return null;
    let chosen = false;
    t.menuSelected = () => void (chosen = true);
    function MenuView(): El {
      useNotices(R, t.notices);
      useLayoutEffect(() => t.laid());
      const { els, root } = draw(t, true);
      const own = root?.props ?? {};
      return h(M, { cancelText: line(own["cancelText"]), onCancel: dismiss }, h(Bar, { key: "bar", ...bar }), menuLabel(own["label"]), h(Mount, { key: "mount", t, cap: CAPS.root }, ...els));
    }
    const doc = win.document;
    const anchor = doc.activeElement && doc.activeElement !== doc.body ? doc.activeElement : doc.body;
    let inst: unknown;
    try {
      inst = Reflect.apply(show as (...a: unknown[]) => unknown, null, [h(Boundary, { onError: dismiss }, h(MenuView, {})), anchor, {}]);
    } catch {
      return null;
    }
    const onHide = get(inst, "SetOnHideCallback");
    if (typeof onHide === "function") Reflect.apply(onHide, inst, [() => void (chosen ? win.setTimeout(dismiss, 1000) : dismiss())]);
    return () => {
      const hide = get(inst, "Hide");
      if (typeof hide === "function") Reflect.apply(hide, inst, []);
    };
  }

  function openModal(win: Window, t: Target, bar: { name: string; icon: () => string | null }, dismiss: () => void): (() => void) | null {
    const top = t.tree.find((n) => n.text === undefined && MODALS.has(n.tag ?? ""));
    // a host dialog of the instance open: Steam's modal, with the dialog's sheet on top, not its context menu, which would
    // close as the sheet takes Steam's focus
    if (top?.tag === "Menu" && !t.layered()) return openMenu(win, t, bar, dismiss);
    const show = E.showModal;
    if (typeof show !== "function" || !steam("ModalRoot")) return null;
    let close: unknown = null;
    function Opened(p: { closeModal?: unknown }): El {
      close = p.closeModal;
      // an error in it closes it at once through hostd, as B does
      return h(Boundary, { onError: dismiss }, h(ModalView, { t, bar, dismiss }));
    }
    const handle = Reflect.apply(show as (...a: unknown[]) => unknown, null, [h(Opened, {}), win]);
    return () => {
      const c = get(handle, "Close");
      if (typeof c === "function") Reflect.apply(c, handle, []);
      else if (typeof close === "function") (close as () => void)();
    };
  }

  return { View, openModal };
}
