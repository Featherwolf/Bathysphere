// SPDX-License-Identifier: MIT
// `dev`: watch, rebuild, run in fake-host, the preview page (1280x800, @bathysphere/renderer,
// keyboard and gamepad), hot reload that keeps state and focus, and build errors shown without
// stopping the last good plugin. The browser part needs Playwright and is skipped without it.
import assert from "node:assert/strict";
import { request } from "node:http";
import { networkInterfaces } from "node:os";
import { join } from "node:path";
import { describe, test } from "node:test";
import { loadProject, startDev, type DevServer } from "@bathysphere/plugin-cli";
import { manifest, playwright, project, writeFiles } from "./helpers.js";

const MAIN = (label: string) => `import { definePlugin, host, Panel, Button, Row, Text } from "@bathysphere/sdk";
let n = 0;
export default definePlugin({
  async activate() { n = (await host.storage.get<number>("n")) ?? 0; },
  panels: {
    main: () => (
      <Panel title="Dev">
        <Text key="count" text={"${label} " + n} />
        <Row>
          <Button key="add" label="Add" onClick={async () => { n++; await host.storage.set("n", n); }} />
          <Button key="other" label="Other" onClick={() => {}} />
        </Row>
      </Panel>
    ),
  },
});
`;

async function json(url: string, body?: unknown): Promise<{ status: number; body: Record<string, unknown> }> {
  const r = await fetch(url, body === undefined ? {} : { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
  return { status: r.status, body: (await r.json()) as Record<string, unknown> };
}

async function waitFor<T>(f: () => Promise<T | undefined> | T | undefined, what: string, ms = 15_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await f();
    if (v !== undefined && v !== false) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 50));
  }
}

const treeText = (s: Record<string, unknown>) => JSON.stringify((s.surfaces as { tree: unknown }[])[0]?.tree ?? null);

describe("dev server", () => {
  test("serves the plugin, hot reloads on save, survives build errors, restarts on manifest changes", async () => {
    const p = project({ "src/main.tsx": MAIN("Count") }, manifest({ permissions: ["storage"] }));
    let dev: DevServer | undefined;
    try {
      dev = await startDev(loadProject(p.dir), { port: 0, mode: "vm", debounceMs: 50 });
      assert.match(dev.url, /^http:\/\/127\.0\.0\.1:\d+\/$/);
      assert.equal(dev.generation, 1);
      const status = await json(`${dev.url}dev/status`);
      assert.deepEqual([status.body.running, status.body.viewport], [true, { width: 1280, height: 800 }]);
      const page = await (await fetch(dev.url)).text();
      assert.match(page, /id="frame"/);
      assert.match(page, /"width":1280,"height":800/);

      // The preview API is proxied: open the panel and press Add.
      assert.deepEqual((await json(`${dev.url}api/open`, { surface: "panel", id: "main" })).body, { ok: true, result: 1 });
      let state = (await json(`${dev.url}state`)).body;
      const addId = /"label":"Add","onClick":"(h:\d+)"/.exec(treeText(state))![1];
      await json(`${dev.url}api/event`, { surface: "panel", id: "main", inst: 1, handler: addId });
      state = await waitFor(async () => {
        const s = (await json(`${dev!.url}state`)).body;
        return treeText(s).includes("Count 1") ? s : undefined;
      }, "Count 1");

      // Save a change: the same host restarts the plugin, storage survives, the panel is rendered again.
      const reload = dev.next((e) => e.type === "reload");
      writeFiles(p.dir, { "src/main.tsx": MAIN("Clicks") });
      const ev = await reload;
      assert.equal(ev.how, "restart");
      assert.equal(dev.generation, 2);
      await waitFor(async () => treeText((await json(`${dev!.url}state`)).body).includes("Clicks 1") || undefined, "the reloaded tree");

      // A broken save: the build fails, the old plugin keeps running.
      const failed = dev.next((e) => e.type === "build");
      writeFiles(p.dir, { "src/main.tsx": "export default (" });
      const fb = await failed;
      assert.equal(fb.build!.ok, false);
      assert.ok(fb.build!.diagnostics.some((d) => d.severity === "error" && d.file === "src/main.tsx"));
      assert.ok(treeText((await json(`${dev.url}state`)).body).includes("Clicks 1"), "still the last good plugin");
      assert.equal(dev.host?.running, true);

      // A manifest change: a new host (and a new fake world), the page reconnects.
      const fresh = dev.next((e) => e.type === "reload");
      writeFiles(p.dir, { "src/main.tsx": MAIN("Again"), "manifest.json": JSON.stringify(manifest({ name: "Renamed", permissions: ["storage"] })) });
      assert.equal((await fresh).how, "new-host");
      assert.equal(dev.host?.manifest.name, "Renamed");
      assert.deepEqual((await json(`${dev.url}state`)).body.surfaces, [], "a new host has no open surfaces");

      // Files the build writes do not trigger rebuilds.
      const gen = dev.generation;
      await dev.rebuild();
      assert.equal(dev.generation, gen + 1);
      await new Promise((r) => setTimeout(r, 400));
      assert.equal(dev.generation, gen + 1, "writing dist/ and .bathys/ did not loop");
    } finally {
      await dev?.close();
      p.cleanup();
    }
  });

  test("before any good build the API answers 503 and the page shows the errors", async () => {
    const p = project({ "src/main.js": "nope(" });
    let dev: DevServer | undefined;
    try {
      dev = await startDev(loadProject(p.dir), { port: 0, mode: "vm" });
      assert.equal(dev.host, undefined);
      assert.equal(dev.lastBuild?.ok, false);
      const r = await json(`${dev.url}state`);
      assert.equal(r.status, 503);
      assert.match(String(r.body.error), /build failed/);
      // It listens on 127.0.0.1 only: another address of this machine is refused.
      const port = Number(new URL(dev.url).port);
      const ip = Object.values(networkInterfaces()).flat().find((i) => i && i.family === "IPv4" && !i.internal)?.address;
      if (ip) {
        const outcome = await new Promise<string>((resolve) => {
          const req = request({ host: ip, port, path: "/dev/status", timeout: 2000 }, () => resolve("answered"));
          req.on("error", (e) => resolve((e as NodeJS.ErrnoException).code ?? "error"));
          req.on("timeout", () => req.destroy(Object.assign(new Error("timeout"), { code: "ETIMEDOUT" })));
          req.end();
        });
        assert.notEqual(outcome, "answered", `reachable on ${ip}`);
      }
    } finally {
      await dev?.close();
      p.cleanup();
    }
  });
});

describe("dev server fixtures", () => {
  test("--fixtures seeds the fake world; editing the file starts a new host with the new world", async () => {
    const p = project({ "src/main.tsx": MAIN("Count"), "fixtures.json": JSON.stringify({ storage: { n: 5 } }) }, manifest({ permissions: ["storage"] }));
    let dev: DevServer | undefined;
    try {
      dev = await startDev(loadProject(p.dir), { port: 0, mode: "vm", debounceMs: 50, fixtures: join(p.dir, "fixtures.json") });
      await json(`${dev.url}api/open`, { surface: "panel", id: "main" });
      assert.match(treeText((await json(`${dev.url}state`)).body), /Count 5/);
      const next = dev.next((e) => e.type === "reload");
      writeFiles(p.dir, { "fixtures.json": JSON.stringify({ storage: { n: 7 } }) });
      assert.equal((await next).how, "new-host");
      await json(`${dev.url}api/open`, { surface: "panel", id: "main" });
      assert.match(treeText((await json(`${dev.url}state`)).body), /Count 7/);
    } finally {
      await dev?.close();
      p.cleanup();
    }
  });
});

describe("dev server without the renderer", () => {
  test("--renderer builtin embeds fake-host's own fallback page in the frame", async () => {
    const p = project({ "src/main.tsx": MAIN("Count") }, manifest({ permissions: ["storage"] }));
    let dev: DevServer | undefined;
    try {
      dev = await startDev(loadProject(p.dir), { port: 0, mode: "vm", renderer: "builtin" });
      assert.equal((await json(`${dev.url}dev/status`)).body.renderer, "builtin");
      assert.match(await (await fetch(dev.url)).text(), /"renderer":false/);
      const inner = await (await fetch(`${dev.url}fallback`)).text();
      assert.match(inner, /<title>Bathysphere fake host<\/title>/);
      assert.match(inner, /drawn by the built-in fallback|KIND = "builtin"/);
    } finally {
      await dev?.close();
      p.cleanup();
    }
  });
});

describe("dev page in Chromium", () => {
  test("1280x800 frame drawn by the renderer; keyboard and gamepad drive it; hot reload keeps focus", async (t) => {
    const pw = playwright();
    if (!pw) return t.skip("Playwright is not installed");
    const p = project({ "src/main.tsx": MAIN("Count") }, manifest({ permissions: ["storage"] }));
    let dev: DevServer | undefined;
    let browser: import("playwright").Browser | undefined;
    try {
      dev = await startDev(loadProject(p.dir), { port: 0, mode: "vm", debounceMs: 50 });
      if ((await json(`${dev.url}dev/status`)).body.renderer !== "renderer") return t.skip("@bathysphere/renderer is not built");
      await json(`${dev.url}api/open`, { surface: "panel", id: "main" });
      browser = await pw.chromium.launch();
      const ctx = await browser.newContext({ viewport: { width: 1920, height: 1080 }, deviceScaleFactor: 1 });
      // A fake standard-mapping gamepad (the renderer polls navigator.getGamepads).
      await ctx.addInitScript(`
        window.__pad = { id: "Fake pad", index: 0, connected: true, mapping: "standard", timestamp: 0, axes: [0, 0, 0, 0],
          buttons: Array.from({ length: 17 }, () => ({ pressed: false, touched: false, value: 0 })) };
        navigator.getGamepads = () => [window.__pad, null, null, null];
        window.__padSet = (i, on) => { window.__pad.buttons[i] = { pressed: on, touched: on, value: on ? 1 : 0 }; window.__pad.timestamp++; };
      `);
      const page = await ctx.newPage();
      const errors: string[] = [];
      page.on("pageerror", (e) => errors.push(e.message));
      await page.goto(dev.url);
      await page.waitForFunction(() => (window as unknown as { __bsDev?: { renderer: unknown } }).__bsDev?.renderer != null);
      type Dev = { renderer: { test: { focusedId(): string | null } }; state: { surfaces: { tree: unknown }[] }; scale: number };
      const devState = () => page.evaluate(() => {
        const d = (window as unknown as { __bsDev: Dev }).__bsDev;
        const r = document.getElementById("frame")!.getBoundingClientRect();
        return { focused: d.renderer.test.focusedId(), tree: JSON.stringify(d.state.surfaces[0]!.tree), w: r.width, h: r.height, scale: d.scale };
      });
      let s = await devState();
      assert.deepEqual([s.w, s.h, s.scale], [1280, 800, 1]);
      assert.equal(s.focused, "k:add");
      // Keyboard: right moves to Other, left back, Enter presses Add.
      await page.keyboard.press("ArrowRight");
      assert.equal((await devState()).focused, "k:other");
      await page.keyboard.press("ArrowLeft");
      await page.keyboard.press("Enter");
      await page.waitForFunction(() => JSON.stringify((window as unknown as { __bsDev: Dev }).__bsDev.state.surfaces[0]!.tree).includes("Count 1"));
      // Gamepad: A (button 0) presses Add again.
      await page.evaluate(() => (window as unknown as { __padSet(i: number, on: boolean): void }).__padSet(0, true));
      await page.waitForTimeout(100);
      await page.evaluate(() => (window as unknown as { __padSet(i: number, on: boolean): void }).__padSet(0, false));
      await page.waitForFunction(() => JSON.stringify((window as unknown as { __bsDev: Dev }).__bsDev.state.surfaces[0]!.tree).includes("Count 2"));
      // Focus Other, then hot reload: the new tree arrives and focus stays on Other (restored by key).
      await page.keyboard.press("ArrowRight");
      assert.equal((await devState()).focused, "k:other");
      writeFiles(p.dir, { "src/main.tsx": MAIN("Reloaded") });
      await page.waitForFunction(() => JSON.stringify((window as unknown as { __bsDev: Dev }).__bsDev.state.surfaces[0]!.tree).includes("Reloaded 2"), undefined, { timeout: 15_000 });
      s = await devState();
      assert.equal(s.focused, "k:other", "focus survives the hot reload");
      // A smaller window scales the frame down, never the layout.
      await page.setViewportSize({ width: 1000, height: 700 });
      await page.waitForFunction(() => (window as unknown as { __bsDev: Dev }).__bsDev.scale < 1);
      const small = await devState();
      assert.ok(Math.abs(small.w / small.h - 1.6) < 0.01, "the frame keeps 16:10");
      // A broken save shows the errors over the frame.
      writeFiles(p.dir, { "src/main.tsx": "export default (" });
      await page.waitForFunction(() => !document.getElementById("overlay")!.hidden, undefined, { timeout: 15_000 });
      assert.match(await page.locator("#overlay").innerText(), /Build failed[\s\S]*src\/main\.tsx/);
      assert.deepEqual(errors, []);
    } finally {
      await browser?.close();
      await dev?.close();
      p.cleanup();
    }
  });
});
