// SPDX-License-Identifier: MIT
/** A stub of the runtime's bridge (SPEC §5.2) that records broker calls and pushed trees, and the §6 schema check. */
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

/** Timers set so far: setTimeout and setImmediate are wrapped before React's scheduler captures them, when this module is imported first. */
export const timers = { count: 0 };
for (const k of ["setTimeout", "setImmediate"]) {
  const real = (globalThis as any)[k];
  (globalThis as any)[k] = (...args: unknown[]) => (timers.count++, real(...args));
}

export const host = {
  calls: [] as { method: string; params: any }[],
  pushes: [] as { surface: string; id: string; tree: any; inst?: number }[],
  /** Broker answers by method; a missing one rejects with EINVAL, as hostd does for an unknown method. */
  answers: {} as Record<string, (params: any) => unknown>,
  invoke: (_method: string, _params: unknown): unknown => undefined,
  reset() {
    this.calls.length = 0;
    this.pushes.length = 0;
  },
};

(globalThis as any).__bathys = {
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
    host.pushes.push({ surface, id, tree: JSON.parse(JSON.stringify(tree)), inst });
  },
  log() {},
};

const repo = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const Ajv = createRequire(import.meta.url)("ajv/dist/2020").default;
const schema = JSON.parse(readFileSync(join(repo, "schemas", "ui-tree.schema.json"), "utf8"));
const check = new Ajv({ allErrors: true, strict: false, unicodeRegExp: true }).compile(schema);

/** The tree as it goes on the wire, checked against schemas/ui-tree.schema.json. */
export function valid(tree: unknown): any {
  const wire = JSON.parse(JSON.stringify(tree));
  assert.ok(check(wire), `${JSON.stringify(check.errors)}\n${JSON.stringify(wire)}`);
  return wire;
}

/** Lets the microtasks of the current turn (React's updates) run. */
export const turn = () => new Promise((done) => setTimeout(done, 0));
