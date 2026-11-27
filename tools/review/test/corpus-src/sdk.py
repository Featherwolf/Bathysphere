# SPDX-License-Identifier: GPL-2.0-or-later
# Shared pieces for the v1 corpus generator: a bundled-SDK prelude in the shape esbuild produces.
import json

HEAD = '''// built by bathys-plugin build (esbuild); @bathysphere/sdk is bundled below
// node_modules/@bathysphere/sdk/dist/bridge.js
var bridge = globalThis.__bathys;
function call(method, params) {
  return bridge.call(method, params ?? {});
}
'''

NS = {
    'storage': '''var storage = {
  get: (key) => call("storage.get", { key }),
  set: (key, value) => call("storage.set", { key, value }),
  delete: (key) => call("storage.delete", { key }),
  keys: () => call("storage.keys", {})
};''',
    'secrets': '''var secrets = {
  get: (key) => call("secrets.get", { key }),
  set: (key, value) => call("secrets.set", { key, value }),
  delete: (key) => call("secrets.delete", { key })
};''',
    'fs': '''var files = {
  read: (path, encoding = "utf8") => call("fs.read", { path, encoding }),
  write: (path, data, encoding = "utf8") => call("fs.write", { path, data, encoding }),
  list: (path = "") => call("fs.list", { path }),
  remove: (path) => call("fs.delete", { path }),
  stat: (path) => call("fs.stat", { path })
};''',
    'toasts': '''var toasts = {
  show: (title, body, durationMs) => call("toasts.show", { title, body, durationMs })
};''',
    'net': '''var net = {
  fetch: (url, init = {}) => call("net.fetch", { url, ...init })
};''',
    'apps': '''var apps = {
  list: (opts = {}) => call("steam.apps.list", opts),
  details: (appid) => call("steam.apps.details", { appid }),
  current: () => call("steam.apps.current", {})
};''',
    'launch': '''var launcher = {
  launch: (appid) => call("steam.apps.launch", { appid })
};''',
    'user': '''var user = {
  current: () => call("steam.user.current", {})
};''',
    'sysinfo': '''var device = {
  info: () => call("system.info", {})
};''',
    'perf': '''var tdp = {
  get: () => call("system.tdp.get", {}),
  set: (watts) => call("system.tdp.set", { watts })
};
var gpu = {
  get: () => call("system.gpu.get", {}),
  set: (level, clockMhz) => call("system.gpu.set", { level, clockMhz })
};''',
    'battery': '''var chargeLimit = {
  get: () => call("system.chargeLimit.get", {}),
  set: (percent) => call("system.chargeLimit.set", { percent })
};''',
    'clipboard': '''var clipboard = {
  write: (text) => call("clipboard.write", { text })
};''',
    'events': '''var events = {
  subscribe: (...names) => call("events.subscribe", { names })
};''',
    'settings': '''var settings = {
  get: () => call("settings.get", {})
};''',
}

UI = '''// node_modules/@bathysphere/sdk/dist/ui.js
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
'''


def sdk(*names):
    parts = [HEAD, "// node_modules/@bathysphere/sdk/dist/host.js"]
    for n in names:
        parts.append(NS[n])
    parts.append(UI)
    parts.append("// src/main.js")
    return "\n".join(parts) + "\n"


def manifest(**kw):
    m = {"manifestVersion": 1}
    m.update(kw)
    m.setdefault("api", "^1.0")
    m.setdefault("main", "main.js")
    return json.dumps(m, indent=2, ensure_ascii=False) + "\n"


def mit(holder):
    return f'''MIT License

Copyright (c) 2026 {holder}

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.
'''
