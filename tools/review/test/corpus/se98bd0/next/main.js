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
var toasts = {
  show: (title, body, durationMs) => call("toasts.show", { title, body, durationMs })
};
var settings = {
  get: () => call("settings.get", {})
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
var TIPS = [
  "Look at something far away for 20 seconds.",
  "Roll your shoulders and unclench your hands.",
  "Grab some water.",
  "Stand up and stretch for a minute.",
  "Shake out your thumbs.",
  "Blink a few times. Seriously."
];
var EMPTY_STATS = { reminders: 0, taken: 0 };
var cfg = { minutes: 45, quietHours: true };
var lastBreak = Date.now();
var tipIdx = 0;
var snoozeUntil = 0;

async function loadStats() {
  return { ...EMPTY_STATS, ...(await storage.get("stats") || {}) };
}

async function bump(field) {
  const s = await loadStats();
  s[field] += 1;
  await storage.set("stats", s);
  return s;
}

function quiet(now = new Date()) {
  if (!cfg.quietHours) return false;
  const h = now.getHours();
  return h >= 23 || h < 8;
}

async function tick() {
  const now = Date.now();
  if (now < snoozeUntil || quiet()) return;
  if (now - lastBreak < cfg.minutes * 60000) return;
  lastBreak = now;
  const body = TIPS[tipIdx++ % TIPS.length];
  await toasts.show("Take five", body);
  await bump("reminders");
}

async function tookBreak() {
  lastBreak = Date.now();
  snoozeUntil = 0;
  await bump("taken");
  await call("ui.refresh", { surface: "panel", id: "main" });
}

definePlugin({
  async activate(initial) {
    cfg = { ...cfg, ...initial };
    setInterval(() => tick().catch(() => {}), 30000);
  },
  onSettings(next) {
    cfg = { ...cfg, ...next };
  },
  commands: { "took-break": tookBreak },
  async render() {
    const stats = await loadStats();
    const nextIn = Math.max(0, lastBreak + cfg.minutes * 60000 - Date.now());
    const status = Date.now() < snoozeUntil ? "Snoozed." : `Next reminder in ${Math.ceil(nextIn / 60000)} min.`;
    return ui.panel("Take Five", [
      ui.text(status),
      ui.button("I took a break", tookBreak),
      ui.button("Snooze 30 min", async () => {
        snoozeUntil = Date.now() + 30 * 60000;
      }, "secondary"),
      ui.text(`${stats.reminders} reminders, ${stats.taken} breaks taken`, "muted"),
      ui.button("Reset counters", () => storage.set("stats", { ...EMPTY_STATS }), "secondary")
    ]);
  }
});
