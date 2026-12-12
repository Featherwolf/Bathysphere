// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// Read-only access to React's fiber tree (React internals: L3 only, SPEC §7). Every walk is
// bounded, every read goes through `get` (fibers are plain objects, but nothing from Steam is
// trusted not to throw), and nothing here writes to a fiber except the Quick Access wrapper's
// explicit `type` swap (qam.ts).
import { get, hasOwn, isBag, keys } from "./util";

export type Fiber = Record<string, unknown>;

/** React 19 fiber tags used here. */
export const TAG = {
  FunctionComponent: 0,
  ClassComponent: 1,
  HostRoot: 3,
  HostPortal: 4,
  HostComponent: 5,
  ContextProvider: 10,
  ForwardRef: 11,
  MemoComponent: 14,
  SimpleMemoComponent: 15,
  HostHoistable: 26,
  HostSingleton: 27,
} as const;

const REACT_CONTEXT = Symbol.for("react.context");
const REACT_PROVIDER = Symbol.for("react.provider");

/** The fiber React DOM attached to a DOM node (`__reactFiber$<random>`). */
export function fiberOf(node: unknown): Fiber | null {
  if (!isBag(node)) return null;
  for (const k of keys(node)) {
    if (k.startsWith("__reactFiber$")) {
      const f = get(node, k);
      return isBag(f) ? (f as Fiber) : null;
    }
  }
  return null;
}

/**
 * The current HostRoot fiber of a React root container. The container's
 * `__reactContainer$<random>` is the HostRoot fiber React created first, which after a commit
 * can be the stale alternate; the FiberRoot (its `stateNode`) knows the current one.
 */
export function rootFiberOf(container: unknown): Fiber | null {
  if (!isBag(container)) return null;
  for (const k of keys(container)) {
    if (k.startsWith("__reactContainer$")) {
      const f = get(container, k);
      if (!isBag(f)) return null;
      const cur = get(get(f, "stateNode"), "current");
      return (isBag(cur) ? cur : f) as Fiber;
    }
  }
  return null;
}

export const ret = (f: Fiber | null): Fiber | null => {
  const r = get(f, "return");
  return isBag(r) ? (r as Fiber) : null;
};
export const child = (f: Fiber | null): Fiber | null => {
  const r = get(f, "child");
  return isBag(r) ? (r as Fiber) : null;
};
export const sibling = (f: Fiber | null): Fiber | null => {
  const r = get(f, "sibling");
  return isBag(r) ? (r as Fiber) : null;
};

/** Is this fiber's stateNode a DOM element (a host component)? */
export function hostNode(f: Fiber | null): Element | null {
  const s = get(f, "stateNode");
  if (!isBag(s)) return null;
  const nt = get(s, "nodeType");
  return nt === 1 ? (s as unknown as Element) : null;
}

/** The nearest host ancestor element of a fiber (itself excluded). */
export function hostAncestor(f: Fiber | null, max = 200): Element | null {
  let x = ret(f);
  for (let i = 0; x && i < max; i++, x = ret(x)) {
    const el = hostNode(x);
    if (el) return el;
  }
  return null;
}

/** Walk up from `f` (inclusive), at most `max` fibers. */
export function* ancestors(f: Fiber | null, max = 200): Generator<Fiber> {
  let x = f;
  for (let i = 0; x && i < max; i++, x = ret(x)) yield x;
}

/**
 * Depth-first walk of the subtree under `root` (inclusive), without recursion, at most `budget`
 * fibers. `visit` returns `false` to skip a fiber's children.
 */
export function walk(root: Fiber | null, visit: (f: Fiber) => boolean | void, budget = 50_000): number {
  if (!root) return 0;
  let n = 0;
  const stack: Fiber[] = [root];
  while (stack.length && n < budget) {
    const f = stack.pop()!;
    n++;
    let descend = true;
    try {
      descend = visit(f) !== false;
    } catch {
      descend = false;
    }
    if (f !== root) {
      const s = sibling(f);
      if (s) stack.push(s);
    }
    if (descend) {
      const c = child(f);
      if (c) stack.push(c);
    }
  }
  return n;
}

/** The function(s) a component fiber's type stands for: the type, and for wrappers their inner render. */
export function componentFunctions(type: unknown): unknown[] {
  const out: unknown[] = [];
  if (typeof type === "function") out.push(type);
  if (isBag(type)) {
    const inner = get(type, "type");
    if (typeof inner === "function") out.push(inner);
    if (isBag(inner) && typeof get(inner, "type") === "function") out.push(get(inner, "type"));
    const render = get(type, "render");
    if (typeof render === "function") out.push(render);
  }
  const proto = typeof type === "function" ? get(type, "prototype") : null;
  const pr = get(proto, "render");
  if (typeof pr === "function") out.push(pr);
  return out;
}

/** The context object a provider fiber provides (React 19: the type is the context; older: Provider with `_context`). */
export function providedContext(f: Fiber): unknown {
  const t = get(f, "type");
  if (!isBag(t)) return null;
  const tt = get(t, "$$typeof");
  if (tt === REACT_CONTEXT) return t;
  if (tt === REACT_PROVIDER) {
    const c = get(t, "_context");
    return isBag(c) ? c : null;
  }
  const c = get(t, "_context");
  if (isBag(c) && get(c, "$$typeof") === REACT_CONTEXT) return c;
  return null;
}

/** Context providers above `f` (innermost first), each context once, at most `max` fibers up. */
export function providersAbove(f: Fiber | null, max = 400): { context: unknown; value: unknown }[] {
  const seen = new Set<unknown>();
  const out: { context: unknown; value: unknown }[] = [];
  for (const x of ancestors(f, max)) {
    const ctx = providedContext(x);
    if (!ctx || seen.has(ctx)) continue;
    const props = get(x, "memoizedProps");
    if (!isBag(props) || !hasOwn(props, "value")) continue;
    seen.add(ctx);
    out.push({ context: ctx, value: get(props, "value") });
  }
  return out;
}

/** Own keys of a fiber's memoizedProps (an empty list when they are not an object). */
export function propKeys(f: Fiber): string[] {
  const p = get(f, "memoizedProps");
  return isBag(p) ? keys(p) : [];
}
