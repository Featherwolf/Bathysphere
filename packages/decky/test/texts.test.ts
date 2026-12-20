// SPDX-License-Identifier: MIT
// Steam's texts in `LocalizationManager` (SPEC §5.6; a process of its own: `start` takes one plugin).
import assert from "node:assert/strict";
import { test } from "node:test";
import { createElement as h } from "react";
import { host, turn, valid } from "./helpers.js";
import "../src/globals.js";
import * as decky from "../src/index.js";
import { start } from "../src/loader.js";

const L = (globalThis as any).LocalizationManager;
const text = (key: string, fallback?: string) => L.m_mapTokens.get(key) ?? L.m_mapFallbackTokens.get(key) ?? fallback ?? key;
// Steam's texts are read as the plugin draws, as Bluetooth's are
const Panel = () => h(decky.PanelSection, { title: text("Settings_Bluetooth_Devices") }, text("Settings_Bluetooth_Unavailable", "Unavailable"));
// inside an element made once, as plugins' providers are
const Provider = ({ children }: { children?: unknown }) => children as any;
start(() => ({ content: h(Provider, null, h(Panel)) }));

test("a text read the first time is asked of the host, with the others of that turn, and the surface draws again", async () => {
  let fails = 1;
  host.answers["steam.texts.get"] = ({ keys }) => {
    if (fails-- > 0) throw Object.assign(new Error("busy"), { code: "ERATE" });
    return { texts: { Settings_Bluetooth_Devices: "Devices", Not_Asked: "x", ...(keys.length > 2 && { Many: "" }) } };
  };
  await host.invoke("activate", {});
  // a refused ask is asked again when the text is next read
  await host.invoke("render", { surface: "quickAccessTab", id: "main", inst: 9 });
  await turn();
  await host.invoke("surface.closed", { surface: "quickAccessTab", id: "main", inst: 9 });
  host.reset();
  const first = JSON.stringify(valid(await host.invoke("render", { surface: "quickAccessTab", id: "main", inst: 1 })));
  assert.match(first, /Settings_Bluetooth_Devices/, "the key until Steam's text arrives");
  await turn();
  await turn();
  assert.deepEqual(host.calls.filter((c) => c.method === "steam.texts.get").map((c) => c.params), [{ keys: ["Settings_Bluetooth_Devices", "Settings_Bluetooth_Unavailable"] }]);
  assert.match(JSON.stringify(host.pushes.at(-1)?.tree), /"Devices".*Unavailable/);
  assert.equal(L.LocalizeString("#Settings_Bluetooth_Devices"), "Devices");
  assert.equal(text("Settings_Bluetooth_Unavailable", "Unavailable"), "Unavailable", "one Steam has no text for keeps the plugin's fallback");
  L.m_mapTokens.get("bad key");
  await turn();
  assert.equal(host.calls.filter((c) => c.method === "steam.texts.get").length, 1, "asked once, and only valid keys");
});
