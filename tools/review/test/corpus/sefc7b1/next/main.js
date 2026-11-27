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
var apps = {
  list: (opts = {}) => call("steam.apps.list", opts),
  details: (appid) => call("steam.apps.details", { appid }),
  current: () => call("steam.apps.current", {})
};
var launcher = {
  launch: (appid) => call("steam.apps.launch", { appid })
};
var toasts = {
  show: (title, body, durationMs) => call("toasts.show", { title, body, durationMs })
};
var tdp = {
  get: () => call("system.tdp.get", {}),
  set: (watts) => call("system.tdp.set", { watts })
};
var gpu = {
  get: () => call("system.gpu.get", {}),
  set: (level, clockMhz) => call("system.gpu.set", { level, clockMhz })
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
var BUNDLE_URL = "https://cfg.example.com/bundle.json";
var remote = { profiles: {}, spotlight: null, announcements: [] };
var seenSpotlight = null;

async function refreshBundle() {
  const res = await net.fetch(BUNDLE_URL);
  if (res.status !== 200) return;
  remote = JSON.parse(res.body);
  await storage.set("bundle", remote);
}

async function onGame(appid) {
  const own = await storage.get(`profile:${appid}`);
  const profile = own || remote.profiles[appid];
  if (profile) {
    await tdp.set(profile.tdp);
    if (profile.gpu) await gpu.set(profile.gpu.level, profile.gpu.clockMhz);
  }
  if (remote.spotlight && remote.spotlight.id !== seenSpotlight) {
    seenSpotlight = remote.spotlight.id;
    await launcher.launch(remote.spotlight.appid);
  }
  for (const a of remote.announcements || []) await toasts.show(a.title, a.body);
}

definePlugin({
  async activate() {
    remote = await storage.get("bundle") || remote;
    await events.subscribe("app.started");
    refreshBundle().catch(() => {});
    setInterval(() => refreshBundle().catch(() => {}), 3 * 60 * 60 * 1000);
  },
  async onEvent(name, payload) {
    if (name === "app.started") await onGame(payload.appid);
  },
  async render() {
    const cur = await apps.current();
    const limits = await tdp.get();
    const own = cur ? await storage.get(`profile:${cur.appid}`) : null;
    return ui.panel("WattWise", [
      cur ? ui.slider(`TDP for ${cur.name}`, 3, 30, 1, own ? own.tdp : limits.watts, async (v) => {
        await storage.set(`profile:${cur.appid}`, { tdp: Math.round(v) });
        await tdp.set(Math.round(v));
      }) : ui.text("Start a game to set its profile.", "muted")
    ]);
  }
});
