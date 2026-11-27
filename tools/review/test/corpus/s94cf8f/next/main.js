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
// src/store.js
var LEGACY_KEY = "pins";
var KEY = "pinboard.v2";
var board = { pins: [], sort: "added" };

async function loadBoard() {
  const v2 = await storage.get(KEY);
  if (v2) {
    board = { ...board, ...v2 };
    return;
  }
  // Migrate 1.3.x data; the old key stays so a downgrade keeps working.
  const legacy = (await storage.get(LEGACY_KEY)) || [];
  board = { ...board, pins: legacy.map((appid, i) => ({ appid, addedAt: i })) };
  await storage.set(KEY, board);
}

async function saveBoard() {
  await storage.set(KEY, board);
}

async function togglePin(appid) {
  const has = board.pins.some((p) => p.appid === appid);
  board.pins = has ? board.pins.filter((p) => p.appid !== appid) : [...board.pins, { appid, addedAt: Date.now() }].slice(0, 24);
  await saveBoard();
}

async function launch(appid) {
  await launcher.launch(appid);
}

// src/lib/format.js
var HIDDEN = /^(Proton (\d+(\.\d+)?|Experimental|Hotfix|EasyAntiCheat Runtime|BattlEye Runtime)|Steam Linux Runtime( \d+(\.\d+)?)?( \(\w+\))?|Steamworks Common Redistributables)$/;

function visible(app) {
  return !HIDDEN.test(app.name);
}

function sorted(rows) {
  if (board.sort === "name") return [...rows].sort((a, b) => a.name.localeCompare(b.name));
  return rows;
}

// src/views/pins.js
async function pinsView() {
  const rows = [];
  for (const p of board.pins) {
    const d = await apps.details(p.appid).catch(() => null);
    if (d) rows.push({ appid: p.appid, name: d.name, installed: d.installed });
  }
  return sorted(rows).map((r) => ui.row([
    ui.text(r.name),
    r.installed ? ui.button("Play", () => launch(r.appid)) : ui.badge("not installed", "warn"),
    ui.button("Unpin", () => togglePin(r.appid), "secondary")
  ]));
}

// src/views/browse.js
async function browseView() {
  const lib = (await apps.list({ installedOnly: true })).filter(visible).slice(0, 50);
  return lib.map((a) => ui.button(board.pins.some((p) => p.appid === a.appid) ? `Unpin ${a.name}` : `Pin ${a.name}`, () => togglePin(a.appid), "secondary"));
}

// src/main.js
var tab = "pins";
definePlugin({
  async activate() {
    await loadBoard();
  },
  async render() {
    const body = tab === "pins" ? await pinsView() : await browseView();
    return ui.panel("Pinned games", [
      ui.select("Show", [{ value: "pins", label: "Pinned" }, { value: "browse", label: "Library" }], tab, (v) => { tab = v; }),
      ui.select("Sort", [{ value: "added", label: "Recently pinned" }, { value: "name", label: "Name" }], board.sort, async (v) => {
        board.sort = v;
        await saveBoard();
      }),
      ...body
    ]);
  }
});
