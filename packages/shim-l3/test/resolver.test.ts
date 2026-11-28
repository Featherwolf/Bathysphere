// SPDX-License-Identifier: GPL-2.0-or-later
// The runtime resolver against synthetic webpack and Vite registries built from the anchor packs'
// own markers (test/synthetic.ts): every lookup resolves to the expected value (module reach) or
// to a matcher that accepts the live value (live reach); missing markers, a second match, a
// failed dependency, `notMembers`, `types` and chunks that are not loaded behave per README.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { validatePack, type Lookup, type Pack } from "../src/pack";
import { Slicer } from "../src/registry/types";
import { chunkRefs, isCommonJsWrapper, ViteRegistry } from "../src/registry/vite";
import { WebpackRegistry } from "../src/registry/webpack";
import { matchRoute, resolve, routeSegments } from "../src/resolver";
import { componentSource, exportSource, viteRig, webpackRig } from "./synthetic";

const PKG = join(dirname(fileURLToPath(import.meta.url)), "..");
const pack = (era: "webpack" | "vite"): Pack => validatePack(JSON.parse(readFileSync(join(PKG, `anchors/${era}.json`), "utf8")));
const slicer = (): Slicer => new Slicer(() => Date.now(), () => new Promise<void>((r) => setImmediate(r)));

function styles(p: Pack): Set<string> {
  const s = new Set<string>();
  for (const lk of p.lookups) if (lk.kind === "cssClass" && lk.find.via !== "classMap") s.add(lk.find.via === "cssModule" ? lk.find.value : lk.find.name);
  return s;
}

test("webpack: every lookup of the shipped webpack pack resolves on a registry built from its markers", async () => {
  const p = pack("webpack");
  const rig = webpackRig(p);
  const modules = WebpackRegistry.from(rig.root);
  assert.ok(modules, "the probe chunk captured __webpack_require__");
  assert.equal((rig.root["webpackChunksteamui"] as unknown[]).length, 0, "the probe chunk was taken out again");
  const res = await resolve(p, { era: "webpack", modules, slicer: slicer(), styleClasses: async () => styles(p) });
  for (const lk of p.lookups) {
    const r = res.get(lk.id)!;
    if (lk.kind === "domAnchor") {
      assert.equal(r.status, "live", lk.id);
      continue;
    }
    if ((lk.kind === "component" || lk.kind === "export") && lk.reach === "live") {
      assert.equal(r.status, "live", lk.id);
      const m = r.value as (v: unknown) => boolean;
      assert.equal(m(rig.live.get(lk.id)), true, `${lk.id} matches its live value`);
      assert.equal(m(function other() {}), false, `${lk.id} rejects another value`);
      continue;
    }
    assert.equal(r.status, "resolved", `${lk.id}: ${r.reason ?? ""}`);
    if (lk.kind === "route") assert.deepEqual(r.value, routeSegments(lk.find.path));
    else if (lk.kind === "cssClass") assert.equal(r.value, lk.find.via === "classMap" ? rig.value(lk.id) : lk.find.via === "cssModule" ? lk.find.value : lk.find.name);
    else assert.equal(r.value, rig.value(lk.id), lk.id);
  }
  for (const pt of Object.keys(p.points)) assert.deepEqual(res.point(pt), { ok: true }, pt);
});

test("webpack: a missing marker, a second match, a re-export and notMembers", async () => {
  const p = pack("webpack");
  // focusable without one of its props: missing; dialogButton twice: ambiguous; textField re-exported: still one
  const rig = webpackRig(p, { drop: { "renderer.focusable": "onCancel" }, twice: ["renderer.dialogButton"], reexport: ["renderer.showModal"] });
  const res = await resolve(p, { era: "webpack", modules: WebpackRegistry.from(rig.root), slicer: slicer(), styleClasses: async () => styles(p) });
  assert.equal(res.get("renderer.focusable")!.status, "missing");
  assert.equal(res.get("renderer.dialogButton")!.status, "ambiguous");
  assert.equal(res.get("renderer.showModal")!.status, "resolved");
  assert.equal(res.get("renderer.showModal")!.value, rig.value("renderer.showModal"));
  // both goal-1 points list the focusable: both fail, the context menu does not
  assert.equal(res.point("gamePageSection").ok, false);
  assert.match(res.point("quickAccessTab").reason!, /renderer\.focusable missing/);
  assert.equal(res.point("libraryContextMenu").ok, true);
});

test("webpack: react-dom/client is not taken for core.reactDom (notMembers); a class map needs every key", async () => {
  const p = pack("webpack");
  const rig = webpackRig(p);
  // a react-dom/client-like module that also has the react-dom members
  rig.modules["9001"] = ((m: { exports: unknown }) => {
    m.exports = { createPortal() {}, flushSync() {}, __DOM_INTERNALS_DO_NOT_USE_OR_WARN_USERS_THEY_CANNOT_UPGRADE: {}, createRoot() {}, hydrateRoot() {} };
  }) as never;
  // a class map lacking PlaySection
  rig.modules["9002"] = ((m: { exports: unknown }) => {
    m.exports = { AppDetailsContainer: "_x", AppDetailsRoot: "_y" };
  }) as never;
  const res = await resolve(p, { era: "webpack", modules: WebpackRegistry.from(rig.root), slicer: slicer(), styleClasses: async () => styles(p) });
  assert.equal(res.get("core.reactDom")!.status, "resolved");
  assert.equal(res.get("core.reactDom")!.value, rig.value("core.reactDom"));
  assert.equal(res.get("gamePage.containerClass")!.status, "resolved");
  assert.equal(res.get("gamePage.containerClass")!.value, rig.value("gamePage.containerClass"));
});

test("dependencies: a component `in` a missing module is blocked, and so is everything after it", async () => {
  const lookups = [
    { id: "ui.module", description: "a module holding the marker", kind: "module", eras: ["webpack"], cardinality: "one", find: { strings: ["NoSuchMarkerAnywhere"] } },
    { id: "ui.comp", description: "a component in that module", kind: "component", eras: ["webpack"], cardinality: "one", reach: "module", find: { in: "ui.module", strings: ["x"] } },
    { id: "ui.live", description: "a live component for the anchor", kind: "component", eras: ["webpack"], cardinality: "one", reach: "live", find: { strings: ["y"] } },
    { id: "ui.anchor", description: "an anchor in the live component", kind: "domAnchor", eras: ["webpack"], cardinality: "one", find: { component: "ui.live", prop: "z", place: "before" } },
  ];
  const points = Object.fromEntries(["quickAccessTab", "gamePageSection", "libraryContextMenu", "themes"].map((n) => [n, { description: "d", lookups: ["ui.module", "ui.comp", "ui.live", "ui.anchor"] }]));
  const p = validatePack({ schema: "bathysphere.l3-anchors/1", id: "t", version: 1, appliesTo: { bundler: "webpack" }, description: "t", points, lookups });
  const rig = webpackRig(p);
  const res = await resolve(p, { era: "webpack", modules: WebpackRegistry.from(rig.root), slicer: slicer(), styleClasses: async () => new Set() });
  assert.equal(res.get("ui.module")!.status, "missing");
  assert.equal(res.get("ui.comp")!.status, "blocked");
  assert.equal(res.get("ui.live")!.status, "live");
  assert.equal(res.get("ui.anchor")!.status, "live");
  assert.match(res.point("themes").reason!, /ui\.comp blocked/);
});

test("component `types`: a class-only lookup refuses a function with the same markers", async () => {
  const lk = pack("webpack").lookups.find((l) => l.id === "contextMenu.libraryApp") as Lookup & { kind: "component" };
  const p = pack("webpack");
  const res = await resolve(p, { era: "webpack", modules: null, slicer: slicer(), styleClasses: async () => new Set() });
  const m = res.get("contextMenu.libraryApp")!.value as (v: unknown) => boolean;
  const vm = await import("node:vm");
  const cls = vm.runInThisContext(`(${componentSource(lk, "Menu")})`);
  const fn = vm.runInThisContext(`(${componentSource({ ...lk, find: { ...lk.find, types: ["function"] } } as typeof lk, "MenuFn")})`);
  assert.equal(m(cls), true);
  assert.equal(m(fn), false);
  // a live export (nav node): an instance with the members
  const node = res.get("nav.focusNode")!.value as (v: unknown) => boolean;
  assert.equal(node({ AddChild() {}, RemoveChild() {}, m_rgChildren: [], m_Parent: null, m_element: null }), true);
  assert.equal(node({ AddChild() {}, m_rgChildren: [], m_Parent: null }), false);
  // a live class instance with extra strings: they are looked for in its class's methods
  const menuLk = p.lookups.find((l) => l.id === "contextMenu.menuItem") as Lookup & { kind: "export" };
  const MenuCls = vm.runInThisContext(`(class LiveMenuItem { OnOKButton() { return "contextMenuItem"; } OnMouseEnter() {} OnClick() {} Focus() {} })`) as new () => object;
  const liveLk = { ...menuLk, reach: "live" as const };
  assert.equal(res.exportMatches(liveLk, new MenuCls()), true, "an instance of the class");
  const Plain = vm.runInThisContext(`(class Plain { OnOKButton() {} OnMouseEnter() {} OnClick() {} Focus() {} })`) as new () => object;
  assert.equal(res.exportMatches(liveLk, new Plain()), false, "same members, no marker string");
  // without a module system every module-reach lookup is missing
  assert.equal(res.get("core.react")!.status, "missing");
});

test("vite: chunk discovery, CommonJS wrappers, exports, a lazy chunk is never imported unless loaded", async () => {
  const p = pack("vite");
  const vmod = await import("node:vm");
  const values: Record<string, unknown> = {};
  const sources: Record<string, string> = {};
  for (const lk of p.lookups) {
    if (lk.kind === "component" && lk.reach === "module") {
      const src = componentSource(lk, lk.id.replace(/\W/g, "_"));
      sources[lk.id] = src;
      values[lk.id.replace(/\W/g, "_")] = vmod.runInThisContext(`(${src})`);
    }
    if (lk.kind === "export" && lk.reach === "module" && lk.find.type === "class") {
      const src = exportSource(lk, lk.id.replace(/\W/g, "_"));
      sources[lk.id] = src;
      values[lk.id.replace(/\W/g, "_")] = vmod.runInThisContext(src);
    }
  }
  // the Quick Access renderer is not exported (Vite keeps it in module scope)
  const rig = viteRig(values, sources, { unexported: ["qam_browserView"] });
  const reg = new ViteRegistry(rig.env);
  const disc = await reg.discover();
  assert.equal(disc.all.length, 4);
  assert.equal(disc.loaded.size, 3, "library, react and ui are loaded; the lazy chunk is not");
  const res = await resolve(p, { era: "vite", modules: reg, slicer: slicer(), styleClasses: async () => styles(p) });
  assert.equal(res.get("core.react")!.status, "resolved");
  assert.equal(res.get("core.react")!.value, rig.react, "React through the exported CommonJS wrapper");
  assert.equal(res.get("core.reactDom")!.status, "resolved");
  for (const id of ["renderer.focusable", "renderer.dialogButton", "renderer.modalRoot", "renderer.showModal", "renderer.textField", "qam.embedded", "contextMenu.menuItem"]) {
    const r = res.get(id)!;
    assert.equal(r.status, "resolved", `${id}: ${r.reason ?? ""}`);
    assert.equal(r.value, values[id.replace(/\W/g, "_")], id);
  }
  const bv = res.get("qam.browserView")!;
  assert.equal(bv.status, "live");
  assert.equal(bv.via, "live-fallback");
  assert.equal((bv.value as (v: unknown) => boolean)(values["qam_browserView"]), true);
  assert.deepEqual(res.notes(), ["qam.browserView is matched in the live page"]);
  for (const id of ["theme.appDetailsRoot", "theme.qamContainer", "gamePage.containerClass", "theme.gpfocus"]) assert.equal(res.get(id)!.status, "resolved", id);
  assert.ok(!rig.imported.some((u) => u.includes("lazy")), "the lazy chunk was not imported");
  // once the browser has fetched it, it is a loaded chunk
  const rig2 = viteRig(values, sources, { lazyLoaded: true });
  assert.equal((await new ViteRegistry(rig2.env).discover()).loaded.size, 4);
  // a script the module graph does not name (a classic script, a worker, a worklet) is never
  // imported, even though the browser fetched it: importing would run it again, as a module
  const rig3 = viteRig(values, sources, { resources: ["https://steamloopback.host/classic.js", "https://steamloopback.host/noisegate-audio-worklet.js", "https://elsewhere.example/chunk~ui.js"] });
  const reg3 = new ViteRegistry(rig3.env);
  const d3 = await reg3.discover();
  assert.equal(d3.all.length, 4);
  assert.equal(d3.loaded.size, 3);
  await resolve(p, { era: "vite", modules: reg3, slicer: slicer(), styleClasses: async () => styles(p) });
  assert.deepEqual([...new Set(rig3.imported)].sort(), [...d3.loaded].sort(), "only loaded chunks of the graph are imported");
});

test("vite: chunk references and CommonJS wrapper shapes", async () => {
  const refs = chunkRefs(`import { a as b } from "./chunk~1.js?contenthash=x";
import "./chunk~2.js";
export * from '../chunk~3.js';
const m = (i, m = __vite__mapDeps, d = m.f || (m.f = ["./chunk~4.js?contenthash=y", "./css/x.css"])) => 0;
const l = () => import(\`./chunk~5.js\`);
const s = "not ./a chunk.js"; // import "./chunk~6.js"
`);
  assert.deepEqual(refs.imports, ["./chunk~1.js?contenthash=x", "./chunk~2.js", "../chunk~3.js"]);
  assert.deepEqual(refs.others, ["./chunk~4.js?contenthash=y", "./chunk~5.js"]);
  const vm = await import("node:vm");
  const shapes = [
    "(() => { let t, e; return () => (t || (e((t = { exports: {} }).exports, t, t.exports), (e = null)), t.exports); })()",
    "(() => { let t, e; return ()=>(t||(e((t={exports:{}}).exports,t,t.exports),e=null),t.exports); })()",
    "(() => { let mod, cb; return () => (mod || (0, cb[Object.getOwnPropertyNames(cb)[0]])((mod = { exports: {} }).exports, mod), mod.exports); })()",
  ];
  for (const s of shapes) assert.equal(isCommonJsWrapper(vm.runInThisContext(s)), true, s);
  for (const s of ["(() => 1)", "((a) => a.exports)", "(function () { return { exports: {} }; })", "(() => { const x = { exports: {} }; return x.exports.y; })"]) {
    assert.equal(isCommonJsWrapper(vm.runInThisContext(s)), false, s);
  }
});

test("routes: a pattern matches after any basename, with trailing segments, never a different shape", () => {
  const segs = routeSegments("/library/app/:appid");
  assert.deepEqual(matchRoute(segs, "/routes/library/app/570"), { appid: "570" });
  assert.deepEqual(matchRoute(segs, "/library/app/7/achievements"), { appid: "7" });
  assert.equal(matchRoute(segs, "/library/home"), null);
  assert.equal(matchRoute(segs, "/library/app/"), null);
  assert.equal(matchRoute(segs, "/library/collection/app/1"), null);
});
