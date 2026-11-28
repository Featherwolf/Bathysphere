// SPDX-License-Identifier: BSD-3-Clause
// Store Media under @bathysphere/fake-host (`bathys-plugin test`, vm and native mode). The store
// is a route table: requests go through the host's network rules (only the manifest's hosts), and
// test/fixtures/appdetails-570.json is an answer shaped like the store's (its text is invented).
import assert from "node:assert/strict";
import { test } from "node:test";
import { BrokerError, FakeHost, PROTO_TABLES, walk, type FakeHostOptions, type NetRoute, type WireNode } from "@bathysphere/fake-host";
import type { Json } from "@bathysphere/sdk";
import appdetails from "./fixtures/appdetails-570.json";

const pluginDir = process.env.BATHYS_PLUGIN_DIR ?? "dist";
const mode = (process.env.BATHYS_FAKE_HOST_MODE ?? "auto") as NonNullable<FakeHostOptions["mode"]>;
const STORE = /^https:\/\/store\.steampowered\.com\/api\/appdetails\?/;
const STEAM_MEDIA = new Set<string>((PROTO_TABLES.mediaGroups as Record<string, readonly string[]>)["@steam-media"]);

type Details = typeof appdetails;
/** A JSON response body (the fixture's inferred type is narrower than Json). */
const json = (v: unknown) => v as Json;
const answer = (patch: (d: Details["570"]["data"]) => void = () => {}): Json => {
  const copy = structuredClone(appdetails);
  patch(copy["570"].data);
  return json(copy);
};

async function withPlugin(routes: NetRoute[], opts: Omit<FakeHostOptions, "pluginDir" | "mode">, fn: (host: FakeHost) => Promise<void>): Promise<void> {
  const host = await FakeHost.start({ pluginDir, mode, ...opts, fixtures: { ...opts.fixtures, net: { routes } } });
  try {
    await fn(host);
  } finally {
    await host.stop();
  }
}

const node = (host: FakeHost, key: string) => host.surface("panel", "main")?.find({ key });
const scope = { surface: "panel", id: "main" };

/** Every remote media URL in a tree (image src/srcFull, video poster and sources, gallery items). */
function mediaUrls(tree: unknown): string[] {
  const out: string[] = [];
  walk(tree, (n: WireNode) => {
    for (const k of ["src", "srcFull", "poster", "dash"]) if (typeof n[k] === "string") out.push(n[k] as string);
    for (const s of (n.sources as Array<{ url: string }> | undefined) ?? []) out.push(s.url);
    for (const it of (n.items as Array<Record<string, unknown>> | undefined) ?? []) {
      if (typeof it !== "object") continue;
      for (const k of ["thumb", "full", "poster", "dash"]) if (typeof it[k] === "string") out.push(it[k] as string);
      for (const s of (it.sources as Array<{ url: string }> | undefined) ?? []) out.push(s.url);
    }
  });
  return out;
}

test("the panel shows skeletons, fetches once from the declared host, then draws the store page", async () => {
  await withPlugin([{ url: STORE, response: { body: json(appdetails) } }], { steamLanguage: "german" }, async (host) => {
    const panel = await host.render("panel", "main");
    await host.settle();
    assert.equal(panel.errorCard, undefined);
    // The first tree answered at once with skeletons; the store page came with a later push.
    assert.ok(JSON.stringify(panel.previousTree).includes('"skeleton"'));
    assert.deepEqual(host.callsTo("net.fetch").map((c) => (c.params as { url: string }).url), ["https://store.steampowered.com/api/appdetails?appids=570&l=german"]);

    assert.equal(panel.tree.title, "Dota 2");
    const header = node(host, "header")!;
    assert.deepEqual([header.size, header.aspect, header.zoomable, header.alt], ["hero", "460:215", true, "Dota 2"]);
    assert.deepEqual(node(host, "genres")?.items, ["Action", "Strategy", "Free To Play"]);
    assert.equal(node(host, "short")?.text, "A short description & an entity, written for the tests.");
    const trailer = node(host, "trailer")!;
    assert.equal(trailer.title, "Launch trailer");
    assert.equal(trailer.autoplay, "muted");
    assert.deepEqual((trailer.sources as Array<{ type: string }>).map((s) => s.type), ["video/mp4", "video/mp4", "video/webm", "video/webm"]);
    assert.equal(node(host, "metacritic")?.number, 90);
    assert.equal(node(host, "recommendations")?.number, 1_912_345);
    assert.deepEqual((node(host, "credits")?.details as { lines: string[] }).lines, ["Developer: Example Studio", "Publisher: Example Publisher"]);

    // Re-rendering uses the answer it has.
    await panel.rerender();
    await host.settle();
    assert.equal(host.callsTo("net.fetch").length, 1);
  });
});

test("the media view: a gallery of trailers and screenshots on @steam-media hosts only", async () => {
  await withPlugin([{ url: STORE, response: { body: json(appdetails) } }], {}, async (host) => {
    const panel = await host.render("panel", "main");
    await host.settle();
    await host.change({ key: "view" }, "media");
    await host.settle();
    const gallery = node(host, "gallery")!;
    const items = gallery.items as Array<{ kind: string; key: string; dash?: string; sources?: Array<{ type: string }> }>;
    // The trailer and screenshot on other hosts and the http:// screenshot are left out.
    assert.deepEqual(items.map((i) => i.key), ["movie-256692021", "movie-257000001", "shot-0", "shot-1", "shot-4"]);
    assert.deepEqual(items[1]!.sources!.map((s) => s.type), ["application/vnd.apple.mpegurl"]);
    assert.match(items[1]!.dash!, /dash_h264\.mpd/);
    assert.equal(node(host, "gallery-position")?.text, "1 of 5: Launch trailer");

    // The host-owned gallery reports the selected item; the plugin keeps it across renders.
    await host.event(gallery.onIndexChange as string, 3, scope);
    await host.settle();
    assert.equal(node(host, "gallery-position")?.text, "4 of 5: Screenshot 2");
    assert.equal(node(host, "gallery")?.startIndex, 3);

    for (const url of mediaUrls(panel.tree)) assert.ok(STEAM_MEDIA.has(new URL(url).hostname), url);
    assert.ok(mediaUrls(panel.tree).length >= 10);
  });
});

test("the about view hands the description to the host as rich text", async () => {
  await withPlugin([{ url: STORE, response: { body: json(appdetails) } }], {}, async (host) => {
    await host.render("panel", "main");
    await host.settle();
    await host.change({ key: "view" }, "about");
    await host.settle();
    const about = node(host, "about")!;
    assert.equal(about.format, "html");
    assert.equal(about.clamp, 12);
    assert.equal(about.html, appdetails["570"].data.detailed_description, "sanitising is the host's job, not the plugin's");
  });
});

test("descriptions over the rich-text limits fall back instead of breaking the tree", async () => {
  const big = answer((d) => void (d.detailed_description = `<p>${"x".repeat(300 * 1024)}</p>`));
  await withPlugin([{ url: STORE, response: { body: big } }], {}, async (host) => {
    const panel = await host.render("panel", "main");
    await host.settle();
    await host.change({ key: "view" }, "about");
    await host.settle();
    assert.equal(node(host, "about")?.html, appdetails["570"].data.about_the_game);
    assert.equal(panel.errorCard, undefined);
  });
  const images = answer((d) => {
    d.detailed_description = '<img src="https://shared.akamai.steamstatic.com/a.gif">'.repeat(60);
    d.about_the_game = "";
  });
  await withPlugin([{ url: STORE, response: { body: images } }], {}, async (host) => {
    const panel = await host.render("panel", "main");
    await host.settle();
    await host.change({ key: "view" }, "about");
    await host.settle();
    assert.equal(node(host, "about"), undefined);
    assert.equal(node(host, "about-short")?.text, "A short description & an entity, written for the tests.");
    assert.equal(panel.errorCard, undefined);
  });
});

test("no store page, a server error and a dropped connection are shown, with a retry", async () => {
  await withPlugin([{ url: STORE, response: { body: { "570": { success: false } } } }], {}, async (host) => {
    await host.render("panel", "main");
    await host.settle();
    assert.equal(node(host, "missing")?.title, "No store page");
  });
  await withPlugin([{ url: STORE, response: { status: 502, body: "bad gateway" } }], {}, async (host) => {
    await host.render("panel", "main");
    await host.settle();
    assert.equal(node(host, "error-text")?.text, "The store answered 502.");
  });
  let calls = 0;
  const flaky: NetRoute = {
    url: STORE,
    response: () => {
      if (calls++ === 0) throw new BrokerError("ENET", "connection reset");
      return { body: json(appdetails) };
    },
  };
  await withPlugin([flaky], {}, async (host) => {
    const panel = await host.render("panel", "main");
    await host.settle();
    assert.equal(node(host, "error-text")?.text, "No connection to the store.");
    await host.click("Try again");
    await host.settle();
    assert.equal(panel.tree.title, "Dota 2");
    assert.equal(host.callsTo("net.fetch").length, 2);
  });
});

test("the game on screen is used, and trailers follow the autoplay setting", async () => {
  const other = json({ "730": { success: true, data: { name: "Another Game", short_description: "Another one.", movies: appdetails["570"].data.movies } } });
  await withPlugin(
    [{ url: /appids=730&/, response: { body: other } }],
    { fixtures: { settings: { autoplay: false }, steam: { gamePage: 730, apps: [{ appid: 570, name: "Dota 2", installed: true }, { appid: 730, name: "Another Game", installed: false }] } } },
    async (host) => {
      const panel = await host.render("panel", "main");
      await host.settle();
      assert.equal(panel.tree.title, "Another Game");
      assert.equal(node(host, "game")?.value, "730", "the game on screen is in the picker even when it is not installed");
      assert.equal(node(host, "trailer")?.autoplay, "off");
      assert.equal(node(host, "header"), undefined, "no header image in the answer");
    },
  );
});

test("only the manifest's host is ever fetched; the plugin never fetches media itself", async () => {
  await withPlugin([{ url: STORE, response: { body: json(appdetails) } }], {}, async (host) => {
    await host.render("panel", "main");
    await host.settle();
    for (const view of ["media", "about", "overview"]) {
      await host.change({ key: "view" }, view);
      await host.settle();
    }
    assert.deepEqual([...new Set(host.callsTo("net.fetch").map((c) => new URL((c.params as { url: string }).url).hostname))], ["store.steampowered.com"]);
    assert.deepEqual([...new Set(host.calls.map((c) => c.method))].sort(), ["net.fetch", "steam.apps.list"]);
  });
});
