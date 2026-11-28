// SPDX-License-Identifier: GPL-2.0-or-later
// The §5.3 serialisation rules for steam.call and steam.store.get results.
import assert from "node:assert/strict";
import { test } from "node:test";
import { ShimError } from "../src/errors";
import { neverKey } from "../src/lists";
import { isMobxObservable, serialize, type SerializeOptions } from "../src/serialize";
import { markObservable, observableField } from "./fake-steam";

function opts(over: Partial<SerializeOptions> = {}): SerializeOptions {
  return { now: () => 0, yieldNow: () => new Promise((r) => setImmediate(r)), alive: () => true, dropKey: neverKey, ...over };
}
const ser = async (v: unknown, o: Partial<SerializeOptions> = {}): Promise<unknown> => JSON.parse(await serialize(v, opts(o)));

async function code(p: Promise<unknown>): Promise<string> {
  try {
    await p;
  } catch (e) {
    assert.ok(e instanceof ShimError, String(e));
    return e.code;
  }
  return "ok";
}

test("primitives, undefined and functions", async () => {
  assert.equal(await ser(undefined), null);
  assert.equal(await ser(null), null);
  assert.equal(await ser(3.5), 3.5);
  assert.equal(await ser(NaN), null);
  assert.equal(await ser(Infinity), null);
  assert.equal(await ser(true), true);
  assert.equal(await ser("x"), "x");
  assert.equal(await ser(12345678901234567890n), "12345678901234567890");
  assert.equal(await ser(() => 1), null);
  assert.equal(await ser(Symbol("s")), null);
  assert.deepEqual(await ser({ a: undefined, f: () => 1, n: 1 }), { f: null, n: 1 });
  assert.deepEqual(await ser([undefined, () => 1, 2]), [null, null, 2]);
});

test("own properties only: no prototype chain, no toJSON", async () => {
  class C {
    own = 1;
    get proto(): string {
      return "ran";
    }
    toJSON(): string {
      return "toJSON ran";
    }
  }
  const o = Object.create({ inherited: 1 }) as Record<string, unknown>;
  o.mine = 2;
  assert.deepEqual(await ser(new C()), { own: 1 });
  assert.deepEqual(await ser(o), { mine: 2 });
});

test("accessors run only on MobX observables", async () => {
  let ran = 0;
  const plain = {};
  Object.defineProperty(plain, "x", { get: () => (ran++, 1), enumerable: true });
  assert.deepEqual(await ser(plain), { x: null });
  assert.equal(ran, 0);
  const obs = markObservable({});
  observableField(obs, "x", () => (ran++, 7));
  assert.ok(isMobxObservable(obs));
  assert.deepEqual(await ser(obs), { x: 7 });
  assert.equal(ran, 1);
  const throws = markObservable({});
  observableField(throws, "x", () => {
    throw new Error("boom");
  });
  assert.deepEqual(await ser(throws), { x: null });
});

test("never-list keys are left out, case-insensitively, at every depth", async () => {
  const v = { appid: 1, strToken: "t", deep: { AuthSessionId: 2, ok: { m_strPASSWORD: 3, keep: [{ email: "e", name: "n" }] } }, strLaunchOptions: "-x" };
  assert.deepEqual(await ser(v), { appid: 1, deep: { ok: { keep: [{ name: "n" }] } } });
});

test("depth ≤ 8 and cycles become null", async () => {
  const deep: Record<string, unknown> = {};
  let cur = deep;
  for (let i = 0; i < 12; i++) {
    const next: Record<string, unknown> = {};
    cur.c = next;
    cur = next;
  }
  const out = (await ser(deep)) as Record<string, unknown>;
  let d = 0;
  let x: unknown = out;
  while (x !== null && typeof x === "object") {
    d++;
    x = (x as Record<string, unknown>).c;
  }
  assert.equal(d, 8, "eight containers deep");
  assert.equal(x, null);
  const cyc: Record<string, unknown> = { a: 1 };
  cyc.self = cyc;
  cyc.list = [cyc, 2];
  assert.deepEqual(await ser(cyc), { a: 1, self: null, list: [null, 2] });
  const shared = { s: 1 };
  assert.deepEqual(await ser({ x: shared, y: shared }), { x: { s: 1 }, y: { s: 1 } }, "a shared, non-cyclic object is written twice");
});

test("Maps, Sets and Dates", async () => {
  assert.deepEqual(await ser(new Map<unknown, unknown>([[1, { a: 1 }], ["k", 2]])), [[1, { a: 1 }], ["k", 2]]);
  assert.deepEqual(await ser(new Set([3, 4])), [3, 4]);
  assert.equal(await ser(new Date(1764000000000)), 1764000000000);
  // A fake "Map" with a Map tag but no Map internals is a plain object.
  const fakeMap = { [Symbol.toStringTag]: "Map", size: 1, data: 1 };
  assert.deepEqual(await ser(fakeMap), { size: 1, data: 1 });
});

test("lone surrogates become U+FFFD", async () => {
  const text = await serialize({ ["k\udc00"]: "a\ud800b", ok: "😀" }, opts());
  assert.ok(!/\\ud[89ab]/i.test(text), text);
  assert.deepEqual(JSON.parse(text), { "k�": "a�b", ok: "😀" });
});

test("EQUOTA past 256 KiB or 20,000 values", async () => {
  assert.equal(await code(serialize("x".repeat(300 * 1024), opts())), "EQUOTA");
  assert.equal(await code(serialize(Array.from({ length: 30_000 }, () => 1), opts())), "EQUOTA");
  assert.equal(await code(serialize(Array.from({ length: 5000 }, () => "y".repeat(60)), opts())), "EQUOTA");
  assert.equal(await code(serialize(new Map(Array.from({ length: 25_000 }, (_, i) => [i, i])), opts())), "EQUOTA");
  // Just under both limits passes.
  assert.equal((await ser(Array.from({ length: 19_000 }, () => 1)) as unknown[]).length, 19_000);
  // UTF-8 bytes count, not UTF-16 units: 100,000 three-byte characters are ~300 KB.
  assert.equal(await code(serialize("€".repeat(100_000), opts())), "EQUOTA");
});

test("serialises in slices, yields between them, stops when the shim stops", async () => {
  let t = 0;
  let yields = 0;
  const big = Array.from({ length: 2000 }, (_, i) => ({ i }));
  const text = await serialize(big, opts({ now: () => (t += 1), sliceMs: 5, yieldNow: async () => void yields++ }));
  assert.equal((JSON.parse(text) as unknown[]).length, 2000);
  assert.ok(yields > 5, `${yields} yields`);
  let alive = true;
  const p = serialize(big, opts({ now: () => (t += 1), sliceMs: 5, alive: () => alive, yieldNow: async () => void (alive = false) }));
  assert.equal(await code(p), "EINTERNAL");
});

test("hostile objects: throwing traps and getters read as null", async () => {
  const revoked = Proxy.revocable({}, {});
  revoked.revoke();
  const trap = new Proxy({}, { ownKeys: () => { throw new Error("no"); } });
  const desc = new Proxy({ a: 1 }, { getOwnPropertyDescriptor: () => { throw new Error("no"); } });
  assert.deepEqual(await ser({ r: revoked.proxy, t: trap, d: desc }), { r: null, t: {}, d: { a: null } });
});
