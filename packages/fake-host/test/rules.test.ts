// SPDX-License-Identifier: MIT
// hostd's per-call rules as the fake broker applies them (§3.3, §4, §5.3, §5.4, §7.2, §11):
// permissions and layers, quotas, files, net.fetch (mock table and a local server), Steam,
// launch options, game files, hardware bounds, leases, confirms and read-back, the clipboard,
// the open-URL sheet, steam.call, host dialogs, rate limits and the log limit. Driven through the
// probe plugin in vm mode; the last suite replays a mixed script in both modes and compares.
import assert from "node:assert/strict";
import { createServer, type IncomingMessage } from "node:http";
import type { AddressInfo } from "node:net";
import { gzipSync } from "node:zlib";
import { after, before, describe, test } from "node:test";
import type { FakeHost, Fixtures, Mode } from "@bathysphere/fake-host";
import type { Manifest } from "@bathysphere/sdk";
import { asUser, call, code, MODES, NATIVE_SKIP, startProbe, withHost } from "./helpers.js";

const probe = (manifest: Partial<Manifest>, fixtures: Fixtures = {}, extra: Record<string, unknown> = {}) => () => startProbe("vm", manifest, { fixtures, ...extra });

describe("permissions and layers", () => {
  test("a method whose permission is not granted is EPERM; an unknown method EINVAL", () =>
    withHost(probe({}), async (h) => {
      assert.equal(await code(h, "storage.get", { key: "a" }), "EPERM");
      assert.equal(await code(h, "no.such.method"), "EINVAL");
      assert.equal(await code(h, "plugin.info"), "ok");
      assert.equal(await code(h, "storage.get", [1]), "EINVAL");
    }));

  test("a granted permission whose base layer the manifest does not declare is EPERM", () =>
    withHost(probe({ contributes: { panels: [{ id: "main", title: "P" }] } }, {}, { granted: ["steam.shim"] }), async (h) => {
      const o = await call(h, "steam.call", { method: "Apps.GetX" });
      assert.deepEqual(o.ok ? null : [o.code, o.message], ["EPERM", "`steam.call` needs layer L2, which the plugin does not declare"]);
    }));

  test("events.subscribe: unknown → EINVAL, missing permission or gamePage.opened without L2 → EPERM, set unchanged", () =>
    withHost(probe({ permissions: ["steam.apps.read"], contributes: { panels: [{ id: "main", title: "P" }] } }), async (h) => {
      assert.equal(await code(h, "events.subscribe", { names: ["nope"] }), "EINVAL");
      assert.equal(await code(h, "events.subscribe", { names: ["battery.changed"] }), "EPERM");
      assert.equal(await code(h, "events.subscribe", { names: ["gamePage.opened"] }), "EPERM");
      assert.deepEqual(h.events.subscribed, []);
      assert.equal(await code(h, "events.subscribe", { names: ["app.started", "session.resume"] }), "ok");
      assert.deepEqual(h.events.subscribed, ["app.started", "session.resume"]);
      assert.equal(await h.events.emit("app.started", { appid: 570 }), true);
      assert.equal(await h.events.emit("overlay.shown", {}), false, "not in the effective set");
      assert.deepEqual(await h.invoke("test.events"), [{ name: "app.started", payload: { appid: 570 } }]);
    }));

  test("steam.apps.running is sent when it enters the effective set, then on every change", () =>
    withHost(probe({ permissions: ["steam.apps.read"] }, { steam: { current: 570 } }), async (h) => {
      await call(h, "events.subscribe", { names: ["steam.apps.running"] });
      await h.settle();
      await h.launchGame(440);
      await h.settle();
      assert.deepEqual(await h.invoke("test.events"), [
        { name: "steam.apps.running", payload: { appids: [570] } },
        { name: "steam.apps.running", payload: { appids: [570, 440] } },
      ]);
    }));
});

describe("storage, secrets, files", () => {
  test("storage quota: 1 MiB of keys and values; nothing written when over", () =>
    withHost(probe({ permissions: ["storage"] }), async (h) => {
      const v = "x".repeat(400 * 1024);
      assert.equal(await code(h, "storage.set", { key: "a", value: v }), "ok");
      assert.equal(await code(h, "storage.set", { key: "b", value: v }), "ok");
      assert.equal(await code(h, "storage.set", { key: "c", value: v }), "EQUOTA");
      assert.equal(await code(h, "storage.set", { key: "a", value: "small" }), "ok", "replacing a value frees its bytes");
      assert.equal(await code(h, "storage.set", { key: "c", value: v }), "ok");
      assert.deepEqual((await call(h, "storage.keys")).ok && (await call(h, "storage.keys")), { ok: true, v: ["a", "b", "c"] });
      assert.deepEqual(await call(h, "storage.get", { key: "missing" }), { ok: true, v: null });
    }));

  test("files: directories, missing files, parents, offsets", () =>
    withHost(probe({ permissions: ["files.plugin"] }, { files: { "d/x.txt": "hello", "e": { dir: true } } }), async (h) => {
      assert.equal(await code(h, "fs.read", { path: "d" }), "EINVAL");
      assert.equal(await code(h, "fs.read", { path: "nope" }), "ENOENT");
      assert.deepEqual(await call(h, "fs.read", { path: "d/x.txt", offset: 1, length: 3 }), { ok: true, v: "ell" });
      assert.deepEqual(await call(h, "fs.read", { path: "d/x.txt", offset: 99 }), { ok: true, v: "" });
      assert.equal(await code(h, "fs.write", { path: "d", data: "x" }), "EINVAL");
      assert.equal(await code(h, "fs.write", { path: "d/x.txt/y", data: "x" }), "EINVAL");
      assert.equal(await code(h, "fs.write", { path: "new/deep/f.bin", data: "AAE=", encoding: "base64" }), "ok");
      assert.deepEqual(await call(h, "fs.stat", { path: "new/deep/f.bin" }), { ok: true, v: { dir: false, size: 2, modifiedMs: (await call(h, "fs.stat", { path: "new/deep/f.bin" }) as any).v.modifiedMs } });
      assert.equal(await code(h, "fs.delete", { path: "d" }), "EINVAL", "not empty");
      assert.equal(await code(h, "fs.delete", { path: "e" }), "ok", "an empty directory");
      assert.equal(await code(h, "fs.list", { path: "d/x.txt" }), "EINVAL");
      assert.equal(await code(h, "fs.list", { path: "zzz" }), "ENOENT");
    }));

  test("files: the 50 MiB quota covers every file", () =>
    withHost(probe({ permissions: ["files.plugin"] }, { files: { "big.bin": new Uint8Array(50 * 1024 * 1024 - 10) } }), async (h) => {
      assert.equal(await code(h, "fs.write", { path: "a.txt", data: "0123456789" }), "ok");
      assert.equal(await code(h, "fs.write", { path: "a.txt", data: "x", append: true }), "EQUOTA");
      assert.equal(await code(h, "fs.write", { path: "a.txt", data: "9876543210" }), "ok", "a replacement only counts its new size");
    }));

  test("fs.home / fs.system: declared paths only, symlinks, sizes, modes", () =>
    withHost(
      probe(
        { permissions: ["fs.home.read", "fs.system.read"], homeRead: [".config/a/b.conf", ".config/link/x", ".cache/big"], systemRead: ["/etc/a.conf", "/etc/private.conf"] },
        {
          home: { ".config/a/b.conf": "a=1", ".config/link": { symlink: "/etc" }, ".cache/big": new Uint8Array(512 * 1024 + 1) },
          systemFiles: { "/etc/a.conf": "x", "/etc/private.conf": { content: "secret", mode: 0o600 } },
        },
      ),
      async (h) => {
        assert.deepEqual(await call(h, "fs.home.read", { path: ".config/a/b.conf", maxBytes: 2 }), { ok: true, v: "a=" });
        assert.equal(await code(h, "fs.home.read", { path: ".config/a/other.conf" }), "EPERM");
        assert.equal(await code(h, "fs.home.read", { path: ".config/link/x" }), "EPERM");
        assert.equal(await code(h, "fs.home.read", { path: ".cache/big" }), "EQUOTA");
        assert.equal(await code(h, "fs.system.read", { path: "/etc/a.conf" }), "ok");
        assert.equal(await code(h, "fs.system.read", { path: "/etc/private.conf" }), "EPERM");
      },
    ));
});

describe("net.fetch target codes (§5.4)", () => {
  test("an IP literal is EINVAL (not a hostname), an undeclared host EPERM, a declared name that resolves to a non-public address ENET", () =>
    withHost(probe({ permissions: ["network"], network: ["api.example.com"] }, { net: { dns: { "api.example.com": "10.0.0.7" } } }), async (h) => {
      assert.equal(await code(h, "net.fetch", { url: "https://127.0.0.1/x" }), "EINVAL");
      assert.equal(await code(h, "net.fetch", { url: "https://other.example.com/x" }), "EPERM");
      assert.equal(await code(h, "net.fetch", { url: "https://api.example.com/x" }), "ENET");
    }));
});

describe("net.fetch", () => {
  let server: ReturnType<typeof createServer>;
  let base = "";
  const seen: Array<{ method: string; url: string; headers: IncomingMessage["headers"]; body: string }> = [];
  before(async () => {
    server = createServer((req, res) => {
      const chunks: Buffer[] = [];
      req.on("data", (c: Buffer) => chunks.push(c));
      req.on("end", () => {
        seen.push({ method: req.method!, url: req.url!, headers: req.headers, body: Buffer.concat(chunks).toString() });
        if (req.url === "/redirect") {
          res.writeHead(302, { location: "https://elsewhere.example.org/" }).end();
        } else if (req.url === "/gzip") {
          res.writeHead(200, { "content-encoding": "gzip", "content-type": "text/plain", "set-cookie": ["a=1", "b=2"], "x-multi": ["1", "2"] }).end(gzipSync("compressed body"));
        } else if (req.url === "/big") {
          res.writeHead(200).end(Buffer.alloc(800 * 1024, 0x41));
        } else if (req.url === "/huge") {
          res.writeHead(200).end(Buffer.alloc(5 * 1024 * 1024 + 1, 0x41));
        } else if (req.url === "/bomb") {
          res.writeHead(200, { "content-encoding": "gzip" }).end(gzipSync(Buffer.alloc(50 * 1024 * 1024 + 1)));
        } else if (req.url === "/binary") {
          res.writeHead(200).end(Buffer.from([0xff, 0x00, 0x80]));
        } else {
          res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({ path: req.url }));
        }
      });
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", () => r()));
    base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  });
  after(() => new Promise<void>((r) => server.close(() => r())));

  const manifest: Partial<Manifest> = {
    permissions: ["network", "files.plugin"],
    network: ["api.example.com", { host: "sync.example.com", reason: "Sync", when: "sync" }],
    media: { images: ["img.example.com", "@steam-media"] },
    settings: [{ key: "sync", type: "toggle", label: "Sync", default: false }],
  };

  test("only declared hosts: no subdomains, `when` hosts while the toggle is on, non-group media hosts", () =>
    withHost(probe(manifest, { net: { server: "" } }), async (h) => {
      h.state.net.server = base;
      assert.equal(await code(h, "net.fetch", { url: "https://api.example.com/x" }), "ok");
      assert.equal(await code(h, "net.fetch", { url: "https://API.Example.COM/x" }), "ok", "hosts compare ASCII case-insensitively");
      assert.equal(await code(h, "net.fetch", { url: "https://www.api.example.com/x" }), "EPERM");
      assert.equal(await code(h, "net.fetch", { url: "https://other.example.com/x" }), "EPERM");
      assert.equal(await code(h, "net.fetch", { url: "https://img.example.com/a.png" }), "ok");
      assert.equal(await code(h, "net.fetch", { url: "https://shared.akamai.steamstatic.com/a.jpg" }), "EPERM", "media groups are for the renderers, not net.fetch");
      assert.equal(await code(h, "net.fetch", { url: "https://sync.example.com/x" }), "EPERM");
      await h.setSetting("sync", true);
      assert.equal(await code(h, "net.fetch", { url: "https://sync.example.com/x" }), "ok");
    }));

  test("through a local server: the host's headers, no redirects, decoding, set-cookie removed, size rules, saveTo", () =>
    withHost(probe(manifest), async (h) => {
      h.state.net.server = base;
      seen.length = 0;
      const r = await call(h, "net.fetch", {
        url: "https://api.example.com/echo?q=1",
        method: "POST",
        headers: { "Content-Type": "text/plain", Cookie: "c=1", "User-Agent": "mine", "Proxy-Authorization": "x", "X-Ok": "1" },
        body: "hello",
      });
      assert.deepEqual(r, { ok: true, v: { status: 200, headers: r.ok ? r.v.headers : {}, body: '{"path":"/echo?q=1"}', bodyEncoding: "utf8" } });
      const req = seen[0]!;
      assert.equal(req.method, "POST");
      assert.equal(req.headers.host, "api.example.com");
      assert.equal(req.headers["user-agent"], "Bathysphere/0.1.0 (io.github.test.probe)", "the release version (hostd hello.hostVersion), not the API version");
      assert.equal(req.headers["accept-encoding"], "gzip, br");
      assert.equal(req.headers.cookie, undefined);
      assert.equal(req.headers["proxy-authorization"], undefined);
      assert.equal(req.headers["x-ok"], "1");
      assert.equal(req.body, "hello");

      const redirect = await call(h, "net.fetch", { url: "https://api.example.com/redirect" });
      assert.deepEqual(redirect.ok && [redirect.v.status, redirect.v.headers.location], [302, "https://elsewhere.example.org/"]);

      const gz = await call(h, "net.fetch", { url: "https://api.example.com/gzip" });
      assert.ok(gz.ok);
      assert.equal(gz.v.body, "compressed body");
      assert.equal(gz.v.headers["set-cookie"], undefined);
      assert.equal(gz.v.headers["x-multi"], "1, 2");

      assert.deepEqual(await call(h, "net.fetch", { url: "https://api.example.com/binary" }), { ok: true, v: { status: 200, headers: (await call(h, "net.fetch", { url: "https://api.example.com/binary" }) as any).v.headers, body: "/wCA", bodyEncoding: "base64" } });
      assert.equal(await code(h, "net.fetch", { url: "https://api.example.com/big" }), "EQUOTA", "over the 768 KiB inline rule");
      const saved = await call(h, "net.fetch", { url: "https://api.example.com/big", saveTo: "dl/big.bin" });
      assert.deepEqual(saved.ok && saved.v.saved, { path: "dl/big.bin", size: 800 * 1024 });
      assert.equal(await code(h, "net.fetch", { url: "https://api.example.com/huge" }), "EQUOTA", "over 5 MiB decoded");
      const huge = await call(h, "net.fetch", { url: "https://api.example.com/huge", saveTo: "dl/huge.bin" });
      assert.deepEqual(huge.ok && huge.v.saved, { path: "dl/huge.bin", size: 5 * 1024 * 1024 + 1 }, "a saved body may pass 5 MiB");
      assert.equal(await code(h, "net.fetch", { url: "https://api.example.com/bomb", saveTo: "dl/bomb.bin" }), "EQUOTA", "over 50 MiB decoded");
    }));

  test("mock table: unmatched → ENET, fixture errors, private DNS, timeouts on the host clock, 8 in flight", () =>
    withHost(
      probe(manifest, {
        net: {
          routes: [
            { url: "https://api.example.com/slow", delayMs: 20_000, response: { body: "late" } },
            { url: "https://api.example.com/down", error: "ENET" },
            { url: /^https:\/\/api\.example\.com\/n\//, delayMs: 1000, response: { body: "ok" } },
          ],
          dns: {},
        },
      }, { clock: "manual" }),
      async (h) => {
        assert.equal(await code(h, "net.fetch", { url: "https://api.example.com/nothing" }), "ENET");
        assert.equal(await code(h, "net.fetch", { url: "https://api.example.com/down" }), "ENET");
        h.state.net.dns!["api.example.com"] = "192.168.1.10";
        assert.equal(await code(h, "net.fetch", { url: "https://api.example.com/down" }), "ENET");
        delete h.state.net.dns!["api.example.com"];
        const slow = call(h, "net.fetch", { url: "https://api.example.com/slow", timeoutMs: 5000 });
        await h.advance(5000);
        assert.equal((await slow as { code: string }).code, "ETIMEDOUT");
        const nine = await (async () => {
          const p = h.invoke("test.calls", { calls: [] });
          await p;
          const many = Array.from({ length: 9 }, (_, i) => call(h, "net.fetch", { url: `https://api.example.com/n/${i}` }));
          await h.settle();
          await h.advance(1000);
          return Promise.all(many);
        })();
        assert.deepEqual(nine.map((o) => (o.ok ? "ok" : o.code)), ["ok", "ok", "ok", "ok", "ok", "ok", "ok", "ok", "ERATE"]);
      },
    ));

  test("mock table: a route answers the URL in any spelling that reaches the same server (host case, explicit :443)", () =>
    // Found by hand: §5.4 accepts an explicit :443, but a route for the plain URL did not answer
    // it (ENET "no route"), while hostd would have reached the same server.
    withHost(probe(manifest, { net: { routes: [{ url: "https://api.example.com/v1?q=1", response: { body: "exact" } }, { url: /^https:\/\/api\.example\.com\/re$/g, response: { body: "pattern" } }] } }), async (h) => {
      for (const url of ["https://api.example.com/v1?q=1", "https://api.example.com:443/v1?q=1", "https://API.Example.com:443/v1?q=1"]) {
        const o = (await call(h, "net.fetch", { url })) as { ok: boolean; v?: { body: string } };
        assert.equal(o.ok && o.v?.body, "exact", url);
      }
      assert.equal(await code(h, "net.fetch", { url: "https://api.example.com/v1?q=2" }), "ENET", "the path and query still have to match");
      // A /g pattern answers every time (no lastIndex left over from the previous test()).
      for (let i = 0; i < 3; i++) assert.equal(await code(h, "net.fetch", { url: "https://api.example.com:443/re" }), "ok");
      assert.deepEqual(h.state.fetches.slice(0, 3).map((f) => f.url), ["https://api.example.com/v1?q=1", "https://api.example.com:443/v1?q=1", "https://API.Example.com:443/v1?q=1"], "the record keeps the URL as the plugin wrote it");
    }));
});

describe("Steam", () => {
  const steam: Fixtures["steam"] = {
    apps: [
      { appid: 570, name: "Dota 2", installed: true, launchOptions: "%command% -novid", files: { install: { "bin/a.dll": "x", "bin/sub/b.dll": "y", "bin/link.dll": { symlink: "/etc/passwd" } }, prefix: { "drive_c/users/me/x.dll": "no", "drive_c/x.dll": "ok" } } },
      { appid: 3_000_000_001, name: "Emulator", isShortcut: true, shortcut: { exe: "/usr/bin/emu", startDir: "/home/me", launchOptions: "-f" } },
    ],
    running: [],
  };
  const m: Partial<Manifest> = {
    permissions: ["steam.apps.read", "steam.apps.launch", "steam.apps.launchOptions", "steam.gamefiles.read"],
    launchOptions: { vars: [{ name: "XESS", values: "^(0|1)$" }], args: [{ value: "-dx12" }] },
  };

  test("launch: needs a user action within 5 s, consumes it, 1 per 30 s, never a shortcut", () =>
    withHost(probe(m, { steam }, { clock: "manual" }), async (h) => {
      await h.render("panel", "main");
      assert.equal(await code(h, "steam.apps.launch", { appid: 570 }), "EPERM");
      // One launch per activation: the second call in the same press has none left (EPERM, not counted).
      await h.advance(30_000);
      assert.deepEqual((await asUser(h, [{ m: "steam.apps.launch", p: { appid: 570 } }, { m: "steam.apps.launch", p: { appid: 570 } }])).map((o) => (o.ok ? "ok" : o.code)), ["ok", "EPERM"]);
      await h.advance(31_000);
      assert.deepEqual((await asUser(h, [{ m: "steam.apps.launch", p: { appid: 3_000_000_001 } }])).map((o) => (o.ok ? "ok" : o.code)), ["EPERM"]);
      await h.advance(31_000);
      assert.equal(await code(h, "steam.apps.launch", { appid: 12345 }), "EPERM", "no activation: refused before the app is looked up");
      assert.deepEqual((await asUser(h, [{ m: "steam.apps.launch", p: { appid: 12345 } }])).map((o) => (o.ok ? "ok" : o.code)), ["ENOENT"]);
      await h.command("x").catch(() => {});
      assert.deepEqual(h.state.launched, [570]);
    }));

  // BROKER-CHECK-ORDER (§5.3, hostd broker/mod.rs): the activation is peeked before the rate
  // limits and consumed after them.
  test("a launch refused for want of an activation does not use up the 1 per 30 s; one refused by it keeps its activation", () =>
    withHost(probe({ ...m, permissions: [...m.permissions!, "clipboard.write"] }, { steam }, { clock: "manual" }), async (h) => {
      await h.render("panel", "main");
      for (let i = 0; i < 3; i++) assert.equal(await code(h, "steam.apps.launch", { appid: 570 }), "EPERM");
      // Not counted: the first launch with an activation goes through.
      assert.deepEqual((await asUser(h, [{ m: "steam.apps.launch", p: { appid: 570 } }])).map((o) => (o.ok ? "ok" : o.code)), ["ok"]);
      // Within 30 s the rate limit refuses it, and the activation is kept for the next call.
      assert.deepEqual((await asUser(h, [{ m: "steam.apps.launch", p: { appid: 570 } }, { m: "clipboard.write", p: { text: "x" } }])).map((o) => (o.ok ? "ok" : o.code)), ["ERATE", "ok"]);
      assert.equal(h.state.clipboard, "x");
    }));

  test("shortcuts appear only with steam.shortcuts.read", async () => {
    await withHost(probe(m, { steam }), async (h) => {
      const list = await call(h, "steam.apps.list");
      assert.deepEqual(list.ok && list.v.map((a: { appid: number }) => a.appid), [570]);
      const d = await call(h, "steam.apps.details", { appid: 3_000_000_001 });
      assert.deepEqual(d.ok && d.v, { appid: 3_000_000_001, name: "Emulator", installed: true, isShortcut: true });
    });
    await withHost(probe({ ...m, permissions: [...m.permissions!, "steam.shortcuts.read"] }, { steam }), async (h) => {
      const list = await call(h, "steam.apps.list");
      assert.deepEqual(list.ok && list.v.map((a: { appid: number; installed: boolean }) => [a.appid, a.installed]), [[570, true], [3_000_000_001, true]]);
      const d = await call(h, "steam.apps.details", { appid: 3_000_000_001 });
      assert.deepEqual(d.ok && d.v.shortcut, { exe: "/usr/bin/emu", startDir: "/home/me", launchOptions: "-f" });
    });
  });

  test("launch options: declared words only, values checked, L2 needed, refused while the game runs", async () => {
    await withHost(probe(m, { steam }), async (h) => {
      assert.deepEqual(await call(h, "steam.apps.launchOptions.set", { appid: 570, vars: { XESS: "1" }, args: { add: ["-dx12"] } }), { ok: true, v: { text: "XESS=1 %command% -novid -dx12" } });
      assert.equal(await code(h, "steam.apps.launchOptions.set", { appid: 570, vars: { XESS: "2" } }), "EINVAL");
      assert.equal(await code(h, "steam.apps.launchOptions.set", { appid: 570, vars: { MESA: "1" } }), "EPERM");
      assert.equal(await code(h, "steam.apps.launchOptions.get", { appid: 3_000_000_001 }), "EPERM");
      h.state.running = [570];
      assert.equal(await code(h, "steam.apps.launchOptions.set", { appid: 570, vars: { XESS: null } }), "EBUSY");
    });
    await withHost(probe(m, { steam, health: { l2: false } }), async (h) => {
      assert.equal(await code(h, "steam.apps.launchOptions.set", { appid: 570, vars: { XESS: "1" } }), "ENOTSUP");
      const g = await call(h, "steam.apps.launchOptions.get", { appid: 570 });
      assert.deepEqual(g.ok && g.v.warnings, ["fromFile"], "read from localconfig.vdf while L2 is off");
    });
  });

  test("game files: the prefix's users folder never, symlinks never, depth, sorted results", () =>
    withHost(probe(m, { steam }), async (h) => {
      const all = await call(h, "steam.gamefiles.find", { appid: 570, root: "install", names: ["*.DLL"] });
      assert.deepEqual(all.ok && all.v, { files: [{ path: "bin/a.dll", size: 1 }, { path: "bin/sub/b.dll", size: 1 }], truncated: false });
      await new Promise((r) => setTimeout(r, 1001));
      const shallow = await call(h, "steam.gamefiles.find", { appid: 570, root: "install", names: ["*.dll"], depth: 2 });
      assert.deepEqual(shallow.ok && shallow.v.files.map((f: { path: string }) => f.path), ["bin/a.dll"]);
      await new Promise((r) => setTimeout(r, 1001));
      const prefix = await call(h, "steam.gamefiles.find", { appid: 570, root: "prefix", names: ["*.dll"] });
      assert.deepEqual(prefix.ok && prefix.v.files.map((f: { path: string }) => f.path), ["drive_c/x.dll"]);
      assert.equal(await code(h, "steam.gamefiles.read", { appid: 570, root: "prefix", path: "drive_c/Users/me/x.dll" }), "EPERM");
      assert.equal(await code(h, "steam.gamefiles.read", { appid: 570, root: "install", path: "bin/link.dll" }), "EPERM");
      assert.equal(await code(h, "steam.gamefiles.read", { appid: 570, root: "install", path: "bin" }), "EINVAL");
      assert.equal(await code(h, "steam.gamefiles.stat", { appid: 3_000_000_001, root: "install", path: "x" }), "ENOTSUP");
      assert.deepEqual(await call(h, "steam.gamefiles.read", { appid: 570, root: "install", path: "bin/a.dll", fromEnd: true, maxBytes: 1 }), { ok: true, v: { data: "x", encoding: "utf8", offset: 0, size: 1 } });
    }));

  test("steam.call: the allowlist, the never-list, the contract, arity, Steam throwing", () =>
    withHost(
      probe(
        { permissions: ["steam.shim", "steam.apps.read"] },
        {
          steam: {
            callable: { methods: { "Apps.GetX": { permission: "steam.apps.read" }, "Auth.GetToken": { permission: "steam.apps.read" }, "Apps.GetY": { permission: "system.info" } }, stores: {} },
            contract: { "Apps.GetX": 1, "Apps.GetY": 0 },
            calls: { "Apps.GetX": (n: number) => { if (n < 0) throw new Error("bad"); return { n, fn: () => 1 }; } },
          },
        },
      ),
      async (h) => {
        assert.deepEqual(await call(h, "steam.call", { method: "Apps.GetX", args: [1] }), { ok: true, v: { n: 1, fn: null } });
        assert.equal(await code(h, "steam.call", { method: "Apps.GetX", args: [] }), "EINVAL");
        assert.equal(await code(h, "steam.call", { method: "Apps.GetX", args: [-1] }), "EINTERNAL");
        assert.equal(await code(h, "steam.call", { method: "Apps.GetZ" }), "EPERM");
        assert.equal(await code(h, "steam.call", { method: "Auth.GetToken" }), "EPERM");
        assert.equal(await code(h, "steam.call", { method: "Apps.GetY" }), "EPERM", "the entry's permission is not granted");
      },
    ));

  test("steam.call of writes and registrations: steamWrites, a user action or an open surface, argument rules, handles, steam.callback", () =>
    withHost(
      probe(
        { api: "^1.2", permissions: ["steam.shim", "steam.apps.read"], steamWrites: [{ method: "Apps.SetX" }, { method: "Apps.SetApp" }, { method: "Apps.SetBg", background: true }] },
        {
          steam: {
            callable: {
              methods: {
                "Apps.SetX": { permission: "steam.apps.read", kind: "write", args: [{ type: "integer", min: 1, max: 9 }] },
                "Apps.SetApp": { permission: "steam.apps.read", kind: "write", args: [{ type: "appid" }] },
                "Apps.SetBg": { permission: "steam.apps.read", kind: "write", args: [] },
                "Apps.SetUndeclared": { permission: "steam.apps.read", kind: "write", args: [] },
                "Apps.RegisterForX": { permission: "steam.apps.read", kind: "register", args: [] },
              },
              stores: {},
            },
            contract: { "Apps.SetX": 1, "Apps.SetApp": 1, "Apps.SetBg": 0, "Apps.SetUndeclared": 0, "Apps.RegisterForX": 1 },
            calls: { "Apps.SetX": null, "Apps.SetApp": null, "Apps.SetBg": null },
          },
        },
      ),
      async (h) => {
        assert.equal(await code(h, "steam.call", { method: "Apps.SetX", args: [3] }), "EPERM", "no user action and nothing open");
        assert.equal(await code(h, "steam.call", { method: "Apps.SetBg" }), "ok", "a background write");
        assert.equal(await code(h, "steam.call", { method: "Apps.SetUndeclared" }), "EPERM", "not in steamWrites");
        await h.render("panel", "main");
        const set = (method: string, args: unknown[]) => ({ m: "steam.call", p: { method, args } });
        const r = await asUser(h, [set("Apps.SetX", [3]), set("Apps.SetX", [10]), set("Apps.SetApp", [620]), set("Apps.SetApp", [0]), set("Apps.SetApp", ["620"])]);
        assert.deepEqual([r[0]!.ok, r[1]!.code, r[2]!.ok, r[3]!.code, r[4]!.code], [true, "EINVAL", true, "EINVAL", "EINVAL"]);
        assert.deepEqual(await call(h, "steam.call", { method: "Apps.RegisterForX" }), { ok: true, v: { handle: 1 } });
        assert.equal(await code(h, "steam.call", { method: "Apps.RegisterForX", args: [1] }), "EINVAL", "the callback is the shim's");
        assert.equal(await h.steamCallback("Apps.RegisterForX", { a: 1 }), 1);
        assert.deepEqual(await h.invoke("test.events"), [{ callback: { method: "Apps.RegisterForX", handle: 1, args: [{ a: 1 }] } }]);
        assert.equal(await code(h, "steam.unregister", { handle: 1 }), "ok");
        assert.equal(await h.steamCallback("Apps.RegisterForX"), 0);
      },
    ));
});

describe("hardware (§11)", () => {
  const perms: Partial<Manifest> = { permissions: ["system.info", "system.performance", "system.fan", "system.battery", "system.power.advanced", "system.profiles"] };

  test("sets need an open surface; out of range is EINVAL and never clamped; an absent backend ENOTSUP", () =>
    withHost(probe(perms, { device: { provider: null } }, { clock: "manual" }), async (h) => {
      assert.equal(await code(h, "system.tdp.set", { watts: 12 }), "EPERM");
      await h.render("panel", "main");
      assert.equal(await code(h, "system.tdp.set", { watts: 16 }), "EINVAL");
      await h.advance(1000);
      assert.equal(h.state.knobs.tdp!.watts, 10);
      assert.equal(await code(h, "system.tdp.set", { watts: 15 }), "ok");
      assert.equal(await code(h, "system.boost.get"), "ENOTSUP");
      const hw = await call(h, "system.hardware.get");
      assert.ok(hw.ok);
      assert.deepEqual(hw.v.knobs.find((k: { knob: string }) => k.knob === "boost"), { knob: "boost", backend: "none", available: false, owner: "none", overridden: false, reason: "provider not installed" });
      assert.equal(hw.v.provider, null);
    }));

  test("leases: another plugin's → EBUSY naming it; ours after a set; release restores and tells the plugin", () =>
    withHost(probe(perms, { device: { leases: { energy: "OXP3 Deck" } } }), async (h) => {
      await h.render("panel", "main");
      await call(h, "events.subscribe", { names: ["hardware.changed"] });
      const busy = await call(h, "system.energy.set", { profile: "performance" });
      assert.deepEqual(busy.ok ? null : [busy.code, busy.message], ["EBUSY", "energy is leased by OXP3 Deck; move the lease in Bathysphere Home"]);
      assert.equal(await code(h, "system.cpuGovernor.set", { governor: "performance" }), "ok");
      const hw = await call(h, "system.hardware.get");
      assert.deepEqual(hw.ok && hw.v.knobs.find((k: { knob: string }) => k.knob === "governor").owner, "self");
      assert.equal(await code(h, "system.hardware.release", { knobs: ["governor"] }), "ok");
      assert.equal(h.state.knobs.governor!.governor, "powersave", "restored");
      await h.settle();
      assert.deepEqual(await h.invoke("test.events"), [{ name: "hardware.changed", payload: { knob: "governor", reason: "lease-ended" } }]);
    }));

  test("fan: a provider's `manual` read-back is reported but never offered or accepted", async () => {
    await withHost(probe(perms, { device: { knobs: { fan: { mode: "manual", modes: ["auto", "quiet", "max"] } } } }), async (h) => {
      assert.deepEqual(await call(h, "system.fan.get"), { ok: true, v: { mode: "manual", modes: ["auto", "quiet", "max"] } });
      await h.render("panel", "main");
      assert.equal(await code(h, "system.fan.set", { mode: "manual" }), "EINVAL");
      assert.equal(h.state.knobs.fan!.mode, "manual");
    });
    await assert.rejects(probe(perms, { device: { knobs: { fan: { mode: "auto", modes: ["auto", "manual"] } } } })(), /`modes` holds "manual", which is not a settable mode/);
    await assert.rejects(probe(perms, { device: { knobs: { fan: { mode: "turbo", modes: ["auto"] } } } })(), /unknown fan mode "turbo"/);
  });

  test("confirms: the first non-default fan mode asks; declined → EPERM; no Home surface → EBUSY; then remembered", async () => {
    await withHost(probe(perms, { dialogs: { hardware: [false, true] } }, { clock: "manual" }), async (h) => {
      await h.render("panel", "main");
      assert.equal(await code(h, "system.fan.set", { mode: "quiet" }), "EPERM");
      assert.equal(await code(h, "system.fan.set", { mode: "quiet" }), "ok");
      await h.advance(1000);
      assert.equal(await code(h, "system.fan.set", { mode: "max" }), "ok", "asked once");
      assert.deepEqual(h.dialogs.log.map((d) => [d.request.kind, d.answer]), [["hardware", false], ["hardware", true]]);
      assert.equal(await code(h, "system.chargeLimit.set", { percent: 85 }), "ok", "no confirm at 80 and above");
    });
    await withHost(probe(perms, {}, { surfacesIn: "steam" }), async (h) => {
      await h.render("panel", "main");
      assert.equal(await code(h, "system.fan.set", { mode: "quiet" }), "EBUSY");
    });
  });

  test("read-back mismatch → EBUSY naming the owner, value unchanged; minPerfPct only on AC", () =>
    withHost(probe(perms, { device: { readBack: { tdp: "Steam" }, battery: { percent: 50, charging: false, ac: false } } }), async (h) => {
      await h.render("panel", "main");
      const o = await call(h, "system.tdp.set", { watts: 12 });
      assert.deepEqual(o.ok ? null : [o.code, o.message], ["EBUSY", "tdp read back a different value: Steam changed it"]);
      assert.equal(h.state.knobs.tdp!.watts, 10);
      assert.equal(await code(h, "system.cpuLimits.set", { minPerfPct: 10 }), "EBUSY");
      assert.equal(await code(h, "system.cpuLimits.set", { maxPerfPct: 70 }), "ok");
    }));

  test("2 sets per second per method, one set in flight", () =>
    withHost(probe(perms, {}, { clock: "manual" }), async (h) => {
      await h.render("panel", "main");
      const out = await h.invoke("test.calls", { calls: [12, 11, 10].map((w) => ({ m: "system.tdp.set", p: { watts: w } })) });
      assert.deepEqual((out as Array<{ ok: boolean; code?: string }>).map((o) => (o.ok ? "ok" : o.code)), ["ok", "ok", "ERATE"]);
    }));

  test("profile rules: permissions, values and leases at set time; the winning rule applies", () =>
    withHost(probe(perms, { device: { battery: { percent: 20, charging: false, ac: false } }, dialogs: { hardware: [true] } }, { clock: "manual" }), async (h) => {
      await h.render("panel", "main");
      assert.equal(await code(h, "system.profiles.set", { rules: [{ id: "a", when: { power: "battery" }, set: { boost: { mode: "manual", watts: 99 } } }] }), "EINVAL");
      await h.advance(1000);
      const rules = [
        { id: "battery", when: { power: "battery" }, set: { energy: "power-saver" } },
        { id: "low", when: { power: "battery", batteryBelow: 30 }, set: { energy: "power-saver", fan: "quiet" } },
      ];
      assert.equal(await code(h, "system.profiles.set", { rules }), "ok");
      const p = await call(h, "system.profiles.get");
      assert.deepEqual(p.ok && p.v.active, { rule: "low", failed: [] });
      assert.equal(h.state.knobs.fan!.mode, "quiet");
      assert.equal(await code(h, "system.profiles.clear"), "ok");
      assert.equal(h.state.knobs.fan!.mode, "auto", "clear releases and restores");
    }));

  test("profile rules: minPerfPct only in a power:ac rule; the §11.8 order within and across classes", () =>
    withHost(probe(perms, { device: { battery: { percent: 20, charging: false, ac: true } } }, { clock: "manual" }), async (h) => {
      await h.render("panel", "main");
      for (const when of [{}, { power: "battery" }, { batteryBelow: 30 }]) {
        assert.equal(await code(h, "system.profiles.set", { rules: [{ id: "a", when, set: { cpuLimits: { minPerfPct: 10 } } }] }), "EINVAL", JSON.stringify(when));
        await h.advance(1000);
      }
      await h.advance(1000);
      assert.equal(await code(h, "system.profiles.set", { rules: [{ id: "a", when: { power: "ac" }, set: { cpuLimits: { minPerfPct: 10 } } }] }), "ok");
      await h.advance(1000);
      // On AC at 20 %: a batteryBelow rule beats a power rule; within that class the lowest
      // batteryBelow wins, then the rule that names power, then the earlier rule.
      const rules = [
        { id: "ac", when: { power: "ac" }, set: { energy: "balanced" } },
        { id: "below40", when: { batteryBelow: 40 }, set: { energy: "power-saver" } },
        { id: "below30", when: { batteryBelow: 30 }, set: { energy: "power-saver" } },
        { id: "below30ac", when: { batteryBelow: 30, power: "ac" }, set: { energy: "power-saver" } },
      ];
      assert.equal(await code(h, "system.profiles.set", { rules }), "ok");
      const p = await call(h, "system.profiles.get");
      assert.deepEqual(p.ok && p.v.active, { rule: "below30ac", failed: [] });
    }));
});

describe("user activation: clipboard and the open-URL sheet", () => {
  const m: Partial<Manifest> = { permissions: ["clipboard.write", "ui.openUrl"] };

  test("clipboard: one write per user action, refused for 60 s after a host Copy", () =>
    withHost(probe(m, {}, { clock: "manual" }), async (h) => {
      await h.render("panel", "main");
      assert.deepEqual((await asUser(h, [{ m: "clipboard.write", p: { text: "a" } }, { m: "clipboard.write", p: { text: "b" } }])).map((o) => (o.ok ? "ok" : o.code)), ["ok", "EPERM"]);
      assert.equal(h.state.clipboard, "a");
      h.pressHostCopy();
      assert.deepEqual((await asUser(h, [{ m: "clipboard.write", p: { text: "c" } }])).map((o) => (o.ok ? "ok" : o.code)), ["EPERM"]);
      await h.advance(60_000);
      assert.deepEqual((await asUser(h, [{ m: "clipboard.write", p: { text: "d" } }])).map((o) => (o.ok ? "ok" : o.code)), ["ok"]);
      // A slider's onChange is not a user activation.
      await h.invoke("test.arm", { calls: [{ m: "clipboard.write", p: { text: "e" } }] });
      const r = (await h.change("TDP", 11)) as { out: Array<{ ok: boolean; code?: string }> };
      assert.equal(r.out[0]!.code, "EPERM");
    }));

  test("openUrl: a confirm the first time per host, the sheet after; a query always confirms", () =>
    withHost(probe(m, { dialogs: { openUrl: [true, true, false] } }), async (h) => {
      await h.render("panel", "main");
      const opened = async (url: string) => (await asUser(h, [{ m: "ui.openUrl", p: { url } }]))[0];
      assert.deepEqual(await opened("https://store.steampowered.com/app/570/"), { ok: true, v: { opened: true } });
      assert.deepEqual(await opened("https://store.steampowered.com/app/440/"), { ok: true, v: { opened: true } });
      assert.deepEqual(await opened("https://store.steampowered.com/search?q=x"), { ok: true, v: { opened: false } });
      assert.deepEqual(h.dialogs.log.map((d) => (d.request as { confirm: boolean }).confirm), [true, false, true]);
      assert.deepEqual(h.state.openedUrls, ["https://store.steampowered.com/app/570/", "https://store.steampowered.com/app/440/"]);
      assert.equal(await code(h, "ui.openUrl", { url: "https://store.steampowered.com/" }), "EPERM", "no user action");
    }));
});

describe("host dialogs and modals", () => {
  test("need an open surface; one dialog and one modal at a time; closing ids", () =>
    withHost(probe({}, {}, { unscriptedDialogs: "wait" }), async (h) => {
      assert.equal(await code(h, "ui.confirm", { title: "t", body: "b", ok: "OK" }), "EINVAL");
      const s = await h.render("panel", "main");
      const first = call(h, "ui.confirm", { title: "t", body: "b", ok: "OK" });
      await h.dialogs.next();
      assert.equal(await code(h, "ui.details", { title: "t", body: "b" }), "EBUSY");
      h.dialogs.answer(true);
      assert.deepEqual(await first, { ok: true, v: true });
      const tree = { type: "panel", children: [] };
      assert.deepEqual(await call(h, "ui.modal.open", { surface: "panel", id: "main", inst: s.inst, tree }), { ok: true, v: { modalId: "m:1" } });
      assert.equal(await code(h, "ui.modal.open", { surface: "panel", id: "main", inst: s.inst, tree }), "EBUSY");
      assert.equal(await code(h, "ui.modal.open", { surface: "panel", id: "main", inst: 99, tree }), "EINVAL");
      assert.equal(await code(h, "ui.modal.close", { modalId: "m:7" }), "EINVAL");
      assert.equal(await code(h, "ui.modal.close", { modalId: "m:1" }), "ok");
      assert.equal(await code(h, "ui.modal.close", { modalId: "m:1" }), "ok", "already closed");
      assert.equal(await code(h, "ui.refresh", { surface: "panel", id: "main", inst: s.inst }), "ok");
      await h.close("panel", "main");
      assert.equal(await code(h, "ui.refresh", { surface: "panel", id: "main", inst: s.inst }), "EINVAL");
    }));
});

describe("the broker's limits", () => {
  test("token bucket: 200 calls at once, then 50 per second", () =>
    withHost(probe({}, {}, { clock: "manual" }), async (h) => {
      const out = (await h.invoke("test.calls", { calls: Array.from({ length: 201 }, () => ({ m: "plugin.info", p: {} })) })) as Array<{ ok: boolean }>;
      assert.equal(out.filter((o) => o.ok).length, 200);
      await h.advance(100);
      const more = (await h.invoke("test.calls", { calls: Array.from({ length: 6 }, () => ({ m: "plugin.info", p: {} })) })) as Array<{ ok: boolean }>;
      assert.equal(more.filter((o) => o.ok).length, 5);
    }));

  test("toasts: 1 per second, 10 per minute; logs: 50 lines per second, then one 'lines dropped' line", () =>
    withHost(probe({ permissions: ["notifications"] }, {}, { clock: "manual" }), async (h) => {
      const shown: string[] = [];
      for (let i = 0; i < 12; i++) {
        shown.push(await code(h, "toasts.show", { title: `t${i}` }));
        await h.advance(1000);
      }
      assert.deepEqual(shown, [...Array(10).fill("ok"), "ERATE", "ERATE"]);
      assert.deepEqual(h.toasts.map((t) => t.title), Array.from({ length: 10 }, (_, i) => `t${i}`));
      await h.advance(60_000);
      await h.invoke("test.timers", { n: 60, ms: 0 });
      await h.advance(0);
      await h.advance(1000);
      await call(h, "plugin.info");
      await h.invoke("test.timers", { n: 1, ms: 0 });
      await h.advance(0);
      const lines = h.logs.filter((l) => l.msg.startsWith("timer") || l.msg.includes("dropped"));
      assert.equal(lines.filter((l) => l.msg.startsWith("timer")).length, 51);
      assert.ok(lines.some((l) => l.source === "host" && l.msg === "10 lines dropped"));
    }));
});

// A mixed script of rule outcomes, in both modes: the host side is shared, so the outcomes must be identical.
async function mixed(mode: Mode): Promise<unknown> {
  const h: FakeHost = await startProbe(mode, { permissions: ["storage", "system.performance", "clipboard.write", "steam.apps.read"] }, { clock: "manual" });
  try {
    const before = await h.invoke("test.calls", { calls: [{ m: "system.tdp.set", p: { watts: 12 } }, { m: "storage.set", p: { key: "k", value: { a: [1, null] } } }, { m: "storage.get", p: { key: "k" } }] });
    await h.render("panel", "main");
    const user = await asUser(h, [{ m: "clipboard.write", p: { text: "x" } }, { m: "system.tdp.set", p: { watts: 20 } }, { m: "system.tdp.set", p: { watts: 4 } }]);
    await h.launchGame(570);
    return { before, user, events: await h.invoke("test.events"), surfaces: await h.invoke("test.surfaces"), calls: h.calls.map((c) => [c.method, c.ok, c.error?.code]) };
  } finally {
    await h.stop();
  }
}

describe("rule outcomes: native and vm modes agree", { skip: NATIVE_SKIP }, () => {
  test("a mixed script", async () => {
    const [vm, native] = await Promise.all([mixed("vm"), mixed("native")]);
    assert.deepEqual(native, vm);
    assert.ok(MODES.includes("native"));
  });
});
