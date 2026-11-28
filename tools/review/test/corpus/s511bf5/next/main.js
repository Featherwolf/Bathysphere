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
var apps = {
  list: (opts = {}) => call("steam.apps.list", opts),
  details: (appid) => call("steam.apps.details", { appid }),
  current: () => call("steam.apps.current", {})
};
var user = {
  current: () => call("steam.user.current", {})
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
var EVERY_MS = 10 * 60 * 1000;
var KEEP_DAYS = 120;
var prefix = "anon:";
var persona = "";
var last = null;

function day(t) {
  return new Date(t).toISOString().slice(0, 10);
}

async function snapshot() {
  const list = await apps.list({ installedOnly: false });
  const out = {};
  for (const a of list) out[a.appid] = a.playtimeMinutes || 0;
  return out;
}

async function tick() {
  const now = Date.now();
  const snap = await snapshot();
  if (last) {
    const key = prefix + "day:" + day(now);
    const journal = await storage.get(key) || {};
    const wall = Math.ceil((now - last.at) / 60000);
    for (const [appid, minutes] of Object.entries(snap)) {
      const delta = minutes - (last.snap[appid] || 0);
      if (delta <= 0) continue;
      const here = Math.min(delta, wall);
      journal[appid] = (journal[appid] || 0) + here;
      if (delta > here) journal.elsewhere = (journal.elsewhere || 0) + (delta - here);
    }
    await storage.set(key, journal);
  }
  last = { at: now, snap };
  await prune(now);
}

async function prune(now) {
  const cutoff = day(now - KEEP_DAYS * 24 * 60 * 60 * 1000);
  for (const k of await storage.keys()) {
    const m = /day:(\d{4}-\d{2}-\d{2})$/.exec(k);
    if (m && m[1] < cutoff) await storage.delete(k);
  }
}

definePlugin({
  async activate() {
    const u = await user.current();
    if (u) {
      prefix = `u${u.steamid}:`;
      persona = u.persona;
    }
    setInterval(() => tick().catch(() => {}), EVERY_MS);
    await tick();
  },
  async render() {
    const today = await storage.get(prefix + "day:" + day(Date.now())) || {};
    const rows = Object.entries(today).filter(([k]) => k !== "elsewhere").sort((a, b) => b[1] - a[1]).slice(0, 10);
    return ui.panel(persona ? `${persona}'s diary` : "Playtime Diary", [
      ui.list(rows.map(([appid, m]) => ui.listItem(`App ${appid}`, null, `${m} min`))),
      today.elsewhere ? ui.text(`${today.elsewhere} min played on other devices`, "muted") : ui.divider()
    ]);
  }
});
