// built by bathys-plugin build (esbuild); @bathysphere/sdk is bundled below
// node_modules/@bathysphere/sdk/dist/bridge.js
var bridge = globalThis.__bathys;
function call(method, params) {
  return bridge.call(method, params ?? {});
}

// node_modules/@bathysphere/sdk/dist/host.js
var storage = {
  get: (key) => call("storage.get", { key }),
  set: (key, value) => call("storage.set", { key, value }),
  delete: (key) => call("storage.delete", { key }),
  keys: () => call("storage.keys", {})
};
var net = {
  fetch: (url, init = {}) => call("net.fetch", { url, ...init })
};
var device = {
  info: () => call("system.info", {})
};
var tdp = {
  get: () => call("system.tdp.get", {}),
  set: (watts) => call("system.tdp.set", { watts })
};
var gpu = {
  get: () => call("system.gpu.get", {}),
  set: (level, clockMhz) => call("system.gpu.set", { level, clockMhz })
};
// node_modules/@bathysphere/sdk/dist/ui.js
var handlers = new Map();
var nextHandler = 0;
function handler(fn) {
  const id = "h:" + ++nextHandler;
  handlers.set(id, fn);
  return id;
}
var ui = {
  panel: (title, children) => ({ type: "panel", title, children }),
  section: (title, children) => ({ type: "section", title, children }),
  row: (children) => ({ type: "row", gap: 2, children }),
  text: (text, variant = "body") => ({ type: "text", text, variant }),
  badge: (text, tone = "neutral") => ({ type: "badge", text, tone }),
  image: (src, alt, width, height) => ({ type: "image", src, alt, width, height }),
  button: (label, onClick, variant = "primary") => ({ type: "button", label, variant, onClick: handler(onClick) }),
  toggle: (label, value, onChange) => ({ type: "toggle", label, value, onChange: handler(onChange) }),
  slider: (label, min, max, step, value, onChange) => ({ type: "slider", label, min, max, step, value, onChange: handler(onChange) }),
  select: (label, options, value, onChange) => ({ type: "select", label, options, value, onChange: handler(onChange) }),
  textField: (label, value, onSubmit, opts = {}) => ({ type: "textField", label, value, onSubmit: handler(onSubmit), ...opts }),
  list: (children) => ({ type: "list", children }),
  listItem: (label, description, trailing) => ({ type: "listItem", label, description, trailing }),
  divider: () => ({ type: "divider" })
};
// node_modules/@bathysphere/sdk/dist/plugin.js
function definePlugin(def) {
  bridge.onInvoke(async (method, params) => {
    switch (method) {
      case "activate":
        return def.activate ? def.activate(params.settings) : null;
      case "render":
        handlers.clear();
        return def.render(params.surface, params.id, params.ctx);
      case "ui.event": {
        const fn = handlers.get(params.handler);
        return fn ? fn(params.value) : null;
      }
      case "event":
        return def.onEvent ? def.onEvent(params.name, params.payload) : null;
      case "command":
        return def.commands && def.commands[params.id] ? def.commands[params.id](params.ctx) : null;
      case "settings.changed":
        return def.onSettings ? def.onSettings(params.settings) : null;
      default:
        return null;
    }
  });
}

// src/main.js
var API = "https://presets.example.org/v1";
var CACHE_MS = 24 * 60 * 60 * 1000;
var state = { online: true, confirming: null, applied: null };

function slug(model) {
  return String(model || "unknown").toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "").slice(0, 40);
}

function valid(p, limits) {
  return p && typeof p.id === "string" && /^[a-z0-9-]{1,40}$/.test(p.id) &&
    Number.isFinite(p.tdp) && p.tdp >= limits.min && p.tdp <= limits.max &&
    (p.gpuMhz === null || Number.isFinite(p.gpuMhz) && p.gpuMhz >= 200 && p.gpuMhz <= 1600) &&
    typeof p.notes === "string" && p.notes.length <= 280;
}

async function presetsFor(appid) {
  const key = `presets:${appid}`;
  const cached = await storage.get(key);
  if (cached && Date.now() - cached.at < CACHE_MS) return cached.list;
  if (!state.online) return cached ? cached.list : [];
  const info = await device.info();
  const limits = await tdp.get();
  const res = await net.fetch(`${API}/presets?appid=${encodeURIComponent(appid)}&device=${slug(info.product)}`);
  if (res.status !== 200) return cached ? cached.list : [];
  const list = (JSON.parse(res.body).presets || []).filter((p) => valid(p, limits)).slice(0, 10);
  await storage.set(key, { at: Date.now(), list });
  return list;
}

async function apply(p) {
  const limits = await tdp.get();
  const watts = Math.min(limits.max, Math.max(limits.min, Math.round(p.tdp)));
  await tdp.set(watts);
  if (p.gpuMhz) await gpu.set("manual", Math.min(1600, Math.max(200, Math.round(p.gpuMhz))));
  state.applied = p.id;
}

async function share(appid) {
  const info = await device.info();
  const current = await tdp.get();
  const payload = { appid, device: slug(info.product), tdp: current.watts };
  state.confirming = payload;
  return payload;
}

async function upload() {
  if (!state.confirming) return;
  await net.fetch(`${API}/presets`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(state.confirming) });
  state.confirming = null;
}

definePlugin({
  async activate() {
    state.online = (await storage.get("online")) !== false;
  },
  async render(surface, id, ctx) {
    if (state.confirming) {
      return ui.section("Share this preset?", [
        ui.text("This exact data will be sent to presets.example.org:", "caption"),
        ui.text(JSON.stringify(state.confirming), "mono"),
        ui.button("Share", upload),
        ui.button("Cancel", () => { state.confirming = null; }, "secondary")
      ]);
    }
    const list = await presetsFor(ctx.appid);
    return ui.section("Community presets", [
      ui.toggle("Online presets", state.online, async (v) => {
        state.online = !!v;
        await storage.set("online", state.online);
      }),
      ...list.map((p) => ui.button(`Apply ${p.tdp} W${p.gpuMhz ? ` / ${p.gpuMhz} MHz` : ""}${state.applied === p.id ? " (applied)" : ""}`, () => apply(p))),
      ui.button("Share my current settings", () => share(ctx.appid), "secondary")
    ]);
  }
});
