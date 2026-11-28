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
var toasts = {
  show: (title, body, durationMs) => call("toasts.show", { title, body, durationMs })
};
var clipboard = {
  write: (text) => call("clipboard.write", { text })
};
var device = {
  info: () => call("system.info", {})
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
var API_BASE = "/v1/art";
var MAX_RECENT = 20;
var session = null;

async function poll() {
  const cur = await apps.current();
  if (!cur) { session = null; return; }
  if (!session || session.appid !== cur.appid) {
    session = { appid: cur.appid, name: cur.name, since: Date.now() };
    const recent = (await storage.get("recent")) || [];
    recent.unshift({ appid: cur.appid, name: cur.name, at: Date.now() });
    await storage.set("recent", recent.slice(0, MAX_RECENT));
    await toasts.show("Now playing", cur.name);
  }
}

// async function loadGreeting() {
//   const u = await call("steam.user.current", {});
//   return u ? `Hi ${u.persona}` : "";
// }

async function deviceSummary() {
  const info = await device.info();
  return `${info.vendor} ${info.product}`;
}

definePlugin({
  async activate() {
    setInterval(() => poll().catch(() => {}), 15000);
  },
  async render() {
    const recent = (await storage.get("recent")) || [];
    const mins = session ? Math.floor((Date.now() - session.since) / 60000) : 0;
    return ui.panel("Now Playing", [
      ui.text(session ? `${session.name}: ${mins} min this session` : "Nothing running"),
      session ? ui.button("Copy game name", () => clipboard.write(session.name)) : ui.divider(),
      ui.list(recent.map((r) => ui.listItem(r.name, new Date(r.at).toLocaleString()))),
      ui.button("Clear history", () => storage.set("recent", []), "secondary")
    ]);
  }
});
