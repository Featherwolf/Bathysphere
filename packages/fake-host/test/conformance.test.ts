// SPDX-License-Identifier: MIT
// The SDK's conformance plugin (packages/sdk/scripts/fixtures/sdk-sample.tsx) through both
// sandboxes, replaying packages/sdk/scripts/gen-fixtures.mjs against the fake host:
//
// * every tree it renders must equal the SDK's Node-rendered fixture in
//   schemas/fixtures/ui-trees/sdk-generated/ (handler ids included: same render order);
// * a ui.event must push the re-rendered tree the SDK pushed;
// * exerciseHost() (every host.* wrapper) answered from schemas/fixtures/broker/results.json
//   must make exactly the calls of schemas/fixtures/broker/sdk-calls.json, every one accepted
//   by the fake broker's checks;
// * the native runtime and the vm sandbox must be observably identical: trees, pushes, calls
//   and outcomes, invoke replies, plugin logs.
import assert from "node:assert/strict";
import { join } from "node:path";
import { describe, test } from "node:test";
import { FakeHost, type Mode } from "@bathysphere/fake-host";
import { MANIFEST, RENDERS } from "../../sdk/scripts/fixtures/sdk-sample.js";
import { fixturesDir, MODES, NATIVE_SKIP, pkg, readJson } from "./helpers.js";

const ENTRY = join(pkg, "test", "fixtures", "conformance-plugin.ts");
const results = readJson(fixturesDir, "broker", "results.json").results as Record<string, unknown>;
const fallback = readJson(pkg, "..", "sdk", "scripts", "fixtures", "results-fallback.json").results as Record<string, unknown>;
const expectedCalls = readJson(fixturesDir, "broker", "sdk-calls.json").calls as Array<{ m: string; p: unknown }>;
const treesDir = join(fixturesDir, "ui-trees", "sdk-generated");

function findByKey(node: any, key: string): any {
  if (node && typeof node === "object") {
    if (node.key === key) return node;
    for (const c of node.children ?? []) {
      const f = findByKey(c, key);
      if (f) return f;
    }
  }
  return undefined;
}

interface Observed {
  trees: Record<string, unknown>;
  pushed: unknown;
  calls: Array<{ m: string; p: unknown; ok: boolean | undefined; code?: string }>;
  exercise: unknown;
  invokes: Array<{ method: string; outcome: unknown }>;
  pushes: Array<{ surface: string; id: string; inst?: number; tree: unknown; delivered: boolean }>;
  logs: string[];
  problems: string[];
}

async function run(mode: Mode): Promise<Observed> {
  const host = await FakeHost.start({
    entry: ENTRY,
    manifest: MANIFEST,
    mode,
    rateLimits: false,
    fixtures: { responders: { ...fallback, ...results } },
  });
  try {
    assert.equal(host.mode, mode);
    const trees: Record<string, unknown> = {};
    for (const [name, surface, id, inst, ctx] of RENDERS) {
      const s = await host.render(surface, id, ctx);
      assert.equal(s.inst, inst, `${name}: instance numbers follow the render order`);
      assert.equal(s.errorCard, undefined, `${name}: the host accepts the tree`);
      trees[name] = s.tree;
    }
    // A UI event re-renders open surfaces (autoRefresh) with fresh handler ids.
    const qam = host.surface("quickAccessTab", "performance")!;
    const tabs = findByKey(qam.tree, "tabs");
    const before = host.pushes.length;
    await host.change(tabs.onChange, "gpu");
    const pushed = host.pushes.slice(before).find((p) => p.surface === "quickAccessTab" && p.id === "performance")?.tree;

    const phaseA = host.surface("panel", "phase-a")!;
    const callsBefore = host.calls.length;
    const exercise = await host.invoke("test.exerciseHost", { parent: { surface: "panel", id: "phase-a", inst: phaseA.inst } });
    const calls = host.calls.slice(callsBefore).map((c) => ({ m: c.method, p: c.params, ok: c.ok, ...(c.error ? { code: c.error.code } : {}) }));
    await host.settle();
    return {
      trees,
      pushed,
      calls,
      exercise,
      invokes: host.invokes.map((i) => ({ method: i.method, outcome: i.outcome })),
      pushes: host.pushes.map(({ surface, id, inst, tree, delivered }) => ({ surface, id, ...(inst !== undefined ? { inst } : {}), tree, delivered })),
      logs: host.pluginLogs().map((l) => `${l.level}: ${l.msg}`),
      problems: host.problems.map((p) => `${p.kind}: ${p.message}`),
    };
  } finally {
    await host.stop();
  }
}

const observed = new Map<Mode, Promise<Observed>>();
const get = (mode: Mode): Promise<Observed> => {
  if (!observed.has(mode)) observed.set(mode, run(mode));
  return observed.get(mode)!;
};

for (const mode of MODES) {
  describe(`SDK conformance plugin, ${mode} mode`, () => {
    test("renders every tree exactly as the SDK did under Node (schemas/fixtures/ui-trees/sdk-generated)", async () => {
      const o = await get(mode);
      for (const [name] of RENDERS) {
        assert.deepEqual(o.trees[name], readJson(treesDir, `${name}.json`), name);
      }
    });

    test("a ui.event pushes the re-rendered tree the SDK pushed", async () => {
      const o = await get(mode);
      assert.deepEqual(o.pushed, readJson(treesDir, "quick-access-tab-after-tab-change.json"));
    });

    test("exerciseHost makes exactly the calls of sdk-calls.json, and the fake broker accepts every one", async () => {
      const o = await get(mode);
      assert.deepEqual(o.exercise, { done: true });
      assert.deepEqual(
        o.calls.map((c) => ({ m: c.m, p: c.p })),
        expectedCalls.map((c) => ({ m: c.m, p: c.p })),
      );
      const refused = o.calls.filter((c) => c.ok !== true);
      assert.deepEqual(refused, [], "every SDK call passes the method, permission, layer and params checks");
      const modal = o.calls.find((c) => c.m === "ui.modal.open")!;
      assert.deepEqual((modal.p as { tree: unknown }).tree, readJson(treesDir, "modal.json"));
    });

    test("no protocol problems, no dropped trees, no plugin warnings", async () => {
      const o = await get(mode);
      assert.deepEqual(o.problems, []);
      assert.deepEqual(o.logs.filter((l) => !l.startsWith("debug")), []);
    });
  });
}

describe("native and vm modes are observably identical", { skip: NATIVE_SKIP }, () => {
  test("trees, pushes, calls with outcomes, invoke replies and plugin logs", async () => {
    const [vm, native] = await Promise.all([get("vm"), get("native")]);
    assert.deepEqual(native.trees, vm.trees);
    assert.deepEqual(native.pushes, vm.pushes);
    assert.deepEqual(native.calls, vm.calls);
    assert.deepEqual(native.invokes, vm.invokes);
    assert.deepEqual(native.logs, vm.logs);
    assert.deepEqual(native.problems, vm.problems);
  });
});
