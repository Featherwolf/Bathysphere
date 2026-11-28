// SPDX-License-Identifier: MIT
// Copyright (c) 2026 The Bathysphere contributors. From @bathysphere/codemod (MIT): the compatibility
// runtime bathys-codemod copies into a converted Decky plugin (src/decky/). It lets the plugin's React
// components keep running while you port them: a tiny React-like renderer (lazy elements, hooks, context,
// error boundaries) that turns them into Bathysphere UI trees (SPEC §6) on every render, and the glue
// that runs the Decky definePlugin() callback inside Bathysphere's definePlugin().
//
// There is no reconciliation and no DOM. Every state change re-renders the whole surface and pushes a
// new tree. Hooks are kept per component position (React's rules of hooks apply). Rewrite components as
// plain render functions over module state when you can, then delete this directory (BATHYSPHERE-PORT.md).
import {
  Badge,
  Button,
  Callout,
  Card,
  Chips,
  Code,
  Column,
  Divider,
  Field,
  host,
  HostError,
  ICON_NAMES,
  Image,
  Instructions,
  List,
  ListItem,
  log,
  MediaGallery,
  NODE_PROPS,
  Panel,
  Progress,
  RichText,
  Row,
  runtime,
  Section,
  Select,
  serializeTree,
  Setting,
  Skeleton,
  Slider,
  Spacer,
  Tabs,
  Tags,
  Text,
  TextField,
  Toggle,
  TreeError,
  treeContextFromManifest,
  Video,
  type ActivateContext,
  type Element,
  type ModalContext,
  type SurfaceContext,
  type TreeContext,
} from "@bathysphere/sdk";

// ---------------------------------------------------------------------------------------------
// Logging

const warned = new Set<string>();

/** Logs `message` once per `key` (so a render loop does not flood the plugin log). */
export function warnOnce(key: string, message: string): void {
  if (warned.has(key)) return;
  warned.add(key);
  log.warn(`[decky-compat] ${message}`);
}

function errorText(e: unknown): string {
  if (e instanceof Error) return e.message || e.name;
  try {
    return String(e);
  } catch {
    return "unknown error";
  }
}

/** For `.catch(ignore)` after fire-and-forget host calls that Decky made synchronously. */
export function ignore(e: unknown): void {
  log.debug("[decky-compat] ignored:", errorText(e));
}

/** For `.catch(reportError)`: logs the error (a rejected handler must not stay silent). */
export function reportError(e: unknown): void {
  log.warn("[decky-compat]", errorText(e));
}

/** A stand-in for something Bathysphere does not have. Calling it logs once and returns `undefined`. */
export function unsupported(name: string, hint = "see BATHYSPHERE-PORT.md"): any {
  const fn = function (): undefined {
    warnOnce(`unsupported:${name}`, `${name} is not available in Bathysphere (${hint})`);
    return undefined;
  };
  return new Proxy(fn, {
    get(_t, prop) {
      if (prop === "toString") return () => `[unsupported ${name}]`;
      if (prop === Symbol.toPrimitive) return () => "";
      if (typeof prop === "symbol") return undefined;
      return unsupported(`${name}.${prop}`, hint);
    },
    apply() {
      warnOnce(`unsupported:${name}`, `${name}() is not available in Bathysphere (${hint})`);
      return undefined;
    },
    construct() {
      warnOnce(`unsupported:${name}`, `new ${name}() is not available in Bathysphere (${hint})`);
      return {};
    },
  });
}

// ---------------------------------------------------------------------------------------------
// Elements

const VNODE = Symbol.for("bathysphere.decky.vnode");

export interface VNode {
  readonly $$vnode: typeof VNODE;
  readonly type: unknown;
  readonly props: Record<string, unknown>;
  readonly key: string | undefined;
}

export function isVNode(v: unknown): v is VNode {
  return typeof v === "object" && v !== null && (v as { $$vnode?: unknown }).$$vnode === VNODE;
}

/** `<>…</>`. */
export function Fragment(props: { children?: unknown }): unknown {
  return props.children;
}

/** The JSX factory of converted files (`@jsx dk.h`): a lazy element, rendered top-down later. */
export function h(type: unknown, config?: Record<string, unknown> | null, ...children: unknown[]): VNode {
  const props: Record<string, unknown> = {};
  let key: string | undefined;
  if (config) {
    for (const name of Object.keys(config)) {
      if (name === "key") {
        const k = config[name];
        if (k !== undefined && k !== null) key = String(k);
      } else if (name !== "ref" && name !== "__self" && name !== "__source") {
        props[name] = config[name];
      }
    }
    if (typeof config.ref === "object" && config.ref !== null) props.__ref = config.ref;
  }
  if (children.length === 1) props.children = children[0];
  else if (children.length > 1) props.children = children;
  const defaults = typeof type === "function" ? (type as unknown as { defaultProps?: Record<string, unknown> }).defaultProps : undefined;
  if (defaults) {
    const d = defaults;
    for (const k of Object.keys(d)) if (props[k] === undefined) props[k] = d[k];
  }
  return { $$vnode: VNODE, type, props, key };
}

export function cloneElement(el: unknown, config?: Record<string, unknown> | null, ...children: unknown[]): unknown {
  if (!isVNode(el)) return el;
  const merged: Record<string, unknown> = { ...el.props, ...(config ?? {}) };
  if (el.key !== undefined && (config?.key === undefined || config.key === null)) merged.key = el.key;
  if (children.length > 0) return h(el.type, merged, ...children);
  return h(el.type, merged);
}

export function isValidElement(v: unknown): boolean {
  return isVNode(v);
}

function childArray(children: unknown): unknown[] {
  const out: unknown[] = [];
  const walk = (c: unknown): void => {
    if (c === null || c === undefined || typeof c === "boolean") return;
    if (Array.isArray(c)) c.forEach(walk);
    else if (isVNode(c) && c.type === Fragment) walk(c.props.children);
    else out.push(c);
  };
  walk(children);
  return out;
}

export const Children = {
  toArray: (c: unknown): unknown[] => childArray(c),
  count: (c: unknown): number => childArray(c).length,
  map: (c: unknown, fn: (child: unknown, i: number) => unknown): unknown[] => childArray(c).map(fn),
  forEach: (c: unknown, fn: (child: unknown, i: number) => void): void => childArray(c).forEach(fn),
  only: (c: unknown): unknown => {
    const a = childArray(c);
    if (a.length !== 1) throw new Error("Children.only expected one child");
    return a[0];
  },
};

// ---------------------------------------------------------------------------------------------
// Context, refs, memo, forwardRef, class components

interface ContextObject<T> {
  readonly $$context: true;
  readonly defaultValue: T;
  Provider: (props: { value: T; children?: unknown }) => unknown;
  Consumer: (props: { children?: (value: T) => unknown }) => unknown;
  displayName?: string;
}

const contextStacks = new Map<ContextObject<unknown>, unknown[]>();

export function createContext<T>(defaultValue: T): ContextObject<T> {
  const ctx = { $$context: true, defaultValue } as ContextObject<T>;
  const Provider = (props: { value: T; children?: unknown }): unknown => props.children;
  (Provider as unknown as { $$provider: ContextObject<T> }).$$provider = ctx;
  const Consumer = (props: { children?: (value: T) => unknown }): unknown =>
    typeof props.children === "function" ? props.children(readContext(ctx)) : null;
  ctx.Provider = Provider;
  ctx.Consumer = Consumer;
  return ctx;
}

function readContext<T>(ctx: ContextObject<T>): T {
  const stack = contextStacks.get(ctx as ContextObject<unknown>);
  return stack && stack.length > 0 ? (stack[stack.length - 1] as T) : ctx.defaultValue;
}

export function createRef<T>(): { current: T | null } {
  return { current: null };
}

export function memo<T>(component: T): T {
  return component;
}

export function forwardRef<P>(render: (props: P, ref: unknown) => unknown): (props: P & { __ref?: unknown }) => unknown {
  const f = (props: P & { __ref?: unknown }): unknown => render(props, props.__ref ?? null);
  Object.defineProperty(f, "name", { value: render.name || "ForwardRef" });
  return f;
}

export function lazy(): unknown {
  return unsupported("React.lazy", "bundle the component instead");
}

export function StrictMode(props: { children?: unknown }): unknown {
  return props.children;
}

export function Suspense(props: { children?: unknown }): unknown {
  return props.children;
}

export function startTransition(fn: () => void): void {
  fn();
}

/** Base class for class components: `state`, `setState`, `forceUpdate`; lifecycle methods are best effort. */
export class Component<P = any, S = any> {
  static readonly isReactComponent = true;
  props: P;
  state: S = {} as S;
  /** @internal set by the renderer */
  __frame: Frame | undefined;
  constructor(props: P) {
    this.props = props;
  }
  setState(update: Partial<S> | ((s: S, p: P) => Partial<S>), done?: () => void): void {
    const next = typeof update === "function" ? (update as (s: S, p: P) => Partial<S>)(this.state, this.props) : update;
    this.state = { ...this.state, ...next };
    if (this.__frame) scheduleRender(this.__frame.root);
    if (done) setTimeout(done, 0);
  }
  forceUpdate(): void {
    if (this.__frame) scheduleRender(this.__frame.root);
  }
  render(): unknown {
    return null;
  }
}

export class PureComponent<P = any, S = any> extends Component<P, S> {}

// ---------------------------------------------------------------------------------------------
// Hooks

interface Root {
  readonly key: string;
  frames: Map<string, Frame>;
  pass: number;
  effects: Array<() => void>;
  refresh: () => Promise<boolean>;
  scheduled: boolean;
  /** Renders caused by state changes in the current 5 s window (loop guard). */
  burst: { start: number; count: number; muted: boolean };
  alive: boolean;
}

interface Frame {
  readonly root: Root;
  readonly path: string;
  readonly name: string;
  hooks: unknown[];
  index: number;
  pass: number;
  instance?: Component;
  mounted: boolean;
}

interface EffectSlot {
  kind: "effect";
  deps: readonly unknown[] | undefined;
  cleanup: (() => void) | undefined;
}

let currentFrame: Frame | undefined;
let currentRoot: Root | undefined;

function frameOrThrow(hook: string): Frame {
  if (!currentFrame) throw new Error(`${hook}() can only be called while a component renders`);
  return currentFrame;
}

function nextSlot<T>(frame: Frame, init: () => T): T {
  const i = frame.index++;
  if (i >= frame.hooks.length) frame.hooks.push(init());
  return frame.hooks[i] as T;
}

function depsChanged(prev: readonly unknown[] | undefined, next: readonly unknown[] | undefined): boolean {
  if (prev === undefined || next === undefined) return true;
  if (prev.length !== next.length) return true;
  for (let i = 0; i < prev.length; i++) if (!Object.is(prev[i], next[i])) return true;
  return false;
}

type SetState<T> = (value: T | ((prev: T) => T)) => void;

export function useState<T>(initial?: T | (() => T)): [T, SetState<T>] {
  const frame = frameOrThrow("useState");
  const slot = nextSlot(frame, () => {
    const s: { value: T; set: SetState<T> } = {
      value: (typeof initial === "function" ? (initial as () => T)() : initial) as T,
      set: (v) => {
        const next = typeof v === "function" ? (v as (prev: T) => T)(s.value) : v;
        if (Object.is(next, s.value)) return;
        s.value = next;
        scheduleRender(frame.root);
      },
    };
    return s;
  });
  return [slot.value, slot.set];
}

export function useReducer<S, A>(reducer: (s: S, a: A) => S, initialArg: S, init?: (arg: S) => S): [S, (a: A) => void] {
  const frame = frameOrThrow("useReducer");
  const slot = nextSlot(frame, () => {
    const s: { value: S; dispatch: (a: A) => void; reducer: (s: S, a: A) => S } = {
      value: init ? init(initialArg) : initialArg,
      reducer,
      dispatch: (a) => {
        const next = s.reducer(s.value, a);
        if (Object.is(next, s.value)) return;
        s.value = next;
        scheduleRender(frame.root);
      },
    };
    return s;
  });
  slot.reducer = reducer;
  return [slot.value, slot.dispatch];
}

export function useEffect(effect: () => void | (() => void) | Promise<unknown>, deps?: readonly unknown[]): void {
  const frame = frameOrThrow("useEffect");
  const slot = nextSlot<EffectSlot>(frame, () => ({ kind: "effect", deps: undefined, cleanup: undefined }));
  const first = !frame.mounted && slot.deps === undefined;
  if (first || depsChanged(slot.deps, deps)) {
    slot.deps = deps;
    frame.root.effects.push(() => {
      if (slot.cleanup) runCleanup(slot.cleanup, frame.name);
      slot.cleanup = undefined;
      try {
        const r = effect();
        if (typeof r === "function") slot.cleanup = r as () => void;
        else if (r && typeof (r as Promise<unknown>).then === "function") (r as Promise<unknown>).then(undefined, reportError);
      } catch (e) {
        warnOnce(`effect:${frame.path}:${errorText(e)}`, `an effect of <${frame.name}> threw: ${errorText(e)}`);
      }
    });
  }
}

export const useLayoutEffect = useEffect;
export const useInsertionEffect = useEffect;

function runCleanup(fn: () => void, name: string): void {
  try {
    fn();
  } catch (e) {
    warnOnce(`cleanup:${name}`, `an effect cleanup of <${name}> threw: ${errorText(e)}`);
  }
}

export function useMemo<T>(factory: () => T, deps?: readonly unknown[]): T {
  const frame = frameOrThrow("useMemo");
  const slot = nextSlot(frame, () => ({ value: undefined as T, deps: undefined as readonly unknown[] | undefined, init: false }));
  if (!slot.init || depsChanged(slot.deps, deps)) {
    slot.value = factory();
    slot.deps = deps;
    slot.init = true;
  }
  return slot.value;
}

export function useCallback<T>(fn: T, deps?: readonly unknown[]): T {
  return useMemo(() => fn, deps);
}

export function useRef<T>(initial?: T): { current: T } {
  const frame = frameOrThrow("useRef");
  return nextSlot(frame, () => ({ current: initial as T }));
}

export function useContext<T>(ctx: ContextObject<T>): T {
  frameOrThrow("useContext");
  return readContext(ctx);
}

export function useId(): string {
  const frame = frameOrThrow("useId");
  const slot = nextSlot(frame, () => `dk-${frame.path.length}-${hash(frame.path)}-${frame.index}`);
  return slot;
}

export function useImperativeHandle(ref: unknown, create: () => unknown): void {
  if (ref && typeof ref === "object") (ref as { current: unknown }).current = create();
}

export function useDebugValue(): void {}

export function useTransition(): [boolean, (fn: () => void) => void] {
  return [false, (fn) => fn()];
}

export function useDeferredValue<T>(value: T): T {
  return value;
}

export function useSyncExternalStore<T>(subscribe: (cb: () => void) => () => void, getSnapshot: () => T): T {
  const frame = frameOrThrow("useSyncExternalStore");
  const slot = nextSlot(frame, () => ({ unsubscribe: undefined as (() => void) | undefined, subscribe: undefined as unknown }));
  if (slot.subscribe !== subscribe) {
    slot.unsubscribe?.();
    slot.subscribe = subscribe;
    try {
      slot.unsubscribe = subscribe(() => scheduleRender(frame.root));
    } catch (e) {
      warnOnce(`store:${frame.path}`, `useSyncExternalStore subscribe failed: ${errorText(e)}`);
    }
  }
  return getSnapshot();
}

// ---------------------------------------------------------------------------------------------
// Roots and re-rendering

const roots = new Map<string, Root>();

function rootFor(key: string, refresh: () => Promise<boolean>): Root {
  let r = roots.get(key);
  if (!r) {
    r = { key, frames: new Map(), pass: 0, effects: [], refresh, scheduled: false, burst: { start: 0, count: 0, muted: false }, alive: true };
    roots.set(key, r);
  }
  r.refresh = refresh;
  r.alive = true;
  return r;
}

const MAX_RENDERS_PER_WINDOW = 60;
const RENDER_WINDOW_MS = 5000;

function scheduleRender(root: Root): void {
  if (root.scheduled || !root.alive) return;
  const now = Date.now();
  if (now - root.burst.start > RENDER_WINDOW_MS) root.burst = { start: now, count: 0, muted: false };
  if (++root.burst.count > MAX_RENDERS_PER_WINDOW) {
    if (!root.burst.muted) {
      root.burst.muted = true;
      warnOnce(`loop:${root.key}`, `${root.key} re-rendered more than ${MAX_RENDERS_PER_WINDOW} times in ${RENDER_WINDOW_MS / 1000} s; state updates are paused until the window ends (an effect that sets state on every render?)`);
    }
    return;
  }
  root.scheduled = true;
  setTimeout(() => {
    root.scheduled = false;
    root.refresh().then(
      (pushed) => {
        if (!pushed && !surfaceOpen(root)) dropRoot(root);
      },
      () => undefined,
    );
  }, 16);
}

/** Re-renders every open converted surface (what a Decky state change would have done). */
export function rerenderAll(): void {
  for (const r of roots.values()) scheduleRender(r);
}

const openRoots = new Set<string>();
function surfaceOpen(root: Root): boolean {
  return openRoots.has(root.key);
}

function dropRoot(root: Root): void {
  root.alive = false;
  for (const f of root.frames.values()) unmountFrame(f);
  root.frames.clear();
  roots.delete(root.key);
}

function unmountFrame(f: Frame): void {
  for (const slot of f.hooks) {
    const s = slot as Partial<EffectSlot> & { unsubscribe?: () => void };
    if (s && s.kind === "effect" && s.cleanup) runCleanup(s.cleanup, f.name);
    if (s && typeof s.unsubscribe === "function") runCleanup(s.unsubscribe, f.name);
  }
  const inst = f.instance as (Component & { componentWillUnmount?: () => void }) | undefined;
  if (inst?.componentWillUnmount) runCleanup(() => inst.componentWillUnmount!(), f.name);
}

function hash(s: string): string {
  let h1 = 0x811c9dc5;
  for (let i = 0; i < s.length; i++) {
    h1 ^= s.charCodeAt(i);
    h1 = Math.imul(h1, 0x01000193) >>> 0;
  }
  return h1.toString(36);
}

// ---------------------------------------------------------------------------------------------
// Icons (react-icons stand-ins)

const ICON = Symbol.for("bathysphere.decky.icon");
const ICON_SET: ReadonlySet<string> = new Set(ICON_NAMES as readonly string[]);

export interface IconComponent {
  (props?: unknown): null;
  readonly [ICON]: { readonly name: string; readonly mapped: string | undefined };
}

/** A react-icons component stand-in: as a child it draws nothing; as an `icon` prop it becomes `mapped` (SPEC §6.7). */
export function icon(name: string, mapped?: string): IconComponent {
  const f = (() => null) as unknown as IconComponent;
  Object.defineProperty(f, ICON, { value: { name, mapped: mapped && ICON_SET.has(mapped) ? mapped : undefined } });
  Object.defineProperty(f, "name", { value: name });
  return f;
}

function iconOf(v: unknown): string | undefined {
  if (typeof v === "string") return ICON_SET.has(v) || /^asset:[A-Za-z0-9_-][A-Za-z0-9._/-]*\.(png|jpe?g|webp)$/.test(v) ? v : undefined;
  if (typeof v === "function" && (v as Partial<IconComponent>)[ICON]) return (v as IconComponent)[ICON].mapped;
  if (isVNode(v)) return iconOf(v.type);
  return undefined;
}

// ---------------------------------------------------------------------------------------------
// Rendering: VNodes -> SDK nodes

type Node = Record<string, unknown> & { type: string; children?: Node[]; key?: string };
type Out = Node | string;

const SDK_TYPES = new Map<unknown, string>([
  [Panel, "panel"],
  [Section, "section"],
  [Row, "row"],
  [Column, "column"],
  [Text, "text"],
  [Image, "image"],
  [Divider, "divider"],
  [Spacer, "spacer"],
  [Progress, "progress"],
  [Badge, "badge"],
  [Button, "button"],
  [Toggle, "toggle"],
  [Slider, "slider"],
  [Select, "select"],
  [TextField, "textField"],
  [List, "list"],
  [ListItem, "listItem"],
  [Tabs, "tabs"],
  [Code, "code"],
  [Callout, "callout"],
  [Instructions, "instructions"],
  [Setting, "setting"],
  [Video, "video"],
  [RichText, "richText"],
  [MediaGallery, "mediaGallery"],
  [Card, "card"],
  [Chips, "chips"],
  [Skeleton, "skeleton"],
  [Tags, "tags"],
  [Field, "field"],
]);

const CONTAINERS = new Set(["panel", "section", "row", "column", "tabs", "card"]);
const TEXTUAL: Readonly<Record<string, string>> = {
  text: "text",
  badge: "text",
  button: "label",
  listItem: "label",
  code: "text",
  callout: "text",
  richText: "html",
};
const BOOL_PROPS = new Set(["disabled", "wrap", "focusStop", "collapsible", "defaultOpen", "secret", "zoomable", "lazy", "loop", "copy"]);
const NUM_PROPS = new Set(["gap", "min", "max", "step", "width", "height", "date", "number", "count", "clampLines", "dwellMs", "startIndex", "chunk", "clamp"]);
const TEXT_PROPS = new Set(["title", "subtitle", "label", "text", "description", "placeholder", "valueLabel", "trailing", "actionLabel", "alt", "html"]);
const STRING_VALUE = new Set(["select", "chips", "textField", "field", "tabs"]);
const REQUIRED_HANDLER: Readonly<Record<string, string>> = { button: "onClick", toggle: "onChange", slider: "onChange", select: "onChange", tabs: "onChange", chips: "onChange" };
const REQUIRED_TEXT: Readonly<Record<string, string[]>> = {
  button: ["label"],
  toggle: ["label"],
  slider: ["label"],
  select: ["label"],
  textField: ["label", "value"],
  listItem: ["label"],
  badge: ["text"],
  code: ["text"],
  callout: ["text"],
  field: ["label"],
};
const MAX_TEXT_BYTES = 4000;
const noop = (): void => undefined;

/** Plain text of anything renderable (strings, numbers, elements, SDK nodes). */
export function text(value: unknown, fallback = ""): string {
  const parts: string[] = [];
  collectText(value, parts, 0);
  const s = parts.join("").replace(/[ \t]+/g, " ").replace(/\s*\n\s*/g, "\n").trim();
  return s === "" ? fallback : clampBytes(s, MAX_TEXT_BYTES);
}

function collectText(v: unknown, out: string[], depth: number): void {
  if (depth > 64 || v === null || v === undefined || typeof v === "boolean") return;
  if (typeof v === "string") out.push(v);
  else if (typeof v === "number" || typeof v === "bigint") out.push(String(v));
  else if (Array.isArray(v)) v.forEach((c) => collectText(c, out, depth + 1));
  else if (isVNode(v)) {
    try {
      for (const o of resolveDetached(v)) collectText(o, out, depth + 1);
    } catch {
      /* text of a failing component: nothing */
    }
  } else if (typeof v === "object") {
    const n = v as Node;
    if (typeof n.type === "string") {
      for (const p of ["text", "label", "title", "value", "description", "html"]) {
        if (typeof n[p] === "string") {
          if (out.length > 0 && !/\s$/.test(out[out.length - 1]!)) out.push(" ");
          out.push(n[p] as string);
        }
      }
      if (Array.isArray(n.children)) {
        for (const c of n.children) {
          if (out.length > 0 && !/\s$/.test(out[out.length - 1]!)) out.push(" ");
          collectText(c, out, depth + 1);
        }
      }
    }
  }
}

function clampBytes(s: string, max: number): string {
  if (s.length * 3 <= max) return s;
  const enc = new TextEncoder();
  if (enc.encode(s).length <= max) return s;
  let lo = 0;
  let hi = s.length;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (enc.encode(s.slice(0, mid)).length <= max - 3) lo = mid;
    else hi = mid - 1;
  }
  return `${s.slice(0, lo)}…`;
}

/** Cuts `s` to at most `max` characters (Unicode scalar values). */
export function clampChars(s: string, max: number): string {
  const cps = [...s];
  return cps.length <= max ? s : `${cps.slice(0, Math.max(0, max - 1)).join("")}…`;
}

let detachedDepth = 0;
function resolveDetached(v: unknown): Out[] {
  // Text of an element outside a render (a toast body, a dialog text): render it in a scratch root.
  if (currentFrame) return resolve(v, `${currentFrame.path}~text`, "text");
  if (detachedDepth > 4) return [];
  detachedDepth++;
  const scratch = rootFor("~detached", async () => false);
  const savedRoot = currentRoot;
  currentRoot = scratch;
  try {
    scratch.pass++;
    return resolve(v, "~", "text");
  } finally {
    currentRoot = savedRoot;
    scratch.effects = [];
    detachedDepth--;
  }
}

function componentName(type: unknown): string {
  const t = type as { displayName?: unknown; name?: unknown };
  if (typeof t?.displayName === "string" && t.displayName) return t.displayName;
  if (typeof t?.name === "string" && t.name) return t.name;
  return "Anonymous";
}

function resolve(node: unknown, path: string, parent: string): Out[] {
  if (node === null || node === undefined || typeof node === "boolean") return [];
  if (typeof node === "string") return node === "" ? [] : [node];
  if (typeof node === "number" || typeof node === "bigint") return [String(node)];
  if (Array.isArray(node)) {
    const out: Out[] = [];
    node.forEach((c, i) => {
      const k = isVNode(c) && c.key !== undefined ? `k${c.key}` : String(i);
      for (const o of resolve(c, `${path}.${k}`, parent)) out.push(o);
    });
    return out;
  }
  if (isVNode(node)) return resolveVNode(node, path, parent);
  if (typeof node === "function") {
    if ((node as Partial<IconComponent>)[ICON]) return [];
    warnOnce(`fn-child:${componentName(node)}`, `a function was used as a child (${componentName(node)}); render it as <${componentName(node)} /> instead`);
    return [];
  }
  if (typeof node === "object") {
    const n = node as Node;
    if (typeof n.type === "string" && NODE_PROPS[n.type] !== undefined) return [n]; // an SDK node built directly
    if (typeof (node as Promise<unknown>).then === "function") {
      warnOnce(`promise-child:${path}`, "a Promise was rendered as a child (an async component?); render a placeholder and set state when it resolves");
      return [];
    }
    if (n.type === "#fragment" && Array.isArray(n.children)) return resolve(n.children, path, parent);
    return [];
  }
  return [];
}

function resolveVNode(v: VNode, path: string, parent: string): Out[] {
  const type = v.type;
  const props = v.props;
  if (type === Fragment || type === StrictMode || type === Suspense) return resolve(props.children, path, parent);
  const provider = typeof type === "function" ? (type as unknown as { $$provider?: ContextObject<unknown> }).$$provider : undefined;
  if (provider) {
    let stack = contextStacks.get(provider);
    if (!stack) contextStacks.set(provider, (stack = []));
    stack.push(props.value);
    try {
      return resolve(props.children, path, parent);
    } finally {
      stack.pop();
    }
  }
  if (typeof type === "string") return domElement(type, props, v.key, path, parent);
  const sdkType = SDK_TYPES.get(type);
  if (sdkType) return [sdkNode(sdkType, props, v.key, path)];
  if (typeof type === "function") {
    if ((type as Partial<IconComponent>)[ICON]) return [];
    return renderComponent(type as (p: unknown) => unknown, props, v.key, path, parent);
  }
  if (typeof type === "object" && type !== null && (type as { $$context?: boolean }).$$context) {
    return resolve(props.children, path, parent);
  }
  warnOnce(`bad-type:${String(type)}`, `cannot render an element of type ${String(type)}`);
  return [];
}

function renderComponent(type: (p: unknown) => unknown, props: Record<string, unknown>, key: string | undefined, path: string, parent: string): Out[] {
  const root = currentRoot;
  if (!root) throw new Error("rendering outside a root");
  const name = componentName(type);
  const fpath = `${path}:${name}`;
  let frame = root.frames.get(fpath);
  if (!frame) {
    frame = { root, path: fpath, name, hooks: [], index: 0, pass: root.pass, mounted: false };
    root.frames.set(fpath, frame);
  }
  frame.pass = root.pass;
  frame.index = 0;
  const saved = currentFrame;
  currentFrame = frame;
  let result: unknown;
  try {
    const proto = (type as { prototype?: { render?: unknown } }).prototype;
    if (proto && typeof proto.render === "function") {
      let inst = frame.instance;
      const first = !inst;
      if (!inst) {
        inst = new (type as unknown as new (p: unknown) => Component)(props);
        inst.__frame = frame;
        frame.instance = inst;
        const didMount = (inst as Component & { componentDidMount?: () => void }).componentDidMount;
        if (first && typeof didMount === "function") root.effects.push(() => runCleanup(() => didMount.call(inst), name));
      }
      inst.props = props;
      result = inst.render();
    } else {
      result = type(props);
    }
    frame.mounted = true;
    return resolve(result, fpath, parent);
  } catch (e) {
    warnOnce(`render:${fpath}:${errorText(e)}`, `<${name}> failed to render: ${errorText(e)}`);
    return [errorNode(name, e, key, parent)];
  } finally {
    currentFrame = saved;
  }
}

function errorNode(name: string, e: unknown, key: string | undefined, parent: string): Node {
  const msg = clampBytes(`${name}: ${errorText(e)}`, 1000);
  if (parent === "list") return { type: "listItem", label: `${name} failed to render`, description: msg, tone: "bad", ...(key ? { key: `err:${key}` } : {}) };
  return { type: "callout", tone: "bad", title: "Part of this page failed to render", text: msg };
}

// --- DOM elements --------------------------------------------------------------------------

const HEADINGS = new Set(["h1", "h2", "h3", "h4", "h5", "h6"]);
const INLINE = new Set(["span", "strong", "b", "em", "i", "u", "s", "small", "label", "a", "abbr", "mark", "sup", "sub", "code", "time", "kbd", "q", "cite"]);
const DROPPED = new Set(["style", "script", "svg", "canvas", "iframe", "video", "audio", "source", "track", "path", "g", "noscript", "template", "link", "meta", "head", "title", "object", "embed"]);

function styleOf(props: Record<string, unknown>): Record<string, unknown> {
  return typeof props.style === "object" && props.style !== null ? (props.style as Record<string, unknown>) : {};
}

function domElement(tag: string, props: Record<string, unknown>, key: string | undefined, path: string, parent: string): Out[] {
  const style = styleOf(props);
  if (props.hidden === true || style.display === "none" || style.visibility === "hidden") return [];
  if (DROPPED.has(tag)) {
    warnOnce(`dom:${tag}`, `<${tag}> is not drawn in Bathysphere`);
    return [];
  }
  const kids = (): Out[] => resolve(props.children, path, parent);
  const withKey = (n: Node): Node => (key !== undefined ? { ...n, key } : n);
  switch (tag) {
    case "br":
      return ["\n"];
    case "hr":
      return [withKey({ type: "divider" })];
    case "img": {
      const src = typeof props.src === "string" ? props.src : "";
      if (/^(asset:|https:\/\/|data:image\/(png|jpeg|webp);base64,)/.test(src)) {
        return [withKey({ type: "image", src, alt: typeof props.alt === "string" ? props.alt : "" })];
      }
      warnOnce(`img:${src.slice(0, 40)}`, `<img src="${src.slice(0, 80)}"> is not an asset:, https: or data: image; not drawn`);
      return [];
    }
    case "button":
      return [withKey({ type: "button", label: text(props.children, text(props["aria-label"], "Button")), onClick: fn(props.onClick) ?? noop, ...(props.disabled ? { disabled: true } : {}) })];
    case "input": {
      const t = typeof props.type === "string" ? props.type : "text";
      if (t === "checkbox") {
        return [withKey({ type: "toggle", label: text(props["aria-label"], "Option"), value: !!props.checked, onChange: (v: unknown) => (fn(props.onChange) ?? noop)({ target: { checked: v, value: v }, currentTarget: { checked: v } }) })];
      }
      return [withKey({ type: "textField", label: text(props["aria-label"] ?? props.placeholder, "Text"), value: String(props.value ?? ""), onChange: inputEvent(props.onChange) })];
    }
    case "progress":
      return [withKey({ type: "progress", value: typeof props.value === "number" && typeof props.max === "number" && props.max > 0 ? Math.min(1, Math.max(0, props.value / props.max)) : null })];
    case "ul":
    case "ol": {
      const items = kids().map((o) => (typeof o === "string" ? { type: "listItem", label: o.trim() } : o.type === "listItem" ? o : { type: "listItem", label: text(o, "•") }));
      const real = items.filter((i) => i.label !== "");
      return real.length ? [withKey({ type: "list", children: real as Node[] })] : [];
    }
    case "li":
      return parent === "list" ? [withKey({ type: "listItem", label: text(props.children, "•") })] : kids();
    case "pre":
      return [withKey({ type: "code", text: text(props.children, " "), copy: false })];
    case "table":
    case "thead":
    case "tbody":
      return kids();
    case "tr":
      return [withKey({ type: "row", gap: 2, children: toContainer(kids()) })];
    case "td":
    case "th":
      return [text(props.children)];
    default:
      break;
  }
  if (props.dangerouslySetInnerHTML && typeof (props.dangerouslySetInnerHTML as { __html?: unknown }).__html === "string") {
    const html = (props.dangerouslySetInnerHTML as { __html: string }).__html;
    return html.trim() ? [withKey({ type: "richText", html: clampBytes(html, 256 * 1024) })] : [];
  }
  const inner = kids();
  if (inner.length === 0) return [];
  const allText = inner.every((o) => typeof o === "string");
  if (allText) {
    const s = (inner as string[]).join("");
    if (s.trim() === "") return [];
    if (INLINE.has(tag) && (parent === "text" || parent === "inline")) return [s];
    if (INLINE.has(tag)) return [s];
    const variant = HEADINGS.has(tag) ? "heading" : tag === "small" ? "caption" : undefined;
    return [withKey({ type: "text", text: clampBytes(s.trim(), MAX_TEXT_BYTES), wrap: true, ...(variant ? { variant } : {}) })];
  }
  // Mixed content: a flex row becomes a row, anything else lets its children flow into the parent.
  const display = style.display;
  const dir = style.flexDirection;
  if ((display === "flex" || display === "inline-flex") && dir !== "column" && parent !== "row") {
    return [withKey({ type: "row", gap: 2, ...(style.flexWrap === "wrap" ? { wrap: true } : {}), children: toContainer(inner) })];
  }
  return inner;
}

function fn(v: unknown): ((...a: unknown[]) => unknown) | undefined {
  return typeof v === "function" ? (v as (...a: unknown[]) => unknown) : undefined;
}

/** Container children: adjacent strings merged into text nodes, nested panels unwrapped. */
function toContainer(items: Out[]): Node[] {
  const out: Node[] = [];
  let pending = "";
  const flush = (): void => {
    const s = pending.replace(/[ \t]+/g, " ").trim();
    if (s) out.push({ type: "text", text: clampBytes(s, MAX_TEXT_BYTES), wrap: true });
    pending = "";
  };
  for (const it of items) {
    if (typeof it === "string") pending += it;
    else {
      flush();
      if (it.type === "panel") out.push(...(it.children ?? []));
      else out.push(it);
    }
  }
  flush();
  return out;
}

function toListItems(items: Out[]): Node[] {
  const out: Node[] = [];
  for (const it of items) {
    if (typeof it === "string") {
      if (it.trim()) out.push({ type: "listItem", label: clampBytes(it.trim(), MAX_TEXT_BYTES) });
    } else if (it.type === "listItem") out.push(it);
    else if (it.type === "list") out.push(...(it.children ?? []));
    else {
      const t = text(it);
      if (t) out.push({ type: "listItem", label: t });
    }
  }
  return out;
}

// --- SDK nodes -----------------------------------------------------------------------------

function sdkNode(type: string, rawProps: Record<string, unknown>, key: string | undefined, path: string): Node {
  const allowed = NODE_PROPS[type] ?? [];
  const node: Node = { type };
  const textProp = TEXTUAL[type];
  for (const name of Object.keys(rawProps)) {
    if (name === "children" || name === "__ref") continue;
    const v = rawProps[name];
    if (v === undefined || v === null) {
      if (type === "progress" && name === "value" && v === null) node.value = null;
      continue;
    }
    if (type === "setting" && name === "key") continue;
    if (!allowed.includes(name)) {
      warnOnce(`prop:${type}.${name}`, `<${type}> has no prop "${name}"; it is left out`);
      continue;
    }
    const c = coerce(type, name, v);
    if (c !== undefined) node[name] = c;
  }
  if (type === "setting" && rawProps.key !== undefined) node.key = String(rawProps.key);
  else if (key !== undefined) node.key = key;
  // Children.
  const hasChildren = rawProps.children !== undefined && rawProps.children !== null;
  if (hasChildren) {
    const parentKind = CONTAINERS.has(type) ? "container" : type === "list" ? "list" : textProp ? "text" : "none";
    const items = resolve(rawProps.children, path, parentKind === "list" ? "list" : parentKind === "text" ? "text" : type);
    if (parentKind === "container") {
      const kids = toContainer(items);
      if (kids.length) node.children = kids;
    } else if (parentKind === "list") {
      const kids = toListItems(items);
      if (kids.length) node.children = kids;
    } else if (parentKind === "text" && textProp) {
      if (node[textProp] === undefined || node[textProp] === "") node[textProp] = text(items);
    } else if (items.length > 0) {
      warnOnce(`children:${type}`, `<${type}> takes no children; they are left out`);
    }
  }
  // Required props.
  for (const p of REQUIRED_TEXT[type] ?? []) {
    if (typeof node[p] !== "string") node[p] = p === "value" ? "" : p === "label" ? labelFallback(type) : " ";
  }
  if (type === "text" && node.text === undefined && node.date === undefined && node.number === undefined) node.text = " ";
  const h = REQUIRED_HANDLER[type];
  if (h && typeof node[h] !== "function") node[h] = noop;
  if (type === "toggle") node.value = !!node.value;
  if (type === "progress" && !("value" in node)) node.value = null;
  if (type === "slider") fixSlider(node);
  if ((type === "select" || type === "chips") && !fixOptions(node)) {
    return { type: "field", label: clampChars(String(node.label ?? "Choice"), 80) || "Choice", value: "No options" };
  }
  if (type === "tabs" && !fixTabs(node)) return { type: "column", ...(node.children ? { children: node.children } : {}) };
  if (type === "image" && typeof node.alt !== "string") node.alt = "";
  if (type === "field") {
    node.label = clampChars(String(node.label || "Value"), 80);
    if (node.value === undefined && node.date === undefined && node.number === undefined) node.value = "";
  }
  return node;
}

function labelFallback(type: string): string {
  return type === "button" ? "Button" : type === "toggle" ? "Option" : type === "listItem" ? "Item" : "Value";
}

function coerce(type: string, name: string, v: unknown): unknown {
  if (name.startsWith("on")) return typeof v === "function" ? v : undefined;
  if (name === "icon") return iconOf(v);
  if (name === "value") {
    if (type === "toggle") return !!v;
    if (type === "slider" || type === "progress") return typeof v === "number" && Number.isFinite(v) ? v : Number(v) || 0;
    if (STRING_VALUE.has(type)) return typeof v === "string" ? v : isVNode(v) || Array.isArray(v) ? text(v) : String(v);
    return v;
  }
  if (BOOL_PROPS.has(name)) return !!v;
  if (NUM_PROPS.has(name)) {
    const n = typeof v === "number" ? v : Number(v);
    return Number.isFinite(n) ? n : undefined;
  }
  if (TEXT_PROPS.has(name)) {
    const s = typeof v === "string" ? v : text(v);
    if (name === "actionLabel") return s ? clampChars(s, 32) : undefined;
    if (name === "title" && type === "callout") return clampChars(s, 80);
    return clampBytes(s, MAX_TEXT_BYTES);
  }
  if (name === "options" && Array.isArray(v)) {
    return v.map((o) => {
      const r = (o ?? {}) as Record<string, unknown>;
      const value = String(r.value ?? r.data ?? "");
      return { value, label: clampChars(text(r.label, value || "—"), type === "chips" ? 32 : 64) };
    });
  }
  if (name === "tabs" && Array.isArray(v)) {
    return v.map((t) => {
      const r = (t ?? {}) as Record<string, unknown>;
      const id = String(r.id ?? "");
      return { id, label: clampChars(text(r.label ?? r.title, id || "Tab"), 64) };
    });
  }
  if (name === "notches" && Array.isArray(v)) {
    return v
      .map((n) => (n ?? {}) as Record<string, unknown>)
      .filter((n) => typeof n.value === "number")
      .map((n) => ({ value: n.value as number, label: text(n.label, String(n.value)) }));
  }
  if (name === "details" && typeof v === "object") {
    const d = v as Record<string, unknown>;
    const out: Record<string, unknown> = { title: clampChars(text(d.title, "Details"), 80), body: clampBytes(text(d.body, " "), 4096) };
    if (Array.isArray(d.lines)) out.lines = d.lines.slice(0, 32).map((l) => clampChars(text(l), 200));
    return out;
  }
  if (name === "items" && type === "tags" && Array.isArray(v)) {
    return v.map((x) => clampChars(text(x), 64)).filter((x) => x !== "").slice(0, 64);
  }
  return v;
}

function fixSlider(n: Node): void {
  let min = typeof n.min === "number" ? n.min : 0;
  let max = typeof n.max === "number" ? n.max : 100;
  if (!(min < max)) max = min + 1;
  let step = typeof n.step === "number" && n.step > 0 ? n.step : 1;
  if (step > max - min) step = max - min;
  let value = typeof n.value === "number" ? n.value : min;
  value = Math.min(max, Math.max(min, value));
  Object.assign(n, { min, max, step, value });
  if (Array.isArray(n.notches)) {
    const notches = (n.notches as Array<{ value: number }>).filter((x) => x.value >= min && x.value <= max).slice(0, 32);
    if (notches.length) n.notches = notches;
    else delete n.notches;
  }
}

function fixOptions(n: Node): boolean {
  const opts = Array.isArray(n.options) ? (n.options as Array<{ value: string; label: string }>) : [];
  const seen = new Set<string>();
  const unique = opts.filter((o) => (seen.has(o.value) ? false : (seen.add(o.value), true))).slice(0, n.type === "chips" ? 12 : 64);
  if (unique.length === 0) return false;
  n.options = unique;
  if (typeof n.value !== "string" || !seen.has(n.value) || !unique.some((o) => o.value === n.value)) n.value = unique[0]!.value;
  return true;
}

function fixTabs(n: Node): boolean {
  const tabs = Array.isArray(n.tabs) ? (n.tabs as Array<{ id: string; label: string }>) : [];
  const seen = new Set<string>();
  const unique = tabs.filter((t) => t.id !== "" && (seen.has(t.id) ? false : (seen.add(t.id), true))).slice(0, 12);
  if (unique.length === 0) return false;
  n.tabs = unique;
  if (typeof n.value !== "string" || !unique.some((t) => t.id === n.value)) n.value = unique[0]!.id;
  return true;
}

// --- Whole trees -----------------------------------------------------------------------------

const AUTO_KEY = new Set(["video", "mediaGallery"]);

/** Keys: React's are unique among siblings, Bathysphere's within the whole tree (SPEC §6). */
function fixKeys(root: Node): void {
  const used = new Set<string>();
  const walk = (n: Node, path: string): void => {
    const needs = AUTO_KEY.has(n.type) || (n.type === "section" && n.collapsible === true);
    if (n.type !== "setting") {
      if (typeof n.key === "string" && n.key !== "") {
        let k = n.key;
        for (let i = 2; used.has(k); i++) k = `${n.key}~${i}`;
        n.key = k;
        used.add(k);
      } else if (needs) {
        let k = `auto:${path}`;
        for (let i = 2; used.has(k); i++) k = `auto:${path}~${i}`;
        n.key = k;
        used.add(k);
      } else delete n.key;
    }
    n.children?.forEach((c, i) => walk(c, `${path}.${i}`));
  };
  walk(root, "0");
}

let validationIds = 0;

/** Validates `panel` with the host's rules (SDK `validateWireTree`) and repairs what fails, by JSON Pointer. */
function repair(panel: Node, context: TreeContext | undefined): Node {
  const seen = new Map<string, number>();
  for (let attempt = 0; attempt < 200; attempt++) {
    try {
      serializeTree(panel as unknown as Element, () => ++validationIds, context);
      return panel;
    } catch (e) {
      if (!(e instanceof TreeError) || e.pointer === undefined || e.pointer === "") {
        warnOnce(`tree:${errorText(e)}`, `the converted tree is invalid and could not be repaired: ${errorText(e)}`);
        return { type: "panel", ...(panel.title ? { title: panel.title } : {}), children: [{ type: "callout", tone: "bad", title: "This page cannot be shown", text: clampBytes(errorText(e), 1000) }] };
      }
      const n = (seen.get(e.pointer) ?? 0) + 1;
      seen.set(e.pointer, n);
      applyRepair(panel, e.pointer, e.code, n > 1, errorText(e));
    }
  }
  return panel;
}

function applyRepair(root: Node, pointer: string, code: string, hard: boolean, message: string): void {
  const segs = pointer.split("/").slice(1).map((s) => s.replace(/~1/g, "/").replace(/~0/g, "~"));
  let node = root;
  let parent: Node | undefined;
  let index = -1;
  let i = 0;
  while (i < segs.length && segs[i] === "children") {
    const idx = Number(segs[i + 1]);
    const next = node.children?.[idx];
    if (!next) break;
    parent = node;
    index = idx;
    node = next;
    i += 2;
  }
  const prop = segs[i];
  warnOnce(`repair:${pointer}:${code}`, `fixed the converted tree at ${pointer} (${code}): ${message}`);
  if (prop !== undefined && prop !== "children" && !hard) {
    if (code === "focusable-in-card" || (node.type === "card" && (prop === "onClick" || prop === "actions" || prop === "details"))) {
      delete node.onClick;
      delete node.actions;
      delete node.details;
      return;
    }
    const required = (REQUIRED_TEXT[node.type] ?? []).includes(prop) || REQUIRED_HANDLER[node.type] === prop || ["src", "poster", "sources", "items", "options", "tabs", "min", "max", "step", "id"].includes(prop);
    if (!required) {
      delete node[prop];
      return;
    }
  }
  if (code === "duplicate-key" && !hard) {
    delete node.key;
    return;
  }
  if (code === "focusable-in-card" && node.type === "card" && !hard) {
    delete node.onClick;
    delete node.actions;
    delete node.details;
    return;
  }
  if (!parent) {
    root.children = [{ type: "callout", tone: "bad", title: "This page cannot be shown", text: clampBytes(message, 1000) }];
    return;
  }
  const kids = parent.children!;
  if (parent.type === "list" || hard) kids.splice(index, 1);
  else kids.splice(index, 1, { type: "text", variant: "muted", text: clampBytes(`(${node.type} not shown: ${code})`, 200) });
  if (kids.length === 0) delete parent.children;
}

function treeContext(): TreeContext | undefined {
  try {
    return treeContextFromManifest(runtime.manifest);
  } catch {
    return undefined;
  }
}

/**
 * Renders `content` (an element of the converted plugin) as one surface tree: a `panel` titled
 * `title`. Hooks state lives in a root per surface instance; effects run after the tree is built.
 */
export function renderTree(rootKey: string, refresh: () => Promise<boolean>, title: string | undefined, content: () => unknown): Element {
  const root = rootFor(rootKey, refresh);
  openRoots.add(rootKey);
  root.pass++;
  const savedRoot = currentRoot;
  const savedFrame = currentFrame;
  currentRoot = root;
  currentFrame = undefined;
  let children: Node[];
  try {
    let el: unknown;
    let failed: Node | undefined;
    try {
      el = content();
    } catch (e) {
      failed = errorNode("content", e, undefined, "panel");
    }
    children = failed ? [failed] : toContainer(resolve(el, "r", "panel"));
  } finally {
    currentRoot = savedRoot;
    currentFrame = savedFrame;
  }
  // Unmount frames this pass did not reach.
  for (const [p, f] of root.frames) {
    if (f.pass !== root.pass) {
      unmountFrame(f);
      root.frames.delete(p);
    }
  }
  const panel: Node = { type: "panel", ...(title ? { title: clampBytes(title, MAX_TEXT_BYTES) } : {}), ...(children.length ? { children } : {}) };
  fixKeys(panel);
  const fixed = repair(panel, treeContext());
  const effects = root.effects;
  root.effects = [];
  if (effects.length) {
    setTimeout(() => {
      for (const run of effects) run();
    }, 0);
  }
  return fixed as unknown as Element;
}

/** The surface was closed: run its cleanups and forget its state. */
export function closeRoot(rootKey: string): void {
  openRoots.delete(rootKey);
  const r = roots.get(rootKey);
  if (r) dropRoot(r);
}

// ---------------------------------------------------------------------------------------------
// Helpers the converted code calls (dk.*)

/** A React `onChange` handler of an `<input>` (event) as a Bathysphere `onChange(value)` handler. */
export function inputEvent(handler: unknown): (value: string) => unknown {
  const f = fn(handler);
  if (!f) return noop;
  return (value: string) => {
    const target = { value, checked: undefined, name: "", type: "text" };
    return f({ target, currentTarget: target, type: "change", preventDefault: noop, stopPropagation: noop });
  };
}

interface DeckyOption {
  data?: unknown;
  label?: unknown;
  options?: DeckyOption[];
}

function flatOptions(opts: unknown): DeckyOption[] {
  const out: DeckyOption[] = [];
  const walk = (list: unknown, prefix: string): void => {
    if (!Array.isArray(list)) return;
    for (const o of list as DeckyOption[]) {
      if (o && Array.isArray(o.options)) walk(o.options, `${prefix}${text(o.label)} / `);
      else if (o) out.push(prefix ? { data: o.data, label: `${prefix}${text(o.label)}` } : o);
    }
  };
  walk(opts, "");
  return out;
}

function optionKey(data: unknown, i: number): string {
  if (typeof data === "string") return data;
  if (typeof data === "number" || typeof data === "boolean") return `${typeof data}:${String(data)}`;
  return `#${i}`;
}

/** Decky `rgOptions` (`{data, label}`, possibly grouped) as Bathysphere select options. */
export function options(rgOptions: unknown): Array<{ value: string; label: string }> {
  return flatOptions(rgOptions).map((o, i) => ({ value: optionKey(o.data, i), label: text(o.label, String(o.data ?? "—")) }));
}

/** The select `value` for Decky's `selectedOption` (compared like Decky: by `data`). */
export function optionValue(rgOptions: unknown, selected: unknown): string {
  const flat = flatOptions(rgOptions);
  const i = flat.findIndex((o) => Object.is(o.data, selected) || (typeof o.data === "object" && JSON.stringify(o.data) === JSON.stringify(selected)));
  return i >= 0 ? optionKey(flat[i]!.data, i) : flat.length ? optionKey(flat[0]!.data, 0) : "";
}

/** Decky's `onChange(option)` (the whole `{data, label}`) as Bathysphere's `onChange(value)`. */
export function optionChange(rgOptions: unknown, handler: unknown): (value: string) => unknown {
  const f = fn(handler);
  return (value: string) => {
    const flat = flatOptions(rgOptions);
    const i = flat.findIndex((o, j) => optionKey(o.data, j) === value);
    if (i >= 0 && f) return f(flat[i], i);
    return undefined;
  };
}

/** Decky slider `notchLabels` (`{notchIndex, label, value?}`) as Bathysphere `notches`. */
export function notches(notchLabels: unknown, min = 0, max = 100, notchCount?: number): Array<{ value: number; label: string }> | undefined {
  if (!Array.isArray(notchLabels) || notchLabels.length === 0) return undefined;
  const count = typeof notchCount === "number" && notchCount > 1 ? notchCount : notchLabels.length;
  const out = (notchLabels as Array<{ notchIndex?: number; label?: unknown; value?: number }>).map((n, i) => {
    const value = typeof n.value === "number" ? n.value : count > 1 ? min + ((n.notchIndex ?? i) * (max - min)) / (count - 1) : min;
    return { value, label: text(n.label, String(value)) };
  });
  return out.length ? out : undefined;
}

/** Decky `showValue` + `valueSuffix` as a Bathysphere slider `valueLabel`. */
export function valueLabel(value: unknown, suffix?: unknown, show = true): string | undefined {
  if (!show || typeof value !== "number") return undefined;
  return `${value}${typeof suffix === "string" ? suffix : ""}`;
}

/** Decky `nProgress` (0–100) / `indeterminate` as a Bathysphere progress value (0–1, `null` = busy). */
export function progress(nProgress: unknown, indeterminate?: unknown): number | null {
  if (indeterminate || typeof nProgress !== "number" || !Number.isFinite(nProgress)) return null;
  return Math.min(1, Math.max(0, nProgress / 100));
}

interface DeckyTab {
  id?: unknown;
  title?: unknown;
  content?: unknown;
}

/** Decky `<Tabs tabs>` as Bathysphere `tabs`. */
export function tabsOf(tabs: unknown): Array<{ id: string; label: string }> {
  return Array.isArray(tabs) ? (tabs as DeckyTab[]).map((t, i) => ({ id: String(t?.id ?? i), label: text(t?.title, String(t?.id ?? i)) })) : [];
}

/** The content of Decky's active tab. */
export function tabContent(tabs: unknown, active: unknown): unknown {
  if (!Array.isArray(tabs)) return null;
  const list = tabs as DeckyTab[];
  return (list.find((t) => String(t?.id) === String(active)) ?? list[0])?.content ?? null;
}

const uncontrolled = new Map<string, unknown>();

/** The value of a control Decky left uncontrolled (a `DialogCheckbox` without `checked`). */
export function uncontrolledValue<T>(id: string, initial: T): T {
  return (uncontrolled.has(id) ? uncontrolled.get(id) : initial) as T;
}

/** Keeps an uncontrolled control's value, then calls the plugin's handler. */
export function uncontrolledChange(id: string, handler: unknown): (value: unknown) => unknown {
  const f = fn(handler);
  return (value: unknown) => {
    uncontrolled.set(id, value);
    return f ? f(value) : undefined;
  };
}

/** A Decky toast (`{title, body, duration, ...}`) as a Bathysphere toast (SPEC §5.3 limits). */
export function toast(t: unknown, fallbackTitle?: string): { title: string; body?: string; durationMs?: number } {
  const o = (typeof t === "object" && t !== null && !isVNode(t) ? t : { title: t }) as Record<string, unknown>;
  const title = clampChars(text(o.title, fallbackTitle ?? runtime.manifest?.name ?? "Notice").replace(/\s+/g, " "), 64);
  const body = o.body === undefined ? "" : clampChars(text(o.body).replace(/\s+/g, " "), 300);
  const out: { title: string; body?: string; durationMs?: number } = { title: title || "Notice" };
  if (body) out.body = body;
  if (typeof o.duration === "number" && Number.isFinite(o.duration)) out.durationMs = Math.min(10000, Math.max(1000, Math.round(o.duration)));
  return out;
}

/** A caption line (Decky's `description`/`label` next to a control), or nothing for an empty value. */
export function caption(v: unknown): VNode | null {
  if (v === undefined || v === null || v === false || v === "") return null;
  const t = text(v);
  return t ? h(Text, { variant: "caption", wrap: true }, t) : null;
}

/** Text for a host dialog title (1–80 chars). */
export function dialogTitle(v: unknown, fallback = "Confirm"): string {
  return clampChars(text(v, fallback).replace(/\s+/g, " "), 80) || fallback;
}

/** Text for a host dialog body (1 B–4 KiB). */
export function dialogBody(v: unknown, fallback = " "): string {
  return clampBytes(text(v, fallback), 4096) || fallback;
}

/** Text for a dialog button (1–32 chars). */
export function buttonText(v: unknown, fallback: string): string;
export function buttonText(v: unknown): string | undefined;
export function buttonText(v: unknown, fallback?: string): string | undefined {
  const s = clampChars(text(v).replace(/\s+/g, " "), 32);
  return s || fallback;
}

/** Fetch options Decky passed to `fetchNoCors`/`fetch`, in the shape `host.net.fetch` takes. */
export function fetchInit(init: unknown): Record<string, unknown> | undefined {
  if (typeof init !== "object" || init === null) return undefined;
  const i = init as Record<string, unknown>;
  const out: Record<string, unknown> = {};
  if (typeof i.method === "string") out.method = i.method.toUpperCase();
  if (i.headers && typeof i.headers === "object") {
    const h: Record<string, string> = {};
    const src = i.headers as Record<string, unknown> & { forEach?: (cb: (v: string, k: string) => void) => void };
    if (typeof src.forEach === "function" && !Array.isArray(src)) src.forEach((v, k) => (h[k] = String(v)));
    else if (Array.isArray(src)) for (const [k, v] of src as Array<[string, string]>) h[k] = String(v);
    else for (const k of Object.keys(src)) h[k] = String(src[k]);
    out.headers = h;
  }
  if (typeof i.body === "string" || i.body instanceof Uint8Array) out.body = i.body;
  else if (i.body !== undefined && i.body !== null) out.body = JSON.stringify(i.body);
  if (typeof i.timeoutMs === "number") out.timeoutMs = i.timeoutMs;
  if (i.signal) warnOnce("fetch-signal", "fetch: AbortSignal is not supported; requests time out after 15 s instead");
  return out;
}

// ---------------------------------------------------------------------------------------------
// Features (permissioned host calls live in features/*.ts, imported by main.tsx only when used)

export interface Features {
  toast?: (t: { title: string; body?: string; durationMs?: number }) => Promise<void>;
  fetch?: (url: string, init?: Record<string, unknown>) => Promise<unknown>;
  openUrl?: (url: string) => Promise<boolean>;
  clipboard?: (text: string) => Promise<void>;
  storage?: { load(): Promise<Record<string, string>>; save(data: Record<string, string>): Promise<void> };
  steam?: {
    current?: () => Promise<{ appid: number; name: string } | null>;
    cachedCurrent?: () => { appid: number; name: string } | null;
    details?: (appid: number) => Promise<Record<string, unknown>>;
    onApp?: (cb: (appid: number, running: boolean) => void) => () => void;
    running?: () => number[];
    launch?: (appid: number) => Promise<void>;
    call?: (method: string, args: unknown[]) => Promise<unknown>;
  };
  activate?: Array<() => Promise<void>>;
}

/** Filled in by the feature modules main.tsx imports. */
export const features: Features = { activate: [] };

export function needFeature<K extends keyof Features>(name: K, what: string, permission: string): NonNullable<Features[K]> {
  const f = features[name];
  if (!f) {
    throw new HostError("ENOTSUP", `${what} needs the "${permission}" feature of the Decky compatibility layer; add permission "${permission}" and import ./decky/features/${name === "steam" ? "steam-apps" : name}.ts in main.tsx`);
  }
  return f as NonNullable<Features[K]>;
}

// ---------------------------------------------------------------------------------------------
// The Python backend (stubs)

function backendError(name: string): HostError {
  return new HostError(
    "ENOTSUP",
    `the Python backend method ${name}() does not run in Bathysphere; port it to the plugin (see src/decky/backend.ts and BATHYSPHERE-PORT.md)`,
    { method: `backend.${name}` },
  );
}

/** A Decky `callable()` whose Python method has not been ported: rejects like an unavailable broker method (`ENOTSUP`). */
export function backendMethod<A extends unknown[] = unknown[], R = unknown>(name: string): (...args: A) => Promise<R> {
  return async (..._args: A): Promise<R> => {
    warnOnce(`backend:${name}`, `Python backend method ${name}() called; it has not been ported (it rejects with ENOTSUP)`);
    throw backendError(name);
  };
}

/** A v3 `serverAPI.callPluginMethod()` stub: resolves `{success: false, result}` like a failed Decky call. */
export function backendLegacyMethod(name: string): (args?: unknown) => Promise<{ success: false; result: string }> {
  return async () => {
    warnOnce(`backend:${name}`, `Python backend method ${name}() called through callPluginMethod; it has not been ported`);
    return { success: false, result: backendError(name).message };
  };
}

// ---------------------------------------------------------------------------------------------
// Routes, modals and the plugin itself

interface RouteEntry {
  path: string;
  component: unknown;
  exact: boolean;
}

export const routes = new Map<string, RouteEntry>();

export function matchRoute(path: string): RouteEntry | undefined {
  const exact = routes.get(path);
  if (exact) return exact;
  for (const r of routes.values()) {
    const pattern = r.path.replace(/\/:[^/]+\?/g, "(?:/[^/]+)?").replace(/:[^/]+/g, "[^/]+");
    const re = new RegExp(`^${pattern}${r.exact ? "$" : "(?:/.*)?$"}`);
    if (re.test(path)) return r;
  }
  return undefined;
}

/** Params of `path` against a route pattern (`/foo/:id`). */
export function routeParams(pattern: string, path: string): Record<string, string> {
  const names: string[] = [];
  const re = new RegExp(`^${pattern.replace(/:([A-Za-z0-9_]+)\??/g, (_m, n: string) => (names.push(n), "([^/]*)"))}(?:/.*)?$`);
  const m = re.exec(path);
  const out: Record<string, string> = {};
  if (m) names.forEach((n, i) => (out[n] = decodeURIComponent(m[i + 1] ?? "")));
  return out;
}

let lastSurface: SurfaceContext | undefined;
let currentPath = "/";

/** The route a converted page is drawing (what `useParams`/`location` read). */
export function currentRoutePath(): string {
  return currentPath;
}

interface OpenModal {
  id: string;
  close: () => Promise<void>;
}
let openModal: OpenModal | undefined;
let modalSeq = 0;

/**
 * Shows `content` (an element) in a Bathysphere modal over the surface the user is on. Decky's
 * `showModal` and `Navigation.Navigate` to a registered route both end up here.
 */
export async function showModalTree(title: string | undefined, content: (close: () => Promise<void>) => unknown, routePath?: string): Promise<OpenModal | undefined> {
  const parent = lastSurface;
  if (!parent) {
    warnOnce("modal-no-surface", "cannot open a modal: no surface of the plugin is open");
    return undefined;
  }
  if (openModal) await openModal.close().catch(ignore);
  const rootKey = `modal:${++modalSeq}`;
  let handle: { id: string; close(): Promise<void>; closed: Promise<void> } | undefined;
  const close = async (): Promise<void> => {
    if (handle) await handle.close();
  };
  handle = await host.ui.modal.open(parent, (m: ModalContext) => {
    const saved = currentPath;
    if (routePath) currentPath = routePath;
    try {
      return renderTree(rootKey, () => m.refresh(), title, () => content(close));
    } finally {
      currentPath = saved;
    }
  });
  const entry: OpenModal = { id: handle.id, close };
  openModal = entry;
  void handle.closed.then(() => {
    if (openModal === entry) openModal = undefined;
    closeRoot(rootKey);
  });
  return entry;
}

/** Closes the modal opened by showModalTree, if any (Decky `closeModal`, `NavigateBack`). */
export async function closeModal(): Promise<void> {
  if (openModal) await openModal.close().catch(ignore);
}

/** `Navigation.Navigate(path)`: a registered route opens as a modal; anything else is logged. */
export function navigate(path: unknown): void {
  const p = typeof path === "string" ? path : "/";
  const r = matchRoute(p);
  if (!r) {
    warnOnce(`navigate:${p}`, `Navigate("${p}") has no equivalent in Bathysphere (Steam's own pages cannot be opened by plugins)`);
    return;
  }
  void showModalTree(undefined, () => h(r.component, { path: p }), p).catch(reportError);
}

interface DeckyPluginObject {
  name?: unknown;
  title?: unknown;
  titleView?: unknown;
  content?: unknown;
  icon?: unknown;
  onDismount?: () => void;
  alwaysRender?: boolean;
}

export interface DeckyPluginDefinition {
  readonly $$decky: true;
  readonly factory: (...args: unknown[]) => DeckyPluginObject | undefined;
}

let loaded: DeckyPluginObject | undefined;
let loadError: unknown;
let serverApi: unknown;

/** Decky's `definePlugin(fn)` as the converted entry exports it. */
export function deckyDefinition(factory: unknown): DeckyPluginDefinition {
  return { $$decky: true, factory: typeof factory === "function" ? (factory as DeckyPluginDefinition["factory"]) : () => factory as DeckyPluginObject };
}

/** Lets the @decky/api stand-in hand `serverAPI` (v3 plugins) to the factory. */
export function setServerApi(api: unknown): void {
  serverApi = api;
}

export interface RenderOptions {
  /** The panel title (Decky's `titleView`/`title` text, else the plugin name). */
  title?: string;
}

function rootKeyOf(ctx: SurfaceContext): string {
  return `${ctx.surface}:${ctx.id}:${ctx.inst}`;
}

/** What src/main.tsx calls: the Decky plugin inside Bathysphere's definePlugin(). */
export const decky = {
  /** Runs the Decky definePlugin() callback once (routes, listeners and patches register here). */
  async activate(_ctx: ActivateContext, definition: unknown): Promise<void> {
    for (const run of features.activate ?? []) {
      try {
        await run();
      } catch (e) {
        warnOnce(`feature:${errorText(e)}`, `a compatibility feature failed to start: ${errorText(e)}`);
      }
    }
    const def = definition as Partial<DeckyPluginDefinition> | undefined;
    if (!def || def.$$decky !== true || typeof def.factory !== "function") {
      loadError = new Error("the converted entry does not export definePlugin(...) as its default export");
      return;
    }
    try {
      loaded = def.factory(serverApi) ?? {};
    } catch (e) {
      loadError = e;
      log.error("[decky-compat] the Decky definePlugin() callback threw:", errorText(e));
    }
  },

  /** Decky's `onDismount`. */
  async deactivate(): Promise<void> {
    try {
      loaded?.onDismount?.();
    } catch (e) {
      log.warn("[decky-compat] onDismount threw:", errorText(e));
    }
    for (const key of [...roots.keys()]) closeRoot(key);
  },

  /** The Decky plugin's `name`, `title`/`titleView` text (for the panel title). */
  title(fallback: string): string {
    const t = text(loaded?.titleView ?? loaded?.title ?? loaded?.name).replace(/^"(.*)"$/s, "$1").trim();
    return clampChars(t || fallback, 200);
  },

  /** Renders Decky's Quick Access `content` on a Bathysphere surface. */
  renderContent(ctx: SurfaceContext, options: RenderOptions = {}): Element {
    lastSurface = ctx;
    currentPath = "/";
    return renderTree(rootKeyOf(ctx), () => ctx.refresh(), options.title, () => {
      if (loadError) throw loadError;
      return loaded?.content ?? null;
    });
  },

  /** Renders the component a Decky route (`routerHook.addRoute`) registered, as a page of its own. */
  renderRoute(ctx: SurfaceContext, path: string, options: RenderOptions = {}): Element {
    lastSurface = ctx;
    currentPath = path;
    return renderTree(rootKeyOf(ctx), () => ctx.refresh(), options.title, () => {
      if (loadError) throw loadError;
      const r = matchRoute(path);
      if (!r) throw new Error(`no route "${path}" was registered (routerHook.addRoute did not run?)`);
      return h(r.component, { path });
    });
  },

  /** Re-render every converted surface (e.g. after an event). */
  rerender: rerenderAll,
};

// react-dom: there is no DOM to render into.
export function createPortal(): null {
  warnOnce("createPortal", "createPortal: portals into Steam's DOM are not available in Bathysphere; the content is not drawn");
  return null;
}
export function flushSync<T>(fn: () => T): T {
  return fn();
}
export const render = unsupported("ReactDOM.render", "Bathysphere draws the trees your render functions return");
export const createRoot = unsupported("ReactDOM.createRoot", "Bathysphere draws the trees your render functions return");
export const hydrateRoot = createRoot;
export const findDOMNode = (): null => null;
export const unmountComponentAtNode = (): boolean => false;
export const ReactDOM = { createPortal, flushSync, render, createRoot, hydrateRoot, findDOMNode, unmountComponentAtNode };

export const React = {
  createElement: h,
  cloneElement,
  isValidElement,
  Children,
  Fragment,
  StrictMode,
  Suspense,
  Component,
  PureComponent,
  createContext,
  createRef,
  memo,
  forwardRef,
  lazy,
  startTransition,
  useState,
  useReducer,
  useEffect,
  useLayoutEffect,
  useInsertionEffect,
  useMemo,
  useCallback,
  useRef,
  useContext,
  useId,
  useImperativeHandle,
  useDebugValue,
  useTransition,
  useDeferredValue,
  useSyncExternalStore,
  version: "18.2.0-bathysphere-compat",
};

/** The helpers converted files call as `dk.*`. */
export const dk = {
  h,
  Fragment,
  text,
  caption,
  toast,
  dialogTitle,
  dialogBody,
  buttonText,
  inputEvent,
  options,
  optionValue,
  optionChange,
  notches,
  valueLabel,
  progress,
  tabsOf,
  tabContent,
  uncontrolledValue,
  uncontrolledChange,
  fetchInit,
  ignore,
  reportError,
  navigate,
  closeModal,
  icon,
  unsupported,
};

// Types converted files may import from "react" (erased at build time; converted files are not type-checked).
export type FC<P = any> = (props: P) => any;
export type VFC<P = any> = FC<P>;
export type FunctionComponent<P = any> = FC<P>;
export type ComponentType<P = any> = FC<P>;
export type ReactNode = any;
export type ReactElement = any;
export type ReactChild = any;
export type JSXElement = any;
export type CSSProperties = Record<string, unknown>;
export type PropsWithChildren<P = unknown> = P & { children?: any };
export type Dispatch<A> = (a: A) => void;
export type SetStateAction<S> = S | ((prev: S) => S);
export type MutableRefObject<T> = { current: T };
export type RefObject<T> = { readonly current: T | null };
export type Ref<T> = RefObject<T> | ((v: T | null) => void) | null;
export type ComponentProps<_T = any> = any;
export type HTMLAttributes<_T = any> = any;
export type ChangeEvent<_T = any> = { target: { value: string; checked?: boolean } };
export type SyntheticEvent<_T = any> = any;
export type MouseEvent<_T = any> = any;
export type KeyboardEvent<_T = any> = any;
export type FocusEvent<_T = any> = any;
export type ReactPortal = any;
export type Context<T> = ContextObject<T>;
