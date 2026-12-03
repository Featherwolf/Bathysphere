// SPDX-License-Identifier: GPL-2.0-or-later
/** HostClient (src/api/client.ts) with a fake socket and manual timers. */
import assert from "node:assert/strict";
import { describe, test } from "node:test";
import type { ClientClass } from "../../src/api/access.js";
import { BACKOFF_MS, HostClient, HostError, type ClientDeps, type ConnState, type SocketLike } from "../../src/api/client.js";

class FakeSocket implements SocketLike {
  readyState = 0;
  onopen: ((ev: unknown) => void) | null = null;
  onclose: ((ev: { code: number; reason: string }) => void) | null = null;
  onerror: ((ev: unknown) => void) | null = null;
  onmessage: ((ev: { data: unknown }) => void) | null = null;
  sent: Record<string, unknown>[] = [];
  closed = false;
  send(data: string): void {
    if (this.readyState !== 1) throw new Error("not open");
    this.sent.push(JSON.parse(data) as Record<string, unknown>);
  }
  close(): void {
    this.closed = true;
    this.readyState = 3;
    this.onclose?.({ code: 1000, reason: "" });
  }
  // test side
  open(): void {
    this.readyState = 1;
    this.onopen?.({});
  }
  fail(): void {
    this.readyState = 3;
    this.onerror?.({});
    this.onclose?.({ code: 1006, reason: "" });
  }
  reply(id: unknown, v: unknown): void {
    this.onmessage?.({ data: JSON.stringify({ id, ok: true, v }) });
  }
  error(id: unknown, code: string, message = code): void {
    this.onmessage?.({ data: JSON.stringify({ id, ok: false, e: { code, message } }) });
  }
  push(ev: string, p: unknown): void {
    this.onmessage?.({ data: JSON.stringify({ ev, p }) });
  }
  last(): Record<string, unknown> {
    return this.sent.at(-1)!;
  }
}

class Clock {
  t = 1_000_000;
  timers: { at: number; fn: () => void; id: number }[] = [];
  private n = 0;
  set = (fn: () => void, ms: number): unknown => {
    const id = ++this.n;
    this.timers.push({ at: this.t + ms, fn, id });
    return id;
  };
  clear = (id: unknown): void => {
    this.timers = this.timers.filter((x) => x.id !== id);
  };
  advance(ms: number): void {
    const end = this.t + ms;
    for (;;) {
      this.timers.sort((a, b) => a.at - b.at);
      const next = this.timers[0];
      if (!next || next.at > end) break;
      this.timers.shift();
      this.t = next.at;
      next.fn();
    }
    this.t = end;
  }
}

function setup(opts: { cls?: ClientClass; probe?: (bearer: string) => Promise<number>; bearer?: string | null } = {}) {
  const clock = new Clock();
  const sockets: FakeSocket[] = [];
  const opened: { url: string; protocols: string[] }[] = [];
  const probes: string[] = [];
  const states: ConnState[] = [];
  const deps: ClientDeps = {
    wsUrl: "ws://127.0.0.1:33771/api/ws",
    openSocket: (url, protocols) => {
      opened.push({ url, protocols });
      const s = new FakeSocket();
      sockets.push(s);
      return s;
    },
    checkToken: async (b) => {
      probes.push(b);
      return opts.probe ? opts.probe(b) : 200;
    },
    bearer: () => (opts.bearer === undefined ? "a".repeat(64) : opts.bearer),
    cls: () => opts.cls ?? "local",
    version: "test",
    setTimeout: clock.set,
    clearTimeout: clock.clear,
    now: () => clock.t,
    random: () => 0.5,
  };
  const c = new HostClient(deps);
  c.onState((s) => states.push(s));
  return { c, clock, sockets, opened, probes, states, sock: () => sockets.at(-1)! };
}

const flush = () => new Promise((r) => setImmediate(r));

async function openSession(t: ReturnType<typeof setup>): Promise<void> {
  t.c.start();
  t.sock().open();
  const hello = t.sock().last();
  assert.equal(hello["op"], "hello");
  assert.deepEqual(hello["p"], { client: "web", version: "test" });
  t.sock().reply(hello["id"], { hostVersion: "1.0.0", api: "1.1.0", trusted: false });
  await flush();
  assert.equal(t.c.current.kind, "open");
}

describe("HostClient", () => {
  test("the socket offers the token as a subprotocol next to bathysphere.v1, never in the URL (§8.1)", async () => {
    const t = setup();
    await openSession(t);
    assert.deepEqual(t.opened, [{ url: "ws://127.0.0.1:33771/api/ws", protocols: ["bathysphere.v1", `bathysphere.token.${"a".repeat(64)}`] }]);
    // An unpaired phone has no token: the API subprotocol only.
    const u = setup({ cls: "unpaired", bearer: null });
    u.c.start();
    assert.deepEqual(u.opened.map((o) => o.protocols), [["bathysphere.v1"]]);
  });

  test("a loopback page without a token is unauthorized at once and opens no socket", () => {
    const t = setup({ bearer: null });
    t.c.start();
    assert.equal(t.c.current.kind, "unauthorized");
    assert.equal((t.c.current as { noToken?: boolean }).noToken, true);
    assert.equal(t.sockets.length, 0);
    t.clock.advance(60_000);
    assert.equal(t.sockets.length, 0);
  });

  test("hello opens a session; responses match requests by id; ids are integers from 1", async () => {
    const t = setup();
    await openSession(t);
    assert.equal(t.sock().sent[0]!["id"], 1);
    const a = t.c.call("plugins.list");
    const b = t.c.call("health");
    const [ra, rb] = t.sock().sent.slice(1);
    assert.equal(ra!["id"], 2);
    assert.equal(rb!["id"], 3);
    assert.deepEqual(rb!["p"], {});
    t.sock().reply(3, { safeMode: false });
    t.sock().reply(2, []);
    assert.deepEqual(await a, []);
    assert.deepEqual(await b, { safeMode: false });
  });

  test("hostd errors reject with their code; late replies after a timeout are ignored", async () => {
    const t = setup();
    await openSession(t);
    const p = t.c.call("plugin.enable", { id: "x.y.z" });
    t.sock().error(t.sock().last()["id"], "ENOENT", "no plugin");
    await assert.rejects(p, (e: HostError) => e.code === "ENOENT" && e.message === "no plugin" && !e.local);
    const q = t.c.call("health", {}, { timeoutMs: 1000 });
    const id = t.sock().last()["id"];
    t.clock.advance(1001);
    await assert.rejects(q, (e: HostError) => e.code === "ETIMEDOUT");
    t.sock().reply(id, {}); // no crash, nothing resolves twice
  });

  test("ops this client may not use are refused locally and never sent", async () => {
    const t = setup();
    await openSession(t);
    const n = t.sock().sent.length;
    for (const [op, p] of [
      ["consent.answer", { consentId: "c", accept: true }],
      ["consent.pending", {}],
      ["safemode.set", { on: true }],
      ["steam.restart", {}],
      ["remote.pair.start", {}],
      ["plugin.rollback", { id: "a.b.c" }],
      ["install.start", { source: "file", path: "/tmp/x.bpk" }],
      ["settings.set", { key: "layers.l2", value: true }],
      ["settings.set", { key: "catalogUrl", value: null }],
      ["remote.pair.complete", { code: "123456", deviceName: "x" }],
      ["no.such.op", {}],
    ] as const) {
      await assert.rejects(t.c.call(op, p as Record<string, unknown>), (e: HostError) => e.local && e.code === "EPERM", op);
    }
    assert.equal(t.sock().sent.length, n, "nothing was sent");
    // What a local web client may do is sent.
    void t.c.call("settings.set", { key: "autoUpdate", value: false });
    void t.c.call("install.start", { source: "catalog", id: "a.b.c" });
    assert.equal(t.sock().sent.length, n + 2);
  });

  test("a paired phone may not install, enable, uninstall, update, change settings or list devices", async () => {
    const t = setup({ cls: "remote" });
    await openSession(t);
    for (const op of ["install.start", "plugin.enable", "plugin.uninstall", "update.apply", "settings.set", "remote.devices"]) {
      await assert.rejects(t.c.call(op, op === "install.start" ? { source: "catalog", id: "a.b.c" } : { id: "a.b.c", key: "autoUpdate", value: true }), (e: HostError) => e.local, op);
    }
    void t.c.call("plugin.disable", { id: "a.b.c" });
    assert.equal(t.sock().last()["op"], "plugin.disable");
  });

  test("pushes reach listeners; trusted-only pushes never do", async () => {
    const t = setup();
    await openSession(t);
    const got: string[] = [];
    t.c.on("toast", (p) => got.push(`toast:${String(p["title"])}`));
    t.c.on("consent.request", () => got.push("consent"));
    t.c.on("doctor.progress", () => got.push("doctor"));
    t.c.on("*", (p) => got.push(`*:${String(p["ev"])}`));
    t.sock().push("toast", { plugin: "a.b.c", pluginName: "A", title: "Hi" });
    t.sock().push("consent.request", { consentId: "x" });
    t.sock().push("doctor.progress", { runId: "r", id: "x", status: "pass" });
    t.sock().push("plugins.changed", []); // p must be an object: ignored
    t.sock().onmessage?.({ data: "not json" });
    assert.deepEqual(got, ["toast:Hi", "*:toast"]);
  });

  test("a dropped session fails pending calls, backs off and reconnects with a new hello", async () => {
    const t = setup();
    await openSession(t);
    const p = t.c.call("health");
    t.sock().fail();
    await assert.rejects(p, (e: HostError) => e.code === "EDISCONNECTED");
    assert.equal(t.c.current.kind, "waiting");
    await assert.rejects(t.c.call("health"), (e: HostError) => e.code === "EDISCONNECTED");
    assert.equal(t.sockets.length, 1);
    t.clock.advance(BACKOFF_MS[0]! - 1);
    assert.equal(t.sockets.length, 1, "waits the first backoff");
    t.clock.advance(1);
    assert.equal(t.sockets.length, 2);
    t.sock().open();
    assert.equal(t.sock().last()["op"], "hello");
    t.sock().reply(t.sock().last()["id"], { hostVersion: "1", api: "1.1.0", trusted: false });
    await flush();
    const open = t.states.filter((s) => s.kind === "open") as Extract<ConnState, { kind: "open" }>[];
    assert.deepEqual(open.map((s) => s.session), [1, 2]);
    assert.deepEqual(t.probes, [], "an opened socket that drops needs no auth check");
  });

  test("hostd down: the backoff grows (500 ms … 15 s) and resets after a session", async () => {
    const t = setup({ probe: () => Promise.reject(new Error("ECONNREFUSED")) });
    t.c.start();
    const delays: number[] = [];
    for (let i = 0; i < 8; i++) {
      t.sock().fail();
      await flush();
      const s = t.c.current;
      assert.equal(s.kind, "waiting");
      delays.push((s as { retryAt: number }).retryAt - t.clock.t);
      t.clock.advance(delays.at(-1)!);
    }
    assert.deepEqual(delays, [500, 1000, 2000, 4000, 8000, 15000, 15000, 15000]);
  });

  test("a socket refused before it opens checks the stored token (Bearer on GET /), then retries", async () => {
    const t = setup();
    t.c.start();
    t.sock().fail();
    await flush();
    assert.deepEqual(t.probes, ["a".repeat(64)]);
    assert.equal(t.c.current.kind, "waiting");
    t.clock.advance(BACKOFF_MS[0]!);
    assert.equal(t.sockets.length, 2);
    assert.deepEqual(t.opened[1]!.protocols, ["bathysphere.v1", `bathysphere.token.${"a".repeat(64)}`], "the retry offers the token again");
  });

  test("an unpaired phone whose socket fails has no token to check: it only retries", async () => {
    const t = setup({ cls: "unpaired", bearer: null });
    t.c.start();
    t.sock().fail();
    await flush();
    assert.deepEqual(t.probes, []);
    assert.equal(t.c.current.kind, "waiting");
  });

  test("a token hostd refuses (403) stops the client: unauthorized, no more attempts", async () => {
    const t = setup({ probe: async () => 403 });
    t.c.start();
    t.sock().fail();
    await flush();
    assert.equal(t.c.current.kind, "unauthorized");
    t.clock.advance(60_000);
    assert.equal(t.sockets.length, 1);
    t.c.retryNow();
    assert.equal(t.sockets.length, 2, "only on request");
  });

  test("unpaired (LAN): no hello, only remote.pair.complete", async () => {
    const t = setup({ cls: "unpaired" });
    t.c.start();
    t.sock().open();
    assert.equal(t.c.current.kind, "pairing");
    assert.deepEqual(t.sock().sent, []);
    await assert.rejects(t.c.call("plugins.list"), (e: HostError) => e.local);
    const p = t.c.call("remote.pair.complete", { code: "012345", deviceName: "Phone" });
    assert.deepEqual(t.sock().last(), { id: 1, op: "remote.pair.complete", p: { code: "012345", deviceName: "Phone" } });
    t.sock().reply(1, { deviceId: "d", token: "t".repeat(64) });
    assert.deepEqual(await p, { deviceId: "d", token: "t".repeat(64) });
  });

  test("a hello refused with EPERM (a device token hostd dropped) is unauthorized", async () => {
    const t = setup({ cls: "remote" });
    t.c.start();
    t.sock().open();
    t.sock().error(t.sock().last()["id"], "EPERM", "`hello` needs a paired device or a local client");
    await flush();
    assert.equal(t.c.current.kind, "unauthorized");
    t.clock.advance(60_000);
    assert.equal(t.sockets.length, 1);
  });

  test("stop closes the socket and rejects pending calls", async () => {
    const t = setup();
    await openSession(t);
    const p = t.c.call("health");
    t.c.stop();
    await assert.rejects(p, (e: HostError) => e.code === "EDISCONNECTED");
    assert.equal(t.sock().closed, true);
    assert.equal(t.c.current.kind, "stopped");
    t.clock.advance(60_000);
    assert.equal(t.sockets.length, 1);
  });

  test("probe: a liveness request that times out drops the socket", async () => {
    const t = setup();
    await openSession(t);
    const alive = t.c.probe(5000);
    t.clock.advance(5001);
    assert.equal(await alive, false);
    assert.equal(t.sock().closed, true);
  });
});
