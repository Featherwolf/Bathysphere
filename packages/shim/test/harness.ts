// SPDX-License-Identifier: GPL-2.0-or-later
// Unit-test harness: a fake global object with the fake Steam installed, the binding recording
// every payload, a manual clock, and helpers to talk to the shim like hostd does.
import { startShim, type Handler, type ShimEnv } from "../src/shim";
import { FakeClock } from "./clock";
import { FakeSteam, type FakeOptions } from "./fake-steam";

export type Root = EventTarget & Record<string, unknown>;

export interface Msg {
  nonce: string;
  id?: number;
  op: string;
  p: Record<string, unknown> & { id?: number; ok?: boolean; v?: unknown; e?: { code: string; message: string } };
}

let seq = 0;
export function binding(): string {
  seq++;
  return `b${seq.toString(16).padStart(32, "0")}`;
}
export function nonce(c = "a"): string {
  return c.repeat(64);
}

export interface Rig {
  clock: FakeClock;
  fake: FakeSteam;
  root: Root;
  env: ShimEnv;
  sent: string[];
  binding: string;
  nonce: string;
  handler: Handler;
  msgs(): Msg[];
  events(name?: string): Msg[];
  push(ev: string, p: unknown): void;
  /** Push and wait for the shim.result with p.id. */
  ask(ev: string, p: { id: number } & Record<string, unknown>): Promise<Msg["p"]>;
  /**
   * Start another injection on the same page as hostd does: stop the instance of the previous
   * injection through its handler, add the binding, evaluate. `addBinding: false` evaluates only
   * (a double run, nothing stopped); `stop: false` skips the stop (hostd lost the old handler).
   */
  inject(b?: string, n?: string, o?: { addBinding?: boolean; stop?: boolean }): { handler: Handler; binding: string; nonce: string };
}

export function makeRoot(): Root {
  const root = new EventTarget() as Root;
  root.location = { pathname: "/routes/library/home" };
  root.navigation = new EventTarget();
  return root;
}

export async function until(pred: () => boolean, rounds = 400): Promise<void> {
  for (let i = 0; i < rounds && !pred(); i++) await new Promise<void>((r) => setImmediate(r));
}

export function rig(opt: Partial<FakeOptions> & { binding?: string; nonce?: string; noBinding?: boolean; root?: Root } = {}): Rig {
  const clock = new FakeClock();
  const fake = new FakeSteam({ timers: clock, ...opt });
  const root = opt.root ?? makeRoot();
  fake.install(root);
  const sent: string[] = [];
  const env: ShimEnv = {
    root,
    setTimeout: clock.setTimeout,
    clearTimeout: clock.clearTimeout,
    setInterval: clock.setInterval,
    clearInterval: clock.clearInterval,
    now: clock.now,
    yieldNow: () => new Promise<void>((r) => setImmediate(r)),
  };
  const install = (b: string): void => {
    root[b] = (s: string) => {
      sent.push(s);
    };
  };
  const b = opt.binding ?? binding();
  const n = opt.nonce ?? nonce();
  if (!opt.noBinding) install(b);
  const handler = startShim(b, n, env);
  // The handler hostd holds: the last one an injection gave it.
  let held = handler;
  const msgs = (): Msg[] => sent.map((s) => JSON.parse(s) as Msg);
  const r: Rig = {
    clock,
    fake,
    root,
    env,
    sent,
    binding: b,
    nonce: n,
    handler,
    msgs,
    events: (name) => msgs().filter((m) => m.op === "shim.event" && (name === undefined || m.p.name === name)),
    push: (ev, p) => handler.receive(JSON.stringify({ ev, p })),
    async ask(ev, p) {
      const before = sent.length;
      r.push(ev, p);
      const find = () => msgs().slice(before).find((m) => m.op === "shim.result" && m.p.id === p.id);
      await until(() => find() !== undefined);
      const m = find();
      if (m === undefined) throw new Error(`no shim.result for ${ev} ${p.id}`);
      return m.p;
    },
    inject(b2 = binding(), n2 = nonce("c"), o = {}) {
      if (o.addBinding !== false && o.stop !== false) held.stop();
      if (o.addBinding !== false) install(b2);
      const h = startShim(b2, n2, env);
      if (o.addBinding !== false) held = h;
      return { handler: h, binding: b2, nonce: n2 };
    },
  };
  return r;
}
