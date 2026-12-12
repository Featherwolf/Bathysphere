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
//   with a handler sends one `ui.event` (the stand-ins bubble it), cut down as rule 6 says; moves,
//   wheels, scrolls and video time updates at most 10 a second per element.
// - What the user types in an `input`, `textarea` or `TextField` stays while it has focus.
// - Refs: the boxes of nodes with `ref` and their element children go to hostd with `ui.layout`
//   (at most 2,000 a report, the rest in the next), and hostd's `ref` pushes run on them; a
//   `focus` without a user activation only as the one after a gamepad or keyboard move, while
//   Steam's focus is in the mount.
// - Modals open through Steam's modal manager under a host bar the plugin can neither cover nor
//   style; B and a tap outside close one at once through hostd, whatever its props say.
import type { Elements } from "../elements";
import { confine } from "../elements";
import { focusFirstStop } from "../focusutil";
import { isSteamMedia } from "../media";
import type { El, SteamReact } from "../react";
import { get, isBag, isObject } from "../util";
import { groupBlocks, linksOf, type Block, type Inline } from "@bathysphere/renderer";
import { HOST_LINE_SECRET } from "./preprocess";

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

const MOUNT = "data-bathysphere-l3-mount";
const MAX_BOXES = 2000;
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
const MODALS = new Set(["ModalRoot", "ConfirmModal", "SimpleModal", "ModalPosition"]);
/** Readable-class dialog parts that Steam's components draw as headings. */
const HEADINGS: Record<string, number> = { DialogSubHeader: 3, DialogControlsSectionHeader: 3 };
const EVENT_FIELDS = ["key", "code", "repeat", "shiftKey", "ctrlKey", "altKey", "button", "clientX", "clientY", "deltaX", "deltaY", "newState"];
const TARGET_FIELDS = ["scrollLeft", "scrollTop", "currentTime", "duration", "paused"];

/**
 * Never made, whatever a tree holds (hostd drops them first, rule 4): elements that load or run
 * code, and props that are an HTML sink, an `on*` string or a URL that could run code.
 */
const BLOCKED = new Set(["script", "iframe", "frame", "frameset", "object", "embed", "link", "meta", "base", "template", "noscript", "portal", "math", "html", "head", "body", "title", "foreignObject", "image"]);
const UNSAFE = /^(on|dangerously|formaction$|action$|srcset$|srcdoc$|xlink)/i;
const isHandler = (k: string, v: unknown): v is string => /^on[A-Z]/.test(k) && !/Description$/.test(k) && typeof v === "string" && /^h:\d+$/.test(v);
const prim = (v: unknown): boolean => ["string", "number", "boolean"].includes(typeof v);

/** An object `value` within 1 KiB (rule 6): a long `target.value` is shortened, else the value is left out. */
function fit(v: Record<string, unknown>): Record<string, unknown> | undefined {
  for (;;) {
    const n = JSON.stringify(v).length;
    if (n <= MAX_VALUE) return v;
    const t = v["target"] as Record<string, unknown> | undefined;
    const s = t?.["value"];
    if (typeof s !== "string" || !s) return undefined;
    t!["value"] = s.slice(0, Math.max(0, s.length - (n - MAX_VALUE)));
  }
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

/** User moves of Steam's focus, per document: a gamepad button or a key (never a DOM focus event). */
const moves = new WeakMap<Document, { moved: boolean }>();
function moveTracker(doc: Document): { moved: boolean } {
  let m = moves.get(doc);
  if (!m) {
    const st = { moved: false };
    const on = (): void => void (st.moved = true);
    doc.addEventListener("keydown", on, true);
    doc.addEventListener("vgp_onbuttondown", on, true);
    moves.set(doc, (m = st));
  }
  return m;
}

export type Send = (op: "ui.event" | "link.open" | "ui.layout", p: Record<string, unknown>) => void;

/** One element-tree instance or modal: its tree, its mounts and refs, and what it says to hostd. */
export class Target {
  tree: Node[] = [];
  rev: unknown = undefined;
  readonly els = new Map<string, Element>();
  readonly mounts = new Set<HTMLElement>();
  /** Keys whose box a report holds, in tree order (nodes with ref and their element children). */
  order: string[] = [];
  private readonly subs = new Set<() => void>();
  private readonly sent = new Map<string, string>();
  private viewSent = "";
  private frame: number | null = null;
  private readonly timers = new Map<string, { at: number; t: unknown; v: () => void }>();
  private ro: ResizeObserver | null = null;
  closed = false;

  constructor(
    readonly plugin: string,
    readonly doc: Document,
    /** Draw slots only in `doc` (a main-window tree, §6.8 rule 3). */
    readonly mainOnly: boolean,
    readonly media: (ref: string) => string | null,
    readonly send: Send,
  ) {
    moveTracker(doc);
  }

  /** A tree arrived; false when it is not an element tree (a §6 one). */
  set(tree: unknown, rev: unknown): boolean {
    if (!isObject(tree) || tree["type"] !== "elements") return false;
    this.tree = Array.isArray(tree["children"]) ? (tree["children"] as Node[]) : [];
    this.rev = rev;
    this.notify();
    return true;
  }

  subscribe(f: () => void): () => void {
    this.subs.add(f);
    return () => this.subs.delete(f);
  }

  notify(): void {
    for (const f of [...this.subs]) f();
  }

  event(handler: string, value: unknown, rev: unknown): void {
    if (this.closed) return;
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

  /** The ref callback of a node whose box a report holds. */
  refOf(key: string): (el: unknown) => void {
    return (el) => {
      if (el instanceof (this.doc.defaultView?.Element ?? Element)) {
        this.els.set(key, el);
        this.ro?.observe(el);
      } else if (el === null) {
        this.els.delete(key);
        this.sent.delete(key);
      }
    };
  }

  /** A mount was drawn or updated: report the boxes that changed, at most once a frame. */
  laid(): void {
    const win = this.doc.defaultView;
    if (this.closed || this.frame !== null || !win) return;
    if (!this.ro && typeof win.ResizeObserver === "function") {
      this.ro = new win.ResizeObserver(() => this.laid());
      for (const el of [...this.mounts, ...this.els.values()]) this.ro.observe(el);
    }
    this.frame = win.requestAnimationFrame(() => {
      this.frame = null;
      this.measure();
    });
  }

  private measure(): void {
    const win = this.doc.defaultView;
    if (this.closed || !win) return;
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
    if (n || vs !== this.viewSent) this.send("ui.layout", { view, boxes, layer: null });
    this.viewSent = vs;
    if (more) this.laid();
  }

  /** Is Steam's focus inside one of this target's mounts? */
  focused(): boolean {
    const a = this.doc.activeElement;
    return !!a && [...this.mounts].some((m) => m.contains(a));
  }

  /** hostd's `ref` push (§5.3 `ui.ref`); the host layer's operations come with step 4b. */
  ref(p: Record<string, unknown>): string | null {
    const el = this.els.get(String(p["key"])) as HTMLElement | undefined;
    if (!el?.isConnected) return "its node is not drawn";
    const op = p["op"];
    const args = isObject(p["args"]) ? p["args"] : undefined;
    switch (op) {
      case "focus": {
        if (p["noActivation"] === true) {
          const mv = moveTracker(this.doc);
          if (!mv.moved || !this.focused()) return "a focus without a user activation that no user move of Steam's focus in the mount allows";
          mv.moved = false;
        }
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
      default:
        return `${String(op)} comes with the host layer`;
    }
  }

  close(): void {
    this.closed = true;
    this.ro?.disconnect();
    const win = this.doc.defaultView;
    if (this.frame !== null) win?.cancelAnimationFrame(this.frame);
    for (const c of this.timers.values()) if (c.t) win?.clearTimeout(c.t as number);
    this.subs.clear();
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
  const useEffect = R.hook<(f: () => unknown, d?: unknown[]) => void>("useEffect");
  const useLayoutEffect = R.hook<(f: () => unknown, d?: unknown[]) => void>("useLayoutEffect");
  const useRef = R.hook<(i: unknown) => { current: unknown }>("useRef");
  const steam = (n: string): unknown => E.steam.get(n);
  const h = (type: unknown, props: Record<string, unknown> | null, ...kids: El[]): El => R.h(type, props, ...kids);

  /** A mount (§6.8 rule 10): a host element, confined, around the element plugin CSS is scoped to. */
  function Mount(p: { t: Target; slot?: boolean; children?: El }): El {
    const { t } = p;
    const ref = useRef(null);
    const [shown, setShown] = useState(!p.slot || !t.mainOnly) as [boolean, (v: boolean) => void];
    useLayoutEffect(() => {
      const el = ref.current as HTMLElement;
      confine(el);
      t.mounts.add(el);
      const off = E.styles.attach(t.plugin, el.ownerDocument);
      // a main-window tree's slot is drawn only in that window (hostd counts it there)
      setShown(!p.slot || !t.mainOnly || el.ownerDocument === t.doc);
      const scrolled = (): void => t.laid();
      el.addEventListener("scroll", scrolled, true);
      t.laid();
      return () => {
        off();
        el.removeEventListener("scroll", scrolled, true);
        t.mounts.delete(el);
      };
    }, []);
    return h("div", { ref, [MOUNT]: "" }, h("div", { "data-bs-plugin": t.plugin }, shown ? (p.children ?? null) : null));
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
    const [, force] = useState(0) as [number, (f: (n: number) => number) => void];
    useEffect(() => t.subscribe(() => force((n) => n + 1)), [t]);
    useLayoutEffect(() => t.laid());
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
    const watch = (n: Node, props: Record<string, unknown>, within: boolean): void => {
      if (!n.ref && !within) return;
      order.push(n.key);
      props["ref"] = t.refOf(n.key);
    };
    const kids = (ns: Node[] | undefined, cx: Cx): El[] => (ns ?? []).filter((c) => c.slot === undefined).map((c) => node(c, cx));

    interface Cx {
      svg: boolean;
      /** The parent has `ref`: element children's boxes are reported too. */
      within: boolean;
    }

    function node(n: Node, cx: Cx): El {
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
      if (tag === "a") {
        delete props["href"];
        const click = props["onClick"] as ((e: unknown) => void) | undefined;
        const href = p["href"];
        props["onClick"] = (e: unknown) => {
          click?.(e);
          if (typeof href === "string") t.send("link.open", { href });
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
      const inner = n.doc ? docBlocks(n.doc.blocks ?? []) : kids(n.children, { svg, within: !!n.ref });
      if ((tag === "input" || tag === "textarea") && "value" in p) return h(Typed, { ...props, __type: tag });
      return h(tag, props, ...inner);
    }

    function elementHandler(key: string, prop: string, handler: string): (e: unknown) => void {
      return (e) => {
        // the innermost element with a handler sends the event; the stand-ins bubble it (rule 6)
        const stop = get(e, "stopPropagation");
        if (typeof stop === "function") Reflect.apply(stop, e, []);
        const value = eventValue(e);
        if (COALESCED.test(prop)) t.coalesce(`${key}:${prop}`, () => fire(handler, value));
        else fire(handler, value);
      };
    }

    /** A component's props: its own, class tokens mapped, handlers, slots in mounts of their own. */
    function componentProps(n: Node, name: string): Record<string, unknown> {
      const props: Record<string, unknown> = { key: n.key };
      for (const [k, v] of Object.entries(n.props ?? {})) {
        if (HOSTS.has(k) || (/^dangerously/i.test(k))) continue;
        if (k === "style") props[k] = css(v);
        else if (CLASS_PROPS.has(k)) props[k] = E.classes(v);
        else if (isHandler(k, v)) props[k] = (a: unknown) => void fire(v, componentValue(name, k, a));
        else props[k] = v;
      }
      for (const c of n.children ?? []) if (c.slot !== undefined) setPath(props, c.slot.split("/"), h(Mount, { t, slot: true }, ...kids(c.children, { svg: false, within: false })));
      return props;
    }

    function component(n: Node, name: string, cx: Cx): El {
      const props = componentProps(n, name);
      watch(n, props, cx.within);
      const children = kids(n.children, { svg: false, within: !!n.ref });
      const C = steam(name);
      if (typeof C === "string") {
        const lv = HEADINGS[name];
        return h("div", { ...pick(props, "key", "ref", "style"), className: [C, props["className"]].filter(Boolean).join(" "), ...(lv ? { role: "heading", "aria-level": lv } : {}) }, ...children);
      }
      if (name === "TextField" && C) {
        if (props["bIsPassword"] === true) return h("span", { key: n.key, role: "note" }, HOST_LINE_SECRET);
        return h(Typed, { ...props, __type: C }, ...children);
      }
      const own = HOST_WRITTEN[name];
      if (own && !MODALS.has(name)) return own(props, children);
      if (C && !MODALS.has(name)) return h(C, props, ...children);
      // not drawn by Steam here (a lookup that did not resolve, a modal component outside a modal, a menu): its children
      return h("div", pick(props, "key", "ref"), ...children);
    }

    /** hostd's sanitised `doc` drawn as plain elements in richText's readable stops (Steam Focusables). */
    function docBlocks(blocks: Block[]): El[] {
      const F = steam("Focusable");
      return groupBlocks(blocks, CHUNK).map((g, i) => {
        const links = linksOf(g);
        const els = g.map((b, j) => block(b, `${j}`));
        if (!F) return h("div", { key: i }, ...els);
        return h(F, { key: i, focusable: true, noFocusRing: false, ...(links.length ? { onActivate: () => t.send("link.open", { href: links[0]!.href }) } : {}) }, ...els);
      });
    }

    function block(b: Block, key: string): El {
      const blocks = (bs: Block[]): El[] => bs.map((x, i) => block(x, `${i}`));
      switch (b.t) {
        case "p":
          return h("p", { key, style: b.align ? { "text-align": b.align } : undefined }, ...inlines(b.inl));
        case "h":
          return h(`h${b.level}`, { key, style: b.align ? { "text-align": b.align } : undefined }, ...inlines(b.inl));
        case "ul":
        case "ol":
          return h(b.t, { key }, ...b.items.map((it, i) => h("li", { key: i }, ...blocks(it))));
        case "quote":
          return h("blockquote", { key }, ...blocks(b.blocks));
        case "pre":
          return h("pre", { key }, b.text);
        case "hr":
          return h("hr", { key });
        case "table":
          return h("table", { key }, h("tbody", null, ...b.rows.map((r, i) => h("tr", { key: i }, ...r.cells.map((c, j) => h(c.th ? "th" : "td", { key: j }, ...inlines(c.inl)))))));
        case "img":
          return h("img", { key, src: media(b.src), alt: b.alt, width: b.w, height: b.h });
        case "clip": {
          const src = b.sources.find((s) => isSteamMedia(s.url))?.url;
          const poster = b.poster ? media(b.poster) : undefined;
          return src ? h("video", { key, src, poster, muted: true, autoPlay: true, loop: true, playsInline: true }) : poster ? h("img", { key, src: poster, alt: "" }) : null;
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
            return h("a", { key: i, role: "link", onClick: () => t.send("link.open", { href: x.href }) }, ...inlines(x.inl));
          case "img":
            return h("img", { key: i, src: media(x.src), alt: x.alt });
        }
        return null;
      });
    }

    const top = modal ? t.tree.find((n) => n.text === undefined && MODALS.has(n.tag ?? "")) : undefined;
    let root: { name: string; props: Record<string, unknown> } | null = null;
    const els: El[] = [];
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
  const cls = (map: string, key: string): string | undefined => {
    const v = get(E.maps.get(map), key);
    return typeof v === "string" ? v : undefined;
  };
  const join = (...c: unknown[]): string => c.filter((x) => typeof x === "string" && x).join(" ");

  /** Decky's own components, host-written from Steam's components and class names to their public props (rule 9). */
  const HOST_WRITTEN: Record<string, (p: Record<string, unknown>, children: El[]) => El> = {
    PanelSection: ({ key, ref, title, spinner }, children) => {
      const S = steam("Spinner");
      return h(
        "div",
        { key, ref, className: cls("quickAccessControlsClasses", "PanelSection") },
        typeof title === "string" && title ? h("div", { className: cls("quickAccessControlsClasses", "PanelSectionTitle") }, title, spinner === true && S && typeof S !== "string" ? h(S, null) : null) : null,
        ...children,
      );
    },
    PanelSectionRow: ({ key, ref, className, style }, children) => h("div", { key, ref, style, className: join(cls("quickAccessControlsClasses", "PanelSectionRow"), className) }, ...children),
    ButtonItem: (p, children) => {
      const { onClick, disabled, layout, childrenLayout, ...field } = p;
      const Field = steam("Field");
      const Button = steam("DialogButton");
      const button = Button ? h(Button, { onClick, disabled }, ...children) : h("div", null, ...children);
      return Field && typeof Field !== "string" ? h(Field, { ...field, childrenLayout: layout === "below" ? "below" : childrenLayout }, button) : h("div", pick(field, "key", "ref"), button);
    },
    Button: (p, children) => {
      const F = steam("Focusable");
      return F ? h(F, p, ...children) : h("div", pick(p, "key", "ref"), ...children);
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
   * An element-tree modal (§6.8 rule 9): its first modal component drawn by Steam, given the host's
   * closing (B, a tap outside, Escape, Cancel: `dismiss`, at once through hostd) and never the
   * plugin's `onEscKeypress`, `bCancelDisabled` or `bDisableBackgroundDismiss`; a ConfirmModal's
   * `closeModal` does nothing, as the stand-ins close it after its OK or middle button's handler.
   * Its content goes in a mount under the host bar; another tree in Steam's ModalRoot.
   */
  function ModalView(p: { t: Target; bar: { name: string; icon: () => string | null }; dismiss: () => void }): El {
    const { t, dismiss } = p;
    const [, force] = useState(0) as [number, (f: (n: number) => number) => void];
    useEffect(() => t.subscribe(() => force((n) => n + 1)), [t]);
    useLayoutEffect(() => t.laid());
    const { els, root } = draw(t, true);
    const body = [h(Bar, { key: "bar", ...p.bar }), h(Mount, { key: "mount", t }, ...els)];
    const C = root ? steam(root.name === "SimpleModal" ? "ModalPosition" : root.name) : undefined;
    const { key: _key, ref: _ref, ...own } = root?.props ?? {};
    if (!root || !C || typeof C === "string") return h(steam("ModalRoot"), { onCancel: dismiss, closeModal: dismiss }, ...body);
    if (root.name === "SimpleModal" || root.name === "ModalPosition") return h(C, { onEscKeypress: dismiss }, ...body);
    return h(C, { ...own, onCancel: dismiss, closeModal: root.name === "ConfirmModal" ? () => undefined : dismiss }, ...body);
  }

  function openModal(win: Window, t: Target, bar: { name: string; icon: () => string | null }, dismiss: () => void): (() => void) | null {
    const show = E.showModal;
    if (typeof show !== "function" || !steam("ModalRoot")) return null;
    let close: unknown = null;
    function Opened(p: { closeModal?: unknown }): El {
      close = p.closeModal;
      return h(ModalView, { t, bar, dismiss });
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
