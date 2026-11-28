// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// The gallery, the header art fallback and the About text as the host gets them (S6, S7, S9, X6).
import assert from "node:assert/strict";
import { test } from "node:test";
import { CDN, steamRoutes } from "./fixtures/steam.js";
import { byKey, finish, nodes, startHost, until } from "./helpers.js";

test("Videos & screenshots hidden: no gallery and no gallery placeholder", async () => {
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570 }) }, settings: { sectionMedia: "hidden" } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  assert.deepEqual(
    nodes(s.tree).filter((n) => n.type === "skeleton").map((n) => n.shape),
    ["lines", "bars"],
  );
  await until(host, () => !!byKey(s.tree, "short"));
  assert.equal(byKey(s.tree, "media"), undefined);
  assert.equal(byKey(s.tree, "media-art"), undefined);
  await finish(host);
});

test("a listing without trailers or screenshots shows its header art instead", async () => {
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570, details: { screenshots: [], movies: [] } }) } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "short"));
  assert.equal(byKey(s.tree, "media"), undefined);
  const art = byKey(s.tree, "media-art")!;
  assert.equal(art.type, "image");
  assert.equal(art.src, `${CDN}/570/header.jpg?t=1`);
  assert.equal(art.zoomable, true);
  await finish(host);
});

test("the gallery holds at most 64 items, every video has a poster, and only Steam's CDN is used", async () => {
  const shots = Array.from({ length: 80 }, (_, i) => ({ id: i, path_thumbnail: `${CDN}/570/ss_${i}.600x338.jpg`, path_full: `${CDN}/570/ss_${i}.1920x1080.jpg` }));
  shots.push({ id: 999, path_thumbnail: "https://evil.example/t.jpg", path_full: "https://evil.example/f.jpg" });
  const movies = [
    { id: 11, name: "No thumbnail", dash_h264: "https://video.akamai.steamstatic.com/store_trailers/11/dash_h264.mpd" },
    { id: 12, name: "Off-CDN", thumbnail: "https://evil.example/m.jpg", mp4: { "480": "https://evil.example/480.mp4" } },
  ];
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570, details: { screenshots: shots, movies } }) } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "media"));
  const items = byKey(s.tree, "media")!.items as Array<{ kind: string; poster?: string; thumb?: string; full?: string; sources?: Array<{ url: string }>; dash?: string }>;
  assert.equal(items.length, 64);
  const videos = items.filter((i) => i.kind === "video");
  assert.ok(videos.length >= 1);
  for (const v of videos) {
    assert.ok(v.poster, "a video without a poster");
    for (const src of v.sources ?? []) assert.match(new URL(src.url).hostname, /\.steamstatic\.com$/);
  }
  assert.ok(!JSON.stringify(items).includes("evil.example"));
  await finish(host);
});

test("About: AVIF store images become their JPEG/PNG twins, posters stay, and a huge description is cut to one document", async () => {
  const huge = `<p>start</p><img src="${CDN}/570/extras/a.avif"><img src="${CDN}/570/extras/b.poster.avif">${"<p>filler text that repeats</p>".repeat(12_000)}`;
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570, details: { about_the_game: huge } }) } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "about-text"));
  const about = byKey(s.tree, "about-text")!;
  const html = String(about.html);
  assert.ok(html.includes(`src="${CDN}/570/extras/a"`), "the .avif suffix is dropped");
  assert.ok(html.includes("b.poster.avif"), "posters keep their name");
  assert.ok(Buffer.byteLength(html) <= 256 * 1024);
  // 12,000 paragraphs are 24,000 document nodes; one richText holds 2,000 (SPEC §6.3).
  assert.ok((html.match(/<p>/g) ?? []).length * 2 <= 2000, "cut to the node budget");
  assert.ok(html.endsWith("</p><p>…</p>"), "cut at a tag boundary, and says so");
  // The host splits it into D-pad readable stops of about this many characters.
  assert.equal(about.chunk, 1100);
  await finish(host);
});
