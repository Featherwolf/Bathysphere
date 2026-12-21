// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// Steam's own React, as resolved from the pack (`core.react`, `core.reactDom` and, for the
// game-page slot's root, `core.reactDomClient`). shim-l3 never ships a second React: every
// element it renders is created with the React instance Steam renders with, so Steam's
// components (Focusable, DialogButton, TextField, ModalRoot) work inside it.
import { get, isBag } from "./util";

type AnyFn = (...a: unknown[]) => unknown;
export type El = unknown;

/** The views to draw again when what they show changes; `sent` counts the notices. */
export class Notices {
  sent = 0;
  readonly subs = new Set<() => void>();

  notify(): void {
    this.sent++;
    for (const f of [...this.subs]) f();
  }
}

/**
 * Draw the calling component again on each of `n`'s notices, one sent between its render and its
 * subscription included (a reply to a request the render made, for media say, can come first).
 */
export function useNotices(R: Pick<SteamReact, "hook">, n: Notices): void {
  const [, force] = R.hook<(i: number) => [number, (f: (k: number) => number) => void]>("useState")(0);
  const seen = n.sent;
  R.hook<(f: () => unknown, d: unknown[]) => void>("useLayoutEffect")(() => {
    const f = (): void => force((k) => k + 1);
    n.subs.add(f);
    if (n.sent !== seen) f();
    return () => void n.subs.delete(f);
  }, [n]);
}

export interface Root {
  render(el: El): void;
  unmount(): void;
}

export class SteamReact {
  readonly createElement: AnyFn;
  readonly Component: (new (props: unknown) => unknown) | null;

  constructor(
    readonly react: Record<string, unknown>,
    readonly reactDom: Record<string, unknown> | null,
    readonly reactDomClient: Record<string, unknown> | null,
  ) {
    this.createElement = get(react, "createElement") as AnyFn;
    const C = get(react, "Component");
    this.Component = typeof C === "function" ? (C as new (props: unknown) => unknown) : null;
  }

  static from(react: unknown, reactDom: unknown, client: unknown): SteamReact | null {
    if (!isBag(react) || typeof get(react, "createElement") !== "function") return null;
    for (const k of ["useState", "useEffect", "useRef"]) if (typeof get(react, k) !== "function") return null;
    return new SteamReact(react as Record<string, unknown>, isBag(reactDom) ? (reactDom as Record<string, unknown>) : null, isBag(client) ? (client as Record<string, unknown>) : null);
  }

  h(type: unknown, props?: Record<string, unknown> | null, ...children: El[]): El {
    return Reflect.apply(this.createElement, this.react, [type, props ?? null, ...children]);
  }

  hook<T extends (...a: never[]) => unknown>(name: "useState" | "useEffect" | "useLayoutEffect" | "useRef" | "useMemo" | "useCallback"): T {
    const f = get(this.react, name);
    if (typeof f === "function") return f as T;
    // useLayoutEffect falls back to useEffect (both exist in every React shim-l3 supports)
    return get(this.react, "useEffect") as T;
  }

  get Fragment(): unknown {
    return get(this.react, "Fragment");
  }

  /** Wrap `child` in providers of every context in `contexts` (innermost first in the list). */
  provide(contexts: { context: unknown; value: unknown }[], child: El): El {
    let out = child;
    for (const { context, value } of contexts) {
      const P = get(context, "Provider") ?? context;
      out = this.h(P, { value }, out);
    }
    return out;
  }

  /** `child` drawn into `container` from where it is in the tree (react-dom `createPortal`), or null. */
  portal(child: El, container: Element): El | null {
    const cp = get(this.reactDom, "createPortal");
    return typeof cp === "function" ? Reflect.apply(cp, this.reactDom, [child, container]) : null;
  }

  /** A React root on a host-owned container (react-dom/client `createRoot`), or null. */
  createRoot(container: Element): Root | null {
    const cr = get(this.reactDomClient, "createRoot");
    if (typeof cr !== "function") return null;
    try {
      const r = Reflect.apply(cr, this.reactDomClient, [container, { identifierPrefix: "bathysl3-" }]);
      if (!isBag(r) || typeof get(r, "render") !== "function" || typeof get(r, "unmount") !== "function") return null;
      return {
        render: (el) => void Reflect.apply(get(r, "render") as AnyFn, r, [el]),
        unmount: () => void Reflect.apply(get(r, "unmount") as AnyFn, r, []),
      };
    } catch {
      return null;
    }
  }
}
