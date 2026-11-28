// SPDX-License-Identifier: MIT
// Browser side of the bathys-plugin dev page. State comes from fake-host's preview API (proxied by
// the dev server): GET /events (server-sent `state`), POST /api/<action>. Build and reload news
// comes from GET /dev/events. Trees are drawn by @bathysphere/renderer (/renderer/index.js) in a
// 1280x800 frame; its focus engine takes the keyboard (on the frame) and the Gamepad API.
const CONFIG = window.__BATHYS_DEV__;
const W = CONFIG.width;
const H = CONFIG.height;
const $ = (id) => document.getElementById(id);
const h = (tag, attrs, ...kids) => {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (k.startsWith("on")) e.addEventListener(k.slice(2), v);
    else if (v !== undefined && v !== null && v !== false) e.setAttribute(k, v === true ? "" : String(v));
  }
  for (const c of kids.flat()) if (c !== null && c !== undefined) e.append(c instanceof Node ? c : String(c));
  return e;
};
const post = (path, body) =>
  fetch("/api/" + path, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body || {}) })
    .then((r) => r.json())
    .then((r) => {
      if (!r.ok) hostNote("warn", path + ": " + r.error);
      return r;
    });

const EVENT_PAYLOADS = {
  "app.started": { appid: 570 },
  "app.stopped": { appid: 570 },
  "gamePage.opened": { appid: 570 },
  "steam.apps.running": { appids: [570] },
  "battery.changed": { percent: 42, charging: false, ac: false },
  "power.ac": { online: true },
  "hardware.changed": { knob: "tdp", reason: "changed" },
  "session.suspend": {},
  "session.resume": {},
  "overlay.shown": {},
  "overlay.hidden": {},
};

const dev = (window.__bsDev = {
  state: null,
  status: null,
  renderer: null,
  renderedKey: null,
  renderedTree: null,
  modalShown: null,
  dialogShown: null,
  selected: null,
  lastToast: null,
  generation: -1,
  events: [],
  notes: [],
});

let mod = null;
if (CONFIG.renderer) mod = await import("/renderer/index.js");

function hostNote(level, msg) {
  dev.notes.push({ level, msg, source: "dev" });
  drawLogs();
}

// --- the frame ---------------------------------------------------------------------------------

function fit() {
  const vp = $("viewport").getBoundingClientRect();
  const s = Math.min(1, vp.width / W, vp.height / H);
  $("frame-wrap").style.width = W * s + "px";
  $("frame-wrap").style.height = H * s + "px";
  $("frame").style.transform = "scale(" + s + ")";
  dev.scale = s;
  $("frame-info").textContent = W + "×" + H + (s < 1 ? " shown at " + Math.round(s * 100) + "%" : "") + (CONFIG.renderer ? " · @bathysphere/renderer" : " · fake-host's fallback renderer (no focus engine)");
}
new ResizeObserver(fit).observe($("viewport"));
window.addEventListener("resize", fit);
fit();
$("frame").addEventListener("pointerdown", () => $("frame").focus());

const keyOf = (s) => s.surface + ":" + s.id + ":" + (s.ctx && s.ctx.appid !== undefined && s.surface === "gamePageSection" ? s.ctx.appid : "");
const scopeOf = (s) => ({ surface: s.surface, id: s.id, inst: s.inst });
const current = () => (dev.state ? dev.state.surfaces.find((s) => keyOf(s) === dev.selected) : undefined);

function onRendererEvent(e) {
  dev.events.push(e);
  const s = current();
  if (e.kind === "ui.event") {
    if (e.modalId) post("event", { surface: "modal", id: e.modalId, handler: e.handler, value: e.value });
    else if (s) post("event", { ...scopeOf(s), handler: e.handler, value: e.value });
  } else if (e.kind === "ui.setting") post("setting", { key: e.key, value: e.value });
  else if (e.kind === "dialog.answer") post("dialog", { value: e.value === true });
  else if (e.kind === "modal.close") post("modal-close");
  else if (e.kind === "copy") post("copy");
  else if (e.kind === "link.open") hostNote("warn", "link.open " + e.href + ": links are not emulated by fake-host");
}

function destroyRenderer() {
  if (dev.renderer) dev.renderer.destroy();
  dev.renderer = null;
  dev.renderedKey = null;
  dev.renderedTree = null;
  dev.modalShown = null;
  dev.dialogShown = null;
}

function placeholder(text) {
  destroyRenderer();
  $("stage").replaceChildren(h("div", { class: "placeholder" }, text));
}

function createRenderer() {
  $("stage").replaceChildren();
  const st = dev.state;
  dev.renderer = mod.createRenderer($("stage"), {
    onEvent: onRendererEvent,
    onClose: () => {
      const s = current();
      if (s) post("close", { surface: s.surface, id: s.id });
    },
    pluginName: st.plugin.name,
    media: (ref) => "/media?u=" + encodeURIComponent(ref),
    styles: "none",
    theme: "dark",
    input: { keyboard: $("frame"), gamepad: true, pointer: true },
    linksEnabled: st.linksEnabled,
    settings: (key) => {
      const s = (dev.state.settings || []).find((x) => x.key === key);
      return s ? { ...s } : undefined;
    },
    instructions: (id) => {
      const i = (dev.state.instructions || []).find((x) => x.id === id);
      return i ? { title: i.title, admin: i.admin, steps: i.steps.map((st2) => ({ ...st2, runsCode: st2.command !== undefined && mod.runsCode ? mod.runsCode(st2.command) : undefined })) } : undefined;
    },
  });
}

function drawStage() {
  const st = dev.state;
  if (!CONFIG.renderer) {
    // Without the renderer, the frame shows fake-host's own fallback page.
    if (!$("stage").querySelector("iframe")) $("stage").replaceChildren(h("iframe", { src: "/fallback", title: "fake-host preview" }));
    return;
  }
  const cur = current();
  if (!st || !cur) return placeholder(st && st.surfaces.length === 0 ? "Open a surface on the left." : "Waiting for the plugin…");
  if (cur.errorCard) {
    destroyRenderer();
    $("stage").replaceChildren(h("div", { class: "card-error" }, "Error card: " + cur.errorCard.code + " at " + (cur.errorCard.pointer || "/") + ": " + cur.errorCard.message));
    return;
  }
  const key = keyOf(cur);
  const text = JSON.stringify(cur.tree);
  if (!dev.renderer || dev.renderedKey !== key) {
    destroyRenderer();
    createRenderer();
    dev.renderer.render(cur.tree);
    dev.renderedKey = key;
    $("frame").focus();
  } else if (text !== dev.renderedTree) {
    // Same surface (also after a hot reload, with a new inst): keep focus by key.
    dev.renderer.update(cur.tree);
  }
  dev.renderedTree = text;
  if (st.modal && dev.modalShown !== st.modal.modalId) {
    if (dev.modalShown) dev.renderer.closeModal(dev.modalShown);
    dev.renderer.openModal(st.modal.modalId, st.modal.tree, st.plugin.name);
    dev.modalShown = st.modal.modalId;
  } else if (st.modal) dev.renderer.updateModal(st.modal.modalId, st.modal.tree);
  else if (dev.modalShown) {
    dev.renderer.closeModal(dev.modalShown);
    dev.modalShown = null;
  }
  const d = st.dialog;
  if (d && dev.dialogShown !== d.dialogId) {
    if (dev.dialogShown) dev.renderer.closeDialog(dev.dialogShown);
    dev.renderer.openDialog(d);
    dev.dialogShown = d.dialogId;
  } else if (!d && dev.dialogShown) {
    dev.renderer.closeDialog(dev.dialogShown);
    dev.dialogShown = null;
  }
  // New toasts appear in the frame, as hostd's renderers draw them.
  const toasts = st.toasts || [];
  const last = toasts.length ? JSON.stringify(toasts[toasts.length - 1]) : null;
  if (last !== dev.lastToast) {
    const prev = dev.lastToast === null ? -1 : toasts.findIndex((t) => JSON.stringify(t) === dev.lastToast);
    for (const t of toasts.slice(prev + 1)) dev.renderer.toast(t.title, t.body);
    dev.lastToast = last;
  }
}

// --- the side panels ------------------------------------------------------------------------------

function settingControl(s) {
  const set = (value) => post("setting", { key: s.key, value });
  if (s.type === "toggle") return h("label", { class: "row" }, h("input", { type: "checkbox", checked: s.value, onchange: (e) => set(e.target.checked) }), s.label);
  if (s.type === "slider") return h("label", { class: "row" }, s.label, h("input", { type: "range", min: s.min, max: s.max, step: s.step, value: s.value, onchange: (e) => set(Number(e.target.value)) }), String(s.value));
  if (s.type === "select") return h("label", { class: "row" }, s.label, h("select", { onchange: (e) => set(e.target.value) }, s.options.map((o) => h("option", { value: o.value, selected: o.value === s.value }, o.label))));
  return h("label", { class: "row" }, s.label, h("input", { value: s.value, onchange: (e) => set(e.target.value) }));
}

function drawSide() {
  const st = dev.state;
  const status = dev.status;
  if (st) {
    $("title").textContent = st.plugin.name;
    $("meta").textContent = st.plugin.id + (status && status.plugin ? " · " + status.plugin.mode + " mode" : "");
    $("contribs").replaceChildren(
      ...st.contributions.map((c) => {
        if (c.surface === "gamePageSection") {
          const appid = h("input", { type: "number", value: "570", min: "1", title: "appid" });
          return h("div", { class: "row" }, h("button", { type: "button", onclick: () => open(c, Number(appid.value)) }, "game page " + c.id), appid);
        }
        return h("div", { class: "row" }, h("button", { type: "button", onclick: () => open(c) }, c.surface + " " + c.id));
      }),
    );
    $("commands").replaceChildren(...(st.commands.length ? st.commands.map((c) => h("button", { type: "button", onclick: () => post("command", { id: c.id }) }, c.title)) : [h("div", { class: "muted" }, "none")]));
    $("settings").replaceChildren(...(st.settings.length ? st.settings.map((s) => settingControl(s)) : [h("div", { class: "muted" }, "none")]));
    const keys = st.surfaces.map(keyOf);
    if (!keys.includes(dev.selected)) dev.selected = keys[0] || null;
    $("tabs").replaceChildren(
      ...st.surfaces.map((s, i) =>
        h(
          "span",
          {},
          h("button", { type: "button", class: "tab" + (keys[i] === dev.selected ? " active" : ""), onclick: () => select(keys[i]) }, s.surface + " " + s.id + (s.ctx && s.ctx.appid !== undefined ? " (" + s.ctx.appid + ")" : "") + " #" + s.inst),
          h("button", { type: "button", title: "close", onclick: () => post("close", { surface: s.surface, id: s.id }) }, "×"),
        ),
      ),
    );
  }
  const b = status && status.build;
  const box = $("build");
  if (!b) {
    box.className = "build";
    box.textContent = "building…";
  } else if (b.ok) {
    box.className = "build ok";
    const warn = b.diagnostics.filter((d) => d.severity === "warning").length;
    box.textContent = "built in " + b.ms + " ms · " + (b.mainBytes || 0) + " bytes" + (warn ? " · " + warn + " warning" + (warn === 1 ? "" : "s") : "") + " · generation " + status.generation;
  } else {
    box.className = "build fail";
    box.textContent = "build failed (the last good build keeps running)";
  }
  const overlay = $("overlay");
  if (b && !b.ok) {
    overlay.hidden = false;
    overlay.replaceChildren(
      h("h3", {}, "Build failed"),
      ...b.diagnostics
        .filter((d) => d.severity === "error")
        .map((d) => h("div", {}, (d.file ? d.file + (d.line ? ":" + d.line + (d.column ? ":" + d.column : "") : d.pointer !== undefined ? "#" + d.pointer : "") + ": " : "") + d.message + " [" + d.code + "]")),
    );
  } else if (dev.startError) {
    overlay.hidden = false;
    overlay.replaceChildren(h("h3", {}, "The plugin did not start"), h("div", {}, dev.startError));
  } else overlay.hidden = true;
}

function drawLogs() {
  const st = dev.state;
  $("toasts").replaceChildren(...((st && st.toasts) || []).map((t) => h("div", { class: "log" }, t.title + (t.body ? ": " + t.body : ""))));
  const logs = [...((st && st.logs) || []), ...dev.notes.slice(-50)];
  $("logs").replaceChildren(...logs.slice(-300).map((l) => h("div", { class: "log " + l.level + (l.source === "host" || l.source === "dev" ? " host" : "") }, l.level + " " + l.msg)));
  $("logs").scrollTop = $("logs").scrollHeight;
}

function drawEvents() {
  const sel = h("select", {}, Object.keys(EVENT_PAYLOADS).map((n) => h("option", { value: n }, n)));
  const payload = h("textarea", {}, JSON.stringify(EVENT_PAYLOADS["app.started"]));
  sel.addEventListener("change", () => (payload.value = JSON.stringify(EVENT_PAYLOADS[sel.value])));
  const result = h("span", { class: "muted" });
  const emit = () => {
    let p;
    try {
      p = JSON.parse(payload.value || "{}");
    } catch (e) {
      result.textContent = "payload is not JSON";
      return;
    }
    post("emit", { name: sel.value, payload: p }).then((r) => (result.textContent = r.ok ? (r.result ? "delivered" : "not delivered (not subscribed, or no permission)") : r.error));
  };
  $("events").replaceChildren(sel, payload, h("div", { class: "row" }, h("button", { type: "button", onclick: emit }, "Emit"), result));
}

function open(c, appid) {
  post("open", c.surface === "gamePageSection" ? { surface: c.surface, id: c.id, appid } : { surface: c.surface, id: c.id }).then((r) => {
    if (r.ok) {
      dev.selected = c.surface + ":" + c.id + ":" + (c.surface === "gamePageSection" ? appid : "");
      draw();
    }
  });
}

function select(key) {
  dev.selected = key;
  draw();
}

function draw() {
  drawSide();
  drawStage();
  drawLogs();
}

// --- streams --------------------------------------------------------------------------------------

let es = null;
function connectState() {
  if (es) es.close();
  es = new EventSource("/events");
  es.addEventListener("state", (e) => {
    dev.state = JSON.parse(e.data);
    dev.startError = null;
    draw();
  });
}

function flash(text) {
  const f = $("flash");
  f.textContent = text;
  f.hidden = false;
  clearTimeout(flash.t);
  flash.t = setTimeout(() => (f.hidden = true), 900);
}

const devEs = new EventSource("/dev/events");
devEs.addEventListener("status", (e) => {
  dev.status = JSON.parse(e.data);
  dev.generation = dev.status.generation;
  if (dev.status.running) connectState();
  draw();
});
devEs.addEventListener("dev", (e) => {
  const ev = JSON.parse(e.data);
  if (!dev.status) dev.status = { generation: 0, build: null, running: false };
  if (ev.type === "build") dev.status.build = ev.build;
  if (ev.type === "reload") {
    dev.status.generation = ev.generation;
    dev.status.running = true;
    dev.startError = null;
    // A new host means a new upstream stream; a restart keeps the stream, which pushes the new trees.
    if (ev.how !== "restart" || !es) connectState();
    flash(ev.how === "restart" ? "reloaded" : "started");
    fetch("/dev/status").then((r) => r.json()).then((s) => {
      dev.status = s;
      drawSide();
    });
  }
  if (ev.type === "error") dev.startError = ev.message;
  dev.generation = dev.status.generation;
  drawSide();
});

$("rebuild").addEventListener("click", () => fetch("/dev/rebuild", { method: "POST" }));
drawEvents();
draw();
dev.ready = true;
