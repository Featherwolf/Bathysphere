// SPDX-License-Identifier: MIT
// `build --decky` end to end (SPEC §5.6): two small synthetic Decky plugins, one on @decky/api with
// automatic JSX and one on decky-frontend-lib with classic JSX, built into one main.js each and driven
// in @bathysphere/fake-host (init, activate, render, ui.event and the re-render), whose trees pass the
// host's §6 checks. fake-host runs no backend, so `backend.call` is answered EPERM: the calls are
// checked as they reach the host, and the plugins show the failure.
import assert from "node:assert/strict";
import { existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { FakeHost, find, findAll, ManualClock } from "@bathysphere/fake-host";
import { cli, manifest, PNG, project } from "./helpers.js";

const API_PLUGIN = `// SPDX-License-Identifier: MIT
import { callable, definePlugin } from "@decky/api";
import { ButtonItem, PanelSection, PanelSectionRow, ToggleField } from "@decky/ui";
import Logger from "@decky/ui/dist/logger";
import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import logo from "../assets/logo.png";
import badge from "./img/badge.png";
import font from "./font.ttf";
// import look from "./look.css";
import "./look.css";
import raw from "./raw.css";
import re from "./styles";
import sassy from "./sassy.scss";
import probe from "probe";
import styled from "./styled.js";
const note = 'import look from "./look.css"';
const tag = (c: any, ..._: unknown[]) => c;
@tag class Tagged { name(@tag n: string) { return n; } }

const status = callable<[], string>("get_status");
const logger = new Logger("API Fixture");
logger.log("loaded");

function Content() {
  const [on, setOn] = useState(localStorage.getItem("on") === "true");
  const [text, setText] = useState("...");
  useEffect(() => void status().then(setText, (e) => setText("backend " + e.code)), []);
  useEffect(() => localStorage.setItem("on", String(on)), [on]);
  return (
    <PanelSection title={__PLUGIN_NAME__ + " " + __PLUGIN_VERSION__}>
      <PanelSectionRow><ToggleField label="Enabled" checked={on} onChange={setOn} /></PanelSectionRow>
      <PanelSectionRow><div>Status: {text}{font}</div></PanelSectionRow>
      <PanelSectionRow><div>Language: {navigator.language}</div></PanelSectionRow>
      <PanelSectionRow><div>{"Raw: " + raw.includes("padding: 1px") + " " + re.includes("margin: 2px") + " " + sassy.includes(".a .b") + " " + probe + " " + note.length + " " + new Tagged().name(styled)}</div></PanelSectionRow>
      <img src={logo} alt="Logo" />
      <img src={badge} alt="Badge" />
      <PanelSectionRow><ButtonItem onClick={() => import("./lazy").then((m) => setText(m.word))}>Load</ButtonItem></PanelSectionRow>
      <PanelSectionRow><ButtonItem onClick={() => createPortal(null, null)}>Portal</ButtonItem></PanelSectionRow>
    </PanelSection>
  );
}

export default definePlugin(() => ({ name: "API Fixture", titleView: <div>API Fixture</div>, content: <Content />, icon: <span /> }));
`;

const DFL_PLUGIN = `// SPDX-License-Identifier: MIT
import { ButtonItem, definePlugin, PanelSection, PanelSectionRow, ServerAPI, SliderField, staticClasses } from "decky-frontend-lib";
import { Spinner } from "decky-frontend-lib/dist/deck-components/Spinner";
import { useState, VFC } from "react";

const Content: VFC<{ api: ServerAPI }> = ({ api }) => {
  const [level, setLevel] = useState(3);
  const [saved, setSaved] = useState("not saved");
  return (
    <PanelSection title="Classic">
      <PanelSectionRow>
        <SliderField label="Level" value={level} min={0} max={10} step={1} showValue onChange={async (v: number) => {
          setLevel(v);
          const r = await api.callPluginMethod("set_level", { level: v });
          setSaved(r.success ? "saved" : "not saved: " + r.result);
        }} />
      </PanelSectionRow>
      <div className={staticClasses.Text}>{saved}</div>
      {saved === "not saved" && <Spinner />}
      <PanelSectionRow><ButtonItem onClick={() => new XMLHttpRequest().open("GET", new Intl.Locale("en").baseName)}>Legacy</ButtonItem></PanelSectionRow>
      <PanelSectionRow><ButtonItem onClick={() => navigator.clipboard.writeText(saved)}>Copy</ButtonItem></PanelSectionRow>
    </PanelSection>
  );
};

export default definePlugin((serverApi: ServerAPI) => ({ title: <div className={staticClasses.Title}>Classic</div>, content: <Content api={serverApi} />, icon: <span /> }));
`;

const fork = (id: string, name: string, files: Record<string, string | Uint8Array>, permissions: string[], more: object = {}) =>
  project(
    { "plugin.json": JSON.stringify({ name, author: "tester", flags: [] }), "package.json": JSON.stringify({ name: id, version: "2.0.1" }), ...files },
    manifest({ id: `io.github.tester.${id}`, name, contributes: { quickAccessTabs: [{ id: "main", title: name }] }, permissions, ...more }),
  );

/** Builds with the CLI and starts the package in fake-host; `unavailable` are the globals the build reports. */
async function start(dir: string, { unavailable = [], ...opts }: { clock?: ManualClock; unavailable?: string[] } = {}) {
  const r = cli(["build", "--decky", "--json"], dir);
  assert.equal(r.code, 0, r.stdout + r.stderr);
  const diagnostics = JSON.parse(r.stdout).diagnostics as { severity: string; code: string; message: string }[];
  assert.deepEqual(diagnostics.filter((d) => d.severity === "error"), []);
  assert.deepEqual(diagnostics.filter((d) => d.code === "build.unavailable-global").map((d) => d.message.split('"')[1]), unavailable, "window, localStorage, fetch and navigator's language and languages are the stand-in's globals");
  return FakeHost.start({ pluginDir: join(dir, "dist"), mode: "vm", ...opts });
}

test("a fork's backend is packed: its plugin.json, package.json, the .py files beside the manifest, py_modules/ and what defaults/ holds; another folder is left out, with a warning", () => {
  const p = project(
    {
      "plugin.json": JSON.stringify({ name: "Backed" }),
      // Backends read their version from it, as Decky packages carry it (EnhancedGV, decky-translator, varta, free-loader).
      "package.json": JSON.stringify({ name: "backed", version: "1.0.0" }),
      "main.py": "class Plugin:\n    pass\n",
      "helpers.py": "X = 1\n",
      "py_modules/dep/__init__.py": "",
      "defaults/settings.json": "{}",
      "defaults/bin/data.txt": "x",
      "extra/notes.txt": "x",
      "src/index.tsx": 'import { definePlugin } from "@decky/api";\nexport default definePlugin(() => ({ title: "Backed", content: null, icon: null }));\n',
    },
    manifest({ api: "^1.2", backend: "main.py", contributes: { quickAccessTabs: [{ id: "main", title: "Backed" }] } }),
  );
  try {
    const r = cli(["build", "--decky", "--json"], p.dir);
    assert.equal(r.code, 0, r.stdout + r.stderr);
    for (const f of ["main.py", "helpers.py", "plugin.json", "package.json", "py_modules/dep/__init__.py"]) assert.ok(existsSync(join(p.dir, "dist", f)), f);
    for (const f of ["settings.json", "bin/data.txt"]) assert.ok(existsSync(join(p.dir, "dist", f)), `defaults/${f} at the package root`);
    assert.ok(!existsSync(join(p.dir, "dist", "defaults")) && !existsSync(join(p.dir, "dist", "extra")));
    const diagnostics = JSON.parse(r.stdout).diagnostics as { code: string; file?: string }[];
    assert.deepEqual(diagnostics.filter((d) => d.code === "package.backend-folder-left-out").map((d) => d.file), ["extra"]);
    // pack takes that dist/ as it is, and pack --decky builds the fork and packs it in one go.
    for (const args of [["pack", "--no-build"], ["pack", "--decky"]]) {
      const pk = cli([...args, "--json"], p.dir, { BATHYS_REVIEW_CLI: "off" });
      assert.equal(pk.code, 0, pk.stdout + pk.stderr);
      const files = (JSON.parse(pk.stdout).files as string[]).filter((f) => !f.endsWith("/"));
      assert.deepEqual(files, ["LICENSE", "README.md", "bin/data.txt", "helpers.py", "main.js", "main.py", "manifest.json", "package.json", "plugin.json", "py_modules/dep/__init__.py", "settings.json"], args.join(" "));
    }
    // A file of defaults/ that the package already holds refuses the build.
    writeFileSync(join(p.dir, "defaults", "plugin.json"), "{}");
    const clash = cli(["build", "--decky", "--json"], p.dir);
    assert.notEqual(clash.code, 0);
    assert.ok((JSON.parse(clash.stdout).diagnostics as { code: string; file?: string }[]).some((d) => d.code === "package.bad-path" && d.file === "defaults/plugin.json"), clash.stdout);
    rmSync(join(p.dir, "defaults", "plugin.json"));
    // But no compiled file, a C extension included: pack refuses it as build does (SPEC §5.6).
    writeFileSync(join(p.dir, "dist/py_modules/dep/_speedups.cpython-314-x86_64-linux-gnu.so"), "\x7fELF");
    const so = cli(["pack", "--no-build", "--json"], p.dir, { BATHYS_REVIEW_CLI: "off" });
    assert.equal(so.code, 1, so.stdout + so.stderr);
    const refused = (JSON.parse(so.stdout).diagnostics as { code: string; file?: string }[]).filter((d) => d.code === "package.executable");
    assert.deepEqual(refused.map((d) => d.file), ["py_modules/dep/_speedups.cpython-314-x86_64-linux-gnu.so"]);
  } finally {
    p.cleanup();
  }
});

test("an @decky/api plugin with automatic JSX: defines, imported files and CSS, Logger, localStorage, dynamic import(), events", async () => {
  const p = fork("decky-api", "API Fixture", {
    "tsconfig.json": JSON.stringify({ compilerOptions: { jsx: "react-jsx", strict: true, experimentalDecorators: true } }),
    "assets/logo.png": PNG,
    "src/img/badge.png": PNG,
    "src/index.tsx": API_PLUGIN,
    "src/font.ttf": "not a font",
    "src/look.css": '@import "./base.css";\n.look { background: url(./bg.png) }\n',
    "src/base.css": ".base { margin: 0 }\n",
    "src/raw.css": ".raw { padding: 1px }\n",
    "src/re.css": ".re { margin: 2px }\n",
    "src/styles.ts": 'export { default } from "./re.css";\n',
    "src/styled.js": 'import "./side.css";\nconst tag = (c) => c;\n@tag class Styled {}\nexport default Styled.name;\n',
    "src/side.css": ".side { margin: 3px }\n",
    "src/sassy.scss": '@use "./part";\n.a { .b { margin: part.$m } }\n',
    "src/_part.scss": "$m: 4px;\n",
    // As localforage and moment do: look for require, call it for what is not bundled, and do without.
    "node_modules/probe/index.js": 'let r = "none"; try { if (typeof require === "function" && require) r = require("./x" + Date.now()); } catch { r = "caught"; }\nmodule.exports = r;\n',
    "src/lazy.ts": 'export const word = "lazy";\n',
  }, ["storage"], { api: "^1.2", look: "elements" });
  // Before the host starts: a command blocks this process, and the host's watchdog ends a plugin that looks busy for 2 s.
  const built = JSON.parse(cli(["build", "--decky", "--json"], p.dir).stdout).diagnostics as { code: string; severity: string }[];
  assert.deepEqual(built.filter((d) => d.code === "build.require").map((d) => d.severity), ["warning"]);
  const packed = cli(["pack", "--no-build", "--json"], p.dir, { BATHYS_REVIEW_CLI: "off" });
  assert.deepEqual((JSON.parse(packed.stdout).diagnostics as { code: string }[]).filter((d) => d.code === "build.unavailable-global"), [], "pack knows the stand-ins' globals too");
  const clock = new ManualClock();
  const host = await start(p.dir, { clock });
  try {
    const main = readFileSync(join(p.dir, "dist", "main.js"), "utf8");
    assert.doesNotMatch(main, /^\s*import[\s({]/m, "one module: dynamic import() is bundled in");
    assert.ok(existsSync(join(p.dir, "dist", "assets", "logo.png")));
    assert.ok(existsSync(join(p.dir, "dist", "assets", "src", "img", "badge.png")), "an image from outside assets/ is copied into the package");
    const tab = await host.render("quickAccessTab", "main");
    await host.settle();
    assert.equal(find(tab.tree, { type: "section" })!.title, "API Fixture 2.0.1");
    assert.deepEqual(findAll(tab.tree, { type: "image" }).map((n) => n.src), ["asset:assets/logo.png", "asset:assets/src/img/badge.png"]);
    assert.ok(host.pluginLogs().some((l) => l.msg === "[API Fixture] loaded"), "@decky/ui/dist/logger's Logger logs");
    assert.equal(find(tab.tree, { type: "text" })!.text, "Status: backend EPERM");
    assert.ok(findAll(tab.tree, { type: "text" }).some((n) => n.text === "Language: en"), "navigator.language is the init locale");
    assert.deepEqual(host.callsTo("backend.call").map((c) => c.params), [{ method: "get_status", args: [] }]);
    // An imported CSS file, its @import bundled in, is a stylesheet of the stand-ins' document.head, sent with ui.styles
    // (§6.9), however its importer's comments and strings name it, and beside decorated classes; one imported for its
    // text (a default import or a re-export) gives that, and is not added.
    assert.ok(findAll(tab.tree, { type: "text" }).some((n) => n.text === "Raw: true true true caught 29 Styled"), JSON.stringify(tab.tree));
    await clock.advance(0);
    await host.settle();
    const sheets = host.callsTo("ui.styles").map((c) => (c.params as { sheets: string[] }).sheets);
    assert.deepEqual(sheets.map((s) => s.length), [2], "one call, with look.css and side.css: raw.css and re.css were imported for their text");
    assert.match(sheets[0]![0]!, /\.base \{\s+margin: 0;\s+\}[^]*\.look \{\s+background: url\(\.\/bg\.png\);/);

    const timers = clock.pending;
    await host.click("Enabled");
    assert.equal(find(tab.tree, { type: "toggle" })!.value, true);
    assert.equal(clock.pending, timers, "the update and its effects set no timer");
    assert.equal(host.state.storage.get("on"), "true", "localStorage is written through to storage.set");

    await host.click("Load");
    assert.equal(find(tab.tree, { type: "text" })!.text, "Status: lazy");
    await assert.rejects(host.click("Portal"), { code: "ENOTSUP" }, "react-dom is the stand-in, and createPortal is not provided yet");
    assert.deepEqual(host.problems, []);
  } finally {
    await host.stop();
    p.cleanup();
  }
});

test("a decky-frontend-lib plugin with classic JSX: ServerAPI.callPluginMethod, a slider's number, XMLHttpRequest, Intl and navigator.clipboard reported", async () => {
  const p = fork("decky-dfl", "Classic Fixture", {
    "tsconfig.json": JSON.stringify({ compilerOptions: { jsx: "react", jsxFactory: "window.SP_REACT.createElement", jsxFragmentFactory: "window.SP_REACT.Fragment" } }),
    "src/index.tsx": DFL_PLUGIN,
  }, []);
  const host = await start(p.dir, { unavailable: ["XMLHttpRequest", "Intl.Locale", "navigator.clipboard"] });
  try {
    const tab = await host.render("quickAccessTab", "main");
    assert.deepEqual({ ...find(tab.tree, { type: "slider" }), onChange: 0 }, { type: "slider", label: "Level", min: 0, max: 10, step: 1, value: 3, valueLabel: "3", onChange: 0 });
    assert.deepEqual(find(tab.tree, { type: "progress" }), { type: "progress", value: null }, "a deep import resolves to the stand-in");
    await host.change({ type: "slider" }, 7);
    assert.equal(find(tab.tree, { type: "slider" })!.value, 7);
    assert.match(find(tab.tree, (n) => n.type === "text" && /saved/.test(String(n.text)))!.text as string, /^not saved: /);
    assert.deepEqual(host.callsTo("backend.call").map((c) => c.params), [{ method: "set_level", kwargs: { level: 7 } }]);
    assert.deepEqual(host.problems, []);
  } finally {
    await host.stop();
    p.cleanup();
  }
});
