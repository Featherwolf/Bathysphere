// SPDX-License-Identifier: MIT
// The dev preview: the HTTP API round trip (open, events, dialogs, settings, SSE, media), the
// renderer it serves, and the delivered trees it draws, checked by @bathysphere/renderer's own
// delivered-tree gate and driven through its headless renderer (when that package is built).
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { describe, test } from "node:test";
import { deliver, FakeHost, find, findAll, rendererDist, startPreview, type PreviewServer, type WireNode } from "@bathysphere/fake-host";
import type { Manifest } from "@bathysphere/sdk";
import { PROBE, pkg, probeManifest } from "./helpers.js";

const manifest: Manifest = {
  manifestVersion: 1,
  id: "io.github.test.notes",
  name: "Notes",
  version: "1.0.0",
  description: "Notes for the fake host's tests.",
  authors: ["test"],
  license: "MIT",
  api: "^1.1",
  contributes: { panels: [{ id: "main", title: "Notes" }], commands: [{ id: "tick", title: "Tick" }] },
  permissions: ["storage", "steam.apps.read", "steam.apps.launch", "system.performance"],
  settings: [{ key: "showCount", type: "toggle", label: "Show count", default: true }],
};

const start = () =>
  FakeHost.start({ entry: join(pkg, "test", "fixtures", "notes-plugin.tsx"), manifest, mode: "vm", unscriptedDialogs: "wait", fixtures: { storage: { notes: ["a", "b"] } } });

type State = {
  renderer: string;
  contributions: unknown[];
  commands: unknown[];
  surfaces: Array<{ surface: string; id: string; inst: number; tree: WireNode }>;
  modal: { modalId: string; tree: WireNode } | null;
  dialog: { dialogId: string; kind: string; title: string; body?: string; ok?: string; destructive?: boolean } | null;
  settings: Array<{ key: string; value: unknown }>;
  logs: unknown[];
};

async function state(pv: PreviewServer): Promise<State> {
  return (await (await fetch(new URL("state", pv.url))).json()) as State;
}

async function post(pv: PreviewServer, action: string, body: unknown = {}): Promise<{ status: number; json: { ok?: boolean; result?: unknown; error?: string } }> {
  const r = await fetch(new URL(`api/${action}`, pv.url), { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
  return { status: r.status, json: (await r.json()) as { ok?: boolean; result?: unknown; error?: string } };
}

async function until<T>(f: () => Promise<T | undefined | null>, what: string): Promise<T> {
  const end = Date.now() + 5000;
  for (;;) {
    const v = await f();
    if (v !== undefined && v !== null) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 20));
  }
}

describe("dev preview", () => {
  test("HTTP round trip: open, ui.event, a waiting confirm, settings, SSE, media, errors", async () => {
    const host = await start();
    const pv = await startPreview(host, { renderer: "builtin" });
    try {
      assert.equal(pv.renderer, "builtin");
      assert.match(pv.url, /^http:\/\/127\.0\.0\.1:\d+\/$/);

      // The page, and its client script parses as a module.
      const page = await (await fetch(pv.url)).text();
      assert.match(page, /<title>Bathysphere fake host<\/title>/);
      assert.match(page, /const KIND = "builtin"/);
      const script = /<script type="module">([\s\S]*)<\/script>/.exec(page)![1]!;
      const dir = mkdtempSync(join(tmpdir(), "bathys-fake-preview-"));
      try {
        writeFileSync(join(dir, "client.mjs"), script);
        execFileSync(process.execPath, ["--check", join(dir, "client.mjs")]);
      } finally {
        rmSync(dir, { recursive: true, force: true });
      }

      let st = await state(pv);
      assert.equal(st.renderer, "builtin");
      assert.deepEqual(st.contributions, [{ surface: "panel", id: "main", title: "Notes" }]);
      assert.deepEqual(st.surfaces, []);

      const opened = await post(pv, "open", { surface: "panel", id: "main" });
      assert.deepEqual(opened, { status: 200, json: { ok: true, result: 1 } });
      st = await state(pv);
      assert.equal(st.surfaces.length, 1);
      const scope = { surface: "panel", id: "main", inst: 1 };
      assert.deepEqual(findAll(st.surfaces[0]!.tree, { type: "listItem" }).map((n) => n.label), ["a", "b"]);

      // A toggle, as the page sends it.
      const fan = find(st.surfaces[0]!.tree, "Fan")!;
      assert.equal((await post(pv, "event", { ...scope, handler: fan.onChange, value: true })).status, 200);
      st = await state(pv);
      assert.equal(find(st.surfaces[0]!.tree, "Fan")!.value, true);
      assert.equal(find(host.tree("panel", "main"), "Fan")!.value, true);

      // A confirm waits for the page's answer; the event request completes after it.
      const clear = find(st.surfaces[0]!.tree, { type: "button", label: "Clear" })!;
      const pending = post(pv, "event", { ...scope, handler: clear.onClick });
      const dialog = await until(async () => (await state(pv)).dialog, "the confirm");
      assert.deepEqual({ ...dialog, dialogId: "?" }, { dialogId: "?", kind: "confirm", pluginName: "Notes", title: "Clear?", body: "Remove every note.", ok: "Clear", destructive: true });
      assert.equal((await post(pv, "dialog", { value: true })).status, 200);
      assert.equal((await pending).status, 200);
      st = await state(pv);
      assert.equal(st.dialog, null);
      assert.equal(findAll(st.surfaces[0]!.tree, { type: "listItem" }).length, 0);
      assert.deepEqual(host.dialogs.log.map((d) => [d.request.kind, d.answer, d.by]), [["confirm", true, "test"]]);

      // A modal, closed with B from the page.
      await post(pv, "event", { ...scope, handler: find(st.surfaces[0]!.tree, { type: "button", label: "Pick" })!.onClick });
      st = await until(async () => {
        const s = await state(pv);
        return s.modal ? s : undefined;
      }, "the modal");
      assert.equal(st.modal!.tree.title, "Pick");
      // An event inside the modal (the plugin's own Done button closes it).
      const done = find(st.modal!.tree, { type: "button", label: "Done" })!;
      assert.equal((await post(pv, "event", { surface: "modal", id: st.modal!.modalId, handler: done.onClick })).status, 200);
      await host.settle();
      assert.equal((await state(pv)).modal, null);
      // Again, closed with B.
      await post(pv, "event", { ...scope, handler: find((await state(pv)).surfaces[0]!.tree, { type: "button", label: "Pick" })!.onClick });
      await until(async () => (await state(pv)).modal, "the modal");
      await post(pv, "modal-close");
      assert.equal((await state(pv)).modal, null);

      // A setting changed in the page reaches the plugin.
      await post(pv, "setting", { key: "showCount", value: false });
      st = await state(pv);
      assert.deepEqual(st.settings.map((s) => [s.key, s.value]), [["showCount", false]]);
      assert.equal(host.settings.showCount, false);

      // Server-sent state.
      const ac = new AbortController();
      const res = await fetch(new URL("events", pv.url), { signal: ac.signal });
      assert.equal(res.headers.get("content-type"), "text/event-stream");
      const reader = res.body!.getReader();
      let text = "";
      while (!text.includes("\n\n")) text += new TextDecoder().decode((await reader.read()).value);
      assert.match(text, /^event: state\ndata: \{/);
      ac.abort();

      // Media: package paths only.
      assert.equal((await fetch(new URL("media?u=" + encodeURIComponent("asset:../manifest.json"), pv.url))).status, 404);
      assert.equal((await fetch(new URL("media?u=" + encodeURIComponent("asset:missing.png"), pv.url))).status, 404);
      assert.equal((await fetch(new URL("renderer/index.js", pv.url))).status, 404, "no renderer in builtin mode");

      // Errors come back as 4xx with the host's message.
      assert.equal((await post(pv, "nope")).status, 404);
      const bad = await post(pv, "event", { ...scope, handler: "h:999" });
      assert.equal(bad.status, 400);
      assert.match(bad.json.error!, /h:999/);
    } finally {
      await pv.close();
      await host.stop();
    }
  });

  test("auto mode serves @bathysphere/renderer when it is built", { skip: rendererDist() ? false : "packages/renderer is not built" }, async () => {
    const host = await start();
    const pv = await startPreview(host);
    try {
      assert.equal(pv.renderer, "renderer");
      const page = await (await fetch(pv.url)).text();
      assert.match(page, /const KIND = "renderer"/);
      assert.match(page, /href="\/renderer\/renderer\.css"/);
      const js = await fetch(new URL("renderer/index.js", pv.url));
      assert.equal(js.status, 200);
      assert.equal(js.headers.get("content-type"), "text/javascript");
      assert.match(await js.text(), /function createRenderer\(/);
      assert.equal((await fetch(new URL("renderer/renderer.css", pv.url))).status, 200);
      assert.equal((await fetch(new URL("renderer/headless.js", pv.url))).status, 404);
    } finally {
      await pv.close();
      await host.stop();
    }
  });

  const dist = rendererDist();
  const headless = dist && existsSync(join(dist, "headless.js")) ? join(dist, "headless.js") : undefined;

  test("delivered trees pass the renderer's gate and its headless renderer drives the plugin", { skip: headless ? false : "packages/renderer is not built" }, async () => {
    type R = {
      render(t: unknown): void;
      update(t: unknown): void;
      events: Array<{ kind: string; handler?: string; value?: unknown }>;
      test: { press(b: string): void; focused(): { label: string } | null };
      dump(): string;
    };
    const mod = (await import(pathToFileURL(headless!).href)) as {
      createHeadlessRenderer(o: object): R;
      checkDeliveredTree(t: unknown): { pointer: string; message: string } | null;
    };

    // Formatted text, data: images and richText become their delivered forms.
    const refs = new Map<string, string>();
    const synthetic = deliver(
      {
        type: "panel",
        title: "T",
        children: [
          { type: "text", text: "pi is {}", number: 3.14159 },
          { type: "image", src: "data:image/png;base64,iVBORw0KGgo=", alt: "dot" },
          { type: "richText", html: "<p>Hi &amp; <b>bye</b></p><script>x()</script><p>two</p>", format: "html" },
        ],
      },
      { locale: "en", dataRefs: refs },
    ) as WireNode;
    assert.equal(mod.checkDeliveredTree(synthetic), null);
    assert.equal(synthetic.children![0]!.text, "pi is 3.14");
    assert.match(String(synthetic.children![1]!.src), /^data-sha256:[0-9a-f]{64}$/);
    assert.equal(refs.get(String(synthetic.children![1]!.src)), "data:image/png;base64,iVBORw0KGgo=");
    assert.deepEqual(synthetic.children![2], { type: "richText", chunk: 1100, doc: { v: 1, blocks: [{ t: "p", inl: [{ t: "text", s: "Hi & bye" }] }, { t: "p", inl: [{ t: "text", s: "two" }] }] } });

    const host = await start();
    try {
      await host.render("panel", "main");
      const delivered = () => deliver(host.tree("panel", "main"), { locale: "en" });
      assert.equal(mod.checkDeliveredTree(delivered()), null);
      const r = mod.createHeadlessRenderer({ pluginName: "Notes", settings: () => undefined });
      r.render(delivered());

      // Move focus to the Fan toggle with the D-pad and press A; forward the event to the host.
      for (let i = 0; i < 20 && r.test.focused()?.label !== "Fan"; i++) r.test.press("down");
      assert.equal(r.test.focused()?.label, "Fan", r.dump());
      r.test.press("a");
      const e = r.events.at(-1)!;
      assert.equal(e.kind, "ui.event");
      assert.equal(e.value, true);
      await host.event(e.handler!, e.value);
      assert.equal(find(host.tree("panel", "main"), "Fan")!.value, true);
      r.update(delivered());
      assert.equal(mod.checkDeliveredTree(delivered()), null);
      assert.equal(r.test.focused()?.label, "Fan", "focus is restored across the re-render");
    } finally {
      await host.stop();
    }
  });

  test("the bathys-fake-host command runs a plugin directory and serves the preview", async () => {
    // Through the package's bin, the launcher npm links (bin/bathys-fake-host.js runs dist/dev/cli.js).
    const bin = (JSON.parse(readFileSync(join(pkg, "package.json"), "utf8")) as { bin: Record<string, string> }).bin["bathys-fake-host"];
    assert.equal(bin, "./bin/bathys-fake-host.js");
    const dir = mkdtempSync(join(tmpdir(), "bathys-fake-cli-"));
    try {
      writeFileSync(join(dir, "manifest.json"), JSON.stringify(probeManifest()));
      writeFileSync(join(dir, "main.js"), PROBE);
      const child = spawn(process.execPath, [join(pkg, bin), dir, "--mode", "vm", "--port", "0", "--renderer", "builtin"], { stdio: ["ignore", "pipe", "pipe"] });
      let out = "";
      let err = "";
      child.stderr.on("data", (d: Buffer) => (err += d.toString()));
      const exited = new Promise<number | null>((r) => child.on("exit", (c) => r(c)));
      const url = await new Promise<string>((res, rej) => {
        child.stdout.on("data", (d: Buffer) => {
          out += d.toString();
          const m = /preview: (http:\/\/127\.0\.0\.1:\d+\/)/.exec(out);
          if (m) res(m[1]!);
        });
        void exited.then((c) => rej(new Error(`exited ${c}: ${err}`)));
      });
      assert.match(out, /^Probe \(io\.github\.test\.probe\) in vm mode\n/);
      assert.match(out, /built-in fallback renderer/);
      const r = await fetch(new URL("api/open", url), { method: "POST", body: JSON.stringify({ surface: "panel", id: "main" }) });
      assert.deepEqual(await r.json(), { ok: true, result: 1 });
      const st = (await (await fetch(new URL("state", url))).json()) as State;
      assert.equal(st.surfaces[0]!.tree.title, "panel:main:1");
      child.kill("SIGTERM");
      assert.equal(await exited, 0, err);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
