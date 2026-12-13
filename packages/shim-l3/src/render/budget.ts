// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// The paint budget (SPEC §6.8 rule 15): effects that cost the browser much per element, bounded per
// mount from the browser's own computed styles. The mount's elements are read before the mount is
// shown, counting what each can reach later too (the `@keyframes` its `animation-name` names, what
// its running transitions go between, and the rules with user-action and input-state
// pseudo-classes as if they matched), and read again on every change
// the budget can see, at most once a frame. A declaration over a limit is turned off for that
// mount, its neutral value set inline with `!important` (it stays), and reported as a drop. A
// `::before` or `::after` that one of the plugin's rules gives an element is measured as an element;
// one over a limit is turned off by a host rule in a cascade layer of its own, declared first in the
// document under a name the plugin cannot know (layered `!important` beats the plugin's). A slot
// drawn inside the mount counts toward it (only a slot drawn outside every mount has a budget of its own).

export interface Drop {
  kind: string;
  n: number;
}

/** The budgeted properties, and the value that turns each off. */
const PROPS = ["backdrop-filter", "mix-blend-mode", "filter", "transform", "translate", "rotate", "scale", "perspective", "mask-image", "box-shadow", "text-shadow", "stroke-dasharray", "background-image", "background-color"];
const OFF = (p: string): string => (p === "mix-blend-mode" ? "normal" : p === "background-color" ? "transparent" : "none");
/** Pseudo-elements a plugin rule can give an element (hostd allows these); `::before` and `::after` exist only with a `content`. */
const PSEUDOS = ["::before", "::after", "::first-line", "::first-letter", "::placeholder"];
const CONTENT = new Set(["::before", "::after"]);
/** An element's turned-off pseudo-element effects, as `before:filter` tokens (hostd refuses `data-bathysphere-*` in trees). */
const OFF_ATTR = "data-bathysphere-off";
const LAYER = `bathysphere-budget-${Math.random().toString(36).slice(2)}`;
/** The host rules that turn a pseudo-element's effects off, once per document, first in it (gone at teardown). */
const ruled = new Set<HTMLStyleElement>();
function offRules(doc: Document): void {
  // a window that went keeps none
  for (const s of ruled) if (!s.ownerDocument.defaultView) ruled.delete(s);
  if ([...ruled].some((s) => s.ownerDocument === doc && s.isConnected)) return;
  const s = doc.createElement("style");
  ruled.add(s);
  s.setAttribute("data-bathysphere-l3-budget", "");
  s.textContent = `@layer ${LAYER} { ${PSEUDOS.flatMap((w) => PROPS.map((p) => `[${OFF_ATTR}~="${w.slice(2)}:${p}"]${w} { ${p}: ${OFF(p)} !important; transition: none !important; }`)).join(" ")} }`;
  (doc.head ?? doc.documentElement).prepend(s);
}
/** Teardown: the host rules and probes go (a plugin's mounts are gone with shim-l3). */
export function clearOffRules(): void {
  for (const s of [...ruled, ...probes]) s.remove();
  ruled.clear();
  probes.clear();
}

/** Events that may bring a style the plugin's sheets do not show ahead: a measure at most 10 times a second (hover is counted ahead). */
const EVENTS = ["animationstart", "transitionrun", "pointerdown", "focusin", "focusout", "change", "input"];
const NEUTRAL = /^\s*(?:|none|normal|initial|inherit|unset|revert|revert-layer|transparent|rgba\(0, 0, 0, 0\))\s*$/i;
const STATE = /:(?:hover|active|focus(?:-visible|-within)?|checked|indeterminate|placeholder-shown|(?:user-)?(?:in)?valid|in-range|out-of-range|required|optional|enabled|disabled|read-only|read-write|open|closed)(?![\w-])/g;
const COLOR = /(?:rgba?|hsla?|hwb|(?:ok)?l(?:ab|ch)|color(?:-mix)?|light-dark)\((?:[^()]|\([^()]*\))*\)|#[\da-f]+/gi;
const NUM = /(-?(?:\d*\.)?\d+(?:e[+-]?\d+)?)([a-z%]*)/gi;
const BLURS = /(?:blur|drop-shadow)\(/;
/** A filter list's functions (not the `rgb()` or `calc()` in their arguments). */
const FILTERS = /(?:blur|brightness|contrast|drop-shadow|grayscale|hue-rotate|invert|opacity|saturate|sepia)\(/g;
const D3 = /(?:matrix3d|translate3d|translateZ|scale3d|scaleZ|rotate3d|rotate[XY]|perspective)\(/i;
const UNIT: Record<string, number> = { "": 1, px: 1, in: 96, cm: 96 / 2.54, mm: 96 / 25.4, q: 96 / 101.6, pt: 4 / 3, pc: 16 };
const AXIS: Record<string, string> = { x: "1,0,0", y: "0,1,0", z: "0,0,1" };

/** What a value is measured against, for one element (lazily, as most values need none of it). */
interface Ctx {
  rem: number;
  /** 1% of the window's larger side. */
  vw: number;
  /** The largest font size and line height the element has now or in its keyframes and state rules. */
  fs(): number;
  lh(): number;
  /** 1% of an SVG element's normalised viewport diagonal. */
  pct(): number;
  /** A geometry element's length. */
  len(): number;
  /** Its box's area inside the mount, the mount's as 1. */
  area(): number;
}
type Metric = (p: string, v: string, c: Ctx) => number;

const once = <T>(f: () => T): (() => T) => {
  let v: { r: T } | undefined;
  return () => (v ??= { r: f() }).r;
};
const add = <K, V>(m: Map<K, V[]>, k: K, ...v: V[]): void => void (m.get(k) ?? m.set(k, []).get(k)!).push(...v);
/** A comma-separated list's items (commas inside functions and strings stay); the same values come again on many elements. */
const lists = new Map<string, string[]>();
const split = (v: string): string[] => {
  let l = lists.get(v);
  if (l) return l;
  let d = 0;
  l = v
    .replace(/"(?:[^"\\]|\\[\s\S])*"|'(?:[^'\\]|\\[\s\S])*'|\\[\s\S]|[(),]/g, (ch) => (ch.length > 1 ? ch : ch !== "," ? ((d += ch === "(" ? 1 : -1), ch) : d ? ch : "\u0000"))
    .split("\u0000")
    .map((s) => s.trim())
    .filter(Boolean);
  if (lists.size > 1000) lists.clear();
  lists.set(v, l);
  return l;
};
const count = (v: string): number => (NEUTRAL.test(v) ? 0 : split(v).length);
/** A value the budget could not read (past the bounds below): it counts as over every limit. */
const UNREAD = "\u0000";
const VAR = /var\(/i;
/** A value whose computed form depends on what can change later: a `var()`, or a length of the font's size. */
const RELATIVE = /var\(|\d(?:em|ex|ch|lh|cap|ic)\b/i;
type Var = { at: number; end: number; name: string; fb: string | null };
/** A CSS-wide keyword taking a value from the parent or another layer. */
const KEYWORD = /^(?:inherit|unset|revert|revert-layer)$/i;
/** A math function the budget's reading of a text cannot fold: such a text is computed by the browser. */
const FOLD = /(?:^|[^\w-])(?:calc|min|max|clamp|round|mod|rem|sin|cos|tan|asin|acos|atan2?|pow|sqrt|hypot|log|exp|abs|sign)\(/i;
/** A value's outermost `var()`s (any case), each with its property and fallback, their parentheses balanced (none in a string or escape). */
const varsIn = (x: string): Var[] => {
  const out: Var[] = [];
  const low = x.toLowerCase();
  // past a string or an escape starting at `i`
  const skip = (i: number): number => {
    if (x[i] === "\\") return i + 1;
    if (x[i] !== '"' && x[i] !== "'") return i;
    for (let j = i + 1; j < x.length; j++) {
      if (x[j] === "\\") j++;
      else if (x[j] === x[i]) return j;
    }
    return x.length;
  };
  for (let at = 0; at < x.length; at++) {
    const s = skip(at);
    if (s !== at) {
      at = s;
      continue;
    }
    if (!low.startsWith("var(", at) || (at > 0 && /[\w-]/.test(x[at - 1]!))) continue;
    let [d, end, comma] = [0, at + 3, -1];
    for (; end < x.length; end++) {
      const e = skip(end);
      if (e !== end) end = e;
      else if (x[end] === "(") d++;
      else if (x[end] === ")" && --d === 0) break;
      else if (x[end] === "," && d === 1 && comma < 0) comma = end;
    }
    out.push({ at, end, name: x.slice(at + 4, comma < 0 ? end : comma).trim(), fb: comma < 0 ? null : x.slice(comma + 1, end).trim() });
    at = end;
  }
  return out;
};
/**
 * The texts an element's values with `var()`s may take: each `var()` as it is now (its fallback if unset), then in turn
 * with each value its custom property takes in a keyframe or state rule that reaches the element or an ancestor
 * (`cand`), through another `var()` in any of the plugin's rules (`all`), or its fallback; one `var()` at a time, each
 * property and text read once (a cycle reads as nothing), every text counted before it is made: past 256 for the
 * element, its value is unreadable.
 */
function reader(cs: CSSStyleDeclaration, cand: Map<string, string[]>, all: Map<string, string[]>): (x: string) => string[] {
  const ways = new Map<string, string[]>();
  const texts = new Map<string, string[]>();
  let spent = 0;
  const way = (v: Var): string[] => {
    const key = `${v.name}\u0001${v.fb ?? ""}`;
    let w = ways.get(key);
    if (w) return w;
    ways.set(key, [""]);
    const now = cs.getPropertyValue(v.name).trim();
    const alts = [...new Set([...(cand.get(v.name) ?? []), ...(all.get(v.name) ?? []).filter((y) => VAR.test(y)), ...(v.fb === null ? [] : [v.fb])])];
    w = alts.length > 256 ? [UNREAD] : [...new Set([...(now ? [now] : v.fb !== null ? reach(v.fb) : [""]), ...alts.flatMap(reach)])];
    ways.set(key, w);
    return w;
  };
  const reach = (x: string): string[] => {
    let r = texts.get(x);
    if (r) return r;
    const vs = varsIn(x);
    if (!vs.length) return [x];
    // more var()s in one value than any plugin writes: unreadable (each text is as long as the value)
    if (vs.length > 64) return [UNREAD];
    const w = vs.map(way);
    spent += 1 + w.reduce((s, y) => s + y.length - 1, 0);
    if (spent > 256 || w.some((y) => y.includes(UNREAD))) r = [UNREAD];
    else {
      const sub = (i: number, val: string): string => vs.reduceRight((s, v, j) => s.slice(0, v.at) + (j === i ? val : w[j]![0]!) + s.slice(v.end + 1), x);
      const out = new Set([sub(-1, "")]);
      vs.forEach((_, i) => w[i]!.slice(1).forEach((val) => out.add(sub(i, val))));
      r = [...out];
    }
    texts.set(x, r);
    return r;
  };
  return reach;
}
/** What a measure computes values with: its window, root font size, and how many more it may compute (past: unreadable). */
interface Eval {
  win: Window;
  rem: number;
  left: number;
}
/** A hidden element in each document's head, on whose child a rule's value is computed by the browser (gone at teardown). */
const probes = new Set<HTMLElement>();
const computed = new Map<string, string>();
const SIZED = /\d(?:em|ex|ch|lh|cap|ic)\b|%/i;
/**
 * What `p: text` computes to ("" if not a value) on an element whose font size and line height are `fs` and `lh` px,
 * in a parent whose font size is `pfs` px; at most 512 not computed before in a measure.
 */
function evaluate(ev: Eval, p: string, text: string, fs: number, lh: number, pfs: number): string {
  if (text === UNREAD) return UNREAD;
  const doc = ev.win.document;
  const sized = SIZED.test(text) || p === "font-size" || p === "line-height";
  const key = `${p}\u0001${text}\u0001${sized ? `${fs},${lh},${pfs}` : ""}\u0001${ev.win.innerWidth}x${ev.win.innerHeight},${ev.rem}`;
  let v = computed.get(key);
  if (v !== undefined) return v;
  if (ev.left-- <= 0) return UNREAD;
  let e = [...probes].find((x) => x.ownerDocument === doc && x.isConnected);
  if (!e) {
    probes.add((e = (doc.head ?? doc.documentElement).appendChild(doc.createElement("bathysphere-probe"))));
    e.appendChild(doc.createElement("i"));
  }
  const i = e.firstElementChild as HTMLElement;
  e.style.cssText = `display: none; font-size: ${pfs}px`;
  i.style.cssText = `font-size: ${fs}px; line-height: ${lh}px`;
  i.style.setProperty(p, text);
  v = i.style.getPropertyValue(p) ? ev.win.getComputedStyle(i).getPropertyValue(p) : "";
  if (computed.size > 4000) computed.clear();
  computed.set(key, v);
  return v;
}
const px = (n: string, u: string, c: Ctx): number =>
  +n * (u === "%" ? c.pct() : u === "lh" ? c.lh() : u[0] === "r" ? c.rem : /^(?:em|ex|ch|cap|ic)$/.test(u) ? c.fs() : /^(?:[sld]?v|cq)/.test(u) ? c.vw : (UNIT[u] ?? 1));
const lens = (s: string, c: Ctx): number[] => [...s.matchAll(NUM)].map(([, n, u]) => px(n!, u!.toLowerCase(), c));
/** A shadow's blur radius: its third length. */
const shadow = (s: string, c: Ctx): number => Math.abs(lens(s.replace(COLOR, " "), c)[2] ?? 0);
/** The largest blur radius of a filter (`blur()`, `drop-shadow()`) or a shadow list. */
const radius: Metric = (_, v, c) => {
  const fs = [...v.matchAll(/(blur|drop-shadow)\(((?:[^()]|\([^()]*\))*)\)/g)];
  const rs = fs.length ? fs.map(([, f, a]) => (f === "blur" ? lens(a!, c).reduce((s, x) => s + Math.abs(x), 0) : shadow(a!, c))) : split(v).map((s) => shadow(s, c));
  return rs.reduce((m, x) => Math.max(m, x), 0);
};
/** A stroke's dashes: its length over the dash array's, times the dashes in it (an odd array repeats). */
const dashes: Metric = (_, v, c) => {
  const d = NEUTRAL.test(v) ? [] : lens(v, c);
  const sum = d.reduce((s, x) => s + x, 0);
  return sum > 0 && d.every((x) => x >= 0) ? (c.len() * d.length) / (2 * sum) : 0;
};
/** Painted layers: a solid or image background 1, a gradient 4, each text shadow 2. */
const layers = (p: string, v: string): number =>
  p === "background-image" ? split(v).reduce((s, x) => s + (NEUTRAL.test(x) ? 0 : /gradient\(/.test(x) ? 4 : 1), 0) : (p === "text-shadow" ? 2 : 1) * count(v);
/** A transform with depth (its matrix leaves the plane), or for any other property a value that is not neutral. */
const is3d: Metric = (p, v, c) => {
  if (!["transform", "translate", "rotate", "scale"].includes(p)) return +!NEUTRAL.test(v);
  if (v.startsWith("matrix(")) return 0;
  const a = v.trim().split(/\s+(?![^(]*\))/);
  const t = p === "transform" ? v : p === "rotate" ? (a.length > 1 ? `rotate3d(${AXIS[a[0]!] ?? a.slice(0, 3).join()},${a.at(-1)})` : "") : a.length > 2 ? `${p}3d(${a.join()})` : "";
  if (NEUTRAL.test(t)) return 0;
  try {
    const m = new DOMMatrix(t.replace(NUM, (all, n: string, u: string) => (/^(?:|deg|g?rad|turn|d)$/i.test(u) ? all : `${px(n, u.toLowerCase(), c)}px`)));
    return +(m.m33 !== 1 || m.m44 !== 1 || [m.m13, m.m14, m.m23, m.m24, m.m31, m.m32, m.m34, m.m43].some((x) => x !== 0));
  } catch {
    return +D3.test(t);
  }
};
const on: Metric = (_, v) => +!NEUTRAL.test(v);

/**
 * The limits (SPEC §6.8 rule 15), in the order they are applied: the kind, its properties, what a
 * value counts, the limit, and what it bounds: 0 each declaration, 1 the elements that have one,
 * 2 the sum over elements. Over one, the declarations of the elements past it are turned off, those
 * whose effect shows now before those that could only reach it, each in tree order.
 */
const KINDS: [string, string[], Metric, number, 0 | 1 | 2][] = [
  ["reused", PROPS.filter((p) => !p.startsWith("background")), is3d, -1, 0],
  ["blurRadius", ["filter", "backdrop-filter", "box-shadow", "text-shadow"], radius, 64, 0],
  ["shadows", ["box-shadow", "text-shadow"], (_, v) => count(v), 8, 0],
  ["dashesStroke", ["stroke-dasharray"], dashes, 1000, 0],
  // a backdrop filter counts each function in it, a filter each blurring one (a long list costs as many)
  ["blend", ["backdrop-filter", "mix-blend-mode"], (p, v) => (NEUTRAL.test(v) ? 0 : p === "backdrop-filter" ? Math.max(1, (v.match(FILTERS) ?? []).length) : 1), 4, 2],
  ["blurFilter", ["filter"], (_, v) => (v.match(/(?:blur|drop-shadow)\(/g) ?? []).length, 64, 2],
  ["layer3d", ["transform", "translate", "rotate", "scale", "perspective", "mask-image"], is3d, 64, 1],
  ["filter", ["filter"], (_, v) => +!(NEUTRAL.test(v) || BLURS.test(v)), 256, 1],
  ["textShadow", ["text-shadow"], on, 128, 1],
  ["dashesMount", ["stroke-dasharray"], dashes, 10_000, 2],
  ["area", ["background-color", "background-image", "text-shadow"], (p, v, c) => layers(p, v) && layers(p, v) * c.area(), 16, 2],
];

/** The kinds of drop, as `ui.paint` names them (§7.1). */
export const KIND_NAMES = KINDS.map(([k]) => k);

/** A rule's budgeted declarations (and its `animation-name`). */
type Decl = [string, string][];
/** What a stylesheet can give an element: keyframes by name, every value of each property, state rules, media queries. */
interface Sheet {
  frames: Map<string, Decl[]>;
  all: Map<string, string[]>;
  /** Rules with user-action or input-state pseudo-classes, as selectors that match as if they held, with their pseudo-element (`""`: none). */
  state: [string, Decl, string][];
  /** Other rules whose budgeted declarations hold a `var()` or a length of the font's size: those declarations, likewise. */
  vars: [string, Decl, string][];
  /** Selectors of rules for a `::before` or `::after` (as if their pseudo-classes held), by pseudo-element. */
  pseudo: [string, string][];
  media: string[];
}
const read = new WeakMap<CSSStyleSheet, Sheet>();
function sheetOf(sheet: CSSStyleSheet): Sheet {
  let s = read.get(sheet);
  if (s) return s;
  const t: Sheet = { frames: new Map(), all: new Map(), state: [], vars: [], media: [], pseudo: [] };
  // the budgeted declarations, the custom properties a `var()` in one may read, and the sizes an `em` or `lh` is of
  const take = (d: CSSStyleDeclaration): Decl => {
    const e = [...PROPS, "animation-name", "font-size", "line-height", ...[...d].filter((p) => p.startsWith("--"))].flatMap((p): Decl => (d.getPropertyValue(p) ? [[p, d.getPropertyValue(p).trim()]] : []));
    for (const [p, v] of e) if (p !== "animation-name") add(t.all, p, v);
    return e;
  };
  // each pseudo-class matches; one under `:not()` makes the `:not()` match too
  const held = (sel: string): string => {
    let a = sel.replace(STATE, "\u0001");
    for (let b; (b = a.replace(/:not\([^()]*\u0001[^()]*\)/g, "\u0001")) !== a; ) a = b;
    return a.replace(/\u0001/g, ":is(*)");
  };
  const walk = (rules: CSSRuleList, scope: string | null): void => {
    for (const r of rules) {
      if ("findRule" in r) for (const k of (r as CSSKeyframesRule).cssRules) add(t.frames, (r as CSSKeyframesRule).name, take((k as CSSKeyframeRule).style));
      else if ("selectorText" in r) {
        const { selectorText, style } = r as CSSStyleRule;
        const d = take(style);
        // each selector of the list, with its pseudo-element taken off
        for (const raw of split(selectorText)) {
          const one = scope ? raw.replace(/:scope(?![\w-])/g, `:is(${scope})`) : raw;
          const m = /::?(before|after|first-line|first-letter|placeholder)\s*$/.exec(one);
          const ps = m ? `::${m[1]}` : "";
          // what is left ends in a combinator (`:scope ::before`, `.l > ::before`): any element there
          const pre = one.slice(0, m ? m.index : undefined);
          const sel = held(/(?:^|[\s>+~])$/.test(pre) ? `${pre}*` : pre);
          if (ps) t.pseudo.push([sel, ps]);
          // a state rule with budgeted declarations, or one that gives a `::before` or `::after` its content
          if ((d.length || (CONTENT.has(ps) && style.getPropertyValue("content"))) && one.search(STATE) >= 0) t.state.push([sel, d, ps]);
          // a rule whose budgeted declarations read custom properties or the font's size: those values, read, on the
          // elements it matches
          else if (d.some(([p, v]) => PROPS.includes(p) && RELATIVE.test(v))) t.vars.push([sel, d.filter(([p, v]) => PROPS.includes(p) && RELATIVE.test(v)), ps]);
        }
      } else {
        if ("media" in r && "cssRules" in r) t.media.push((r as CSSMediaRule).media.mediaText);
        if ("cssRules" in r) walk((r as CSSGroupingRule).cssRules, "start" in r ? (r as CSSScopeRule).start : scope);
      }
    }
  };
  try {
    walk(sheet.cssRules, null);
  } catch {
    // a sheet whose rules cannot be read gives nothing
  }
  read.set(sheet, t);
  return t;
}

/** Bound a mount's paint effects (SPEC §6.8 rule 15). `sheets` gives the plugin's stylesheets in the mount's document
 * (for @keyframes, transition targets, media queries and the user-action pseudo-class rules); `report` gets each new set
 * of drops (kinds that went over and how many declarations were turned off). Returns a function that stops watching. */
export function budget(mount: HTMLElement, sheets: () => CSSStyleSheet[], report: (drops: Drop[]) => void): () => void {
  const win = mount.ownerDocument.defaultView;
  if (!win) return () => undefined;
  const style = (el: Element): CSSStyleDeclaration => (el as Element & ElementCSSInlineStyle).style;
  const turned = new WeakMap<Element, Set<string>>();
  /** Turned off here, and still so (a value the plugin set since is measured again). */
  const isOff = (el: Element, p: string, pe = ""): boolean => {
    const s = turned.get(el);
    if (!s?.has(pe + p)) return false;
    if (pe ? (el.getAttribute(OFF_ATTR) ?? "").split(" ").includes(`${pe.slice(2)}:${p}`) : style(el).getPropertyValue(p) === OFF(p) && style(el).getPropertyPriority(p)) return true;
    s.delete(pe + p);
    return false;
  };
  const mqs = new Map<string, MediaQueryList>();
  let frame = 0;
  const schedule = (): void => void (frame ||= win.requestAnimationFrame(() => ((frame = 0), measure())));
  let ev = 0;
  const onEvent = (): void => void (ev ||= win.setTimeout(() => ((ev = 0), schedule()), 100));
  const mo = new win.MutationObserver(schedule);
  const ro = new win.ResizeObserver(schedule);

  const measure = (): void => {
    // a mount the frame backstop hides for a trial is not measured (its content draws nothing then)
    if (!mount.isConnected || mount.style.getPropertyValue("content-visibility") === "hidden") return;
    const list = sheets();
    const S = list.map(sheetOf);
    const frames = new Map<string, Decl[]>();
    const all = new Map<string, string[]>();
    const state = new Map<string, Map<Element, Decl[]>>((["", ...PSEUDOS] as string[]).map((p) => [p, new Map()]));
    const varsOf = new Map<string, Map<Element, Decl[]>>((["", ...PSEUDOS] as string[]).map((p) => [p, new Map()]));
    const cands = new Map<Element, Map<string, string[]>>();
    // each element's font size now and the largest it and its line height reach (an ancestor's carried down)
    const sizes = new Map<Element, { now: number; fs: number; lh: number }>();
    const pseudos = new Map<Element, Set<string>>();
    const all$ = (sel: string): Iterable<Element> => {
      try {
        return mount.querySelectorAll(sel);
      } catch {
        return []; // a selector this browser does not take
      }
    };
    for (const s of S) {
      s.frames.forEach((v, k) => add(frames, k, ...v));
      s.all.forEach((v, k) => add(all, k, ...v));
      for (const [sel, d, ps] of s.state) for (const e of all$(sel)) add(state.get(ps)!, e, d);
      for (const [sel, d, ps] of s.vars) for (const e of all$(sel)) add(varsOf.get(ps)!, e, d);
      for (const [sel, ps] of s.pseudo) for (const e of all$(sel)) (pseudos.get(e) ?? pseudos.set(e, new Set()).get(e)!).add(ps);
      for (const m of s.media) {
        if (mqs.has(m)) continue;
        const q = win.matchMedia(m);
        q.addEventListener("change", schedule);
        mqs.set(m, q);
      }
    }
    // a change to the sheets is a change too
    for (const sh of list) if (sh.ownerNode) mo.observe(sh.ownerNode, { childList: true, characterData: true, subtree: true });
    // what a `use`, a `pattern` or a `mask` shows again
    const reused = new Set<Element>(mount.querySelectorAll("pattern *, mask *"));
    for (const u of mount.querySelectorAll("use")) {
      const id = u.getAttribute("href");
      const e = id?.startsWith("#") ? mount.ownerDocument.getElementById(id.slice(1)) : null;
      if (e) for (const x of [e, ...e.querySelectorAll("*")]) reused.add(x);
    }
    // the mount's box, with what scrolls inside it
    const r = mount.getBoundingClientRect();
    const box = { x: r.left - mount.scrollLeft, y: r.top - mount.scrollTop, w: Math.max(r.width, mount.scrollWidth), h: Math.max(r.height, mount.scrollHeight) };
    const rem = parseFloat(win.getComputedStyle(mount.ownerDocument.documentElement).fontSize) || 16;
    const vw = Math.max(win.innerWidth, win.innerHeight) / 100;
    const ev: Eval = { win, rem, left: 512 };
    const mfs = parseFloat(win.getComputedStyle(mount).fontSize) || rem;
    sizes.set(mount, { now: mfs, fs: mfs, lh: parseFloat(win.getComputedStyle(mount).lineHeight) || 1.2 * mfs });
    // text-shadow is inherited: an element counts it only where it is not its parent's
    const shadows = new Map<Element, string>([[mount, win.getComputedStyle(mount).textShadow]]);
    // what each running transition in the mount goes between (the browser's record of it), by element and
    // pseudo-element and property: it reaches nothing past those (hostd keeps its easing within 0..1)
    const going = new Map<Element, Map<string, string[]>>();
    for (const a of mount.getAnimations({ subtree: true })) {
      const e = a.effect as KeyframeEffect | null;
      if (!("transitionProperty" in a) || !e?.target) continue;
      const p = (a as CSSTransition).transitionProperty;
      const camel = p.replace(/-([a-z])/g, (_, c: string) => c.toUpperCase());
      const vs = e.getKeyframes().flatMap((k) => (typeof k[camel] === "string" ? [k[camel] as string] : []));
      add(going.get(e.target) ?? going.set(e.target, new Map()).get(e.target)!, `${e.pseudoElement ?? ""}|${p}`, ...vs);
    }
    const found = new Map<string, { el: Element; pe: string; ps: [string, number][]; cur: number }[]>(KINDS.map(([k]) => [k, []]));
    // every value the sheets give a property (what a transition or a keyword can reach), once a measure: those reading
    // custom properties, and of the rest the largest of each kind (at the root's font size and a large one)
    const reached = new Map<string, string[]>();
    const sized = (f: number): Ctx => ({ rem, vw, fs: () => f, lh: () => 1.2 * f, pct: () => 1, len: () => 1, area: () => 1 });
    const reachable = (p: string): string[] => {
      let r = reached.get(p);
      if (r) return r;
      const vals = [...new Set(all.get(p) ?? [])].filter((v) => !KEYWORD.test(v.trim()));
      const keep = new Set(vals.filter((v) => VAR.test(v)));
      for (const [, props, f] of KINDS) if (props.includes(p)) for (const c of [sized(rem), sized(1000)]) {
        let [best, bw] = ["", 0];
        for (const v of vals) if (!VAR.test(v)) {
          const w = f(p, v, c);
          if (w > bw) [best, bw] = [v, w];
        }
        if (best) keep.add(best);
      }
      reached.set(p, (r = [...keep]));
      return r;
    };

    for (const el of mount.querySelectorAll("*")) for (const pe of ["", ...(pseudos.get(el) ?? [])]) {
      const cs = pe ? win.getComputedStyle(el, pe) : win.getComputedStyle(el);
      if (CONTENT.has(pe) && /^(?:none|normal)$/.test(cs.content) && !state.get(pe)!.has(el)) continue;
      const inline = !pe && el.hasAttribute("style") ? style(el) : null;
      // what its state rules and the keyframes it or they name give it
      const more = new Map<string, string[]>();
      for (const d of state.get(pe)!.get(el) ?? []) for (const [p, v] of d) add(more, p, v);
      for (const n of [cs.animationName, ...(more.get("animation-name") ?? [])].flatMap((x) => (x === "none" ? [] : split(x)))) {
        for (const d of frames.get(n) ?? []) for (const [p, v] of d) add(more, p, v);
      }
      const runs = going.get(el);
      const ts = cs.textShadow;
      if (!pe) shadows.set(el, ts);
      // the custom properties its keyframes and state rules reach (an ancestor's pass down; shared where it adds none)
      const own = [...more].filter(([k]) => k.startsWith("--"));
      const base = cands.get(pe ? el : el.parentElement!) ?? new Map<string, string[]>();
      const cand = own.length ? new Map(base) : base;
      for (const [k, vs] of own) cand.set(k, [...new Set([...(cand.get(k) ?? []), ...vs])]);
      if (!pe) cands.set(el, cand);
      const read = reader(cs, cand, all);
      const size = (v: string): number => (v === UNREAD ? Infinity : parseFloat(v) || 0);
      // the largest font size and line height it reaches: its own now, grown as its parent's largest over its parent's now,
      // and those its keyframes and state rules give it, computed in a parent of that largest size
      const up = sizes.get(pe ? el : el.parentElement!) ?? sizes.get(mount)!;
      const fsNow = parseFloat(cs.fontSize) || up.now;
      const largest = (p: string, from: number, f: number): number =>
        (more.get(p) ?? []).flatMap(read).reduce((m, t) => Math.max(m, size(evaluate(ev, p, t, f, up.lh, up.fs))), from);
      const fs = largest("font-size", fsNow * (up.fs / up.now), up.fs);
      const lh = largest("line-height", Math.max((parseFloat(cs.lineHeight) || 1.2 * fsNow) * (fs / fsNow), up.lh), fs);
      if (!pe) sizes.set(el, { now: fsNow, fs, lh });
      const c: Ctx = {
        rem,
        vw,
        fs: () => fs,
        lh: () => lh,
        pct: once(() => {
          const svg = (el as SVGGraphicsElement).ownerSVGElement;
          const b = svg?.viewBox.baseVal;
          const [w, h] = b?.width ? [b.width, b.height] : [svg?.clientWidth ?? 0, svg?.clientHeight ?? 0];
          return Math.hypot(w, h) / Math.SQRT2 / 100;
        }),
        len: once(() => {
          if (pe) return 0;
          try {
            return (el as SVGGeometryElement).getTotalLength?.() ?? 0;
          } catch {
            return 0;
          }
        }),
        area: once(() => {
          // a pseudo-element with a size of its own (positioned over the mount, say): that box, at most the mount; one
          // positioned but not drawn yet (its content from a state rule, its size unresolved): the whole mount
          if (pe) {
            const [pw, ph] = [cs.width, cs.height].map((x) => (/px$/.test(x) ? parseFloat(x) : NaN));
            if (Number.isFinite(pw) && Number.isFinite(ph)) return Math.min(1, (pw! * ph!) / (box.w * box.h));
            if (/^(?:absolute|fixed)$/.test(cs.position)) return 1;
          }
          const e = el.getBoundingClientRect();
          const w = Math.min(e.right, box.x + box.w) - Math.max(e.left, box.x);
          const h = Math.min(e.bottom, box.y + box.h) - Math.max(e.top, box.y);
          return w > 0 && h > 0 ? (w * h) / (box.w * box.h) : 0;
        }),
      };
      // a value as the texts it may take: a keyword taking it from the parent or another layer (also once custom
      // properties are read) as the parent's and every value the sheets give the property; one reading custom properties
      // as each text it may take, computed by the browser where it holds a math function to fold
      const as = (p: string, x: string, deep: boolean): string[] => {
        const kw = (): string[] => (deep ? [] : [win.getComputedStyle(pe ? el : el.parentElement!).getPropertyValue(p), ...reachable(p)].flatMap((y) => as(p, y, true)));
        if (KEYWORD.test(x.trim())) return kw();
        if (!VAR.test(x)) return [FOLD.test(x) ? evaluate(ev, p, x, fs, lh, up.fs) : x];
        return read(x).flatMap((t) => (KEYWORD.test(t.trim()) ? kw() : [FOLD.test(t) ? evaluate(ev, p, t, fs, lh, up.fs) : t]));
      };
      // each property's values that are not neutral (the computed one first, in `now`), from what shows and what it can reach
      const V = new Map<string, string[]>();
      const now = new Map<string, string>();
      for (const p of PROPS) {
        const v = p !== "text-shadow" ? cs.getPropertyValue(p) : ts === shadows.get(pe ? el : el.parentElement!) ? "" : ts;
        const rules = [...(more.get(p) ?? []), ...(varsOf.get(pe)!.get(el) ?? []).flatMap((d) => d.flatMap(([q, x]) => (q === p ? [x] : [])))];
        const vs = (inline || more.size || rules.length || runs ? [v, inline?.getPropertyValue(p) ?? "", ...rules, ...(runs?.get(`${pe}|${p}`) ?? [])] : [v])
          .flatMap((x) => as(p, x, false))
          .filter((x) => !NEUTRAL.test(x));
        if (!NEUTRAL.test(v)) now.set(p, v);
        if (vs.length) V.set(p, [...new Set(vs)]);
      }
      if (!V.size) continue;
      for (const [kind, props, f] of KINDS) {
        if (kind === "reused" && !reused.has(el)) continue;
        const ps: [string, number][] = [];
        let cur = 0;
        for (const p of props) {
          const w = (V.get(p) ?? []).reduce((m, v) => Math.max(m, v === UNREAD ? Infinity : f(p, v, c)), 0);
          if (w <= 0) continue;
          ps.push([p, w]);
          cur ||= +(now.has(p) && f(p, now.get(p)!, c) > 0);
        }
        if (ps.length) found.get(kind)!.push({ el, pe, ps, cur });
      }
    }

    const drops: Drop[] = [];
    for (const [kind, , , limit, mode] of KINDS) {
      let sum = 0;
      let n = 0;
      for (const { el, pe, ps } of found.get(kind)!.sort((a, b) => b.cur - a.cur)) {
        const live = ps.filter(([p]) => !isOff(el, p, pe));
        if (!live.length) continue;
        const w = mode === 1 ? 1 : live.reduce((s, [, x]) => s + x, 0);
        const over = !mode ? live.filter(([, x]) => x > limit) : sum + w > limit ? live : ((sum += w), []);
        for (const [p] of over) {
          if (pe) {
            offRules(mount.ownerDocument);
            el.setAttribute(OFF_ATTR, [...new Set([...(el.getAttribute(OFF_ATTR) ?? "").split(" ").filter(Boolean), `${pe.slice(2)}:${p}`])].join(" "));
          } else (style(el).setProperty("transition", "none", "important"), style(el).setProperty(p, OFF(p), "important"));
          (turned.get(el) ?? turned.set(el, new Set()).get(el)!).add(pe + p);
        }
        n += over.length;
      }
      if (n) drops.push({ kind, n });
    }
    // the budget's own changes are not changes to measure again
    mo.takeRecords();
    if (drops.length) report(drops);
  };

  mo.observe(mount, { attributes: true, childList: true, characterData: true, subtree: true });
  ro.observe(mount);
  for (const t of EVENTS) mount.addEventListener(t, onEvent, true);
  measure();
  return () => {
    mo.disconnect();
    ro.disconnect();
    win.cancelAnimationFrame(frame);
    win.clearTimeout(ev);
    for (const t of EVENTS) mount.removeEventListener(t, onEvent, true);
    mqs.forEach((q) => q.removeEventListener("change", schedule));
  };
}
