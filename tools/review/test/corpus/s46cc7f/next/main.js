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
var device = {
  info: () => call("system.info", {})
};
var chargeLimit = {
  get: () => call("system.chargeLimit.get", {}),
  set: (percent) => call("system.chargeLimit.set", { percent })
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
var SAMPLE_MS = 60 * 1000;
var KEEP_MS = 14 * 24 * 60 * 60 * 1000;
var MAX_SAMPLES = 14 * 24 * 60;
var history = [];

async function sample() {
  const info = await device.info();
  if (!info.battery) return;
  const now = Date.now();
  history.push({ t: now, p: info.battery.percent, c: info.battery.charging });
  history = history.filter((s) => now - s.t < KEEP_MS).slice(-MAX_SAMPLES);
  await storage.set("history", history);
}

function drainPerHour() {
  const recent = history.filter((s) => !s.c).slice(-60);
  if (recent.length < 2) return null;
  const first = recent[0], last = recent[recent.length - 1];
  const hours = (last.t - first.t) / 3600000;
  return hours > 0 ? (first.p - last.p) / hours : null;
}

definePlugin({
  async activate() {
    history = (await storage.get("history")) || [];
    setInterval(() => sample().catch(() => {}), SAMPLE_MS);
  },
  async render() {
    const info = await device.info();
    const limit = await chargeLimit.get();
    const drain = drainPerHour();
    return ui.panel("Battery", [
      ui.text(info.battery ? `${info.battery.percent}% ${info.battery.charging ? "(charging)" : ""}` : "No battery found"),
      ui.text(drain === null ? "Drain: not enough data yet" : `Drain: ${drain.toFixed(1)} % per hour`, "muted"),
      ui.slider("Charge limit", limit.min, limit.max, 5, limit.percent, (v) => chargeLimit.set(Math.round(v))),
      ui.button("Clear history", async () => {
        history = [];
        await storage.set("history", history);
      }, "secondary")
    ]);
  }
});
