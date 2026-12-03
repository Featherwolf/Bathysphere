// SPDX-License-Identifier: MIT
// transformFile on small sources: what each Decky construct is rewritten to, and what is reported.
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import ts from "typescript";
import { Collector, transformFile } from "@bathysphere/codemod";

const root = mkdtempSync(join(tmpdir(), "bathys-codemod-transform-"));

function convert(source: string, name = "src/index.tsx", extra: Partial<Parameters<typeof transformFile>[1]> = {}): { text: string; c: Collector } {
  const file = join(root, name);
  const c = new Collector();
  const r = transformFile(source, {
    file,
    relFile: name,
    outFile: `src/ported/${name.replace(/^src\//, "")}`,
    root,
    collector: c,
    constants: new Map(),
    depAvailable: () => false,
    stubMissingDeps: false,
    depVersion: () => "^1.0.0",
    license: "MIT",
    outPathOf: (abs) => `src/ported/${abs.slice(root.length + 1).replace(/^src\//, "")}`,
    ...extra,
  });
  return { text: r.text, c };
}

/** The converted file must still parse. */
function parses(text: string, name = "x.tsx"): void {
  const sf = ts.createSourceFile(name, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
  const diags = (sf as unknown as { parseDiagnostics: ts.Diagnostic[] }).parseDiagnostics;
  assert.deepEqual(diags.map((d) => ts.flattenDiagnosticMessageText(d.messageText, "\n")), [], text);
}

const UI = `import { ButtonItem, PanelSection, PanelSectionRow, ToggleField, SliderField, DropdownItem, TextField, Spinner, Field, Focusable, staticClasses } from "@decky/ui";\n`;

test("@decky/ui components become Bathysphere nodes, with props mapped and the rest reported", () => {
  const { text, c } = convert(`${UI}
export const P = () => (
  <PanelSection title="T" spinner={busy}>
    <PanelSectionRow>
      <ButtonItem layout="below" label="L" description="D" onClick={go}>Press</ButtonItem>
    </PanelSectionRow>
    <ToggleField label="On" checked={on} onChange={(v) => setOn(v)} bottomSeparator="none" />
    <SliderField label="S" value={v} min={1} max={9} onChange={setV} />
    <DropdownItem label="Pick" rgOptions={opts} selectedOption={sel} onChange={(o) => setSel(o.data)} />
    <TextField label="Name" value={n} onChange={(e) => setN(e.target.value)} bIsPassword />
    <Spinner />
    <Field label="K">value</Field>
    <Focusable flow-children="horizontal"><ButtonItem onClick={a}>A</ButtonItem></Focusable>
  </PanelSection>
);`);
  parses(text);
  assert.match(text, /<B\.Section title="T">\{\(busy\) && <B\.Progress value=\{null\} \/>\}/);
  assert.match(text, /<>\{dk\.caption\("L"\)\}<B\.Button onClick=\{go\}>Press<\/B\.Button>\{dk\.caption\("D"\)\}<\/>/);
  assert.match(text, /<B\.Toggle label="On" value=\{on\} onChange=\{\(v\) => setOn\(v\)\} \/>/);
  assert.match(text, /<B\.Slider label="S" value=\{v\} min=\{1\} max=\{9\} onChange=\{setV\} step=\{1\} \/>/);
  assert.match(text, /<B\.Select label="Pick" options=\{dk\.options\(opts\)\} value=\{dk\.optionValue\(opts, sel\)\} onChange=\{dk\.optionChange\(opts, \(\(o\) => setSel\(o\.data\)\)\)\} \/>/);
  assert.match(text, /<B\.TextField label="Name" value=\{n\} onChange=\{dk\.inputEvent\(\(\(e\) => setN\(e\.target\.value\)\)\)\} secret=\{true\} \/>/);
  assert.match(text, /<B\.Progress value=\{null\} \/>/);
  assert.match(text, /<B\.Field label=\{dk\.text\("K", "Value"\)\} value=\{dk\.text\(<>value<\/>\)\} \/>/);
  assert.match(text, /<B\.Row><B\.Button onClick=\{a\}>A<\/B\.Button><\/B\.Row>/);
  // Every Decky component used was rewritten, so the @decky/ui import is gone.
  assert.doesNotMatch(text, /@decky\/ui|decky\/ui"/);
  assert.match(text, /^import \* as B from "@bathysphere\/sdk";$/m);
  const names = new Set(c.constructs.filter((x) => x.category === "ui").map((x) => x.name));
  for (const n of ["PanelSection", "PanelSectionRow", "ButtonItem", "ToggleField", "SliderField", "DropdownItem", "TextField", "Spinner", "Field", "Focusable"]) assert.ok(names.has(n), n);
  const btn = c.constructs.find((x) => x.name === "ButtonItem" && x.dropped);
  assert.deepEqual(Object.keys(btn?.dropped ?? {}), ["layout"]);
  const toggle = c.constructs.find((x) => x.name === "ToggleField");
  assert.deepEqual(Object.keys(toggle?.dropped ?? {}), ["bottomSeparator"]);
});

test("uncontrolled checkboxes keep their value by site; spread props stay for the runtime", () => {
  const { text, c } = convert(`import { DialogCheckbox, ToggleField } from "@decky/ui";
export const X = () => <>{items.map((g) => <DialogCheckbox key={g.id} label={g.name} onChange={(v) => pick(g, v)} />)}<ToggleField {...props} /></>;`);
  parses(text);
  assert.match(text, /value=\{dk\.uncontrolledValue\("src\/index\.tsx:2:\d+" \+ ":" \+ g\.id, false\)\}/);
  assert.match(text, /onChange=\{dk\.uncontrolledChange\("src\/index\.tsx:2:\d+" \+ ":" \+ g\.id, \(\(v\) => pick\(g, v\)\)\)\}/);
  assert.match(text, /<ToggleField \{\.\.\.props\} \/>/);
  assert.match(text, /import \{ ToggleField \} from "\.\.\/decky\/ui";/);
  assert.ok(c.constructs.some((x) => x.name === "ToggleField" && /spread props/.test(x.mapping)));
});

test("Python backend calls become typed stubs", () => {
  const { text, c } = convert(`import { callable, call } from "@decky/api";
export const scale = callable<[a: number, b: number], number>("scale");
export async function go() { return call<[string], string>("echo", "hi"); }
export const legacy = (api) => api.callPluginMethod("old_method", { x: 1 });`, "src/api.ts");
  assert.match(text, /export const scale = backend\.scale;/);
  assert.match(text, /return backend\.echo\("hi"\);/);
  assert.match(text, /api => backendLegacy\.old_method\(\{ x: 1 \}\)|\(api\) => backendLegacy\.old_method\(\{ x: 1 \}\)/);
  assert.match(text, /import \{ backend, backendLegacy \} from "\.\.\/decky\/backend";/);
  assert.doesNotMatch(text, /@decky\/api/);
  assert.deepEqual([...c.backend.keys()].sort(), ["echo", "legacy:old_method", "scale"]);
  assert.equal(c.backend.get("scale")?.argsType, "[a: number, b: number]");
  assert.equal(c.backend.get("scale")?.resultType, "number");
});

test("toasts, confirm modals, external links, fetch and the clipboard map to broker calls", () => {
  const { text, c } = convert(`import { toaster, fetchNoCors } from "@decky/api";
import { showModal, ConfirmModal, Navigation } from "@decky/ui";
const API = "https://api.example.com/v2";
export const a = () => toaster.toast({ title: "Hi", body: "there" });
export const b = () => showModal(<ConfirmModal strTitle="Sure?" strOKButtonText="Go" bDestructiveWarning onOK={() => del()} onCancel={() => keep()}>It is <b>gone</b>.</ConfirmModal>);
export const d = () => Navigation.NavigateToExternalWeb("https://example.com/docs");
export const e = async () => (await fetchNoCors(\`\${API}/items\`, { method: "POST" })).json();
export const f = async () => fetch("https://cdn.example.net/data.json");
export const g = () => navigator.clipboard.writeText("copied");
export const h = async (u) => fetch(u);`);
  parses(text);
  assert.match(text, /host\.toasts\.show\(dk\.toast\(\{ title: "Hi", body: "there" \}\)\)\.catch\(dk\.ignore\)/);
  assert.match(text, /void host\.ui\.confirm\(\{ title: dk\.dialogTitle\("Sure\?"\), body: dk\.dialogBody\(<>It is <b>gone<\/b>\.<\/>\), ok: dk\.buttonText\("Go", "OK"\), destructive: !!true \}\)\.then\(\(ok\) => \(ok \? \(\(\) => del\(\)\)\(\) : \(\(\) => keep\(\)\)\(\)\)\)\.catch\(dk\.reportError\)/);
  assert.match(text, /host\.ui\.openUrl\("https:\/\/example\.com\/docs"\)\.catch\(dk\.ignore\)/);
  assert.match(text, /host\.net\.fetch\(`\$\{API\}\/items`, dk\.fetchInit\(\{ method: "POST" \}\)\)/);
  assert.match(text, /host\.net\.fetch\("https:\/\/cdn\.example\.net\/data\.json"\)/);
  assert.match(text, /host\.clipboard\.write\(String\("copied"\)\)/);
  assert.deepEqual([...c.network.keys()].sort(), ["api.example.com", "cdn.example.net"]);
  assert.equal(c.dynamicFetches.length, 1);
  assert.deepEqual([...c.permissions.keys()].sort(), ["clipboard.write", "network", "notifications", "ui.openUrl"]);
  assert.doesNotMatch(text, /ConfirmModal|toaster/);
});

test("browser and Steam globals point at the stand-ins; local names are left alone", () => {
  const { text, c } = convert(`export function f(document) {
  localStorage.setItem("a", "b");
  const w = window.innerWidth;
  SteamClient.Apps.RunGame("570", "", -1, 100);
  const s = (window as any).SteamClient;
  const o = { window, b: appStore.x };
  return document.title + w + typeof window;
}`, "src/g.ts");
  assert.match(text, /dkLocalStorage\.setItem\("a", "b"\)/);
  assert.match(text, /const w = dkWindow\.innerWidth;/);
  assert.match(text, /dkSteamClient\.Apps\.RunGame/);
  assert.match(text, /\(dkWindow as any\)\.SteamClient/);
  assert.match(text, /\{ window: dkWindow, b: dkSteamGlobals\.appStore\.x \}/);
  assert.match(text, /return document\.title \+ w \+ typeof dkWindow;/); // `document` is a parameter here
  assert.ok(c.permissions.has("storage"));
  assert.ok(c.permissions.has("steam.apps.launch"));
  assert.ok(c.features.has("steam-launch") && c.features.has("storage"));
});

test("an injected name that the file already uses gets an alias", () => {
  const { text } = convert(`import { toaster } from "@decky/api";
const host = "mine";
export const t = () => toaster.toast({ title: host });`, "src/h.ts");
  assert.match(text, /import \{ host as host\$bs \} from "@bathysphere\/sdk";/);
  assert.match(text, /host\$bs\.toasts\.show\(dk\.toast\(\{ title: host \}\)\)/);
  assert.match(text, /const host = "mine";/);
});

test("routes, patches, webpack lookups and CSS classes are reported as L3-only", () => {
  const { c } = convert(`import { definePlugin, routerHook } from "@decky/api";
import { afterPatch, findModuleChild, staticClasses, basicAppDetailsSectionStylerClasses } from "@decky/ui";
export default definePlugin(() => {
  routerHook.addRoute("/my-page", Page);
  routerHook.addPatch("/library/app/:appid", (p) => p);
  afterPatch(findModuleChild((m) => m), "type", () => null);
  const x = staticClasses.Title + basicAppDetailsSectionStylerClasses.AppDetailsContainer;
  return { name: "X", titleView: <div className={staticClasses.Title}>My Title</div>, content: <Page />, icon: <Icon />, onDismount() {} };
});`);
  assert.deepEqual(c.routes.map((r) => r.path), ["/my-page"]);
  const l3 = c.constructs.filter((x) => x.category === "l3");
  const patch = l3.find((x) => x.name.startsWith("routerHook.addPatch"));
  assert.equal(patch?.contribution, "gamePageSections");
  assert.ok(l3.some((x) => x.name === "afterPatch"));
  assert.ok(l3.some((x) => x.name === "findModuleChild"));
  assert.equal(l3.find((x) => x.name.startsWith("basicAppDetailsSectionStylerClasses"))?.contribution, "gamePageSections");
  assert.equal(l3.find((x) => x.name.startsWith("staticClasses"))?.contribution, "not supported");
  assert.equal(c.entry?.title, "My Title");
  assert.equal(c.entry?.onDismount, true);
  assert.equal(c.entry?.content, "<Page />");
});

test("react, react-icons, assets and npm imports are routed", () => {
  const icon = join(root, "assets", "logo.png");
  mkdirSync(join(root, "assets"), { recursive: true });
  mkdirSync(join(root, "src"), { recursive: true });
  writeFileSync(icon, Buffer.from("89504e470d0a1a0a", "hex"));
  writeFileSync(join(root, "src", "styles.css"), "a{}");
  const { text, c } = convert(`import React, { useState, FC } from "react";
import { FaCog, FaShip } from "react-icons/fa";
import logo from "../assets/logo.png";
import "./styles.css";
import moment from "moment";
export const X: FC = () => { const [a] = useState(1); return <div><FaCog /><img src={logo} />{moment().format()}{a}</div>; };`);
  parses(text);
  assert.match(text, /import \{ useState, type FC, dk \} from "\.\.\/decky\/compat";/); // React itself is unused with dk.h
  assert.match(text, /import \{ FaCog \} from "\.\.\/decky\/icons";/);
  assert.match(text, /const logo = "asset:assets\/logo\.png";/);
  assert.doesNotMatch(text, /styles\.css/);
  assert.match(text, /import moment from "moment";/); // kept: npm install brings it
  assert.equal(c.icons.get("FaCog"), "settings");
  assert.equal(c.deps.get("moment"), "^1.0.0");
  assert.equal(c.assets.get(icon), "assets/logo.png");
  // FaShip is imported but never used: dropped with the original import.
  assert.doesNotMatch(text, /FaShip/);
});

test("with stubMissingDeps an npm import that is not installed points at a stub", () => {
  const { text, c } = convert(`import moment, { duration } from "moment";\nexport const d = duration(1);`, "src/m.ts", { stubMissingDeps: true });
  assert.match(text, /import moment, \{ duration \} from "\.\.\/decky\/missing\/moment";/);
  assert.deepEqual([...c.stubbedDeps.get("moment")!.names], ["duration"]);
});

test("comments and formatting outside the rewritten nodes are kept", () => {
  const src = `// a header comment\nimport { PanelSection } from "@decky/ui";\n\n/** Docs for X. */\nexport const X = () => (\n  // inside\n  <PanelSection title="t">\n    {/* jsx comment */}\n    text\n  </PanelSection>\n);\n`;
  const { text } = convert(src);
  assert.match(text, /\/\/ a header comment\n/);
  assert.match(text, /\/\*\* Docs for X\. \*\/\nexport const X = \(\) => \(\n  \/\/ inside\n  <B\.Section title="t">\n    \{\/\* jsx comment \*\/\}\n    text\n  <\/B\.Section>\n\);/);
});

test("a file that names its own licence keeps it, with one SPDX line", () => {
  const src = `// SPDX-License-Identifier: GPL-3.0-or-later\n// Copyright the authors.\nimport { PanelSection } from "@decky/ui";\nexport const X = () => <PanelSection title="t" />;\n`;
  const { text } = convert(src);
  assert.equal(text.match(/SPDX-License-Identifier/g)?.length, 1, text);
  assert.match(text, /^\/\/ SPDX-License-Identifier: GPL-3\.0-or-later\n/);
  assert.match(text, /\/\/ Copyright the authors\.\n/);
  // Without one, the plugin's licence is used.
  assert.match(convert(`export const y = 1;\n`, "src/y.ts").text, /^\/\/ SPDX-License-Identifier: MIT\n/);
  // An SPDX mention after code is not a file header.
  const late = convert(`export const z = 1;\n// SPDX-License-Identifier: Apache-2.0\n`, "src/z.ts").text;
  assert.match(late, /^\/\/ SPDX-License-Identifier: MIT\n/);
  assert.match(late, /\/\/ SPDX-License-Identifier: Apache-2\.0/);
});
