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
/**
 * Per-game notes and checklist.
 *
 * Design goals:
 *  1. Notes never leave the device. Everything is kept in plugin storage under
 *     "notes.v1:<appid>". There is no network permission and no network code.
 *  2. Be forgiving with stored data: anything that does not look like a note is
 *     normalized instead of crashing the section.
 *  3. Keep the UI controller friendly: one text field, a short checklist, and
 *     buttons that are easy to reach with the D-pad.
 */

/** Maximum lengths, chosen to stay well inside the host's 4 KB string limit. */
var MAX_TEXT = 2000;
var MAX_ITEMS = 25;
var MAX_ITEM_TEXT = 120;

/**
 * Storage key for one game's notes.
 * @param {number} appid
 * @returns {string}
 */
function keyFor(appid) {
  return `notes.v1:${appid}`;
}

/**
 * Item ids only need to be unique within one game's checklist, so Math.random
 * is fine here. This is NOT intended to be cryptographically secure.
 */
function newItemId() {
  return Math.random().toString(36).slice(2, 10);
}

/**
 * Normalize whatever is in storage into a well-formed note.
 * @param {unknown} raw
 */
function normalize(raw) {
  const out = { text: "", items: [], updatedAt: 0 };
  if (!raw || typeof raw !== "object") return out;
  if (typeof raw.text === "string") out.text = raw.text.slice(0, MAX_TEXT);
  if (Array.isArray(raw.items)) {
    for (const it of raw.items.slice(0, MAX_ITEMS)) {
      if (!it || typeof it.text !== "string") continue;
      out.items.push({ id: typeof it.id === "string" ? it.id : newItemId(), text: it.text.slice(0, MAX_ITEM_TEXT), done: !!it.done });
    }
  }
  if (Number.isFinite(raw.updatedAt)) out.updatedAt = raw.updatedAt;
  return out;
}

/** Load one game's note; storage errors are logged and treated as "no note yet". */
async function load(appid) {
  try {
    return normalize(await storage.get(keyFor(appid)));
  } catch (e) {
    console.warn("notes: could not read storage", String(e));
    return normalize(null);
  }
}

/** Save with a small debounce so typing does not write on every keystroke. */
var pending = new Map();
function save(appid, note) {
  clearTimeout(pending.get(appid));
  pending.set(appid, setTimeout(() => {
    pending.delete(appid);
    storage.set(keyFor(appid), { ...note, updatedAt: Date.now() }).catch((e) => console.warn("notes: save failed", String(e)));
  }, 800));
}

async function removeAll(appid) {
  await storage.delete(keyFor(appid));
}

definePlugin({
  async render(surface, id, ctx) {
    const appid = ctx.appid;
    const note = await load(appid);
    const items = note.items.map((it) => ui.toggle(it.text, it.done, (v) => {
      it.done = !!v;
      save(appid, note);
    }));
    return ui.section("Notes", [
      ui.textField("Notes for this game", note.text, (v) => {
        note.text = String(v).slice(0, MAX_TEXT);
        save(appid, note);
      }),
      ...items,
      ui.textField("Add checklist item", "", (v) => {
        if (note.items.length >= MAX_ITEMS || !String(v).trim()) return;
        note.items.push({ id: newItemId(), text: String(v).slice(0, MAX_ITEM_TEXT), done: false });
        save(appid, note);
      }),
      ui.button("Delete notes for this game", () => removeAll(appid), "danger")
    ]);
  }
});
