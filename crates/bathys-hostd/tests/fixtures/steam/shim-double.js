// SPDX-License-Identifier: GPL-2.0-or-later
// A test double of packages/shim's shim.js for hostd's CDP tests (tests/steam_cdp.rs). It keeps
// the bundle's injection contract (SPEC §7.1): the binding name and the nonce are string
// literals hostd replaces exactly once, and the script evaluates to the handler object whose
// receive(m) takes one host message (a JSON text), with l3port(), l3State() and stop(). It says hello with a complete contract,
// answers shim.internal launch-option requests, shim.call from an in-page table and shim.register, and exposes
// test controls on window.__double (the real shim never does).
(() => {
  const binding = "__BATHYS_SHIM_BINDING__";
  const nonce = "__BATHYS_SHIM_NONCE__";
  const page = window;
  const send = (op, p, id) => {
    const m = { nonce, op, p };
    if (id !== undefined) m.id = id;
    page[binding](JSON.stringify(m));
  };
  let nextId = 1;
  const state = {
    binding,
    helloResult: null,
    received: [],
    launchOptions: {},
    calls: [],
    responses: {},
  };
  const reply = (id, v) => send("shim.result", { id, ok: true, v });
  const fail = (id, code, message) => send("shim.result", { id, ok: false, e: { code, message } });
  let stopped = false;
  const handler = {
    // The rest of the handler contract (SPEC §7.1): no shim-l3 port in the double, and stop()
    // ends it quietly (hostd calls it before an injection ends or is replaced).
    l3port() {
      return null;
    },
    l3State() {
      return stopped ? "stopped" : "none";
    },
    stop() {
      stopped = true;
    },
    receive(text) {
      if (stopped) return;
      const m = JSON.parse(text);
      state.received.push(m);
      if (m.ev === undefined) {
        // A response to one of the double's own requests (hello, ops).
        if (m.id === 1) state.helloResult = m.ok ? m.v : m.e;
        state.responses[m.id] = m;
        return;
      }
      const p = m.p;
      switch (m.ev) {
        case "shim.internal":
          if (p.op === "launchOptions.get") return reply(p.id, { text: state.launchOptions[p.appid] ?? "" });
          if (p.op === "launchOptions.set") {
            state.launchOptions[p.appid] = p.text;
            return reply(p.id, {});
          }
          return fail(p.id, "EINVAL", "unknown internal op");
        case "shim.call":
          state.calls.push({ method: p.method, args: p.args });
          if (p.method === "Apps.GetPlaytime") return reply(p.id, 42);
          return fail(p.id, "EINTERNAL", "not in the double");
        case "shim.register":
          return reply(p.id, {});
        default:
          return undefined;
      }
    },
  };
  page.__double = {
    state,
    event: (name, payload) => send("shim.event", { name, payload }),
    request: (op, p) => {
      const id = ++nextId;
      send(op, p, id);
      return id;
    },
    raw: (text) => page[binding](text),
  };
  send(
    "hello",
    { steamBuild: String(page.CLSTAMP ?? ""), bundler: "webpack", contract: { ok: true, missing: [], arity: [] } },
    nextId,
  );
  return handler;
})()
