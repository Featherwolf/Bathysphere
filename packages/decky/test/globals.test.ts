// SPDX-License-Identifier: MIT
// The globals module of SPEC §5.6 (this test runs in a process of its own: it replaces globals).
import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import React from "react";
import { host } from "./helpers.js";
import "./stored.js";
import { loadLocalStorage, localDate } from "../src/globals.js";
import { PanelSection } from "../src/index.js";

const g = globalThis as any;
/** A read at a plugin module's top level, which runs after the globals module (decky-launch-options' stores.ts makes one). */
const atModuleScope = g.localStorage.getItem("theme");
const enotsup = { code: "ENOTSUP" };
beforeEach(() => host.reset());

test("window is globalThis; SP_REACT is React; SP_REACTDOM and DFL are the stand-ins", () => {
  assert.equal(g.window, globalThis);
  assert.equal(g.SP_REACT, React);
  assert.throws(() => g.SP_REACTDOM.createPortal(), enotsup);
  assert.equal(g.DFL.PanelSection, PanelSection);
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

test("localStorage is read from storage.* before the plugin's modules run, and written through", async () => {
  host.answers["storage.set"] = () => ({});
  host.answers["storage.delete"] = () => ({});
  assert.equal(atModuleScope, "dark");
  assert.equal(g.localStorage.length, 2);
  assert.equal(g.localStorage.key(1), "count");
  g.localStorage.setItem("count", 4);
  assert.equal(g.localStorage.getItem("count"), "4");
  g.localStorage.removeItem("theme");
  g.localStorage.clear();
  assert.equal(g.localStorage.length, 0);
  assert.deepEqual(host.calls, [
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

test("fetch is net.fetch; SteamClient is steam.call; Audio, XMLHttpRequest and what Intl has no data for throw ENOTSUP", async () => {
  host.answers["net.fetch"] = () => ({ status: 404, headers: {}, body: "missing", bodyEncoding: "utf8" });
  const r = await g.fetch("https://api.example.com/z");
  assert.equal(r.ok, false);
  assert.equal(await r.text(), "missing");
  host.answers["steam.call"] = () => 1;
  assert.equal(await g.SteamClient.Apps.GetCount(), 1);
  assert.deepEqual(host.calls.map((c) => c.method), ["net.fetch", "steam.call"]);
  assert.throws(() => new g.Intl.RelativeTimeFormat("en"), enotsup);
  assert.throws(() => new g.Intl.NumberFormat("en", { notation: "compact" }), enotsup);
  assert.throws(() => new g.Intl.DateTimeFormat("en", { timeZone: "Europe/Berlin" }), enotsup);
  assert.throws(() => new g.Intl.NumberFormat("en").formatRange(1, 2), enotsup);
  assert.ok(new g.Intl.NumberFormat("en") instanceof g.Intl.NumberFormat);
  assert.deepEqual([JSON.stringify(g.Intl), await g.Intl === g.Intl], ["{}", true], "looked at, it throws nothing");
  assert.throws(() => new g.Audio("a.mp3"), enotsup);
  assert.throws(() => new g.XMLHttpRequest(), enotsup);
});

test("AbortController: a fetch whose signal aborts rejects with its reason; one aborted before asks nothing", async () => {
  const g = globalThis as any;
  let answer!: (v: unknown) => void;
  host.answers["net.fetch"] = () => new Promise((ok) => (answer = ok));
  host.reset();
  const c = new g.AbortController();
  const heard: string[] = [];
  c.signal.onabort = (e: { type: string }) => heard.push(`on${e.type}`);
  c.signal.addEventListener("abort", () => heard.push("listener"));
  const p = g.fetch("https://example.com/a", { signal: c.signal });
  c.abort();
  c.abort();
  await assert.rejects(p, (e: any) => e.name === "AbortError");
  assert.deepEqual([c.signal.aborted, heard], [true, ["onabort", "listener"]], "once");
  answer({ status: 200, headers: {}, body: "late", bodyEncoding: "utf8" });
  assert.deepEqual(host.calls.map((x) => [x.method, Object.keys(x.params).includes("signal")]), [["net.fetch", false]], "the signal is not sent");
  host.reset();
  await assert.rejects(g.fetch("https://example.com/b", { signal: g.AbortSignal.abort("why") }), (e: unknown) => e === "why");
  assert.deepEqual(host.calls, []);
  host.answers["net.fetch"] = () => ({ status: 200, headers: {}, body: "ok", bodyEncoding: "utf8" });
  assert.equal(await (await g.fetch("https://example.com/c", { signal: new g.AbortController().signal })).text(), "ok");
  assert.throws(() => g.AbortSignal.abort(new g.DOMException("x", "AbortError")).throwIfAborted(), (e: any) => e.name === "AbortError");
  const any = g.AbortSignal.any([new g.AbortController().signal, c.signal]);
  assert.equal(any.aborted, true);
  const [a, b] = [new g.AbortController(), new g.AbortController()];
  const both = g.AbortSignal.any([a.signal, b.signal]);
  let target: unknown;
  both.onabort = (e: { target: unknown }) => (target = e.target);
  b.abort("b");
  assert.deepEqual([both.reason, target === both], ["b", true], "onabort's event names its signal");
  assert.ok(g.AbortSignal.abort().reason instanceof g.DOMException, "the reason is the global DOMException");
  assert.equal(g.AbortSignal.abort().reason.name, "AbortError");
});

test("DOMParser: HTML read into elements that are searched as element trees are; scripts are text, nothing runs", () => {
  const g = globalThis as any;
  const doc = new g.DOMParser().parseFromString(
    `<!DOCTYPE html><html><head><title>A &amp; B</title><script src="/_next/static/abc/_buildManifest.js"></script></head>
     <body><div id="main" class="x y"><p>One<br>two &lt;3 &#x2764;</p><img src=a.png alt='Cover'><script>if (a < b) run("</p>")</script></div>
     <a href="/game/1">Game</a><ul><li>1<li>2</ul></body></html>`,
    "text/html",
  );
  assert.equal(doc.title, "A & B");
  assert.deepEqual([...doc.querySelectorAll("script")].map((s: any) => s.src), ["/_next/static/abc/_buildManifest.js", ""]);
  assert.equal(doc.head.querySelectorAll("script").length, 1);
  assert.equal(doc.getElementById("main").querySelector("p").textContent, "Onetwo <3 \u2764");
  assert.equal(doc.querySelector("div.y > img").getAttribute("alt"), "Cover");
  assert.match(doc.querySelectorAll("script")[1].textContent, /run\("<\/p>"\)/, "a script's text stays as written");
  assert.equal(doc.querySelector("a[href]").href, "/game/1");
  assert.equal(doc.body.querySelectorAll("li").length, 2);
  assert.equal(new g.DOMParser().parseFromString("plain < text", "text/html").body.textContent, "plain < text");
  const tr = new g.DOMParser().parseFromString("<p>\u0130\u0130\u0130</p><script>x()</script><b>&#0;&#xD800;&#x110000;</b>", "text/html");
  assert.equal(tr.querySelector("script").textContent, "x()", "text before it that grows in lower case moves nothing");
  assert.equal(tr.querySelector("b").textContent, "\ufffd\ufffd\ufffd");
  const broken = "<a".repeat(20000);
  const t0 = Date.now();
  new g.DOMParser().parseFromString(broken, "text/html");
  assert.ok(Date.now() - t0 < 1000, "a tag never closed is read once");
  const el = (globalThis as any).document.createElement("a");
  el.href = "/x";
  el.src = "/y";
  assert.deepEqual([el.getAttribute("href"), el.getAttribute("src")], ["/x", "/y"]);
});

test("dates and numbers are written in the init locale or the one asked for, in the device's time zone", () => {
  const n = 2850382.5;
  assert.equal(n.toLocaleString(), "2.850.382,5", "the init locale is pt-BR");
  assert.equal(n.toLocaleString("en"), "2,850,382.5");
  assert.equal((12345678901234567890n).toLocaleString("en"), "12,345,678,901,234,567,890");
  assert.equal(g.Intl.NumberFormat("en-US", { style: "currency", currency: "EUR" }).format(9.5), "€9.50", "without new");
  assert.deepEqual(new g.Intl.NumberFormat("de").formatToParts(-1234.5).map((p: any) => p.type), ["minusSign", "integer", "group", "integer", "decimal", "fraction"]);
  const usd = new g.Intl.NumberFormat("en", { style: "currency", currency: "usd" });
  assert.deepEqual([usd.format(5n), usd.format("7.5"), usd.format(null)], ["$5.00", "$7.50", "$0.00"]);
  assert.equal((9007199254740993n).toLocaleString("en", { maximumSignificantDigits: 3 }), "9,010,000,000,000,000");
  const D = localDate(() => [[0, 330]]);
  const d = new D(Date.UTC(2026, 11, 4, 20, 0)); // 01:30 on the 5th there
  const day = { year: "numeric", month: "short", day: "numeric" } as const;
  assert.equal(d.toLocaleDateString("en", day), "Dec 5, 2026");
  assert.equal(d.toLocaleDateString(undefined, day), "5 de dez. de 2026");
  assert.equal(d.toLocaleDateString(["xx", "de-AT"]), "5.12.2026", "the first language it knows");
  assert.equal(d.toLocaleTimeString("en"), "1:30:00 AM");
  assert.equal(d.toLocaleString("en"), "12/5/2026, 1:30:00 AM");
  assert.equal(d.toLocaleTimeString("en", { timeZone: "UTC", timeZoneName: "short", hour: "numeric", minute: "2-digit" }), "8:00 PM UTC");
  assert.equal(new g.Intl.DateTimeFormat("en", { timeZone: "+05:30", ...day }).format(d), "Dec 5, 2026");
  assert.equal(new D(NaN).toLocaleDateString(), "Invalid Date");
  assert.throws(() => d.toLocaleDateString("en", { dateStyle: "short", month: "long" }), TypeError);
  assert.throws(() => new g.Intl.DateTimeFormat("en").format("2026-12-05"), RangeError);
  assert.throws(() => new g.Intl.DateTimeFormat("en").format(NaN), RangeError);
  assert.throws(() => n.toLocaleString("not a tag"), RangeError);
});

test("the device's time zone, read from resolvedOptions and asked for again, keeps its summer time", () => {
  const b = g.__bathys;
  // Berlin, the change to winter long past
  b.utcOffsets = [[0, 120], [Date.UTC(2025, 9, 26, 1), 60]];
  const { timeZone } = new g.Intl.DateTimeFormat().resolvedOptions();
  assert.equal(timeZone, "+01:00");
  const at = (zone: string) => new g.Intl.DateTimeFormat("en", { timeZone: zone, hour: "numeric", hour12: false }).format(Date.UTC(2025, 6, 1, 12));
  assert.deepEqual([at(timeZone), at("UTC")], ["14", "12"]);
  delete b.utcOffsets;
});

test("window.open: a web page opens through ui.openUrl, anything else (a steam:// URL) through ui.navigate", async () => {
  host.answers["ui.openUrl"] = () => ({});
  host.answers["ui.navigate"] = () => ({});
  assert.equal(g.window.open("https://www.protondb.com/app/570", "_blank"), undefined);
  g.window.open("steam://store/570", "_blank");
  await new Promise((done) => setTimeout(done, 0));
  assert.deepEqual(host.calls, [
    { method: "ui.openUrl", params: { url: "https://www.protondb.com/app/570" } },
    { method: "ui.navigate", params: { path: "steam://store/570" } },
  ]);
});

test("navigator's language is the init locale; requestAnimationFrame is a timer that cancelAnimationFrame stops", async () => {
  assert.deepEqual([g.navigator.language, g.navigator.languages], ["pt-BR", ["pt-BR"]]);
  const seen: unknown[] = [];
  g.requestAnimationFrame((t: unknown) => seen.push(typeof t));
  g.cancelAnimationFrame(g.requestAnimationFrame(() => seen.push("cancelled")));
  await new Promise((done) => setTimeout(done, 50));
  assert.deepEqual(seen, ["number"]);
});

test("Date keeps the device's time zone (init.utcOffsets): east, west, on the half hour and across a change", () => {
  const at = Date.UTC(2026, 11, 5, 12, 30); // 2026-12-05T12:30Z, a Saturday
  const fields = (d: Date) => [d.getFullYear(), d.getMonth(), d.getDate(), d.getDay(), d.getHours(), d.getMinutes(), d.getTimezoneOffset()];
  for (const [min, want, str] of [
    [60, [2026, 11, 5, 6, 13, 30, -60], "Sat Dec 05 2026 13:30:00 GMT+0100"],
    [-300, [2026, 11, 5, 6, 7, 30, 300], "Sat Dec 05 2026 07:30:00 GMT-0500"],
    [330, [2026, 11, 5, 6, 18, 0, -330], "Sat Dec 05 2026 18:00:00 GMT+0530"],
    [-690, [2026, 11, 5, 6, 1, 0, 690], "Sat Dec 05 2026 01:00:00 GMT-1130"],
    [840, [2026, 11, 6, 0, 2, 30, -840], "Sun Dec 06 2026 02:30:00 GMT+1400"],
  ] as const) {
    const D = localDate(() => [[0, min]]);
    const d = new D(at);
    assert.deepEqual(fields(d), want, `${min}`);
    assert.equal(d.toString(), str);
    assert.equal(d.toTimeString(), str.slice(16));
    assert.equal(d.toDateString(), str.slice(0, 15));
    assert.equal(d.toISOString(), "2026-12-05T12:30:00.000Z", "UTC is UTC");
    const two = (n: number) => String(n).padStart(2, "0");
    assert.equal(new D(2026, 11, want[2], want[4], want[5]).getTime(), at, "local fields make the same time");
    assert.equal(D.parse(`2026-12-${two(want[2])}T${two(want[4])}:${two(want[5])}`), at, "so does a local date and time");
    assert.equal(D.parse("2026-12-05T12:30:00Z"), at, "a zone is kept");
    assert.equal(D.parse("2026-12-05"), Date.UTC(2026, 11, 5), "an ISO date alone is UTC");
    const e = new D(at);
    e.setHours(0, 0, 0, 0);
    assert.deepEqual([e.getHours(), e.getDate(), e.getTime() - (at - ((want[4] * 60 + want[5]) * 60_000))], [0, want[2], 0], "midnight, local");
  }
  // Berlin, 2027: +60 until 2027-03-28T01:00Z, then +120.
  const D = localDate(() => [[Date.UTC(2026, 0, 1), 60], [Date.UTC(2027, 2, 28, 1), 120]]);
  assert.equal(new D(Date.UTC(2027, 2, 28, 0, 30)).getHours(), 1);
  assert.equal(new D(Date.UTC(2027, 2, 28, 1, 30)).getHours(), 3, "an hour skipped");
  assert.equal(new D(2027, 2, 28, 12).getTime(), Date.UTC(2027, 2, 28, 10), "local noon after the change");
  assert.equal(new D(2027, 0, 1, 12).getTime(), Date.UTC(2027, 0, 1, 11), "and before it");
  assert.equal(new D(Date.UTC(2025, 5, 1)).getTimezoneOffset(), -60, "before the table: its first offset");
  assert.ok(new D() instanceof D && typeof D() === "string" && Math.abs(D.now() - Date.now()) < 1000);
  assert.ok(Number.isNaN(new D(NaN).getHours()) && new D(NaN).toString() === "Invalid Date");
});

test("the global Date takes the runtime's offsets, init's and each zone line's after (§5.2)", () => {
  assert.equal(new g.Date(0).getTimezoneOffset(), 0, "no utcOffsets in this test's init: UTC");
  assert.equal(new g.Date(2026, 0, 1).getTime(), Date.UTC(2026, 0, 1));
  const bridge = (globalThis as any).__bathys;
  const d = new g.Date(Date.UTC(2026, 11, 5, 12));
  bridge.utcOffsetMin = -300;
  assert.deepEqual([d.getHours(), d.getTimezoneOffset()], [7, 300], "the device moved west");
  bridge.utcOffsets = [[0, 60], [Date.UTC(2027, 2, 28, 1), 120]];
  assert.deepEqual([d.getHours(), new g.Date(2027, 5, 1).getTime()], [13, Date.UTC(2027, 4, 31, 22)], "and to Berlin");
  delete bridge.utcOffsetMin;
  delete bridge.utcOffsets;
});

test("without steam.apps.read there is no appStore or collectionStore, for plugins that test for them", () => {
  assert.equal(g.appStore, undefined);
  assert.equal(g.collectionStore, undefined);
});

test("self is globalThis; LocalizationManager has Steam's name of the language and no texts; MutationObserver never reports", () => {
  assert.equal(g.self, g);
  assert.deepEqual(g.LocalizationManager.m_rgLocalesToUse, ["pt-br"]);
  assert.equal(g.LocalizationManager.m_mapTokens.get("Settings") ?? g.LocalizationManager.m_mapFallbackTokens.get("Settings") ?? "fallback", "fallback");
  const o = new g.MutationObserver(() => assert.fail("reported"));
  o.observe({}, { childList: true });
  assert.deepEqual(o.takeRecords(), []);
  o.disconnect();
});
