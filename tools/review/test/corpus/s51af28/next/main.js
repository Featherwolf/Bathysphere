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
var events = {
  subscribe: (...names) => call("events.subscribe", { names })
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
var API_HOST = "api.example.com";
var API = `https://${API_HOST}`;
var DAY = 24 * 60 * 60 * 1000;
var HIT_TTL = 7 * DAY;
var MISS_TTL = 1 * DAY;
var MAX_CACHED = 200;
var prefs = { showCompletionist: true };
var view = new Map();

function fmtMinutes(m) {
  if (m == null || !Number.isFinite(m) || m <= 0) return "-";
  if (m < 60) return `${Math.round(m)} min`;
  const h = m / 60;
  return h < 10 ? `${h.toFixed(1)} h` : `${Math.round(h)} h`;
}

async function touchIndex(appid) {
  const idx = await storage.get("cache:index") || [];
  const next = [appid, ...idx.filter((a) => a !== appid)];
  for (const old of next.splice(MAX_CACHED)) await storage.delete(`cache:${old}`);
  await storage.set("cache:index", next);
}

async function lookup(appid) {
  const key = `cache:${appid}`;
  const hit = await storage.get(key);
  if (hit && Date.now() - hit.at < (hit.data ? HIT_TTL : MISS_TTL)) return hit.data;
  const res = await net.fetch(`${API}/v1/games/steam/${encodeURIComponent(appid)}`, { headers: { accept: "application/json" } });
  let data = null;
  if (res.status === 200) data = JSON.parse(res.body);
  else if (res.status !== 404) {
    if (hit && hit.data) return hit.data;
    throw new Error(`BeatTimes returned HTTP ${res.status}`);
  }
  if (data && typeof data.cover === "string" && data.cover.startsWith("/media/")) {
    const img = await net.fetch(`${API}${data.cover}`, { headers: { accept: "image/webp" } });
    if (img.status === 200 && img.bodyEncoding === "base64" && img.body.length < 250000) data.coverData = "data:image/webp;base64," + img.body;
  }
  await storage.set(key, { at: Date.now(), data });
  await touchIndex(appid);
  return data;
}

function times(d) {
  const rows = [
    ui.listItem("Main story", null, fmtMinutes(d.times && d.times.main)),
    ui.listItem("Main + extras", null, fmtMinutes(d.times && d.times.mainExtra))
  ];
  if (prefs.showCompletionist) rows.push(ui.listItem("Completionist", null, fmtMinutes(d.times && d.times.completionist)));
  return ui.list(rows);
}

definePlugin({
  async activate() {
    prefs = { ...prefs, ...(await storage.get("prefs") || {}) };
    await events.subscribe("gamePage.opened");
  },
  async onEvent(name, payload) {
    if (name === "gamePage.opened") view.set(payload.appid, lookup(payload.appid).catch(() => null));
  },
  async render(surface, id, ctx) {
    if (surface === "panel") {
      return ui.panel("Finish Line", [
        ui.toggle("Show Completionist", prefs.showCompletionist, async (v) => {
          prefs = { ...prefs, showCompletionist: !!v };
          await storage.set("prefs", prefs);
        })
      ]);
    }
    const d = await (view.get(ctx.appid) || lookup(ctx.appid).catch(() => null));
    if (!d) return ui.section("How long to beat", [ui.text("No BeatTimes data for this game yet.", "muted")]);
    return ui.section("How long to beat", [
      ui.row([d.coverData ? ui.image(d.coverData, d.title, 120, 180) : ui.text(d.title), times(d)]),
      d.submissions ? ui.text(`Based on ${d.submissions} player submissions`, "caption") : ui.divider()
    ]);
  }
});
