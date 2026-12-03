// SPDX-License-Identifier: GPL-2.0-or-later
/** Token handling, routes, media references, authenticated media fetches and the settings form model. */
import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { HostImages, mediaFetcher, type FetchLike } from "../../src/api/assets.js";
import { captureToken, isToken, LOCAL_TOKEN_KEY, onLanPort, TokenStore, wsProtocols, type TokenEnv } from "../../src/api/token.js";
import { buildFields, coerce, descriptor, isSettingDef } from "../../src/model/settingsForm.js";
import { assetUrl, canPlayVideo, hostPath, mediaResolver, pluginIcon, STEAM_MEDIA_HOSTS } from "../../src/model/media.js";
import { focusAppidOf } from "../../src/model/wire.js";
import { pluginToastMs } from "../../src/ui/toasts.js";
import { href, parseRoute } from "../../src/routes.js";
import { NOTES_SETTINGS } from "../fake-hostd/fixtures.js";

class MemStorage implements Storage {
  m = new Map<string, string>();
  get length(): number {
    return this.m.size;
  }
  clear(): void {
    this.m.clear();
  }
  getItem(k: string): string | null {
    return this.m.get(k) ?? null;
  }
  key(i: number): string | null {
    return [...this.m.keys()][i] ?? null;
  }
  removeItem(k: string): void {
    this.m.delete(k);
  }
  setItem(k: string, v: string): void {
    this.m.set(k, v);
  }
}

function env(href: string): TokenEnv & { replaced: string[] } {
  const replaced: string[] = [];
  return {
    replaced,
    location: { href, protocol: new URL(href).protocol },
    history: { replaceState: (_d, _u, url) => void replaced.push(String(url)) },
    sessionStorage: new MemStorage(),
    localStorage: new MemStorage(),
  };
}

const TOKEN = "0123456789abcdef".repeat(4);

describe("token", () => {
  test("?token= moves to sessionStorage and is stripped, keeping other params and the hash", () => {
    const e = env(`http://127.0.0.1:33771/?token=${TOKEN}&lang=en#/store`);
    assert.equal(captureToken(e), TOKEN);
    assert.deepEqual(e.replaced, ["/?lang=en#/store"]);
    assert.equal(e.sessionStorage!.getItem(LOCAL_TOKEN_KEY), TOKEN);
    assert.equal(e.localStorage!.length, 0, "never localStorage");
  });

  test("no token: nothing changes; a bad or repeated token is stripped but not kept", () => {
    const none = env("http://127.0.0.1:33771/#/plugins");
    assert.equal(captureToken(none), null);
    assert.deepEqual(none.replaced, []);
    for (const q of ["token=short", "token=has%20space%20" + "x".repeat(20), `token=${TOKEN}&token=${TOKEN}`, "token="]) {
      const e = env(`http://127.0.0.1:33771/?${q}`);
      assert.equal(captureToken(e), null, q);
      assert.deepEqual(e.replaced, ["/"], q);
      assert.equal(e.sessionStorage!.getItem(LOCAL_TOKEN_KEY), null, q);
    }
  });

  test("blocked storage does not throw", () => {
    const e = env(`http://127.0.0.1:33771/?token=${TOKEN}`);
    e.sessionStorage = {
      getItem: () => {
        throw new Error("denied");
      },
      setItem: () => {
        throw new Error("denied");
      },
      removeItem: () => {
        throw new Error("denied");
      },
    } as unknown as Storage;
    assert.equal(captureToken(e), TOKEN);
    assert.deepEqual(e.replaced, ["/"]);
    assert.equal(new TokenStore(e).local(), null);
  });

  test("device credentials: remembered in localStorage or kept for the tab; bearer by port", () => {
    const lan = env("https://192.168.1.20:33772/");
    const store = new TokenStore(lan);
    assert.equal(onLanPort(lan), true);
    assert.equal(store.bearer(), null);
    store.setDevice({ deviceId: "d1", token: TOKEN, name: "Phone" }, true);
    assert.equal(store.remembered(), true);
    assert.equal(store.bearer(), TOKEN);
    store.setDevice({ deviceId: "d2", token: TOKEN, name: "Phone" }, false);
    assert.equal(store.remembered(), false);
    assert.equal(store.device()?.deviceId, "d2");
    store.clearDevice();
    assert.equal(store.device(), null);
    lan.localStorage!.setItem("bathys.device", "{broken");
    assert.equal(store.device(), null);

    const local = env(`http://127.0.0.1:33771/?token=${TOKEN}`);
    captureToken(local);
    assert.equal(onLanPort(local), false);
    assert.equal(new TokenStore(local).bearer(), TOKEN);
  });

  test("isToken", () => {
    assert.ok(isToken(TOKEN));
    assert.ok(!isToken("x".repeat(15)));
    assert.ok(!isToken(`${TOKEN}\n`));
    assert.ok(!isToken(42));
  });

  test("WebSocket subprotocols: bathysphere.v1, and the token's only for a token", () => {
    assert.deepEqual(wsProtocols(TOKEN), ["bathysphere.v1", `bathysphere.token.${TOKEN}`]);
    assert.deepEqual(wsProtocols(null), ["bathysphere.v1"]);
    assert.deepEqual(wsProtocols("not, a token"), ["bathysphere.v1"], "never a malformed subprotocol");
  });
});

describe("authenticated media (§8.1: Bearer, credentials omit, blob: URLs)", () => {
  function fakeFetch(status = 200, type = "image/png") {
    const calls: { url: string; init: RequestInit }[] = [];
    const fn: FetchLike = async (url, init) => {
      calls.push({ url, init });
      return { ok: status >= 200 && status < 300, status, headers: new Headers({ "content-type": type }), blob: async () => new Blob(["png"], { type }) };
    };
    return { fn, calls };
  }

  test("hostd media paths are fetched with the token and no credentials; nothing else is", async () => {
    const { fn, calls } = fakeFetch();
    const get = mediaFetcher(() => TOKEN, fn);
    assert.ok(await get("/plugin-assets/a.b.c/assets/i.png"));
    assert.ok(await get("/media/a.b.c?u=https%3A%2F%2Fx"));
    assert.equal(await get("https://evil.example/x.png"), null);
    assert.equal(await get("//evil.example/x.png"), null);
    assert.equal(await get("/api/ws"), null);
    assert.equal(calls.length, 2);
    for (const c of calls) {
      assert.deepEqual(c.init.headers, { Authorization: `Bearer ${TOKEN}` });
      assert.equal(c.init.credentials, "omit");
      assert.equal(c.init.mode, "same-origin");
    }
  });

  test("no token, a refusal or something that is not an image draws the placeholder", async () => {
    assert.equal(await mediaFetcher(() => null, fakeFetch().fn)("/plugin-assets/a.b.c/i.png"), null);
    assert.equal(await mediaFetcher(() => TOKEN, fakeFetch(403).fn)("/plugin-assets/a.b.c/i.png"), null);
    assert.equal(await mediaFetcher(() => TOKEN, fakeFetch(200, "text/html").fn)("/plugin-assets/a.b.c/i.png"), null);
  });

  test("host images: one blob: URL per path, failures not kept, the oldest revoked past the limit", async () => {
    let n = 0;
    const revoked: string[] = [];
    const urls = { createObjectURL: () => `blob:test/${++n}`, revokeObjectURL: (u: string) => void revoked.push(u) };
    let fail = true;
    const images = new HostImages(async (u) => (fail && u.endsWith("bad") ? null : new Blob([u])), urls, 2);
    assert.equal(await images.get("/plugin-assets/a/1"), "blob:test/1");
    assert.equal(await images.get("/plugin-assets/a/1"), "blob:test/1", "cached");
    assert.equal(await images.get("/plugin-assets/a/bad"), null);
    fail = false;
    assert.equal(await images.get("/plugin-assets/a/bad"), "blob:test/2", "a failure is fetched again");
    assert.equal(await images.get("/plugin-assets/a/3"), "blob:test/3");
    await new Promise((r) => setImmediate(r));
    assert.deepEqual(revoked, ["blob:test/1"], "the least recently used is revoked");
    images.clear();
    await new Promise((r) => setImmediate(r));
    assert.deepEqual(revoked.sort(), ["blob:test/1", "blob:test/2", "blob:test/3"]);
  });
});

describe("pushes and health", () => {
  test("toast durationMs: clamped to 1,000–10,000 ms, 4,000 without one (§8.2)", () => {
    assert.equal(pluginToastMs(undefined), 4000);
    assert.equal(pluginToastMs(2500), 2500);
    assert.equal(pluginToastMs(10), 1000);
    assert.equal(pluginToastMs(60_000), 10_000);
    assert.equal(pluginToastMs(Number.NaN), 4000);
    assert.equal(pluginToastMs("5000"), 4000);
  });

  test("health.focusAppid: a Steam app id or nothing", () => {
    assert.equal(focusAppidOf({ focusAppid: 1245620 }), 1245620);
    assert.equal(focusAppidOf({}), null);
    assert.equal(focusAppidOf(null), null);
    for (const v of [0, -1, 1.5, 2 ** 32, "1245620", null]) assert.equal(focusAppidOf({ focusAppid: v }), null, String(v));
  });
});

describe("routes", () => {
  test("parse and build", () => {
    assert.deepEqual(parseRoute(""), { name: "plugins" });
    assert.deepEqual(parseRoute("#/plugin/io.example.a/game.notes/1245620"), { name: "plugin", id: "io.example.a", tab: "game.notes", appid: 1245620 });
    assert.deepEqual(parseRoute("#/plugin/io.example.a/game.notes/0"), { name: "plugin", id: "io.example.a", tab: "game.notes", appid: null });
    assert.deepEqual(parseRoute("#/plugin/io.example.a/game.notes/99999999999"), { name: "plugin", id: "io.example.a", tab: "game.notes", appid: null });
    assert.deepEqual(parseRoute("#/store/io.x.y"), { name: "store", id: "io.x.y" });
    assert.deepEqual(parseRoute("#/plugin/%E0%A4%A"), { name: "plugins" }, "a malformed escape is no plugin id");
    assert.deepEqual(parseRoute("#/nonsense"), { name: "plugins" });
    assert.equal(href("plugin", "a b/c", "x"), "#/plugin/a%20b%2Fc/x");
    assert.deepEqual(parseRoute(href("plugin", "a b/c", "x")), { name: "plugin", id: "a b/c", tab: "x", appid: null });
  });
});

describe("media", () => {
  test("@steam-media has the 27 v1.1 hosts; only https on 443 plays directly", () => {
    assert.equal(STEAM_MEDIA_HOSTS.length, 27);
    assert.ok(canPlayVideo("https://video.akamai.steamstatic.com/a.webm"));
    assert.ok(canPlayVideo("https://steamstore-a.akamaihd.net/x.mp4"));
    assert.ok(!canPlayVideo("http://video.akamai.steamstatic.com/a.webm"));
    assert.ok(!canPlayVideo("https://video.akamai.steamstatic.com:8443/a.webm"));
    assert.ok(!canPlayVideo("https://u:p@video.akamai.steamstatic.com/a.webm"));
    assert.ok(!canPlayVideo("https://evil.example/a.webm"));
    assert.ok(!canPlayVideo("not a url"));
  });

  test("references resolve to hostd's routes only", () => {
    const r = mediaResolver("io.example.a");
    assert.equal(r("asset:assets/icon.png", "icon"), "/plugin-assets/io.example.a/assets/icon.png");
    assert.equal(r("asset:../secret.png", "icon"), null);
    assert.equal(r("asset:/etc/passwd", "icon"), null);
    assert.equal(r(`data-sha256:${"a".repeat(64)}`, "image"), `/media/io.example.a?u=data-sha256%3A${"a".repeat(64)}`);
    assert.equal(r("data-sha256:xyz", "image"), null);
    assert.equal(r("https://shared.akamai.steamstatic.com/a.jpg", "image"), "/media/io.example.a?u=https%3A%2F%2Fshared.akamai.steamstatic.com%2Fa.jpg");
    assert.equal(r("http://example.com/a.jpg", "image"), null);
    assert.equal(r("javascript:alert(1)", "image"), null);
    assert.equal(assetUrl("p.q.r", "assets/a b.png"), null);
    // plugins.list `icon`: only a path under the plugin's own assets.
    assert.equal(pluginIcon({ id: "p.q.r", icon: "/plugin-assets/p.q.r/assets/i.png" }), "/plugin-assets/p.q.r/assets/i.png");
    assert.equal(pluginIcon({ id: "p.q.r" }), null);
    for (const icon of ["/plugin-assets/x.y.z/assets/i.png", "//evil.example/i.png", "https://evil.example/i.png", "/media/p.q.r?u=x", "/plugin-assets/p.q.r/", "/plugin-assets/p.q.r/i.png?x", "assets/i.png"]) {
      assert.equal(pluginIcon({ id: "p.q.r", icon }), null, icon);
    }
    assert.equal(hostPath("/plugin-assets/x/assets/i.png"), "/plugin-assets/x/assets/i.png");
    assert.equal(hostPath("//evil.example/x.png"), null);
    assert.equal(hostPath("icons/x.png"), null);
  });
});

describe("settings form", () => {
  test("from the manifest's definitions (§3.2 example)", () => {
    const f = buildFields({ showPlaytime: false, fontSize: 18, mode: "b", name: "Deck" }, NOTES_SETTINGS);
    assert.deepEqual(
      f.map((x) => [x.key, x.kind, x.label, x.value]),
      [
        ["showPlaytime", "toggle", "Show playtime", false],
        ["sync", "toggle", "Sync notes", false],
        ["fontSize", "slider", "Font size", 18],
        ["mode", "select", "Mode", "b"],
        ["name", "text", "Name", "Deck"],
      ],
    );
    const slider = f[2]!;
    assert.deepEqual(coerce(slider, "17.4"), { ok: true, value: 17 });
    assert.deepEqual(coerce(slider, "9"), { ok: false, error: "Between 10 and 24" });
    assert.deepEqual(coerce(f[3]!, "c"), { ok: false, error: "Choose one of the options" });
    assert.deepEqual(coerce(f[4]!, "x".repeat(1025)), { ok: false, error: "At most 1024 characters" });
    assert.deepEqual(coerce(f[4]!, "😀".repeat(1024)), { ok: true, value: "😀".repeat(1024) }, "chars, not UTF-16 units");
    assert.deepEqual(descriptor(slider), { type: "slider", label: "Font size", value: 18, min: 10, max: 24, step: 1 });
  });

  test("a value the user never changed (missing, or one the definition refuses) shows the default", () => {
    const f = buildFields({ fontSize: 99, mode: "zzz", name: 5, extra: true }, NOTES_SETTINGS);
    assert.deepEqual(
      f.map((x) => [x.key, x.value]),
      [
        ["showPlaytime", true],
        ["sync", false],
        ["fontSize", 14],
        ["mode", "a"],
        ["name", ""],
      ],
      "defaults; a value no definition names is not drawn",
    );
    assert.deepEqual(coerce(f[2]!, "1e400"), { ok: false, error: "Enter a number" });
    assert.deepEqual(coerce(f[2]!, " 10.6 "), { ok: true, value: 11 }, "snapped to the step");
    assert.deepEqual(descriptor(f[3]), { type: "select", label: "Mode", value: "a", options: NOTES_SETTINGS[3]!.type === "select" ? NOTES_SETTINGS[3]!.options : [] });
  });

  test("no definitions, no form: the values alone draw nothing", () => {
    assert.deepEqual(buildFields({ a: true, b: "x" }, undefined), []);
    assert.deepEqual(buildFields({ a: true }, []), []);
  });

  test("definitions this page cannot draw are left out; the others stay", () => {
    const defs = [
      { key: "a", type: "slider", label: "A", min: 0, max: 1, step: 0, default: 0 },
      { key: "b", type: "slider", label: "B", min: 2, max: 1, step: 1, default: 1 },
      { key: "c", type: "select", label: "C", options: [], default: "x" },
      { key: "d", type: "toggle", label: "D" },
      { key: "e", type: "colour", label: "E", default: "red" },
      "nope",
      { key: "ok", type: "toggle", label: "OK", default: false },
      { key: "ok", type: "text", label: "Twice", default: "" },
    ];
    assert.deepEqual(
      buildFields({}, defs).map((x) => [x.key, x.kind, x.label]),
      [["ok", "toggle", "OK"]],
    );
    for (const d of defs.slice(0, 6)) assert.equal(isSettingDef(d), false, JSON.stringify(d));
  });
});
