// SPDX-License-Identifier: GPL-2.0-or-later
// The hostile end-to-end test plugin of bathys-hostd (tests/e2e_hostile.rs). It talks to the
// runtime bridge directly, the way a plugin that wants to get around the SDK's checks would, and
// tries what hostd must refuse: methods it holds no permission for, methods that do not exist,
// hosts it never declared, bad params, trees over the §6.3 limits and floods of calls, log
// lines, tree pushes and toasts. Each attempt's outcome (the error code, or "ok") is shown in
// its panel as JSON so the test can read it from the delivered tree.
const B = globalThis.__bathys;
const SURFACE = "panel";
const ID = "main";
const results = {};
let inst;

async function code(method, params) {
  try {
    await B.call(method, params);
    return "ok";
  } catch (e) {
    return (e && e.code) || "threw";
  }
}

function count(list, c) {
  return list.filter((x) => x === c).length;
}

function tree() {
  return {
    type: "panel",
    title: "E2E Hostile",
    children: [
      { type: "text", key: "results", text: JSON.stringify(results) },
      { type: "button", key: "probe", label: "Probe", onClick: "h:1" },
      { type: "button", key: "flood", label: "Flood", onClick: "h:2" },
      { type: "button", key: "nodes", label: "Too many nodes", onClick: "h:3" },
      { type: "button", key: "bytes", label: "Too many bytes", onClick: "h:4" },
      { type: "button", key: "deep", label: "Too deep", onClick: "h:5" },
      { type: "button", key: "evil", label: "Unknown nodes", onClick: "h:6" },
    ],
  };
}

async function probe() {
  results.undeclaredPermission = await code("secrets.get", { key: "k" });
  results.unknownMethod = await code("host.rootShell", {});
  results.hardware = await code("system.tdp.set", { watts: 30 });
  results.steamCall = await code("steam.call", { method: "Apps.GetPlaytime", args: [620] });
  results.files = await code("fs.read", { path: "../../../state/state.json" });
  results.undeclaredHost = await code("net.fetch", { url: "https://evil.example.org/steal" });
  results.subdomain = await code("net.fetch", { url: "https://x.api.example.com/" });
  results.ipLiteral = await code("net.fetch", { url: "https://127.0.0.1/" });
  results.plainHttp = await code("net.fetch", { url: "http://api.example.com/" });
  results.otherPort = await code("net.fetch", { url: "https://api.example.com:8443/" });
  results.badParams = await code("storage.get", { key: "k", extra: true });
  results.assetEscape = await code("plugin.asset.read", { path: "../../../state/state.json" });
  results.openUrl = await code("ui.openUrl", { url: "https://evil.example.org/" });
  results.clipboard = await code("clipboard.write", { text: "stolen" });
}

async function flood() {
  // Toasts first (1/s and 10/min), while the broker's token bucket is still full.
  const toasts = await Promise.all(Array.from({ length: 20 }, (_, i) => code("toasts.show", { title: `spam ${i}` })));
  results.toastOk = count(toasts, "ok");
  results.toastRate = count(toasts, "ERATE");
  // 1,000 calls at once: the per-plugin bucket (burst 200, 50/s) refuses most of them.
  const calls = await Promise.all(Array.from({ length: 1000 }, () => code("storage.get", { key: "k" })));
  results.floodOk = count(calls, "ok");
  results.floodRate = count(calls, "ERATE");
  // 5,000 log lines: hostd keeps 50 a second and records how many it dropped.
  for (let i = 0; i < 5000; i++) B.log("info", `flood line ${i}`);
  // 300 tree pushes: renderers get at most 10 a second, the newest one wins.
  for (let i = 0; i < 300; i++) {
    results.pushes = i + 1;
    B.pushTree(SURFACE, ID, tree(), inst);
  }
  // A tree for a surface that is not open is dropped.
  B.pushTree(SURFACE, "nope", tree(), 999);
}

function tooManyNodes() {
  const children = Array.from({ length: 2500 }, (_, i) => ({ type: "text", key: `t${i}`, text: "x" }));
  B.pushTree(SURFACE, ID, { type: "panel", title: "Nodes", children }, inst);
}

function tooManyBytes() {
  const big = "y".repeat(4000);
  const children = Array.from({ length: 200 }, (_, i) => ({ type: "text", key: `b${i}`, text: big }));
  B.pushTree(SURFACE, ID, { type: "panel", title: "Bytes", children }, inst);
}

function tooDeep() {
  let node = { type: "text", text: "bottom" };
  for (let i = 0; i < 40; i++) node = { type: "section", title: `level ${i}`, children: [node] };
  B.pushTree(SURFACE, ID, { type: "panel", title: "Deep", children: [node] }, inst);
}

function unknownNodes() {
  B.pushTree(
    SURFACE,
    ID,
    {
      type: "panel",
      title: "Evil",
      children: [
        { type: "iframe", src: "https://evil.example.org/" },
        { type: "button", label: "Run", onClick: "javascript:alert(1)" },
      ],
    },
    inst,
  );
}

B.onInvoke(async (m, p) => {
  switch (m) {
    case "render":
      inst = p.inst;
      return tree();
    case "ui.event":
      inst = p.inst;
      if (p.handler === "h:1") {
        await probe();
        B.pushTree(SURFACE, ID, tree(), inst);
      } else if (p.handler === "h:2") {
        await flood();
      } else if (p.handler === "h:3") {
        tooManyNodes();
      } else if (p.handler === "h:4") {
        tooManyBytes();
      } else if (p.handler === "h:5") {
        tooDeep();
      } else if (p.handler === "h:6") {
        unknownNodes();
      }
      return {};
    default:
      return {};
  }
});
