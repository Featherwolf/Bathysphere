// SPDX-License-Identifier: MIT
// The globals module of SPEC §5.6 (this test runs in a process of its own: it replaces globals).
import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import React from "react";
import { host } from "./helpers.js";
import { loadLocalStorage } from "../src/globals.js";

const g = globalThis as any;
const enotsup = { code: "ENOTSUP" };
beforeEach(() => host.reset());

test("window is globalThis; SP_REACT is React; SP_REACTDOM and DFL are the stand-ins", () => {
  assert.equal(g.window, globalThis);
  assert.equal(g.SP_REACT, React);
  assert.throws(() => g.SP_REACTDOM.createPortal(), enotsup);
  assert.equal(g.DFL.PanelSection, "PanelSection");
  assert.equal(typeof g.DFL.definePlugin, "function");
});

test("Event, CustomEvent and EventTarget; window is an EventTarget", () => {
  const target = new g.EventTarget();
  const seen: unknown[] = [];
  const fn = (e: any) => seen.push([e.type, e.detail, e.target === target]);
  target.addEventListener("stateUpdate", fn);
  target.addEventListener("stateUpdate", { handleEvent: (e: any) => e.preventDefault() });
  assert.equal(target.dispatchEvent(new g.CustomEvent("stateUpdate", { detail: 7 })), false, "preventDefault makes dispatchEvent return false");
  target.removeEventListener("stateUpdate", fn);
  target.dispatchEvent(new g.Event("stateUpdate"));
  assert.deepEqual(seen, [["stateUpdate", 7, true]]);
  let fired = 0;
  g.window.addEventListener("ready", () => fired++);
  g.window.dispatchEvent(new g.Event("ready"));
  assert.equal(fired, 1);
});

test("localStorage is read from storage.* at activate and written through", async () => {
  const stored: Record<string, string> = { theme: "dark", count: "3" };
  host.answers["storage.keys"] = () => Object.keys(stored);
  host.answers["storage.get"] = (p) => stored[p.key];
  host.answers["storage.set"] = () => ({});
  host.answers["storage.delete"] = () => ({});
  assert.equal(g.localStorage.getItem("theme"), null, "nothing before activate");
  await loadLocalStorage();
  assert.equal(g.localStorage.getItem("theme"), "dark");
  assert.equal(g.localStorage.length, 2);
  assert.equal(g.localStorage.key(1), "count");
  g.localStorage.setItem("count", 4);
  assert.equal(g.localStorage.getItem("count"), "4");
  g.localStorage.removeItem("theme");
  g.localStorage.clear();
  assert.equal(g.localStorage.length, 0);
  assert.deepEqual(host.calls.slice(3), [
    { method: "storage.set", params: { key: "count", value: "4" } },
    { method: "storage.delete", params: { key: "theme" } },
    { method: "storage.delete", params: { key: "count" } },
  ]);
  host.reset();
  g.__bathys.manifest.permissions = [];
  await loadLocalStorage();
  assert.deepEqual(host.calls, [], "without the storage permission nothing is read");
  g.__bathys.manifest.permissions = ["storage"];
});

test("fetch is net.fetch; SteamClient is steam.call; Intl, Audio and XMLHttpRequest throw ENOTSUP", async () => {
  host.answers["net.fetch"] = () => ({ status: 404, headers: {}, body: "missing", bodyEncoding: "utf8" });
  const r = await g.fetch("https://api.example.com/z");
  assert.equal(r.ok, false);
  assert.equal(await r.text(), "missing");
  host.answers["steam.call"] = () => 1;
  assert.equal(await g.SteamClient.Apps.GetCount(), 1);
  assert.deepEqual(host.calls.map((c) => c.method), ["net.fetch", "steam.call"]);
  assert.throws(() => new g.Intl.NumberFormat("en"), enotsup);
  assert.throws(() => new g.Audio("a.mp3"), enotsup);
  assert.throws(() => new g.XMLHttpRequest(), enotsup);
});
