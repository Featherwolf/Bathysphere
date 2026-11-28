// SPDX-License-Identifier: GPL-2.0-or-later
/** Token handling, routes, media references and the settings form model. */
import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { captureToken, isToken, LOCAL_TOKEN_KEY, onLanPort, TokenStore, type TokenEnv } from "../../src/api/token.js";
import { buildFields, coerce, descriptor, humanize } from "../../src/model/settingsForm.js";
import { assetUrl, canPlayVideo, hostPath, mediaResolver, pluginIcon, STEAM_MEDIA_HOSTS } from "../../src/model/media.js";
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
    assert.equal(pluginIcon("p.q.r", { panels: [{}, { icon: "assets/i.png" }] }), "/plugin-assets/p.q.r/assets/i.png");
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

  test("from values alone (§8.2 sends no definitions)", () => {
    const f = buildFields({ showPlaytime: true, fontSize: 14, mode: "a", weird: [1] });
    assert.deepEqual(
      f.map((x) => [x.key, x.kind, x.label, x.inferred]),
      [
        ["showPlaytime", "toggle", "Show playtime", true],
        ["fontSize", "number", "Font size", true],
        ["mode", "text", "Mode", true],
        ["weird", "readonly", "Weird", true],
      ],
    );
    assert.deepEqual(coerce(f[1]!, "1e400"), { ok: false, error: "Enter a number" });
    assert.deepEqual(coerce(f[1]!, " 7.5 "), { ok: true, value: 7.5 });
    assert.equal(coerce(f[3]!, "x").ok, false);
    assert.equal(descriptor(f[1]), undefined, "no slider without a range");
    assert.deepEqual(descriptor(f[0]), { type: "toggle", label: "Show playtime", value: true });
  });

  test("malformed definitions fall back to the values", () => {
    assert.equal(buildFields({ a: true }, [{ key: "a", type: "slider", label: "A", min: 0, max: 1, step: 0 }])[0]!.inferred, true);
    assert.equal(buildFields({ a: true }, "nope")[0]!.inferred, true);
  });

  test("humanize", () => {
    assert.equal(humanize("showPlaytime"), "Show playtime");
    assert.equal(humanize("font_size"), "Font size");
    assert.equal(humanize("tdp"), "Tdp");
  });
});
