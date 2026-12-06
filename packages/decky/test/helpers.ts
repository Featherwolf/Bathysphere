// SPDX-License-Identifier: MIT
/** A stub of the runtime's bridge (SPEC §5.2) that records broker calls and pushed trees, and hostd's §6 check. */
import { validateWireTree } from "../../sdk/src/ui/validate.js";

/** Timers set so far: setTimeout and setImmediate are wrapped before React's scheduler captures them, when this module is imported first. */
export const timers = { count: 0 };
for (const k of ["setTimeout", "setImmediate"]) {
  const real = (globalThis as any)[k];
  (globalThis as any)[k] = (...args: unknown[]) => (timers.count++, real(...args));
}

export const host = {
  calls: [] as { method: string; params: any }[],
  pushes: [] as { surface: string; id: string; tree: any; inst?: number }[],
  /** Broker answers by method; a missing one rejects with EINVAL, as hostd does for an unknown method. Nothing is stored. */
  answers: { "storage.keys": () => [] } as Record<string, (params: any) => unknown>,
  invoke: (_method: string, _params: unknown): unknown => undefined,
  reset() {
    this.calls.length = 0;
    this.pushes.length = 0;
  },
};

// The runtime has no navigator (Node 21 and later have one the globals module could not replace).
delete (globalThis as any).navigator;
(globalThis as any).__bathys = {
  locale: "pt-BR",
  manifest: {
    id: "io.github.tester.decky",
    name: "Decky Test",
    permissions: ["storage"],
    contributes: { quickAccessTabs: [{ id: "main", title: "Test" }], routes: [{ id: "page", title: "Page", path: "/decky-test/page" }] },
  },
  async call(method: string, params: any) {
    host.calls.push({ method, params });
    const answer = host.answers[method];
    if (!answer) throw Object.assign(new Error(`${method}: no answer`), { code: "EINVAL" });
    return answer(params);
  },
  onInvoke(handler: (method: string, params: unknown) => unknown) {
    host.invoke = handler;
  },
  pushTree(surface: string, id: string, tree: unknown, inst?: number) {
    const json = JSON.stringify(tree);
    // As the runtime does for a line over 1 MiB (§5.2).
    if (json.length > 1 << 20) throw Object.assign(new RangeError("__bathys.pushTree: the tree is over 1 MiB"), { code: "EINVAL" });
    host.pushes.push({ surface, id, tree: JSON.parse(json), inst });
  },
  log() {},
};

/** The tree as it goes on the wire, checked as hostd checks it (every §6 rule: the SDK's validateWireTree). */
export function valid(tree: unknown): any {
  const wire = JSON.parse(JSON.stringify(tree));
  validateWireTree(wire);
  return wire;
}

/** Lets the microtasks of the current turn (React's updates) run. */
export const turn = () => new Promise((done) => setTimeout(done, 0));
