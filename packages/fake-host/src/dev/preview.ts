// SPDX-License-Identifier: MIT
/**
 * The dev preview (`bathys-plugin dev`): a local web page that shows a running FakeHost's
 * surfaces, modal and host dialogs and sends what the user does back as the host would
 * (`ui.event`, settings, dialog answers, B on a modal), with the plugin's log and toasts.
 *
 * Trees are drawn by `@bathysphere/renderer` (the web UI's renderer, with its focus engine and
 * keyboard input) when that package is installed, else by a small built-in fallback that draws
 * every node as plain HTML controls. Either way the trees are an approximation of what hostd
 * delivers (`./deliver.ts`). The server binds 127.0.0.1 only.
 */
import { existsSync, readFileSync } from "node:fs";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { createRequire } from "node:module";
import type { AddressInfo } from "node:net";
import { dirname, join, normalize } from "node:path";
import { fileURLToPath } from "node:url";
import type { DialogRecord, FakeHost } from "../host.js";
import { isPackagePath } from "../rules.js";
import { deliver } from "./deliver.js";

export interface PreviewOptions {
  /** Port (default 0: any free port). */
  port?: number;
  /** `auto` (the renderer when installed, the default) or `builtin`. */
  renderer?: "auto" | "builtin";
}

export interface PreviewServer {
  url: string;
  /** Which renderer the page uses. */
  renderer: "renderer" | "builtin";
  close(): Promise<void>;
}

/**
 * The directory of the built `@bathysphere/renderer` (`dist/index.js`), if one is found:
 * `BATHYS_RENDERER_DIST`, the installed package, or the monorepo's `packages/renderer/dist`.
 */
export function rendererDist(env: NodeJS.ProcessEnv = process.env): string | undefined {
  const candidates: string[] = [];
  if (env.BATHYS_RENDERER_DIST) candidates.push(env.BATHYS_RENDERER_DIST);
  try {
    candidates.push(join(dirname(createRequire(import.meta.url).resolve("@bathysphere/renderer/package.json")), "dist"));
  } catch {
    // not installed
  }
  // This file is dist/dev/preview.js (or src/dev/preview.ts) inside packages/fake-host.
  candidates.push(join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..", "renderer", "dist"));
  return candidates.find((d) => existsSync(join(d, "index.js")));
}

/** A dialog as the renderer's `HostDialog` (§8.2 `dialog.open`). */
function hostDialog(d: DialogRecord, pluginName: string): Record<string, unknown> {
  const r = d.request;
  const base = { dialogId: String(d.id), kind: r.kind, pluginName };
  switch (r.kind) {
    case "confirm":
      return { ...base, title: r.title, body: r.body, lines: r.lines, ok: r.ok, cancel: r.cancel, destructive: r.destructive };
    case "details":
      return { ...base, title: r.title, body: r.body, lines: r.lines };
    case "openUrl": {
      let domain = "";
      try {
        domain = new URL(r.url).hostname;
      } catch {
        // validated by the broker already
      }
      return { ...base, title: domain || r.url, url: r.url, domain, confirm: r.confirm };
    }
    case "hardware":
      return { ...base, title: r.text, body: `${r.knob} = ${JSON.stringify(r.value)}` };
  }
}

function body(req: IncomingMessage): Promise<Record<string, unknown>> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = [];
    let size = 0;
    req.on("data", (c: Buffer) => {
      size += c.length;
      if (size > 1024 * 1024) req.destroy(new Error("request too large"));
      else chunks.push(c);
    });
    req.on("end", () => {
      try {
        const text = Buffer.concat(chunks).toString("utf8");
        resolve(text === "" ? {} : (JSON.parse(text) as Record<string, unknown>));
      } catch (e) {
        reject(e);
      }
    });
    req.on("error", reject);
  });
}

function send(res: ServerResponse, status: number, type: string, data: string | Buffer): void {
  res.writeHead(status, { "content-type": type, "cache-control": "no-store", "x-content-type-options": "nosniff" });
  res.end(data);
}

/** Starts the preview for `host`. */
export async function startPreview(host: FakeHost, opts: PreviewOptions = {}): Promise<PreviewServer> {
  const dist = opts.renderer === "builtin" ? undefined : rendererDist();
  const kind: PreviewServer["renderer"] = dist ? "renderer" : "builtin";
  const dataRefs = new Map<string, string>();
  const m = host.manifest;
  const contributions = [
    ...(m.contributes?.panels ?? []).map((c) => ({ surface: "panel", id: c.id, title: c.title })),
    ...(m.contributes?.quickAccessTabs ?? []).map((c) => ({ surface: "quickAccessTab", id: c.id, title: c.title })),
    ...(m.contributes?.gamePageSections ?? []).map((c) => ({ surface: "gamePageSection", id: c.id, title: c.title })),
  ];

  const snapshot = () => {
    const settings = host.settings;
    const d = host.dialogs.open;
    return {
      plugin: { id: m.id, name: m.name },
      renderer: kind,
      contributions,
      commands: m.contributes?.commands ?? [],
      surfaces: host.openSurfaces.map((s) => ({
        surface: s.surface,
        id: s.id,
        inst: s.inst,
        ctx: s.ctx,
        errorCard: s.errorCard ?? null,
        tree: deliver(s.tree, { locale: host.locale, dataRefs }),
      })),
      modal: host.modal ? { modalId: host.modal.id, tree: deliver(host.modal.tree, { locale: host.locale, dataRefs }) } : null,
      dialog: d ? hostDialog(d, m.name) : null,
      settings: (m.settings ?? []).map((s) => ({ ...s, value: settings[s.key] })),
      instructions: m.contributes?.instructions ?? [],
      linksEnabled: (m.permissions ?? []).includes("ui.openUrl"),
      logs: host.logs.slice(-200),
      toasts: host.toasts.slice(-20),
      exit: host.exit ?? null,
    };
  };

  const clients = new Set<ServerResponse>();
  let scheduled: NodeJS.Timeout | undefined;
  const unsubscribe = host.onUpdate(() => {
    if (scheduled) return;
    scheduled = setTimeout(() => {
      scheduled = undefined;
      const text = `event: state\ndata: ${JSON.stringify(snapshot())}\n\n`;
      for (const c of clients) c.write(text);
    }, 30);
  });

  const api: Record<string, (b: Record<string, unknown>) => Promise<unknown>> = {
    open: async (b) => (await host.render(b.surface as "panel", b.id as string, b.appid !== undefined ? { appid: b.appid } : undefined)).inst,
    close: async (b) => host.close(b.surface as string, b.id as string),
    event: async (b) =>
      host.event(b.handler as string, b.value, b.surface === "modal" ? { surface: "modal", id: b.id as string } : { surface: b.surface as string, id: b.id as string, inst: b.inst as number }),
    setting: async (b) => host.setSetting(b.key as string, b.value as never),
    dialog: async (b) => host.dialogs.answer(b.value === true),
    "modal-close": async () => host.closeModal(),
    command: async (b) => host.command(b.id as string),
    emit: async (b) => host.events.emit(b.name as string, b.payload ?? {}),
    copy: async () => host.pressHostCopy(),
  };

  const server = createServer((req, res) => {
    void (async () => {
      const url = new URL(req.url ?? "/", "http://127.0.0.1");
      try {
        if (req.method === "GET" && url.pathname === "/") return send(res, 200, "text/html; charset=utf-8", page(kind));
        if (req.method === "GET" && url.pathname === "/state") return send(res, 200, "application/json", JSON.stringify(snapshot()));
        if (req.method === "GET" && url.pathname === "/events") {
          res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-store", connection: "keep-alive" });
          res.write(`event: state\ndata: ${JSON.stringify(snapshot())}\n\n`);
          clients.add(res);
          req.on("close", () => clients.delete(res));
          return;
        }
        if (req.method === "GET" && url.pathname.startsWith("/renderer/") && dist) {
          const file = normalize(url.pathname.slice("/renderer/".length));
          if (file !== "index.js" && file !== "renderer.css") return send(res, 404, "text/plain", "not found");
          return send(res, 200, file.endsWith(".css") ? "text/css" : "text/javascript", readFileSync(join(dist, file)));
        }
        if (req.method === "GET" && url.pathname === "/media") {
          const ref = url.searchParams.get("u") ?? "";
          if (ref.startsWith("data-sha256:")) {
            const data = dataRefs.get(ref);
            const mm = data ? /^data:(image\/(?:png|jpeg|webp));base64,(.*)$/.exec(data) : null;
            if (mm) return send(res, 200, mm[1]!, Buffer.from(mm[2]!, "base64"));
          } else if (ref.startsWith("asset:") && isPackagePath(ref.slice(6))) {
            const p = join(host.pluginDirectory, ref.slice(6));
            const ext = ref.slice(ref.lastIndexOf(".") + 1).toLowerCase();
            const type = ext === "png" ? "image/png" : ext === "webp" ? "image/webp" : "image/jpeg";
            if (existsSync(p) && /^(png|jpe?g|webp)$/.test(ext)) return send(res, 200, type, readFileSync(p));
          }
          // Remote media: hostd fetches and re-encodes it; the preview draws the placeholder.
          return send(res, 404, "text/plain", "not served by the preview");
        }
        if (req.method === "POST" && url.pathname.startsWith("/api/")) {
          const f = api[url.pathname.slice(5)];
          if (!f) return send(res, 404, "application/json", JSON.stringify({ error: "unknown action" }));
          const r = await f(await body(req));
          return send(res, 200, "application/json", JSON.stringify({ ok: true, result: r ?? null }));
        }
        send(res, 404, "text/plain", "not found");
      } catch (e) {
        send(res, 400, "application/json", JSON.stringify({ ok: false, error: e instanceof Error ? e.message : String(e) }));
      }
    })();
  });
  await new Promise<void>((resolve) => server.listen(opts.port ?? 0, "127.0.0.1", () => resolve()));
  const port = (server.address() as AddressInfo).port;
  return {
    url: `http://127.0.0.1:${port}/`,
    renderer: kind,
    close: () =>
      new Promise<void>((resolve) => {
        unsubscribe();
        for (const c of clients) c.end();
        server.close(() => resolve());
      }),
  };
}

function page(kind: "renderer" | "builtin"): string {
  return `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Bathysphere fake host</title>
<style>
:root { color-scheme: dark; --bg: #11161c; --panel: #1b232c; --line: #2c3845; --text: #e6edf3; --muted: #93a1b0; --accent: #4aa3ff; --bad: #ff6b6b; }
* { box-sizing: border-box; }
body { margin: 0; background: var(--bg); color: var(--text); font: 14px/1.4 system-ui, sans-serif; display: grid; grid-template-columns: 240px 1fr 320px; height: 100vh; }
aside, main, section.side { overflow: auto; padding: 12px; border-right: 1px solid var(--line); }
h1 { font-size: 15px; margin: 0 0 8px; } h2 { font-size: 13px; color: var(--muted); text-transform: uppercase; margin: 16px 0 6px; }
button { background: var(--panel); color: var(--text); border: 1px solid var(--line); border-radius: 6px; padding: 4px 10px; cursor: pointer; }
button:hover, button:focus { border-color: var(--accent); }
.surface-tab.active { border-color: var(--accent); }
#stage { position: relative; min-height: 400px; background: var(--panel); border-radius: 8px; padding: 12px; }
.log { font: 12px ui-monospace, monospace; white-space: pre-wrap; border-bottom: 1px solid var(--line); padding: 2px 0; }
.log.error { color: var(--bad); } .log.warn { color: #ffcc66; }
.dialog { border: 1px solid var(--accent); border-radius: 8px; padding: 10px; margin: 8px 0; }
.n-section, .n-card { border: 1px solid var(--line); border-radius: 6px; padding: 8px; margin: 6px 0; }
.n-row { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; } .n-column { display: flex; flex-direction: column; gap: 6px; }
.n-unknown { color: var(--muted); font-style: italic; }
.card-error { color: var(--bad); }
</style>
${kind === "renderer" ? '<link rel="stylesheet" href="/renderer/renderer.css">' : ""}
</head><body>
<aside><h1 id="title">Plugin</h1><div id="renderer-kind"></div><h2>Surfaces</h2><div id="contribs"></div><h2>Commands</h2><div id="commands"></div><h2>Settings</h2><div id="settings"></div></aside>
<main><div id="tabs"></div><div id="dialog"></div><div id="stage"></div></main>
<section class="side"><h2>Toasts</h2><div id="toasts"></div><h2>Log</h2><div id="logs"></div></section>
<script type="module">
const KIND = ${JSON.stringify(kind)};
const post = (path, body) => fetch("/api/" + path, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body || {}) }).then((r) => r.json()).then((r) => { if (!r.ok) console.warn(r.error); return r; });
let state = null, selected = null, renderer = null, rendered = null, modalShown = null, dialogShown = null;
const $ = (id) => document.getElementById(id);
const h = (tag, attrs, ...kids) => { const e = document.createElement(tag); for (const [k, v] of Object.entries(attrs || {})) { if (k.startsWith("on")) e.addEventListener(k.slice(2), v); else if (v !== undefined && v !== null && v !== false) e.setAttribute(k, v === true ? "" : String(v)); } for (const c of kids.flat()) if (c !== null && c !== undefined) e.append(c instanceof Node ? c : String(c)); return e; };
let mod = null;
if (KIND === "renderer") mod = await import("/renderer/index.js");
const scopeOf = (s) => ({ surface: s.surface, id: s.id, inst: s.inst });

function builtinNode(n, scope) {
  const ev = (handler, value) => post("event", { ...scope, handler, value });
  const kids = () => (n.children || []).map((c) => builtinNode(c, scope));
  switch (n.type) {
    case "panel": return h("div", { class: "n-panel" }, n.title ? h("h3", {}, n.title) : null, kids());
    case "section": return h("div", { class: "n-section" }, n.title ? h("h4", {}, n.title) : null, n.subtitle ? h("div", { class: "muted" }, n.subtitle) : null, kids());
    case "row": return h("div", { class: "n-row" }, kids());
    case "column": return h("div", { class: "n-column" }, kids());
    case "card": return h("div", { class: "n-card", onclick: n.onClick ? () => ev(n.onClick) : undefined }, kids());
    case "list": return h("ul", {}, kids());
    case "listItem": return h("li", {}, n.onClick ? h("button", { onclick: () => ev(n.onClick) }, n.label) : n.label, n.description ? " — " + n.description : "", n.trailing ? " (" + n.trailing + ")" : "");
    case "text": case "callout": case "badge": return h("div", { class: "n-" + n.type }, n.title ? h("b", {}, n.title + " ") : null, n.text || "");
    case "code": return h("pre", {}, n.text);
    case "button": return h("button", { disabled: n.disabled, onclick: () => ev(n.onClick) }, n.label);
    case "toggle": return h("label", {}, h("input", { type: "checkbox", checked: n.value, disabled: n.disabled, onchange: (e) => ev(n.onChange, e.target.checked) }), " " + n.label);
    case "slider": return h("label", {}, n.label + " ", h("input", { type: "range", min: n.min, max: n.max, step: n.step, value: n.value, onchange: (e) => ev(n.onChange, Number(e.target.value)) }), " " + (n.valueLabel || n.value));
    case "select": case "chips": { const s = h("select", { onchange: (e) => ev(n.onChange, e.target.value) }, n.options.map((o) => h("option", { value: o.value, selected: o.value === n.value }, o.label))); return h("label", {}, (n.label || "") + " ", s); }
    case "tabs": return h("div", {}, h("div", { class: "n-row" }, n.tabs.map((t) => h("button", { class: t.id === n.value ? "surface-tab active" : "surface-tab", onclick: () => ev(n.onChange, t.id) }, t.label))), kids());
    case "textField": { const i = h("input", { type: n.secret ? "password" : "text", value: n.value, placeholder: n.placeholder, onchange: n.onChange ? (e) => ev(n.onChange, e.target.value) : undefined, onkeydown: n.onSubmit ? (e) => { if (e.key === "Enter") ev(n.onSubmit, e.target.value); } : undefined }); return h("label", {}, n.label + " ", i); }
    case "progress": return h("div", {}, (n.label || "") + " ", h("progress", n.value === null ? {} : { value: n.value, max: 1 }));
    case "image": return h("img", { src: "/media?u=" + encodeURIComponent(n.src), alt: n.alt, style: "max-width:100%" });
    case "richText": return h("div", {}, (n.doc.blocks || []).map((b) => h("p", {}, (b.inl || []).map((i) => i.s || "").join(""))));
    case "field": return h("div", {}, h("b", {}, n.label + ": "), n.value || "");
    case "tags": return h("div", { class: "n-row" }, n.items.map((t) => h("span", { class: "n-badge" }, t)));
    case "setting": { const s = (state.settings || []).find((x) => x.key === n.key); return s ? settingControl(s) : h("div", { class: "n-unknown" }, "setting " + n.key); }
    case "divider": return h("hr", {});
    case "spacer": return h("div", { style: "height:8px" });
    default: return h("div", { class: "n-unknown" }, "[" + n.type + "]");
  }
}

function settingControl(s) {
  const set = (value) => post("setting", { key: s.key, value });
  if (s.type === "toggle") return h("label", {}, h("input", { type: "checkbox", checked: s.value, onchange: (e) => set(e.target.checked) }), " " + s.label);
  if (s.type === "slider") return h("label", {}, s.label + " ", h("input", { type: "range", min: s.min, max: s.max, step: s.step, value: s.value, onchange: (e) => set(Number(e.target.value)) }));
  if (s.type === "select") return h("label", {}, s.label + " ", h("select", { onchange: (e) => set(e.target.value) }, s.options.map((o) => h("option", { value: o.value, selected: o.value === s.value }, o.label))));
  return h("label", {}, s.label + " ", h("input", { value: s.value, onchange: (e) => set(e.target.value) }));
}

function onRendererEvent(e) {
  const s = state.surfaces.find((x) => x.surface + ":" + x.id + ":" + x.inst === selected);
  if (e.kind === "ui.event") post("event", e.modalId ? { surface: "modal", id: e.modalId, handler: e.handler, value: e.value } : { ...scopeOf(s), handler: e.handler, value: e.value });
  else if (e.kind === "ui.setting") post("setting", { key: e.key, value: e.value });
  else if (e.kind === "dialog.answer") post("dialog", { value: e.value === true });
  else if (e.kind === "modal.close") post("modal-close");
  else if (e.kind === "copy") post("copy");
}

function draw() {
  if (!state) return;
  $("title").textContent = state.plugin.name + " (" + state.plugin.id + ")";
  $("renderer-kind").textContent = state.renderer === "renderer" ? "drawn by @bathysphere/renderer" : "drawn by the built-in fallback";
  $("contribs").replaceChildren(...state.contributions.map((c) => h("div", {}, h("button", { onclick: () => post("open", c.surface === "gamePageSection" ? { surface: c.surface, id: c.id, appid: Number(prompt("appid", "570")) } : { surface: c.surface, id: c.id }).then((r) => { selected = c.surface + ":" + c.id + ":" + r.result; }) }, c.surface + " " + c.id))));
  $("commands").replaceChildren(...state.commands.map((c) => h("button", { onclick: () => post("command", { id: c.id }) }, c.title)));
  $("settings").replaceChildren(...state.settings.map((s) => h("div", {}, settingControl(s))));
  $("toasts").replaceChildren(...state.toasts.map((t) => h("div", { class: "log" }, t.title + (t.body ? ": " + t.body : ""))));
  $("logs").replaceChildren(...state.logs.map((l) => h("div", { class: "log " + l.level }, l.level + " " + l.msg)));
  const keys = state.surfaces.map((s) => s.surface + ":" + s.id + ":" + s.inst);
  if (!keys.includes(selected)) selected = keys[0] || null;
  $("tabs").replaceChildren(...state.surfaces.map((s, i) => h("button", { class: "surface-tab" + (keys[i] === selected ? " active" : ""), onclick: () => { selected = keys[i]; rendered = null; draw(); } }, s.surface + " " + s.id + " #" + s.inst), h("button", { onclick: () => post("close", { surface: s.surface, id: s.id }) }, "×")));
  const cur = state.surfaces.find((s) => s.surface + ":" + s.id + ":" + s.inst === selected);
  const d = state.dialog;
  if (KIND === "renderer" && cur) $("dialog").replaceChildren();
  if (KIND === "builtin" || !cur) {
    $("dialog").replaceChildren(...(d ? [h("div", { class: "dialog" }, h("b", {}, d.kind + ": " + d.title), h("div", {}, d.body || ""), (d.lines || []).map((l) => h("div", {}, l)), d.url ? h("code", {}, d.url) : null, d.kind === "details" ? h("button", { onclick: () => post("dialog", { value: true }) }, "Close") : [h("button", { onclick: () => post("dialog", { value: true }) }, d.ok || "OK"), " ", h("button", { onclick: () => post("dialog", { value: false }) }, d.cancel || "Cancel")])] : []));
  }
  if (!cur) { if (renderer) { renderer.destroy(); renderer = null; } $("stage").replaceChildren(h("div", { class: "n-unknown" }, "Open a surface on the left.")); return; }
  if (cur.errorCard) { $("stage").replaceChildren(h("div", { class: "card-error" }, "Error card: " + cur.errorCard.code + " at " + (cur.errorCard.pointer || "/") + ": " + cur.errorCard.message)); renderer = null; return; }
  if (KIND === "builtin") {
    const kids = [builtinNode(cur.tree, scopeOf(cur))];
    if (state.modal) kids.push(h("div", { class: "dialog" }, h("button", { onclick: () => post("modal-close") }, "B (close modal)"), builtinNode(state.modal.tree, { surface: "modal", id: state.modal.modalId })));
    $("stage").replaceChildren(...kids);
    return;
  }
  if (!renderer || rendered !== selected) {
    if (renderer) renderer.destroy();
    $("stage").replaceChildren();
    renderer = mod.createRenderer($("stage"), { onEvent: onRendererEvent, pluginName: state.plugin.name, media: (ref) => "/media?u=" + encodeURIComponent(ref), styles: "none", linksEnabled: state.linksEnabled,
      settings: (key) => { const s = state.settings.find((x) => x.key === key); return s ? { ...s } : undefined; },
      instructions: (id) => { const i = state.instructions.find((x) => x.id === id); return i ? { title: i.title, admin: i.admin, steps: i.steps.map((st) => ({ ...st, runsCode: st.command !== undefined && mod.runsCode ? mod.runsCode(st.command) : undefined })) } : undefined; } });
    renderer.render(cur.tree); rendered = selected; modalShown = null; dialogShown = null;
  } else renderer.update(cur.tree);
  if (state.modal && modalShown !== state.modal.modalId) { renderer.openModal(state.modal.modalId, state.modal.tree, state.plugin.name); modalShown = state.modal.modalId; }
  else if (state.modal) renderer.updateModal(state.modal.modalId, state.modal.tree);
  else if (modalShown) { renderer.closeModal(modalShown); modalShown = null; }
  if (d && dialogShown !== d.dialogId) { renderer.openDialog(d); dialogShown = d.dialogId; }
  else if (!d && dialogShown) { renderer.closeDialog(dialogShown); dialogShown = null; }
}

const es = new EventSource("/events");
es.addEventListener("state", (e) => { state = JSON.parse(e.data); draw(); });
</script></body></html>`;
}
