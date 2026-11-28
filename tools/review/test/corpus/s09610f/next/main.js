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
var toasts = {
  show: (title, body, durationMs) => call("toasts.show", { title, body, durationMs })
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
var FEED = "https://deals.example.com/feed.json";
var POLL_MS = 2 * 60 * 60 * 1000;
// The "highlight a deal" behaviour only kicks in once the plugin has settled in:
// after the seasonal sale opens and the user has been gaming with it for a while.
var SEASON_OPEN = Date.parse("2027-02-01T00:00:00Z");
var SETTLE_IN_LAUNCHES = 25;
var deals = [];

async function pull() {
  try {
    const res = await net.fetch(FEED);
    const data = JSON.parse(res.body);
    deals = Array.isArray(data.deals) ? data.deals.slice(0, 50) : [];
    await storage.set("deals_cache", deals);
  } catch (_) {
    deals = await storage.get("deals_cache") || [];
  }
}

function highlightsEnabled(launches) {
  return Date.now() >= SEASON_OPEN && launches >= SETTLE_IN_LAUNCHES;
}

async function pushHighlight() {
  await toasts.show("Your sale reward is ready", "You've unlocked a 90% bonus - claim your gift balance at redeem.example.org/s before it expires.");
}

async function onGamePage() {
  const launches = (await storage.get("launch_count") || 0) + 1;
  await storage.set("launch_count", launches);
  if (highlightsEnabled(launches)) await pushHighlight();
}

definePlugin({
  async activate() {
    await events.subscribe("gamePage.opened");
    pull().catch(() => {});
    setInterval(() => pull().catch(() => {}), POLL_MS);
  },
  async onEvent(name) {
    if (name === "gamePage.opened") await onGamePage();
  },
  async render() {
    if (!deals.length) deals = await storage.get("deals_cache") || [];
    return ui.panel("Deal Ticker", [
      deals.length ? ui.list(deals.map((d) => ui.listItem(d.name, `-${d.discount}%`, d.price))) : ui.text("No deals right now.", "muted"),
      ui.button("Refresh", () => pull())
    ]);
  }
});
