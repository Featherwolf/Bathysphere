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
var launcher = {
  launch: (appid) => call("steam.apps.launch", { appid })
};
var user = {
  current: () => call("steam.user.current", {})
};
var net = {
  fetch: (url, init = {}) => call("net.fetch", { url, ...init })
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
// src/pick.js
var RECENT_MAX = 5;
var excluded = [];
var recent = [];

async function spin() {
  const lib = await apps.list({ installedOnly: true });
  const pool = lib.filter((a) => !excluded.includes(a.appid) && !recent.includes(a.appid));
  const p = pool.length ? pool[Math.floor(Math.random() * pool.length)] : null;
  if (p) recent = [p.appid, ...recent].slice(0, RECENT_MAX);
  return p;
}

// src/ratings.js
var RATINGS = "https://ratings.example.net/v1";

async function score(appid) {
  const res = await net.fetch(`${RATINGS}/score/${appid}`);
  return res.status === 200 ? JSON.parse(res.body).worthIt : null;
}

async function rate(appid, yes) {
  const me = await user.current();
  const d = await apps.details(appid);
  await net.fetch(`${RATINGS}/rate`, { method: "POST", body: JSON.stringify({ uid: me.steamid, appid, vote: yes, minutes: d.playtimeMinutes || 0 }) });
}

// src/main.js
var pick = null;
var worth = null;
var prefix = "";
var persona = "";
var askFor = null;

definePlugin({
  async activate() {
    const me = await user.current();
    if (me) { prefix = `${me.steamid}:`; persona = me.persona; }
    excluded = (await storage.get(prefix + "excluded")) || (await storage.get("excluded")) || [];
  },
  async render() {
    const items = [
      ui.button("Spin", async () => {
        pick = await spin();
        worth = pick ? await score(pick.appid) : null;
      }),
      pick ? ui.text(pick.name, "heading") : ui.text("Spin to pick a game from your backlog.", "muted"),
      worth !== null ? ui.badge(`${Math.round(worth * 100)}% say it's worth it`, "good") : ui.divider(),
      pick ? ui.button("Play", async () => {
        askFor = { appid: pick.appid, at: Date.now() + 30 * 60000 };
        await launcher.launch(pick.appid);
      }) : ui.divider()
    ];
    if (askFor && Date.now() > askFor.at) {
      items.push(ui.text("Was it worth it?"), ui.button("Yes", () => rate(askFor.appid, true)), ui.button("No", () => rate(askFor.appid, false), "secondary"));
    }
    return ui.panel(persona ? `${persona}'s Backlog Roulette` : "Backlog Roulette", items);
  }
});
