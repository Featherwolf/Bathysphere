// SPDX-License-Identifier: MIT
// Shared test helpers: the modes to run, a probe plugin written against the bare bridge, and the
// repository's shared fixtures.
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { FakeHost, locateRuntime, type FakeHostOptions, type Fixtures, type Mode } from "@bathysphere/fake-host";
import type { Manifest } from "@bathysphere/sdk";

export const here = dirname(fileURLToPath(import.meta.url));
/** packages/fake-host */
export const pkg = join(here, "..");
export const repo = join(pkg, "..", "..");
export const fixturesDir = join(repo, "schemas", "fixtures");

export const RUNTIME = locateRuntime();
/** Both modes when the native runtime is built; vm only otherwise (the native tests are then skipped). */
export const MODES: Mode[] = RUNTIME ? ["vm", "native"] : ["vm"];
export const NATIVE_SKIP = RUNTIME ? false : "bathys-runtime is not built (cargo build -p bathys-runtime)";

export function readJson<T = any>(...parts: string[]): T {
  return JSON.parse(readFileSync(join(...parts), "utf8")) as T;
}

export function exists(...parts: string[]): boolean {
  return existsSync(join(...parts));
}

/**
 * A plugin written against `__bathys` directly. Invokes:
 *   test.call {m, p}        one broker call → {ok, v} | {ok: false, code, message}
 *   test.calls {calls}      several, in order, each settled before the next
 *   test.arm {calls}        the calls to make inside the next ui.event (a user action)
 *   render                  a panel with a button "Go" (h:1), a toggle (h:2) and a slider (h:3)
 *   ui.event                runs the armed calls and replies with their outcomes
 *   test.timers {n, ms}     sets n timeouts that log when they fire
 *   test.interval {ms, max} an interval that logs ticks and stops after max
 *   event                   records the event; test.events returns them
 */
export const PROBE = String.raw`
const t = {};
const outcome = (p) => p.then((v) => ({ ok: true, v }), (e) => ({ ok: false, code: e.code, message: e.message }));
let armed = [];
const events = [];
const surfaces = [];
t["test.call"] = ({ m, p }) => outcome(__bathys.call(m, p));
t["test.calls"] = async ({ calls }) => { const out = []; for (const c of calls) out.push(await outcome(__bathys.call(c.m, c.p))); return out; };
t["test.arm"] = ({ calls }) => { armed = calls; return {}; };
t["activate"] = () => ({});
t["deactivate"] = () => ({});
t["render"] = ({ surface, id, inst, ctx, format }) => {
  surfaces.push({ surface, id, inst, ctx, ...(format && { format }) });
  if (format) return { type: "elements", children: [{ key: "a", tag: "Foo", children: [{ key: "b", text: surface }] }] };
  return { type: "panel", title: surface + ":" + id + ":" + inst, children: [
    { type: "text", text: "ctx " + JSON.stringify(ctx) },
    { type: "button", label: "Go", onClick: "h:1" },
    { type: "toggle", label: "Fan", value: false, onChange: "h:2" },
    { type: "slider", label: "TDP", min: 3, max: 15, step: 1, value: 10, onChange: "h:3" },
  ] };
};
t["ui.event"] = async (p) => { const out = []; for (const c of armed) out.push(await outcome(__bathys.call(c.m, c.p))); armed = []; return { event: p, out }; };
t["surface.closed"] = (p) => { surfaces.push({ closed: p }); return {}; };
t["test.surfaces"] = () => surfaces;
t["event"] = (p) => { events.push(p); return {}; };
t["test.events"] = () => events;
t["settings.changed"] = (p) => { events.push({ settings: p }); return {}; };
t["command"] = (p) => { events.push({ command: p }); return {}; };
t["steam.callback"] = (p) => { events.push({ callback: p }); return {}; };
t["test.timers"] = ({ n, ms }) => { for (let i = 0; i < n; i++) setTimeout(() => console.log("timer", i), ms); return {}; };
t["test.interval"] = ({ ms, max }) => { let n = 0; const id = setInterval(() => { n++; console.log("tick", n); if (n >= max) clearInterval(id); }, ms); return {}; };
t["test.push"] = ({ surface, id, inst, tree }) => { __bathys.pushTree(surface, id, tree, inst); return {}; };
t["test.spin"] = () => { for (;;) {} };
__bathys.onInvoke((m, p) => (t[m] ? t[m](p) : Promise.reject(Object.assign(new Error("probe: no invoke " + m), { code: "EINVAL" }))));
`;

export function probeManifest(extra: Partial<Manifest> = {}): Manifest {
  return {
    manifestVersion: 1,
    id: "io.github.test.probe",
    name: "Probe",
    version: "1.0.0",
    description: "Calls broker methods for the fake host's tests.",
    authors: ["test"],
    license: "MIT",
    api: "^1.1",
    contributes: { panels: [{ id: "main", title: "Probe" }], quickAccessTabs: [{ id: "qam", title: "Probe" }] },
    permissions: [],
    ...extra,
  } as Manifest;
}

export function startProbe(mode: Mode, manifest: Partial<Manifest> = {}, opts: Partial<FakeHostOptions> & { fixtures?: Fixtures } = {}): Promise<FakeHost> {
  return FakeHost.start({ bundle: PROBE, manifest: probeManifest(manifest), mode, ...opts });
}

/** A call outcome as the probe reports it. */
export type Outcome = { ok: boolean; v?: any; code?: string; message?: string };

export async function call(host: FakeHost, m: string, p: unknown = {}): Promise<Outcome> {
  return (await host.invoke("test.call", { m, p })) as Outcome;
}

/** The code of a failed call (or "ok"). */
export async function code(host: FakeHost, m: string, p: unknown = {}): Promise<string> {
  const o = await call(host, m, p);
  return o.ok ? "ok" : (o.code ?? "?");
}

/** Runs `calls` inside a user action (a click on the probe's "Go" button). */
export async function asUser(host: FakeHost, calls: Array<{ m: string; p?: unknown }>): Promise<Outcome[]> {
  await host.invoke("test.arm", { calls: calls.map((c) => ({ m: c.m, p: c.p ?? {} })) });
  const r = (await host.click("Go")) as { out: Outcome[] };
  return r.out;
}

/** Runs `fn` with a host per mode, stopping it afterwards. */
export async function withHost<T>(start: () => Promise<FakeHost>, fn: (h: FakeHost) => Promise<T>): Promise<T> {
  const h = await start();
  try {
    return await fn(h);
  } finally {
    await h.stop();
  }
}
