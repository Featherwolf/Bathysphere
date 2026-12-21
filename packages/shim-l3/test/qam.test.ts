// SPDX-License-Identifier: GPL-2.0-or-later
// The Quick Access point's live scan: Steam mounts the menu renderer only once its main window is
// up, which can take longer than the first 10 s after injection. Then, for the injection, the
// check every 2 s that wraps the renderer again when another loader replaced its type, and the
// plugin list drawn again for an icon that arrives before the list subscribed.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { Health } from "../src/health";
import type { Host } from "../src/host";
import { Media } from "../src/media";
import type { Pack } from "../src/pack";
import { bodyBase, markBody, QAM_REWRAPS, QamPoint, scanTick, type QamDeps } from "../src/points/qam";
import { Resolution } from "../src/resolver";
import { Log, type Clock } from "../src/util";

test("a menu body stand-in's marker: ours of this hook shape unwrap to the body; a patcher's copy and another shape's do not", () => {
  const body = (): null => null;
  const stand = (): null => null;
  markBody(stand, body);
  assert.equal(bodyBase(stand), body);
  // Decky's patcher copies a function's own enumerable properties onto its own (Object.assign): not the marker
  const copy = Object.assign((): null => null, stand);
  assert.equal(bodyBase(copy), copy);
  // a stand-in of the earlier, unversioned marker (another shape, maybe) is left as it is
  const older = Object.assign((): null => null, { [Symbol.for("bathysphere.l3.qamBody")]: body });
  assert.equal(bodyBase(older), older);
});

test("the live scan looks every 250 ms for 10 s, then every 2 s, and gives up 3 minutes in", () => {
  const steps = Array.from({ length: 720 }, (_, i) => scanTick(i + 1));
  assert.deepEqual(steps.slice(0, 40), Array(40).fill("look"));
  assert.deepEqual(steps.slice(40, 48), [...Array(7).fill("wait"), "look"]);
  assert.equal(steps.filter((s) => s === "look").length, 40 + 84);
  assert.equal(steps.indexOf("last"), 719, "the last tick is 720 × 250 ms = 3 minutes");
});

/** A clock whose timers run as `advance` passes them. */
function fakeClock(): { clock: Clock; advance: (ms: number) => void } {
  let now = 0;
  let id = 0;
  const timers = new Map<number, { fn: () => void; at: number; every: number }>();
  const add = (fn: () => void, ms: number, every: number): number => (timers.set(++id, { fn, at: now + ms, every }), id);
  const clock: Clock = {
    now: () => now,
    setTimeout: (fn, ms) => add(fn, ms, 0),
    clearTimeout: (h) => void timers.delete(h as number),
    setInterval: (fn, ms) => add(fn, ms, ms),
    clearInterval: (h) => void timers.delete(h as number),
    frame: (fn) => add(fn, 16, 0),
  };
  const advance = (ms: number): void => {
    const end = now + ms;
    for (;;) {
      const next = [...timers].sort((a, b) => a[1].at - b[1].at)[0];
      if (!next || next[1].at > end) break;
      now = next[1].at;
      if (next[1].every) next[1].at += next[1].every;
      else timers.delete(next[0]);
      next[1].fn();
    }
    now = end;
  };
  return { clock, advance };
}

/** The point on a renderer memo found by its marker (no page: no fibers to move). */
function pointOn(memo: Record<string, unknown>, deps: Record<string, unknown> = {}): { point: QamPoint; health: Health; advance: (ms: number) => void } {
  const pack = JSON.parse(readFileSync(join(dirname(fileURLToPath(import.meta.url)), "..", "anchors/webpack.json"), "utf8")) as Pack;
  const res = new Resolution(pack, "webpack");
  res.results.set("qam.browserView", { id: "qam.browserView", kind: "component", status: "resolved", value: memo });
  const { clock, advance } = fakeClock();
  const health = new Health(null);
  const point = new QamPoint({ root: {}, clock, res, health, log: new Log(), ...deps } as unknown as QamDeps);
  point.start();
  return { point, health, advance };
}

const steam = (): Record<string, unknown> => ({ $$typeof: Symbol.for("react.memo"), compare: null, type: function Renderer() { return "QuickAccessMenuBrowserView"; } });

test("every 2 s the renderer's type is read: kept while ours, wrapped again on top when replaced, never ours twice", () => {
  const memo = steam();
  const { point, health, advance } = pointOn(memo);
  const ours = memo["type"];
  assert.equal(health.get("quickAccessTab"), undefined, "wrapped, but the menu has not drawn our tab: no health yet");
  advance(60_000);
  assert.equal(memo["type"], ours, "unchanged: nothing to do");
  assert.equal(point.debug.wraps, 1);
  const other = (): null => null;
  memo["type"] = other;
  advance(2_000);
  assert.equal(point.debug.wraps, 2);
  assert.notEqual(memo["type"], ours);
  // a loader that unpatches puts our older wrapper back: ours goes on what that one wraps
  memo["type"] = ours;
  advance(2_000);
  assert.equal(point.debug.wraps, 3);
  assert.equal(point.failed, null);
  point.stop();
  assert.equal(String(memo["type"]).includes("QuickAccessMenuBrowserView"), true, "stop puts Steam's renderer back, not one of ours");
});

test(`more than ${QAM_REWRAPS} wraps again in a minute pause the point, with the reason; fewer never do`, () => {
  const slow = steam();
  const s = pointOn(slow);
  for (let i = 0; i < 3 * QAM_REWRAPS; i++) {
    slow["type"] = (): null => null;
    s.advance(8_000);
  }
  assert.equal(s.point.failed, null);
  const memo = steam();
  const { point, health, advance } = pointOn(memo);
  for (let i = 0; i < QAM_REWRAPS; i++) {
    memo["type"] = (): null => null;
    advance(2_000);
  }
  assert.equal(point.failed, null);
  memo["type"] = (): null => null;
  advance(2_000);
  assert.match(String(point.failed), /another loader replaced the Quick Access menu renderer more than 10 times in a minute/);
  assert.equal(health.get("quickAccessTab")?.ok, false);
});

test("the plugin list is drawn again for an icon whose media.get answer comes before the list subscribed", async () => {
  // the list's render asks for the icon; the answer can come before React runs the list's effects (under load)
  let answer: (v: unknown) => void = () => undefined;
  const host = { request: () => new Promise((r) => (answer = r)) } as unknown as Host;
  let ready = (_: string): void => undefined;
  const media = new Media(host, { create: () => "blob:icon", revoke: () => undefined }, (plugin) => ready(plugin));
  const effects: (() => unknown)[] = [];
  let draws = 0;
  const R = { h: (type: unknown, props: unknown) => ({ type, props }), hook: (name: string) => (name === "useState" ? (i: unknown) => [i, () => draws++] : (f: () => unknown) => void effects.push(f)) };
  const { point } = pointOn(steam(), { R, media });
  ready = (plugin) => point.refresh(plugin);
  point.setMounts([{ plugin: "p", pluginName: "P", point: "quickAccessTab", id: "q", title: "Q", icon: "asset:icon.png" }]);
  (point as unknown as { panelComponent: () => unknown }).panelComponent();
  answer({ mime: "image/png", data: "AAAA" });
  await new Promise((r) => setTimeout(r, 0));
  assert.deepEqual(media.liveUrls(), ["blob:icon"]);
  for (const f of effects) f();
  assert.equal(draws, 1, "the list draws again, now with the icon");
});
