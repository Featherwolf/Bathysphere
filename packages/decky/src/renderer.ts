// SPDX-License-Identifier: MIT
/**
 * The React renderer of SPEC §5.6: a react-reconciler host config whose instances are plain records,
 * Decky components being host types of their own name (index.ts). Updates render in a microtask of
 * the turn that caused them (`scheduler` is ./scheduler.ts). After each commit the instances that
 * changed become §6 nodes again, the rest keep theirs, and the root's `commit` sends the tree.
 */
import { Component, createElement } from "react";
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
}

export const bridge = () => (globalThis as any).__bathys;
export const broker = (method: string, params: object): Promise<any> => bridge().call(method, params);
export const fail = (code: string, message: string) => Object.assign(new Error(message), { code });
/** A stand-in for what Bathysphere does not provide yet: calling or constructing it throws ENOTSUP (§5.6). */
export const unsupported = (name: string) =>
  function (..._: unknown[]): never {
    throw fail("ENOTSUP", `${name} is not available in Bathysphere yet`);
  };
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

/** The text of a ReactNode held in a prop: a label, a description, an option's label. */
export const text = (v: any): string =>
  typeof v === "string" || typeof v === "number" ? `${v}` : Array.isArray(v) ? v.map(text).join("") : v?.props ? text(v.props.children) : "";
const DROP = /^(svg|canvas|audio|style)$/;
const BLOCK = /^(div|p|h[1-6]|li)$/;
const FOCUS = /^(button|toggle|slider|select|textField|video|richText)$/;
const IMAGE = /^(asset:|data:image\/(png|jpeg|webp);base64,|https:\/\/)/;
const hostText = (i: Inst): string => (i.type === "#text" ? i.text! : i.type === "br" ? "\n" : DROP.test(i.type) || i.hidden ? "" : i.children.map(hostText).join(""));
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

const kids = (i: Inst | Root): Item[] => i.children.flatMap((c) => (c.hidden ? [] : items(c)));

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

const dirty = (i: Inst | Root | undefined) => {
  for (; i; i = i.parent) i.out = undefined;
};
function place(parent: Inst | Root, child: Inst, before?: Inst) {
  const at = parent.children.indexOf(child);
  if (at >= 0) parent.children.splice(at, 1);
  parent.children.splice(before ? parent.children.indexOf(before) : parent.children.length, 0, child);
  child.parent = parent;
  dirty(parent);
}
function remove(parent: Inst | Root, child: Inst) {
  parent.children.splice(parent.children.indexOf(child), 1);
  dirty(parent);
}
const instance = (type: string, props: Props, root: Root, fiber: { key: string | null }, text?: string): Inst => ({ type, props, text, key: fiber.key, id: ++seq, root, children: [], ids: {} });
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
  createInstance: (type: string, props: Props, root: Root, _: unknown, fiber: { key: string | null }) => instance(type, props, root, fiber),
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
  commitUpdate: (i: Inst, _: unknown, __: string, ___: Props, props: Props) => {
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
  detachDeletedInstance: (i: Inst) => Object.values(i.ids).forEach((id) => handlers.delete(id)),
  resetAfterCommit: (r: Root) => {
    // Nothing may throw out of a commit: React would not restore its state, and no root would render again.
    try {
      if (r.error === undefined) r.tree = { type: "panel", children: nodes(kids(r)) };
      r.commit(r);
    } catch (e) {
      // A tree the runtime refuses (pushTree throws) fails the root like an error React does not catch.
      r.error = e;
      r.commit(r);
    }
  },
  finalizeInitialChildren: () => false,
  shouldSetTextContent: () => false,
  getRootHostContext: () => null,
  getChildHostContext: (c: unknown) => c,
  /**
   * A ref holds an element shown in place whose methods do nothing: the host owns focus, scrolling, layout and playback
   * (§6.6), so as a video it has enough data (`readyState` 4). It holds no other element, and its document has none
   * focused.
   */
  getPublicInstance: (i: Inst) =>
    (i.element ??= {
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

/** Renders `element` in `root` and flushes the commit. */
export const update = (root: Root, element: unknown) =>
  reconciler.flushSync(() => reconciler.updateContainer(createElement(Boundary, { root }, element), root.fiber, null, null));

/** A new root (a surface instance or the modal) holding `element`, rendered and committed. */
export function mount(element: unknown, commit: Root["commit"], close = () => {}): Root {
  const root: Root = { id: ++seq, children: [], commit, close };
  root.fiber = reconciler.createContainer(root, 1, null, false, null, "", (e: unknown) => console.error(e), null);
  update(root, element);
  return root;
}

export const unmount = (root: Root) => reconciler.flushSync(() => reconciler.updateContainer(null, root.fiber, null, null));
