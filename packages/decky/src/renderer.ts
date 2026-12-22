// SPDX-License-Identifier: MIT
/**
 * The React renderer of SPEC §5.6: a react-reconciler host config whose instances are plain records,
 * Decky components being host types of their own name (index.ts). Updates render in a microtask of
 * the turn that caused them (`scheduler` is ./scheduler.ts). After each commit the instances that
 * changed become §6 nodes again, the rest keep theirs, and the root's `commit` sends the tree. A root
 * whose `render` has `format: "elements"` (and its modal) draws element-tree nodes instead (§6.8), its
 * refs hold records of their nodes (rule 11), and `document` is the renderer's document.
 */
import { Component, createContext, createElement, isValidElement } from "react";
import Reconciler from "react-reconciler";
import { DiscreteEventPriority } from "react-reconciler/constants";

/** A §6 node. */
export type Node = { type: string; key?: string; children?: Node[]; [prop: string]: any };
/** What an instance draws: nodes, and inline text that joins the text of its block. */
type Item = Node | string;
type Props = Record<string, any>;

export interface Inst {
  type: string;
  props: Props;
  text?: string;
  /** The element's React key. */
  key: string | null;
  id: number;
  root: Root;
  children: Inst[];
  parent?: Inst | Root;
  /** What it drew at the last commit; cleared when it or a descendant changes. */
  out?: Item[];
  /** Its handler ids, by slot. */
  ids: Record<string, string>;
  hidden?: boolean;
  /** What the user typed into an uncontrolled TextField. */
  typed?: string;
  /** What a ref to it holds. */
  element?: object;
  /** In an element tree: a ref holds it (`ref: true`). */
  refd?: boolean;
  /** Its record's `ui.ref` calls still unanswered that marked it `ref: true` (a node a search found). */
  marks?: number;
  /** Its props cut to 4 KiB, each logged once. */
  cut?: Set<string>;
  /** Attributes and inline style set through its record (null: removed), each until React commits a change of it. */
  dom?: { attrs?: Record<string, string | null>; style?: Record<string, string | null> };
  /** Listeners added through its record, by handler prop. */
  on?: Record<string, Set<any>>;
}

export interface Root {
  id: number;
  children: Inst[];
  parent?: undefined;
  out?: Item[];
  tree?: Node;
  /** The error the plugin's own error boundaries did not catch; the root draws nothing after it. */
  error?: unknown;
  fiber?: unknown;
  /** Runs after every commit, with `tree` up to date. */
  commit(root: Root): void;
  close(): void;
  /** "elements" for an element-tree root (§6.8). */
  format?: string;
  /** What `ui.ref` names it by: its surface instance, or its modal once open. */
  at?: { surface: string; id: string; inst?: number };
  /** The boxes of the last `layout` reports, by key, and the key the host's layer shows. */
  boxes?: Record<string, number[]>;
  /** The size of its window, from `layout`. */
  view?: { w: number; h: number };
  layer?: string | null;
  /** `ui.ref` calls waiting for shim-l3 to report their node's box with `ref`, by key. */
  pending?: Map<string, Waiting[]>;
  /** Searches' `ui.ref` calls waiting for a mark to go, while the tree holds as many `ref: true` nodes as hostd takes; a mark going wakes them all. */
  full?: (() => void)[];
  /** A record's change waits for the next tree. */
  queued?: boolean;
  /** Closes the context menu this root is (`showContextMenu`): after a `MenuItem`'s `onSelected`. */
  menu?: () => void;
}

type Waiting = { go(): void; stop(e: Error): void };

export const bridge = () => (globalThis as any).__bathys;
export const broker = (method: string, params: object): Promise<any> => bridge().call(method, params);
export const fail = (code: string, message: string) => Object.assign(new Error(message), { code });
/** A stand-in for what Bathysphere does not provide yet: calling or constructing it throws ENOTSUP (§5.6). */
export const unsupported = (name: string) =>
  function (..._: unknown[]): never {
    throw fail("ENOTSUP", `${name} is not available in Bathysphere yet`);
  };
const noop = () => {};
/** Logs the failure of a call nobody waits for. */
export const bg = (p: Promise<unknown>) => void p.catch((e) => console.error(e));
export const opt = (k: string, v: unknown) => (v ? { [k]: v } : {});

/** Handler ids (`h:<n>`; one counter with instance and root ids) and what each one runs. */
export const handlers = new Map<string, (value: any) => unknown>();
let seq = 0;
const h = (i: Inst, slot: string, run: (value: any) => unknown) => {
  const id = (i.ids[slot] ??= `h:${++seq}`);
  handlers.set(id, run);
  return id;
};

/** HTML elements whose text is part of the line around it (`<b>`, `<a>`, `<sup>`). */
const PHRASING = /^(a|abbr|b|cite|code|em|i|kbd|mark|q|s|samp|small|strong|sub|sup|time|u|var)$/;
/** Does an element of this type stand apart from the text beside it (a component, a `div`, a `span` in a row)? */
const apartType = (type: unknown) => typeof type !== "string" || !PHRASING.test(type);
/**
 * The space between texts `s` and `t` where such an element gave either (a label and its value, which a row lays out
 * apart) and neither has one: none before punctuation.
 */
const gap = (s: string, t: string, el: boolean) => (el && s && t && !/\s$/.test(s) && !/^[\s.,;:!?)\]}%]/.test(t) ? " " : "");
/** Texts joined, `parts` each text and whether an element standing apart gave it. */
const apart = (parts: (readonly [string, boolean])[]): string => parts.reduce((s, [t, el], k) => s + (k ? gap(s, t, el || parts[k - 1]![1]) : "") + t, "");
/** The text of a ReactNode held in a prop: a label, a description, an option's label. */
export const text = (v: any): string =>
  typeof v === "string" || typeof v === "number"
    ? `${v}`
    : Array.isArray(v)
      ? apart(v.map((x) => [text(x), !!x?.props && apartType(x.type)] as const))
      : v?.props
        ? text(v.props.children)
        : "";
const DROP = /^(svg|canvas|audio|style)$/;
const BLOCK = /^(div|p|h[1-6]|li)$/;
const FOCUS = /^(button|toggle|slider|select|textField|video|richText)$/;
const IMAGE = /^(asset:|data:image\/(png|jpeg|webp);base64,|https:\/\/)/;
const hostText = (i: Inst): string =>
  i.type === "#text" ? i.text! : i.type === "br" ? "\n" : DROP.test(i.type) || i.hidden ? "" : apart(i.children.map((c) => [hostText(c), c.type !== "#text" && apartType(c.type)] as const));
const some = (...xs: unknown[]) => xs.filter(Boolean) as Node[];
const t = (v: unknown) => (text(v) ? { type: "text", text: text(v) } : undefined);
const focusable = (n: Node): boolean => FOCUS.test(n.type) || !!(n.onClick || n.actions) || !!n.children?.some(focusable);
/** The event a Decky handler gets: click-like, or `{target: {value}}` from a text field. */
const ev = (type: string, value?: unknown) => {
  const target = { value };
  return { type, target, currentTarget: target, preventDefault() {}, stopPropagation() {} };
};
/** A keyed element's §6 key is its instance's id: unique in the tree, and kept while React keeps the element. */
const key = (i: Inst) => (i.key === null ? undefined : `${i.id}`);

const UTF8 = new TextEncoder();
/** `s` in pieces of at most `max` bytes of UTF-8 (§6.3: 4 KiB for text), cut between characters; none for "". */
function pieces(s: string, max = 4096): string[] {
  if (s.length * 3 <= max) return s ? [s] : [];
  const b = UTF8.encode(s);
  const out: string[] = [];
  for (let at = 0, end = 0; at < b.length; at = end) {
    for (end = Math.min(at + max, b.length); (b[end]! & 0xc0) === 0x80; ) end--;
    out.push(new TextDecoder().decode(b.subarray(at, end)));
  }
  return out;
}

/** One text node per run of inline text (more for a run over 4 KiB). */
function nodes(xs: Item[]): Node[] {
  const out: Node[] = [];
  let run = "";
  for (const x of [...xs, { type: "" }]) {
    if (typeof x === "string") {
      run += x;
      continue;
    }
    for (const text of pieces(run.trim())) out.push({ type: "text", text });
    run = "";
    if (x.type) out.push(x);
  }
  return out;
}

/** Its children's items, with `gap`'s space between two texts where an element standing apart begins or ends. */
const kids = (i: Inst | Root): Item[] => {
  const out: Item[] = [];
  let el = false;
  for (const c of i.children) {
    if (c.hidden) continue;
    const xs = items(c);
    const [a, b, here] = [out.at(-1), xs[0], c.type !== "#text" && apartType(c.type)];
    if (typeof a === "string" && typeof b === "string" && gap(a, b, el || here)) out.push(" ");
    out.push(...xs);
    el = here;
  }
  return out;
};

/** Focusable's gamepad props: A's description as `actionLabel`, X and Y as `actions`; B and Menu stay the host's (§6.6). */
function pad(i: Inst) {
  const p = i.props;
  const actions: Props = {};
  for (const [name, on, label, dflt] of [
    ["secondary", "onSecondaryButton", "onSecondaryActionDescription", "More"],
    ["options", "onOptionsButton", "onOptionsActionDescription", "Options"],
  ] as const) {
    if (p[on]) actions[name] = { label: (text(p[label]) || dflt).slice(0, 32), handler: h(i, on, () => p[on](ev("click"))) };
  }
  return { ...opt("actionLabel", text(p.onOKActionDescription).slice(0, 32)), ...opt("actions", Object.keys(actions).length && actions) };
}

/** Focusable, or a div holding controls: a row or a column; a Focusable with handlers around no controls: a card. */
function box(i: Inst, children: Node[]): Node {
  const p = i.props;
  const click = p.onActivate ?? p.onClick ?? p.onOKButton;
  if (i.type === "Focusable" && (click || p.onSecondaryButton || p.onOptionsButton) && !children.some(focusable)) {
    return { type: "card", ...opt("onClick", click && h(i, "onClick", () => click(ev("click")))), ...pad(i), children };
  }
  return { type: /^(horizontal|row|right)$/.test(p["flow-children"]) ? "row" : "column", children };
}

/** The component map of §5.6. */
function convert(i: Inst): Item[] {
  const p = i.props;
  const label = text(p.label);
  // HTML the plugin sets is the host's rich text, which hostd sanitises (§6.4), in its first 256 KiB.
  const html = p.dangerouslySetInnerHTML?.__html;
  if (typeof html === "string") return html.trim() ? [{ type: "richText", html: pieces(html, 256 << 10)[0] }] : [];
  switch (i.type) {
    case "#text":
      return [i.text!];
    case "br":
      return ["\n"];
    case "img":
      return IMAGE.test(p.src) ? [{ type: "image", src: p.src, alt: text(p.alt) }] : [];
    case "video": {
      const sources = (p.src ? [p] : i.children.map((c) => c.props)).filter((s) => /^https:\/\//.test(s.src)).map((s) => ({ url: s.src, ...opt("type", s.type) }));
      return sources.length && IMAGE.test(p.poster) ? [{ type: "video", key: `${i.id}`, poster: p.poster, sources, autoplay: p.autoPlay ? "muted" : "off", loop: !!p.loop }] : [];
    }
    case "PanelSection":
      return [{ type: "section", ...opt("title", text(p.title)), children: nodes(kids(i)) }];
    case "Focusable":
      return [box(i, nodes(kids(i)))];
    case "ButtonItem":
    case "DialogButton":
    case "DialogButtonPrimary":
    case "DialogButtonSecondary": {
      const own = hostText(i).trim();
      const variant = /(Primary|Secondary)$/.exec(i.type)?.[1]?.toLowerCase();
      const onClick = h(i, "onClick", () => (p.onClick ?? p.onOKButton)?.(ev("click")));
      // A thumbnail: an enabled button around an image is a card with what it holds.
      const inner = nodes(kids(i));
      if (!p.disabled && inner.some((n) => n.type === "image")) return [{ type: "card", onClick, ...pad(i), children: inner }];
      return some(own && t(label), { type: "button", label: own || label, ...opt("variant", variant), ...opt("disabled", !!p.disabled), onClick, ...pad(i) }, t(p.description));
    }
    case "ToggleField":
    case "Toggle":
    case "DialogCheckbox": {
      const onChange = h(i, "onChange", (v) => p.onChange?.(!!v));
      return [{ type: "toggle", label, ...opt("description", text(p.description)), value: !!(p.checked ?? p.value), ...opt("disabled", !!p.disabled), onChange, ...pad(i) }];
    }
    case "SliderField": {
      const min = p.min ?? 0;
      const step = p.step > 0 ? p.step : 1;
      const top = p.max ?? 100;
      const max = top > min ? top : min + step;
      const value = Math.min(max, Math.max(min, +p.value || 0));
      const count = p.notchCount ?? p.notchLabels?.length;
      const notches = p.notchLabels?.slice(0, 32).map((n: Props) => ({ value: n.value ?? min + ((max - min) * n.notchIndex) / Math.max(1, count - 1), label: text(n.label) }));
      const valueLabel = (p.showValue || p.editableValue) && `${value}${text(p.valueSuffix)}`;
      const onChange = h(i, "onChange", (v) => p.onChange?.(+v));
      return some({ type: "slider", label, min, max, step, value, ...opt("valueLabel", valueLabel), ...opt("notches", notches), onChange }, t(p.description));
    }
    case "DropdownItem":
    case "Dropdown": {
      const rg: Props[] = p.rgOptions ?? [];
      const at = rg.findIndex((o) => o.data === p.selectedOption);
      const options = rg.map((o, k) => ({ value: `${k}`, label: text(o.label) }));
      if (at < 0) options.unshift({ value: "", label: text(p.strDefaultLabel) });
      // §6.2 allows 64 options: a longer list keeps its first 63 and the selected one (or the placeholder and 63).
      if (options.length > 64) options.splice(63, Infinity, options[Math.max(63, at)]!);
      const onChange = h(i, "onChange", (v) => rg[v] && p.onChange?.(rg[v]));
      return some({ type: "select", label, options, value: at < 0 ? "" : `${at}`, onChange, ...pad(i) }, t(p.description));
    }
    case "TextField": {
      const onChange = h(i, "onChange", (v) => {
        i.typed = v;
        p.onChange?.(ev("change", v));
      });
      return some({ type: "textField", label, value: `${p.value ?? i.typed ?? p.defaultValue ?? ""}`, ...opt("secret", !!p.bIsPassword), onChange }, t(p.description));
    }
    case "Field": {
      const ns = nodes(kids(i));
      const textual = ns.every((n) => n.type === "text");
      const value = textual ? ns.map((n) => n.text).join("\n") : "";
      const click = p.onClick ?? p.onActivate;
      if (click) {
        const onClick = h(i, "onClick", () => click(ev("click")));
        return [{ type: "listItem", label, ...opt("description", text(p.description)), ...opt("trailing", value), onClick, ...pad(i) }, ...(textual ? [] : ns)];
      }
      return [...some(label ? { type: "field", label: label.slice(0, 80), value } : t(value), t(p.description)), ...(textual ? [] : ns)];
    }
    case "Spinner":
    case "SteamSpinner":
      return [{ type: "progress", value: null }];
    case "ProgressBar":
    case "ProgressBarWithInfo":
    case "ProgressBarItem":
      return [{ type: "progress", value: p.indeterminate ? null : Math.min(1, Math.max(0, (+p.nProgress || 0) / 100)), ...opt("label", text(p.sOperationText ?? p.label)) }];
    case "Marquee": {
      const s = hostText(i).trim();
      return s ? [{ type: "text", text: s, wrap: false }] : [];
    }
    case "MenuItem":
      // a button whose press runs onSelected and closes the context menu (§5.6)
      return [{ type: "button", label: hostText(i).trim().slice(0, 200) || "Item", ...opt("disabled", !!p.disabled), onClick: h(i, "onSelected", run(i, "onSelected", p.onSelected ?? noop, [])) }];
    case "ConfirmModal": {
      const button = (slot: string, label: string, run: (() => unknown) | undefined, more: object) => ({
        type: "button",
        label,
        ...more,
        onClick: h(i, slot, () => {
          run?.();
          (p.closeModal ?? i.root.close)();
        }),
      });
      const ok = button("onOK", text(p.strOKButtonText) || "OK", p.onOK, { ...opt("variant", p.bDestructiveWarning && "danger"), ...opt("disabled", !!p.bOKDisabled) });
      const cancel = !p.bAlertDialog && button("onCancel", text(p.strCancelButtonText) || "Cancel", p.onCancel, opt("disabled", !!p.bCancelDisabled));
      return [{ type: "section", ...opt("title", text(p.strTitle)), children: [...some(t(p.strDescription)), ...nodes(kids(i)), { type: "row", children: some(ok, cancel) }] }];
    }
  }
  if (DROP.test(i.type)) return [];
  // Other HTML elements are inline; every other component draws its children, its text a run of its own.
  if (!BLOCK.test(i.type)) return /^[a-z]/.test(i.type) ? kids(i) : nodes(kids(i));
  const ns = nodes(kids(i));
  return i.type === "div" && ns.some((n) => n.type !== "text") ? [box(i, ns)] : ns;
}

function items(i: Inst): Item[] {
  if (!i.out) {
    i.out = convert(i);
    const k = key(i);
    const free = i.out.filter((n): n is Node => typeof n === "object" && !n.key);
    const n = free.find(focusable) ?? free[0];
    if (k && n) i.out[i.out.indexOf(n)] = { ...n, key: k };
  }
  return i.out;
}

// Element trees (§6.8).

/** React's prop names as HTML and SVG name their attributes (rule 2), as React DOM writes them. */
const NAMES: Props = { className: "class", htmlFor: "for", xlinkHref: "href", defaultValue: "value", defaultChecked: "checked" };
const CAMEL = /^(viewBox|preserveAspectRatio|textLength|lengthAdjust|startOffset|gradient(Units|Transform)|spreadMethod|pattern(Units|ContentUnits|Transform)|clipPathUnits|mask(Units|ContentUnits)|ref[XY])$/;
const inSvg = (i: Inst | Root | undefined): boolean => isInst(i) && (i.type === "svg" || inSvg(i.parent));
const attrName = (k: string, svg: boolean) => NAMES[k] ?? (!svg || /^(aria-|data-|tabIndex$)/.test(k) ? k.toLowerCase() : CAMEL.test(k) ? k : k.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`));
/** An attribute's value as React DOM writes it: a boolean of `aria-*`, `data-*` and `draggable` as text, any other present (`""`) or absent. */
const attrValue = (name: string, v: unknown) => (typeof v !== "boolean" ? v : /^(aria-|data-|draggable$)/.test(name) ? `${v}` : v ? "" : undefined);
/** A string over 4 KiB of UTF-8, the most an element tree's string holds (§6.8 rule 3). */
const tooLong = (v: unknown) => typeof v === "string" && v.length > 4096 / 3 && UTF8.encode(v).length > 4096;
/** Properties whose numbers React writes without `px`. */
const UNITLESS = /^(animationIterationCount|aspectRatio|borderImage(Outset|Slice|Width)|box(Flex|FlexGroup|OrdinalGroup)|column(Count|s)|flex(Grow|Positive|Shrink|Negative|Order)?|grid(Area|(Row|Column)(End|Span|Start)?)|fontWeight|lineClamp|lineHeight|opacity|order|orphans|scale|tabSize|widows|zIndex|zoom|(fill|flood|stop|stroke)Opacity|stroke(Dasharray|Dashoffset|Miterlimit|Width))$/;

/** An inline style (rule 7): React's camelCase names and numbers written as CSS, as React does. */
function css(s: unknown): Props {
  const out: Props = {};
  for (const [k, v] of Object.entries(s && typeof s === "object" ? s : {})) {
    if (v == null || typeof v === "boolean" || v === "") continue;
    const custom = k.startsWith("--");
    const px = typeof v === "number" && v !== 0 && !custom && !UNITLESS.test(k.replace(/^(Webkit|Moz|ms)([A-Z])/, (_, __, c: string) => c.toLowerCase()));
    out[custom ? k : k.replace(/^ms(?=[A-Z])/, "-ms").replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`)] = px ? `${v}px` : `${v}`;
  }
  return out;
}

/** What a component may draw in a slot (rule 2): React content (an element, or a list that holds one), or a string over 4 KiB, as text in pieces. */
export const isNode = (v: unknown): boolean => isValidElement(v) || tooLong(v) || (Array.isArray(v) && v.some(isNode));
/** Each component's props of kind `node` in element-components.json (rule 9), a list's fields as `list/field`. */
export const NODE_PROPS: Props = {
  ButtonItem: "description icon label",
  ConfirmModal: "strDescription strTitle",
  DialogCheckbox: "description icon label",
  Dropdown: "rgOptions/label rgOptions/options/label",
  DropdownItem: "description icon label rgOptions/label rgOptions/options/label",
  Field: "description icon label",
  Menu: "cancelText label",
  MenuGroup: "label",
  ProgressBarItem: "description label",
  ProgressBarWithInfo: "description label sOperationText sTimeRemaining",
  SidebarNavigation: "pages/content pages/icon pages/title title",
  SliderField: "description icon label notchLabels/label",
  Tabs: "tabs/content tabs/title",
  TextField: "description inlineControls label",
  ToggleField: "description icon label",
};
/** Does a `type` component draw `v`, its prop at `path` (`label`, `rgOptions/2/label`), in a slot? React content, or a string over 4 KiB in a `node` prop. */
export const inSlot = (type: string, path: string, v: unknown) =>
  isNode(v) && (typeof v !== "string" || (NODE_PROPS[type] ?? "").split(" ").includes(path.replace(/\/\d+/g, "")));
/** A string over 4 KiB cut to 4 KiB, as no slot holds it (rule 3), logged once per instance and prop. */
function cut(i: Inst, name: string, v: string) {
  if (!(i.cut ??= new Set()).has(name)) console.warn(`${i.type} ${name}: cut to 4 KiB for its element tree (§6.8 rule 3)`);
  i.cut.add(name);
  return pieces(v)[0];
}
/** A component's prop at `at` as JSON: its React content (in slots) and functions left out, a string over 4 KiB no slot holds cut, nested at most 8 levels (rule 3). */
const json = (i: Inst, at: string, v: any, depth = 0): any =>
  tooLong(v) && !inSlot(i.type, at, v) ? cut(i, at, v)
  : isNode(v) || /^(function|symbol|bigint|undefined)$/.test(typeof v) ? undefined
  : v === null || typeof v !== "object" ? v
  : depth > 7 ? undefined
  : Array.isArray(v) ? v.map((x, n) => json(i, `${at}/${n}`, x, depth + 1) ?? null)
  : Object.fromEntries(Object.entries(v).map(([k, x]) => [k, json(i, `${at}/${k}`, x, depth + 1)]).filter((e) => e[1] !== undefined));
const merge = (o: Props, over: Props = {}) => {
  for (const [k, v] of Object.entries(over)) v === null ? delete o[k] : (o[k] = v);
  return o;
};

/** An element's props (rule 2): its attributes, inline style and a handler id for each event, its record's changes over them. */
function attributes(i: Inst): Props {
  const out: Props = {};
  const svg = inSvg(i);
  for (const [k, v] of Object.entries(i.props)) {
    if (typeof v === "function") /^on[A-Z]/.test(k) && (out[k] = h(i, k, (e) => dispatch(i, k, e)));
    else if (k === "style") out.style = css(v);
    else if (k !== "children" && /^(string|number|boolean)$/.test(typeof v)) {
      const name = attrName(k, svg);
      out[name] = attrValue(name, v);
      if (tooLong(v) && !/^data:/.test(v as string)) out[name] = cut(i, name, v as string);
      if (out[name] === undefined) delete out[name];
    }
  }
  for (const [k, fs] of Object.entries(i.on ?? {})) if (/^on[A-Z]/.test(k) && fs.size) out[k] ??= h(i, k, (e) => dispatch(i, k, e));
  return { ...merge(out, i.dom?.attrs), ...opt("style", i.dom?.style && merge({ ...out.style }, i.dom.style)) };
}

/**
 * A component handler (rule 6) gets `value`: as it is, or as an event-like object when it is an object or absent; a
 * Dropdown's `onChange` the option at its `data` position; and a ConfirmModal's buttons close the modal after, as Steam's do.
 * A DOM event's prop (its `value` an event with a `type`) runs as an element's does, bubbling through the nodes around it.
 */
const run = (i: Inst, k: string, f: (v: unknown) => unknown, options: unknown[]) => (v: any) => {
  if (options.length && k === "onChange") return options[v?.data] && f(options[v.data]);
  if (typeof v?.type === "string" && EVENTS.includes(k.slice(2))) return dispatch(i, k, v);
  try {
    return f(v === undefined || typeof v === "object" ? { ...v, preventDefault() {}, stopPropagation() {} } : v);
  } finally {
    if (i.type === "ConfirmModal" && /^on(OK|Cancel|MiddleButton)$/.test(k)) (i.props.closeModal ?? i.root.close)();
    if (i.type === "MenuItem" && k === "onSelected") i.root.menu?.();
  }
};

/** A component's props (rule 9): its own as JSON, a handler id for each function, a Dropdown's options by position (§5.6). */
function component(i: Inst): Props {
  let p = i.props;
  const options: unknown[] = [];
  // Every button a ConfirmModal shows closes it through hostd, as its §6 drawing does.
  if (i.type === "MenuItem") p = { ...p, onSelected: p.onSelected ?? noop };
  if (i.type === "ConfirmModal") p = { ...p, onOK: p.onOK ?? noop, onCancel: p.onCancel ?? noop, ...(p.strMiddleButtonText && { onMiddleButton: p.onMiddleButton ?? noop }) };
  if (/^Dropdown/.test(i.type)) {
    const at = (os: any): any => (Array.isArray(os) ? os.map((o) => (o?.options ? { ...o, options: at(o.options) } : { ...o, data: options.push(o) - 1 })) : os);
    p = { ...p, rgOptions: at(p.rgOptions), selectedOption: options.findIndex((o: any) => o?.data === p.selectedOption) };
  }
  const out: Props = {};
  for (const [k, v] of Object.entries(p)) {
    const j = k === "children" ? undefined : typeof v === "function" ? h(i, k, run(i, k, v, options)) : k === "style" ? css(v) : json(i, k, v);
    if (j !== undefined) out[k] = j;
  }
  return out;
}

/**
 * An instance's element-tree nodes (rule 2), keyed by its instance id: its text (in pieces of at most 4 KiB), its slot, or
 * its element or component with its props, children and `ref`; a `style` element's text in one piece, an element's
 * `dangerouslySetInnerHTML` as its `html` (its first 256 KiB).
 */
function element(i: Inst): Props[] {
  if (i.hidden) return [];
  if (i.out) return i.out as Props[];
  const key = `${i.id}`;
  let out: Props[];
  if (i.type === "#text") out = pieces(i.text!).map((text, n) => ({ key: n ? `${key}.${n}` : key, text }));
  else if (i.type === "#slot") out = [{ key, slot: i.props.slot, children: i.children.flatMap(element) }];
  else {
    const html = i.props.dangerouslySetInnerHTML?.__html;
    const props = /^[A-Z]/.test(i.type) ? component(i) : attributes(i);
    const style = i.type === "style";
    const children = style ? [{ key: `${key}.0`, text: typeof html === "string" ? html : textOf(i) }] : typeof html === "string" ? [] : i.children.flatMap(element);
    out = [{ key, tag: i.type, ...opt("props", Object.keys(props).length && props), ...opt("children", children.length && children), ...(typeof html === "string" && !style && { html: pieces(html, 256 << 10)[0] ?? "" }), ...opt("ref", i.refd || !!i.marks) }];
  }
  i.out = out as Item[];
  return out;
}

// Records, `document` and `window` (§6.8 rule 11).

const isInst = (x: unknown): x is Inst => !!x && typeof x === "object" && "type" in x;
const textOf = (i: Inst): string => (i.type === "#text" ? i.text! : i.children.map(textOf).join(""));
const below = (i: Inst | Root): Inst[] => i.children.flatMap((c) => (c.hidden ? [] : [c, ...below(c)]));
const top = (i: Inst | Root) => {
  while (i.parent) i = i.parent;
  return i;
};
const rootOf = (i: Inst) => {
  const t = top(i);
  return "commit" in t ? t : undefined;
};
/** An attribute as a record reads it: as set through the record, else from the instance's props. */
function attr(i: Inst, name: string): string | null {
  const set = i.dom?.attrs?.[name];
  if (set !== undefined) return set;
  const svg = inSvg(i);
  for (const [k, v] of Object.entries(i.props)) {
    const x = k !== "children" && /^(string|number|boolean)$/.test(typeof v) && attrName(k, svg) === name ? attrValue(name, v) : undefined;
    if (x !== undefined) return `${x}`;
  }
  return null;
}

/** A matcher of the selectors records search with: type, class, id and attribute selectors, `:not()`, descendant and child combinators, lists. */
function selector(s: string): (i: Inst) => boolean {
  type Step = { comb: string; tests: ((i: Inst) => boolean)[] };
  const alts: Step[][] = [[{ comb: "", tests: [] }]];
  const re = /\s*([,>])\s*|\s+|(\*|[\w-]+)|#([\w-]+)|\.([\w-]+)|\[\s*([\w-]+)\s*(?:=\s*(?:"([^"]*)"|'([^']*)'|([\w-]+))\s*)?\]|:not\(([^()]*)\)/y;
  const text = `${s}`.trim();
  while (re.lastIndex < text.length) {
    const m = re.exec(text);
    if (!m) throw fail("ENOTSUP", `the selector "${s}" is not available in Bathysphere`);
    const [, comb, tag, id, cls, name, v1, v2, v3, not] = m;
    const alt = alts.at(-1)!;
    const want = v1 ?? v2 ?? v3;
    const no = not === undefined ? undefined : selector(not);
    if (comb === ",") alts.push([{ comb: "", tests: [] }]);
    else if (comb || !m[0].trim()) alt.push({ comb: comb ?? " ", tests: [] });
    else alt.at(-1)!.tests.push(no ? (i) => !no(i) : tag ? (i) => tag === "*" || i.type.toLowerCase() === tag.toLowerCase() : id ? (i) => attr(i, "id") === id : cls ? (i) => !!attr(i, "class")?.split(/\s+/).includes(cls) : (i) => attr(i, name!) !== null && (want === undefined || attr(i, name!) === want));
  }
  const match = (steps: Step[], k: number, i: Inst | Root | undefined): boolean => {
    if (!isInst(i) || !steps[k]!.tests.every((t) => t(i))) return false;
    if (k === 0) return true;
    if (steps[k]!.comb === ">") return match(steps, k - 1, i.parent);
    for (let a = i.parent; isInst(a); a = a.parent) if (match(steps, k - 1, a)) return true;
    return false;
  };
  return (i) => i.type !== "#text" && alts.some((steps) => match(steps, steps.length - 1, i));
}

const BOX = [0, 0, 0, 0, 0, 0, 0, 0];
const pick = (o: any, ...keys: string[]) => Object.fromEntries(keys.filter((k) => o?.[k] !== undefined).map((k) => [k, o[k]]));

/**
 * The record a ref holds on an element-tree root: its node's tag, attributes and children, read from the tree and changed
 * as a DOM element's are (a change goes out with the next tree); the host's methods through `ui.ref`; layout from the
 * last `layout` report.
 */
class Rec {
  [k: string]: any;
  #value?: string;
  constructor(readonly i: Inst) {}
  /** What the user typed, from its events, else its `value` attribute. */
  get value() {
    return this.#value ?? this.getAttribute("value") ?? "";
  }
  set value(v) {
    this.#value = `${v}`;
  }
  get element() {
    return this;
  }
  get nodeType() {
    return this.i.type === "#text" ? 3 : 1;
  }
  get tagName() {
    return this.i.type.toUpperCase();
  }
  get nodeName() {
    return this.tagName;
  }
  get id() {
    return this.getAttribute("id") ?? "";
  }
  set id(v) {
    this.setAttribute("id", v);
  }
  get src() {
    return this.getAttribute("src") ?? "";
  }
  set src(v) {
    this.setAttribute("src", v);
  }
  get href() {
    return this.getAttribute("href") ?? "";
  }
  set href(v) {
    this.setAttribute("href", v);
  }
  get className() {
    return this.getAttribute("class") ?? "";
  }
  set className(v) {
    this.setAttribute("class", v);
  }
  get classList() {
    const list = () => this.className.split(/\s+/).filter(Boolean);
    const put = (l: string[]) => void (this.className = [...new Set(l)].join(" "));
    const toggle = (c: string, force?: boolean) => {
      const on = force ?? !list().includes(c);
      put(on ? [...list(), c] : list().filter((x) => x !== c));
      return on;
    };
    return { contains: (c: string) => list().includes(c), add: (...cs: string[]) => put([...list(), ...cs]), remove: (...cs: string[]) => put(list().filter((x) => !cs.includes(x))), toggle, [Symbol.iterator]: () => list()[Symbol.iterator]() };
  }
  get dataset() {
    const name = (k: string | symbol) => `data-${String(k).replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`)}`;
    return new Proxy({}, { get: (_, k) => this.getAttribute(name(k)) ?? undefined, set: (_, k, v) => (this.setAttribute(name(k), v), true) });
  }
  get style() {
    const i = this.i;
    const name = (k: string) => (k.startsWith("--") ? k : k.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`));
    const get = (k: string) => (i.dom?.style?.[name(k)] === undefined ? css(i.props.style)[name(k)] ?? "" : i.dom.style[name(k)] ?? "");
    const set = (k: string, v: unknown) => {
      (i.dom ??= {}).style = { ...i.dom.style, [name(k)]: v == null || v === "" ? null : `${v}` };
      touch(i);
    };
    const methods: Props = { setProperty: set, removeProperty: (k: string) => set(k, null), getPropertyValue: get };
    return new Proxy(methods, { get: (t, k) => (typeof k !== "string" ? undefined : k in t ? t[k] : get(k)), set: (_, k, v) => (set(String(k), v), true) });
  }
  get textContent() {
    return textOf(this.i);
  }
  set textContent(v) {
    for (const c of [...this.i.children]) remove(this.i, c);
    if (`${v ?? ""}`) place(this.i, instance("#text", {}, this.i.root, { key: null }, `${v}`));
    touch(this.i);
  }
  get parentElement(): Rec | null {
    return isInst(this.i.parent) ? rec(this.i.parent) : null;
  }
  get parentNode(): Rec | null {
    return this.parentElement;
  }
  get children(): Rec[] {
    return this.i.children.filter((c) => !c.hidden && !c.type.startsWith("#")).map(rec);
  }
  get childNodes(): Rec[] {
    return this.i.children.filter((c) => !c.hidden && c.type !== "#slot").map(rec);
  }
  get firstChild(): Rec | null {
    return this.childNodes[0] ?? null;
  }
  /** An HTML element's attribute names are lowercase, an SVG element's as written. */
  attr(n: string) {
    return inSvg(this.i) ? `${n}` : `${n}`.toLowerCase();
  }
  getAttribute(n: string) {
    return attr(this.i, this.attr(n));
  }
  hasAttribute(n: string) {
    return this.getAttribute(n) !== null;
  }
  setAttribute(n: string, v: unknown) {
    this.set(n, `${v}`);
  }
  removeAttribute(n: string) {
    this.set(n, null);
  }
  set(n: string, v: string | null) {
    const i = this.i;
    (i.dom ??= {}).attrs = { ...i.dom.attrs, [this.attr(n)]: v };
    touch(i);
  }
  querySelectorAll(s: string) {
    return below(this.i).filter(selector(s)).map(rec);
  }
  querySelector(s: string) {
    return this.querySelectorAll(s)[0] ?? null;
  }
  matches(s: string) {
    return selector(s)(this.i);
  }
  closest(s: string) {
    const m = selector(s);
    for (let n: Inst | Root | undefined = this.i; isInst(n); n = n.parent) if (m(n)) return rec(n);
    return null;
  }
  contains(n: Rec | null) {
    for (let x: Inst | Root | undefined = n?.i; x; x = x.parent) if (x === this.i) return true;
    return false;
  }
  appendChild(n: Rec) {
    return this.insertBefore(n, null);
  }
  insertBefore(n: Rec, before: Rec | null) {
    if ((this.i === HEAD || this.i === BODY) && n.i.type !== "style") throw fail("ENOTSUP", "document.head and document.body take only style elements in Bathysphere");
    const from = n.i.parent;
    place(this.i, n.i, before?.i);
    if (from && from !== this.i) touch(from);
    touch(this.i);
    return n;
  }
  removeChild(n: Rec) {
    remove(this.i, n.i);
    touch(this.i);
    return n;
  }
  remove() {
    const p = this.i.parent;
    if (!p) return;
    remove(p, this.i);
    touch(p);
  }
  addEventListener(type: string, f: unknown) {
    if (f) ((this.i.on ??= {})[propOf(type)] ??= new Set()).add(f);
    touch(this.i);
  }
  removeEventListener(type: string, f: unknown) {
    this.i.on?.[propOf(type)]?.delete(f);
    touch(this.i);
  }
  get isConnected() {
    return !!rootOf(this.i);
  }
  get ownerDocument(): typeof document {
    return document;
  }
  get offsetParent(): Rec | null {
    const [, , w, h] = this.box;
    return w || h ? (this.parentElement ?? document.body) : null;
  }
  get readyState() {
    return 4;
  }
  get networkState() {
    return 1;
  }
  get box(): number[] {
    return rootOf(this.i)?.boxes?.[this.i.id] ?? BOX;
  }
  getBoundingClientRect() {
    const [x, y, width, height] = this.box as [number, number, number, number];
    return { x, y, width, height, left: x, top: y, right: x + width, bottom: y + height };
  }
  /** From the offset parent's content, so its scroll is added back. */
  get offsetLeft() {
    const p = this.offsetParent?.box ?? BOX;
    return this.box[0]! - p[0]! + p[4]!;
  }
  get offsetTop() {
    const p = this.offsetParent?.box ?? BOX;
    return this.box[1]! - p[1]! + p[5]!;
  }
  get offsetWidth() {
    return this.box[2];
  }
  get clientWidth() {
    return this.box[2];
  }
  get offsetHeight() {
    return this.box[3];
  }
  get clientHeight() {
    return this.box[3];
  }
  get scrollLeft() {
    return this.box[4];
  }
  set scrollLeft(left) {
    this.scrollTo({ left });
  }
  get scrollTop() {
    return this.box[5];
  }
  set scrollTop(top) {
    this.scrollTo({ top });
  }
  get scrollWidth() {
    return this.box[6];
  }
  get scrollHeight() {
    return this.box[7];
  }
  /**
   * `ui.ref` (§5.3), once a `layout` has reported the node's box with `ref`, so hostd has a tree that marks it. A node no
   * ref holds (one a search found) is marked `ref: true` until its calls are answered, and a call refused (`EINVAL`) waits
   * once more, for the box of the marked tree, as the one it had may have come from an older tree's layout.
   */
  async host(op: string, args?: object): Promise<unknown> {
    const { i } = this;
    const r = rootOf(i);
    const key = `${i.id}`;
    if (!r) throw fail("EINVAL", "the element is not in an element tree");
    const send = () => broker("ui.ref", { ...r.at, key, op, ...opt("args", args && Object.keys(args).length && args) });
    const marked = !i.refd;
    if (marked) {
      for (let held = refs(r); !i.marks && held.length >= 100; held = refs(r)) {
        if (!held.some((n) => n.marks)) throw fail("EBUSY", "refs hold as many nodes as an element tree takes (100)");
        await new Promise<void>((go) => (r.full ??= []).push(go));
      }
      if (rootOf(i) !== r) throw fail("EINVAL", "the element left its tree");
      i.marks ??= 0;
      if (!i.marks++) {
        delete r.boxes?.[key];
        touch(i);
      }
    }
    try {
      if (!r.boxes?.[key]) await boxed(r, key);
      return await send().catch(async (e) => {
        if (!marked || e?.code !== "EINVAL") throw e;
        await boxed(r, key);
        return send();
      });
    } finally {
      if (marked && !--i.marks!) {
        touch(i);
        r.full?.splice(0).forEach((go) => go());
      }
    }
  }
  focus() {
    bg(this.host("focus"));
  }
  blur() {
    bg(this.host("blur"));
  }
  scrollIntoView(a?: unknown) {
    bg(this.host("scrollIntoView", typeof a === "object" ? pick(a, "block", "inline", "behavior") : { block: a === false ? "end" : "start" }));
  }
  scrollTo(a?: unknown, y?: number) {
    bg(this.host("scrollTo", typeof a === "object" ? pick(a, "left", "top", "behavior") : { left: a, top: y }));
  }
  scrollBy(a?: unknown, y?: number) {
    bg(this.host("scrollBy", typeof a === "object" ? pick(a, "left", "top", "behavior") : { left: a, top: y }));
  }
  play() {
    return this.host("play");
  }
  pause() {
    bg(this.host("pause"));
  }
  showPopover() {
    bg(this.host("showPopover"));
  }
  hidePopover() {
    bg(this.host("hidePopover"));
  }
  requestFullscreen() {
    return this.host("requestFullscreen");
  }
  exitFullscreen() {
    return this.host("exitFullscreen");
  }
  click(): never {
    return unsupported("click()")();
  }
  getContext(): never {
    return unsupported("getContext()")();
  }
  /** Only a `style` element's: its text. */
  get innerHTML() {
    return this.i.type === "style" ? this.textContent : unsupported("innerHTML")();
  }
  set innerHTML(v) {
    if (this.i.type !== "style") unsupported("innerHTML")();
    this.textContent = v;
  }
}
const rec = (i: Inst): Rec => (i.element ??= new Rec(i)) as Rec;

type Listener = ((e: any) => unknown) | { handleEvent(e: any): unknown };
/** A minimal EventTarget: `window`, `document`, and the globals module's own. */
export class EventTarget {
  #listeners = new Map<string, Set<Listener>>();
  addEventListener(type: string, listener?: Listener | null) {
    if (listener) (this.#listeners.get(type) ?? this.#listeners.set(type, new Set()).get(type)!).add(listener);
  }
  removeEventListener(type: string, listener?: Listener | null) {
    if (listener) this.#listeners.get(type)?.delete(listener);
  }
  dispatchEvent(e: any) {
    e.target ??= this;
    e.currentTarget = this;
    for (const l of [...(this.#listeners.get(e.type) ?? [])]) {
      if (typeof l === "function") l.call(this, e);
      else l.handleEvent(e);
    }
    return !e.defaultPrevented;
  }
}

/** `document.head` and `document.body`, which take style elements: the plugin's document stylesheets (§6.9). */
const HEAD: Inst = { type: "head", props: {}, key: null, id: -1, root: undefined!, children: [], ids: {} };
const BODY: Inst = { ...HEAD, type: "body", id: -2, children: [] };
const VOID = new Set("area base br col embed hr img input link meta source track wbr".split(" "));
const RAW = new Set(["script", "style", "textarea", "title"]);
const ENTITIES: Record<string, string> = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: "\u00a0" };
/** Entities decoded as HTML does: a number that is no character (0, a surrogate, above U+10FFFF) is U+FFFD. */
const decode = (s: string) =>
  s.replace(/&(#x[\da-f]{1,8}|#\d{1,10}|[a-z]+);/gi, (m, e: string) => {
    if (e[0] !== "#") return ENTITIES[e.toLowerCase()] ?? m;
    const n = /x/i.test(e[1]!) ? parseInt(e.slice(2), 16) : parseInt(e.slice(1), 10);
    return n > 0 && n <= 0x10ffff && (n < 0xd800 || n > 0xdfff) ? String.fromCodePoint(n) : "\ufffd";
  });

/**
 * `DOMParser` (§5.6): HTML read into detached elements that are searched and read as element trees are; no script runs
 * and nothing loads. `html`, `head` and `body` are the document's own, and an element closes at its end tag or its
 * parent's.
 */
export class DOMParser {
  parseFromString(source: unknown, _type?: string) {
    const [html, head, body] = ["html", "head", "body"].map((t) => created(t));
    html!.appendChild(head!);
    html!.appendChild(body!);
    let open: Rec[] = [body!];
    const src = `${source ?? ""}`;
    // No part of a tag runs over a `<`: a tag never closed costs one scan, not one at each `<` after it.
    const tag = /<!--[\s\S]*?(?:-->|$)|<![^<>]*>|<\/([a-z][\w:-]*)[^<>]*>|<([a-z][\w:-]*)((?:[^<>"']|"[^"]*"|'[^']*')*)>|[^<]+|</giy;
    for (let m: RegExpExecArray | null; (m = tag.exec(src)); ) {
      const [all, end, name, rest] = m;
      if (end) {
        const at = open.map((e) => e.tagName.toLowerCase()).lastIndexOf(end.toLowerCase());
        if (at > 0) open = open.slice(0, at);
      } else if (name) {
        const t = name.toLowerCase();
        if (t === "html") continue;
        if (t === "head" || t === "body") {
          open = [t === "head" ? head! : body!];
          continue;
        }
        const el = created(t);
        const attrs: Record<string, string> = {};
        for (const a of (rest ?? "").matchAll(/([^\s"'>\/=]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?/g)) attrs[a[1]!.toLowerCase()] ??= decode(a[2] ?? a[3] ?? a[4] ?? "");
        el.i.dom = { attrs };
        open.at(-1)!.appendChild(el);
        if (RAW.has(t)) {
          const end = new RegExp(`</${t}`, "gi");
          end.lastIndex = tag.lastIndex;
          const close = end.exec(src)?.index ?? -1;
          const text = src.slice(tag.lastIndex, close < 0 ? src.length : close);
          if (text) el.appendChild(created("#text", t === "script" || t === "style" ? text : decode(text)));
          tag.lastIndex = close < 0 ? src.length : src.indexOf(">", close) + 1 || src.length;
        } else if (!VOID.has(t) && !/\/\s*$/.test(rest ?? "")) open.push(el);
      } else if (all[0] !== "<" || all === "<") open.at(-1)!.appendChild(created("#text", decode(all)));
    }
    return {
      documentElement: html,
      head,
      body,
      get title() {
        return html!.querySelector("title")?.textContent ?? "";
      },
      querySelector: (s: string) => html!.querySelector(s),
      querySelectorAll: (s: string) => html!.querySelectorAll(s),
      getElementById: (id: string) => {
        const i = below(html!.i).find((n) => attr(n, "id") === `${id}`);
        return i ? rec(i) : null;
      },
      getElementsByTagName: (t: string) => html!.querySelectorAll(t),
    };
  }
}

/** The element-tree roots, which `document` searches. */
export const elementRoots = new Set<Root>();
const created = (type: string, text?: string) => rec(instance(type, {}, undefined!, { key: null }, text));
const everything = () => [...elementRoots].flatMap(below);

/** The renderer's document (rule 11): style elements in its head and body, and searches over the plugin's element trees. */
export const document: EventTarget & Props = Object.assign(new EventTarget(), {
  activeElement: null,
  fullscreenElement: null,
  defaultView: globalThis,
  head: rec(HEAD),
  body: rec(BODY),
  createElement: (tag: string) => created(`${tag}`.toLowerCase()),
  createElementNS: (_: string, tag: string) => created(`${tag}`),
  createTextNode: (s: unknown) => created("#text", `${s}`),
  getElementById: (id: string) => everything().map((i) => attr(i, "id") === `${id}` && rec(i)).find(Boolean) || null,
  querySelectorAll: (s: string) => everything().filter(selector(s)).map(rec),
  querySelector: (s: string) => document.querySelectorAll(s)[0] ?? null,
  execCommand: unsupported("document.execCommand"),
});

let sheetsAt = 0;
let sheetsDue = false;
/** Sends the document's stylesheets with `ui.styles` (§6.9), at most one every 600 ms (hostd takes 2 a second), for a plugin with the element look. */
function styles() {
  const m = bridge().manifest;
  if (sheetsDue || (m.look ?? (m.upstream ? "elements" : "bathysphere")) !== "elements") return;
  sheetsDue = true;
  setTimeout(() => {
    sheetsDue = false;
    sheetsAt = Date.now();
    const sheets = [...HEAD.children, ...BODY.children].filter((c) => c.type === "style").map(textOf);
    broker("ui.styles", { sheets }).catch((e) => (e?.code === "ERATE" ? styles() : console.error(e)));
  }, Math.max(0, sheetsAt + 600 - Date.now()));
}

/** The box the last `layout` reports gave an element, if any. */
const reported = (el?: Rec | null) => el?.i && rootOf(el.i)?.boxes?.[el.i.id];
/** The live observers, checked after each `layout` report. */
const observers = new Set<BoxObserver>();
/**
 * `ResizeObserver` and `IntersectionObserver` over the boxes of `layout` (rule 11): `read` gives an element's entry and
 * the part of it whose change is reported. An element without a box yet (one of a §6 instance never has one) waits.
 */
abstract class BoxObserver {
  #seen = new Map<Rec, string | undefined>();
  constructor(private run: (entries: object[], o: BoxObserver) => unknown) {}
  abstract read(el: Rec, box: number[]): [entry: object, state: string];
  observe(el: Rec) {
    if (this.#seen.has(el)) return;
    this.#seen.set(el, undefined);
    observers.add(this);
    setTimeout(() => this.check(), 16); // a frame, as a plugin may observe again in each render its callback causes
  }
  unobserve(el: Rec) {
    this.#seen.delete(el);
  }
  disconnect() {
    this.#seen.clear();
    observers.delete(this);
  }
  takeRecords() {
    return [];
  }
  check() {
    const entries: object[] = [];
    for (const [el, was] of this.#seen) {
      const box = reported(el);
      if (!box) continue;
      const [entry, state] = this.read(el, box);
      if (state !== was) entries.push({ target: el, ...entry });
      this.#seen.set(el, state);
    }
    try {
      if (entries.length) this.run(entries, this);
    } catch (e) {
      console.error(e);
    }
  }
}

export class ResizeObserver extends BoxObserver {
  read(_: Rec, [, , width, height]: number[]): [object, string] {
    const size = [{ inlineSize: width, blockSize: height }];
    return [{ contentRect: { x: 0, y: 0, left: 0, top: 0, width, height, right: width, bottom: height }, borderBoxSize: size, contentBoxSize: size }, `${width} ${height}`];
  }
}

/** In its surface's window, or in `root`'s box when it has one, grown by `rootMargin`; other boxes that clip the element do not count. */
export class IntersectionObserver extends BoxObserver {
  #root?: Rec | null;
  #margin: string[];
  #at: number[];
  constructor(run: (entries: object[], o: BoxObserver) => unknown, { root, rootMargin = "0px", threshold = 0 }: { root?: Rec | null; rootMargin?: string; threshold?: number | number[] } = {}) {
    super(run);
    this.#root = root;
    this.#margin = rootMargin.trim().split(/\s+/);
    this.#at = [threshold].flat();
  }
  read(el: Rec, [x, y, w, h]: number[]): [object, string] {
    const { w: vw, h: vh } = rootOf(el.i)!.view ?? { w: 1280, h: 800 };
    const [rx, ry, rw, rh] = (reported(this.#root) ?? [0, 0, vw, vh]) as [number, number, number, number];
    const m = this.#margin;
    const [top, right, bottom, left] = [m[0], m[1] ?? m[0], m[2] ?? m[0], m[3] ?? m[1] ?? m[0]].map((v, i) => (parseFloat(v!) * (v!.endsWith("%") ? (i % 2 ? rw : rh) / 100 : 1)) || 0) as [number, number, number, number];
    const iw = Math.min(x! + w!, rx + rw + right) - Math.max(x!, rx - left);
    const ih = Math.min(y! + h!, ry + rh + bottom) - Math.max(y!, ry - top);
    const intersectionRatio = iw < 0 || ih < 0 ? 0 : w! * h! ? (iw * ih) / (w! * h!) : 1;
    const isIntersecting = iw >= 0 && ih >= 0 && intersectionRatio >= Math.min(...this.#at);
    return [{ isIntersecting, intersectionRatio, boundingClientRect: el.getBoundingClientRect(), time: Date.now() }, `${isIntersecting} ${this.#at.filter((t) => intersectionRatio >= t).length}`];
  }
}

/** Never reports: the plugin's own tree changes by its own doing, and Steam's is out of its sight. */
export class MutationObserver {
  observe() {}
  disconnect() {}
  takeRecords() {
    return [];
  }
}

/** How long a `ui.ref` call waits for its node's box. */
const BOX_WAIT_MS = 5000;
/** The tree's `ref: true` nodes, of which hostd takes 100 (§6.8 rule 3). */
const refs = (r: Root) => below(r).filter((n) => n.refd || n.marks);
/** Shim-l3's next report of the node's box; `ETIMEDOUT` after BOX_WAIT_MS, or `EINVAL` if the node leaves its tree first. */
const boxed = (r: Root, key: string) =>
  new Promise<void>((go, stop) => {
    const waiting = (r.pending ??= new Map<string, Waiting[]>());
    const w: Waiting = { go: () => (clearTimeout(timer), go()), stop: (e) => (clearTimeout(timer), stop(e)) };
    const timer = setTimeout(() => {
      waiting.set(key, waiting.get(key)!.filter((x) => x !== w));
      stop(fail("ETIMEDOUT", `shim-l3 reported no box for the element in ${BOX_WAIT_MS} ms`));
    }, BOX_WAIT_MS);
    waiting.set(key, [...(waiting.get(key) ?? []), w]);
  });

/** A record changed: its tree goes out after the turn (with a commit's, if one comes first), or the document's stylesheets. */
function touch(n: Inst | Root) {
  dirty(n);
  const t = top(n);
  if (t === HEAD || t === BODY) styles();
  else if ("commit" in t && !t.queued) {
    t.queued = true;
    queueMicrotask(() => {
      t.queued = false;
      if (!t.out) flush(t);
    });
  }
}

/** Rule 6's events, which name the handler props of listeners. */
const EVENTS = "Click DoubleClick ContextMenu Change Input Submit Focus Blur KeyDown KeyUp PointerDown PointerUp PointerMove PointerEnter PointerLeave MouseDown MouseUp MouseMove MouseEnter MouseLeave Wheel Scroll Load Error Play Pause Ended TimeUpdate LoadedData LoadedMetadata CanPlay AnimationEnd TransitionEnd Toggle".split(" ");
const propOf = (type: string) => `on${type === "dblclick" ? "DoubleClick" : EVENTS.find((n) => n.toLowerCase() === type) ?? type}`;
/** The events React does not bubble. */
const STAYS = /^on((Mouse|Pointer)(Enter|Leave)|Scroll|Load|Error|Play|Pause|Ended|TimeUpdate|LoadedData|LoadedMetadata|CanPlay|Toggle|fullscreenchange)$/;

/**
 * An element's event (rule 6): its cut-down `value` as a React event whose target is the element's record (which takes its
 * `value`, `checked`, `paused`, `currentTime` and `duration`), run by the handler props and listeners of the element and,
 * as React bubbles it, of the nodes around it until one stops it.
 */
function dispatch(i: Inst, k: string, value: unknown) {
  const v: any = value && typeof value === "object" ? value : {};
  const target = rec(i);
  for (const [m, from] of [["value", v.target], ["checked", v.target], ["paused", v], ["currentTime", v], ["duration", v]]) if (from && m in from) target[m] = from[m];
  let stopped = false;
  const e: any = { ...v, target, nativeEvent: v, defaultPrevented: false, preventDefault: () => void (e.defaultPrevented = true), stopPropagation: () => void (stopped = true), isPropagationStopped: () => stopped, persist() {} };
  for (let n: Inst | Root | undefined = i; isInst(n) && !stopped; n = STAYS.test(k) ? undefined : n.parent) {
    e.currentTarget = rec(n);
    if (typeof n.props[k] === "function") n.props[k](e);
    n.on?.[k]?.forEach((f) => (typeof f === "function" ? f.call(e.currentTarget, e) : f.handleEvent(e)));
  }
}

/**
 * A `layout` report (§5.2): the boxes records and observers read, `window`'s size and its `resize`, the host layer's `toggle` and
 * `fullscreenchange` on its node, and the `ui.ref` calls that waited for a node's first box.
 */
export function laid(r: Root, { view, boxes = {}, layer }: { view?: { w: number; h: number }; boxes?: Record<string, number[]>; layer?: string | null }) {
  r.view = view ?? r.view;
  const live = new Set(below(r).map((n) => `${n.id}`));
  r.boxes = Object.fromEntries(Object.entries({ ...r.boxes, ...boxes }).filter(([k]) => live.has(k)));
  for (const k of Object.keys(boxes)) {
    const waiting = r.pending?.get(k);
    r.pending?.delete(k);
    waiting?.forEach((w) => w.go());
  }
  const g = globalThis as any;
  if (view && (view.w !== g.innerWidth || view.h !== g.innerHeight)) {
    Object.assign(g, { innerWidth: view.w, innerHeight: view.h });
    g.dispatchEvent(new g.Event("resize"));
  }
  [...observers].forEach((o) => o.check());
  if (layer === undefined || layer === (r.layer ?? null)) return;
  for (const [key, newState] of [[r.layer, "closed"], [layer, "open"]]) {
    const i = below(r).find((n) => `${n.id}` === key);
    if (i) for (const type of ["toggle", "fullscreenchange"]) dispatch(i, propOf(type), { type, newState });
    if (newState === "open") document.fullscreenElement = i ? rec(i) : null;
  }
  r.layer = layer;
  document.dispatchEvent(new g.Event("fullscreenchange"));
}

const dirty = (i: Inst | Root | undefined) => {
  for (; i; i = i.parent) i.out = undefined;
};
function place(parent: Inst | Root, child: Inst, before?: Inst) {
  if (child.parent && child.parent !== parent) remove(child.parent, child);
  const at = parent.children.indexOf(child);
  if (at >= 0) parent.children.splice(at, 1);
  const b = before ? parent.children.indexOf(before) : -1;
  parent.children.splice(b < 0 ? parent.children.length : b, 0, child);
  child.parent = parent;
  dirty(parent);
}
function remove(parent: Inst | Root, child: Inst) {
  const at = parent.children.indexOf(child);
  if (at >= 0) parent.children.splice(at, 1);
  if (child.parent === parent) child.parent = undefined;
  dirty(parent);
}
const instance = (type: string, props: Props, root: Root, fiber: { key: string | null; ref?: unknown }, text?: string): Inst => ({ type, props, text, key: fiber.key, id: ++seq, root, children: [], ids: {}, ...opt("refd", !!fiber.ref) });
/** A commit changed an instance when a prop other than `children` changed (its children are instances of their own). */
const changed = (a: Props, b: Props) => Object.keys({ ...a, ...b }).some((k) => k !== "children" && a[k] !== b[k]);
const show = (hidden: boolean) => (i: Inst) => {
  i.hidden = hidden;
  dirty(i);
};

/** The document of a ref's element. */
const doc = { activeElement: null, defaultView: globalThis, body: {} };

const reconciler = Reconciler({
  supportsMutation: true,
  isPrimaryRenderer: true,
  supportsMicrotasks: true,
  scheduleMicrotask: queueMicrotask,
  scheduleTimeout: setTimeout,
  cancelTimeout: clearTimeout,
  noTimeout: -1,
  getCurrentEventPriority: () => DiscreteEventPriority,
  // A Decky component's React key is its host instance's (index.ts renders it through a forwardRef).
  createInstance: (type: string, props: Props, root: Root, _: unknown, fiber: { key: string | null; ref?: unknown; return?: { key: string | null; type: unknown } }) =>
    instance(type, props, root, { key: fiber.key ?? (components.has(fiber.return?.type as object) ? fiber.return!.key : null), ref: fiber.ref }),
  createTextInstance: (s: string, root: Root) => instance("#text", {}, root, { key: null }, s),
  appendInitialChild: place,
  appendChild: place,
  appendChildToContainer: place,
  insertBefore: place,
  insertInContainerBefore: place,
  removeChild: remove,
  removeChildFromContainer: remove,
  clearContainer: (r: Root) => {
    r.children.length = 0;
  },
  prepareUpdate: (_: Inst, __: string, a: Props, b: Props) => changed(a, b) || null,
  commitUpdate: (i: Inst, _: unknown, __: string, old: Props, props: Props) => {
    // React's commit of a prop wins over what the element's record set of it, as React DOM's does (§6.8 rule 11).
    const svg = inSvg(i);
    for (const k of Object.keys({ ...old, ...props })) if (old[k] !== props[k]) delete i.dom?.attrs?.[attrName(k, svg)];
    const [a, b] = [css(old.style), css(props.style)];
    for (const k of Object.keys({ ...a, ...b })) if (a[k] !== b[k]) delete i.dom?.style?.[k];
    i.props = props;
    dirty(i);
  },
  commitTextUpdate: (i: Inst, _: string, s: string) => {
    i.text = s;
    dirty(i);
  },
  hideInstance: show(true),
  hideTextInstance: show(true),
  unhideInstance: show(false),
  unhideTextInstance: show(false),
  detachDeletedInstance: (i: Inst) => {
    Object.values(i.ids).forEach((id) => handlers.delete(id));
    const key = `${i.id}`;
    i.root?.pending?.get(key)?.forEach((w) => w.stop(fail("EINVAL", "the element left its tree")));
    i.root?.pending?.delete(key);
    delete i.root?.boxes?.[key];
  },
  resetAfterCommit: (r: Root) => flush(r),
  finalizeInitialChildren: () => false,
  shouldSetTextContent: () => false,
  getRootHostContext: () => null,
  getChildHostContext: (c: unknown) => c,
  /**
   * On an element-tree root a ref holds its node's record (§6.8 rule 11). Elsewhere it holds an element shown in place
   * whose methods do nothing: the host owns focus, scrolling, layout and playback (§6.6), so as a video it has enough data
   * (`readyState` 4). It holds no other element, and its document has none focused.
   */
  getPublicInstance: (i: Inst) =>
    i.root?.format ? rec(i) : (i.element ??= {
      focus() {}, blur() {}, scrollIntoView() {}, scrollTo() {}, play: async () => {}, pause() {}, readyState: 4,
      getBoundingClientRect: () => ({ x: 0, y: 0, width: 0, height: 0, top: 0, right: 0, bottom: 0, left: 0 }),
      contains: () => false, querySelector: () => null, querySelectorAll: () => [], children: [], style: {},
      isConnected: true, offsetParent: doc.body, ownerDocument: doc,
    }),
  prepareForCommit: () => null,
});

/** Catches what the plugin's own error boundaries do not: the root then fails (§5.6) instead of drawing nothing. */
class Boundary extends Component {
  state = {};
  static getDerivedStateFromError = (error: unknown) => ({ error });
  render() {
    if (!("error" in this.state)) return this.props.children;
    this.props.root.error ??= this.state.error;
    return null;
  }
}

/** Draws the root's tree and sends it. Nothing may throw out of a commit: React would not restore its state, and no root would render again. */
function flush(r: Root) {
  try {
    if (r.error === undefined) r.tree = r.format ? { type: "elements", children: r.children.flatMap(element) as Node[] } : { type: "panel", children: nodes(kids(r)) };
    r.out = [];
    r.commit(r);
  } catch (e) {
    // A tree the runtime refuses (pushTree throws) fails the root like an error React does not catch.
    r.error = e;
    r.commit(r);
  }
}

/** On an element-tree root, Decky components draw their React content props in slots (index.ts). */
export const Elements = createContext(false);
/** The Decky components, each a forwardRef that renders its host type. */
export const components = new WeakSet<object>();

/** Renders `element` in `root` and flushes the commit. */
export const update = (root: Root, element: unknown) =>
  reconciler.flushSync(() => reconciler.updateContainer(createElement(Boundary, { root }, createElement(Elements.Provider, { value: !!root.format }, element)), root.fiber, null, null));

/** A new root (a surface instance or the modal) holding `element`, rendered and committed; `format: "elements"` draws element trees. */
export function mount(element: unknown, commit: Root["commit"], close = () => {}, format?: string): Root {
  const root: Root = { id: ++seq, children: [], commit, close, ...opt("format", format === "elements" && format) };
  if (root.format) elementRoots.add(root);
  root.fiber = reconciler.createContainer(root, 1, null, false, null, "", (e: unknown) => console.error(e), null);
  update(root, element);
  return root;
}

export const unmount = (root: Root) => {
  elementRoots.delete(root);
  reconciler.flushSync(() => reconciler.updateContainer(null, root.fiber, null, null));
  // Calls waiting for room in its tree find their node gone (EINVAL).
  root.full?.splice(0).forEach((go) => go());
};
