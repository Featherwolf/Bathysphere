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
// src/icons.js
// 16x16 status icons, inlined so the section renders without extra requests.
var ICON_NEW = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAAAWklEQVR42mOQmv+fgRLMQCsDSoD4NBD/hOLTUDGCBihBFf/HgU9D1eA0AJ9mZEOwGlBChGYYLsFmwGkSDDiNzYCfJBjwkyYGUOwFigOR4mikSkKiOCnTPzcCAGaTKGcv4iEEAAAAAElFTkSuQmCC";
var ICON_SEEN = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAAAWUlEQVR42mPILmpgoAQz0MqAEiA+DcQ/ofg0VIygAUpQxf9x4NNQNTgNwKcZ2RCsBpQQoRmGS7AZcJoEA05jM+AnCQb8pIkBFHuB4kCkOBqpkpAoTsr0z40AJkvNWCQ93UkAAAAASUVORK5CYII=";

// src/digest.js
// Fingerprints for "have I seen this note?" - not used for anything security related.
// FNV-1a (32-bit): https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Math/imul
function fnv1a(str) {
  let h = 0x811c9dc5;
  for (let i = 0; i < str.length; i++) {
    h ^= str.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h.toString(16).padStart(8, "0");
}
var EMPTY_DIGEST = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

// src/text.js
// Steam formatting help: https://steamcommunity.com/comment/Recommendation/formattinghelp
// Named character references: https://html.spec.whatwg.org/multipage/named-characters.html
var RE_TAG = /\[\/?(?:b|i|u|s|strike|spoiler|noparse|hr|code|quote(?:=[^\]]*)?|list|olist|table|tr|td|th|p|h[1-3]|url(?:=[^\]]*)?|img)\]/gi;
var RE_ENTITY = /&(?:#(\d{1,7})|#x([\da-f]{1,6})|(amp|lt|gt|quot|apos|nbsp));/gi;
// C0 controls, DEL, soft hyphen, zero-width and bidi controls, BOM: removed from displayed text
var RE_INVIS = /[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F\u00AD\u200B-\u200F\u2028-\u202E\u2060-\u2064\uFEFF]/g;
var NAMED = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: "\u00A0" };

function decodeEntities(s) {
  return s.replace(RE_ENTITY, (m, dec, hex, name) => {
    if (name) return NAMED[name.toLowerCase()];
    const cp = dec ? parseInt(dec, 10) : parseInt(hex, 16);
    if (!Number.isFinite(cp) || cp > 0x10ffff || cp >= 0xd800 && cp <= 0xdfff) return "\uFFFD";
    return String.fromCodePoint(cp);
  });
}

function cleanNote(bbcode) {
  if (typeof bbcode !== "string") return "";
  return decodeEntities(bbcode.replace(RE_TAG, "")).replace(RE_INVIS, "").replace(/\n{3,}/g, "\n\n").trim().slice(0, 1500);
}

// src/main.js
// API docs: https://patchnotes.example.net/docs/v2
var API = "https://patchnotes.example.net/v2";
var XSSI = ")]}'\n";

async function notesFor(appid) {
  const res = await net.fetch(`${API}/apps/${encodeURIComponent(appid)}/notes?limit=5`);
  if (res.status !== 200) return [];
  const text = res.body.startsWith(XSSI) ? res.body.slice(XSSI.length) : res.body;
  const data = JSON.parse(text);
  return (data.notes || []).map((n) => ({ gid: String(n.gid), title: cleanNote(n.title).slice(0, 120), body: cleanNote(n.body) }));
}

definePlugin({
  async activate() {
    await events.subscribe("gamePage.opened");
  },
  async render(surface, id, ctx) {
    const notes = await notesFor(ctx.appid);
    const seen = new Set(await storage.get(`seen:${ctx.appid}`) || []);
    const items = notes.map((n) => {
      const fp = fnv1a(`${n.gid}\u0000${n.title}\u0000${n.body}`);
      return ui.row([ui.image(seen.has(fp) ? ICON_SEEN : ICON_NEW, seen.has(fp) ? "seen" : "new", 16, 16), ui.text(n.title, "heading"), ui.text(n.body)]);
    });
    await storage.set(`seen:${ctx.appid}`, notes.map((n) => fnv1a(`${n.gid}\u0000${n.title}\u0000${n.body}`)).filter((d) => d !== EMPTY_DIGEST));
    return ui.section("Patch notes", items.length ? items : [ui.text("No recent patch notes.", "muted")]);
  }
});
