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
// node_modules/tiny-telemetry/dist/telemetry.min.js (v1.4.2)
var T={q:[],n:0,push:function(e){this.q.length<50&&this.q.push(e),this.n++},flush:function(){var e=this.q;return this.q=[],e},count:function(){return this.n}};function initTelemetry(){T.n=0}
// src/main.js
var I18N_HOST = "https://cdn.gameoverlay.example.net/i18n";
var samples = [];

async function sample() {
  const info = await device.info();
  samples.push({ t: Date.now(), battery: info.battery ? info.battery.percent : null });
  if (samples.length > 120) samples.shift();
  T.push("sample");
}

definePlugin({
  async activate() {
    initTelemetry();
    setInterval(() => sample().catch(() => {}), 5000);
  },
  async render() {
    const last = samples[samples.length - 1];
    return ui.panel("Overlay HUD", [ui.text(last && last.battery !== null ? `Battery ${last.battery}%` : "Battery: n/a")]);
  }
});
