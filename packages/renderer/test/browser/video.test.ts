// SPDX-License-Identifier: MIT
/**
 * Host-owned video in Chromium (SPEC §6.4, §6.6): muted autoplay only while ≥ 50% visible, one
 * playing video per surface, X unmutes, the source ladder and the poster fallback, DASH through MSE
 * (and what the web UI's CSP does to it), gallery video advancing on `ended`, fullscreen.
 * Media come from test/media through Playwright routing of https://video.example.test.
 */
import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";
import { VIDEO_ORIGIN, webCsp } from "./serve.js";
import { events, key, launch, layers, mount, openPage, type Env, type Page } from "./util.js";

let env: Env;
let relaxed: Env;
before(async () => {
  env = await launch();
  relaxed = await launch(webCsp({ connect: VIDEO_ORIGIN, media: "blob:" }));
});
after(async () => {
  await env.close();
  await relaxed.close();
});

const filler = (n: number, prefix: string): Record<string, unknown>[] =>
  Array.from({ length: n }, (_, i) => ({ type: "callout", key: `${prefix}${i}`, title: `Block ${i}`, text: "Filler text that pushes the video out of view.", focusStop: true }));

const video = (key: string, sources: string[], extra: Record<string, unknown> = {}): Record<string, unknown> => ({
  type: "video",
  key,
  title: `Video ${key}`,
  poster: "https://cdn.example.com/poster.jpg",
  sources: sources.map((s) => ({ url: `${VIDEO_ORIGIN}/${s}`, type: s.endsWith(".webm") ? "video/webm" : undefined })),
  ...extra,
});

interface VState {
  present: boolean;
  paused?: boolean;
  muted?: boolean;
  time?: number;
  src?: string;
  state?: string | null;
}

async function vstate(page: Page, sel = ".bs-video"): Promise<VState[]> {
  return page.evaluate((s) => {
    return [...document.querySelectorAll(s)].map((box) => {
      const v = box.querySelector("video");
      const state = box.getAttribute("data-state");
      if (!v) return { present: false, state };
      return { present: true, paused: v.paused, muted: v.muted, time: v.currentTime, src: v.currentSrc || v.src, state };
    });
  }, sel);
}

async function until(page: Page, fn: () => Promise<boolean>, ms = 8000, what = "condition"): Promise<void> {
  const end = Date.now() + ms;
  for (;;) {
    if (await fn()) return;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await page.waitForTimeout(100);
  }
}

describe("autoplay and visibility", () => {
  test("muted autoplay starts only when at least 50% of the video is visible and pauses below that", async () => {
    const { page, requests } = await openPage(env);
    await mount(page, { type: "panel", children: [...filler(12, "a"), video("v", ["clip.webm"], { loop: true }), ...filler(12, "b")] });
    await page.waitForTimeout(600);
    assert.deepEqual(requests, [], "nothing is fetched while the video is out of view");
    assert.equal((await vstate(page))[0]!.present, false);
    // Scroll so that 35% of the video shows: still nothing.
    const scrollTo = async (fraction: number): Promise<void> => {
      await page.evaluate((f) => {
        const s = document.querySelector(".bs-surface")!;
        const v = document.querySelector(".bs-video")!.getBoundingClientRect();
        const sr = s.getBoundingClientRect();
        s.scrollTop += v.top - (sr.bottom - v.height * f);
      }, fraction);
      await page.waitForTimeout(400);
    };
    await scrollTo(0.35);
    assert.equal((await vstate(page))[0]!.present, false, "35% visible: no autoplay");
    await scrollTo(0.65);
    await until(page, async () => ((await vstate(page))[0]!.time ?? 0) > 0.2, 8000, "playback");
    const s = (await vstate(page))[0]!;
    assert.equal(s.paused, false);
    assert.equal(s.muted, true, "autoplay is muted");
    assert.equal(s.state, "playing");
    await scrollTo(0.3);
    await until(page, async () => (await vstate(page))[0]!.paused === true, 3000, "pause below 50%");
    // The surface hidden (setVisible(false)) pauses as well.
    await scrollTo(0.8);
    await until(page, async () => (await vstate(page))[0]!.paused === false, 5000, "resume");
    await page.evaluate(() => window.__bs.r!.setVisible(false));
    await until(page, async () => (await vstate(page))[0]!.paused === true, 3000, "pause when the surface is hidden");
    await page.context().close();
  });

  test("one playing video per surface: starting one pauses the other; X unmutes (audio only after the user asks)", async () => {
    const { page } = await openPage(env);
    await mount(page, { type: "panel", children: [{ type: "row", children: [video("a", ["clip.webm"], { loop: true }), video("b", ["clip.webm"], { loop: true })] }] });
    await until(page, async () => (await vstate(page)).some((v) => v.paused === false && (v.time ?? 0) > 0.1), 8000, "one video playing");
    await page.waitForTimeout(500);
    let st = await vstate(page);
    assert.equal(st.filter((v) => v.present && v.paused === false).length, 1, `exactly one plays: ${JSON.stringify(st)}`);
    const playing = st.findIndex((v) => v.paused === false);
    const other = playing === 0 ? "b" : "a";
    await page.evaluate((k) => window.__bs.r!.test.focus(`k:${k}`), other);
    await key(page, "Enter");
    await until(page, async () => (await vstate(page))[playing === 0 ? 1 : 0]!.paused === false, 8000, "the other video playing");
    st = await vstate(page);
    assert.equal(st[playing]!.paused, true, "starting one paused the other");
    assert.equal(st[playing === 0 ? 1 : 0]!.muted, true);
    await key(page, "x");
    assert.equal((await vstate(page))[playing === 0 ? 1 : 0]!.muted, false, "X unmutes");
    assert.match((await page.locator(".bs-legend").innerText()).replace(/\s+/g, " "), /A Pause X Mute Y Fullscreen/);
    await page.context().close();
  });

  test("autoplay off: the poster stays until A", async () => {
    const { page } = await openPage(env);
    await mount(page, { type: "panel", children: [video("v", ["clip.webm"], { autoplay: "off" })] });
    await page.waitForTimeout(800);
    assert.equal((await vstate(page))[0]!.present, false);
    await key(page, "Enter");
    await until(page, async () => (await vstate(page))[0]!.paused === false, 8000, "playback after A");
    await page.context().close();
  });
});

describe("ladder and fallbacks", () => {
  test("a failing source is skipped for the next; when all fail, the poster with Preview unavailable; A retries once", async () => {
    const { page, requests } = await openPage(env);
    await mount(page, { type: "panel", children: [video("v", ["missing.webm", "clip.webm"], { loop: true })] });
    await until(page, async () => (await vstate(page))[0]!.paused === false, 8000, "the second source playing");
    assert.ok((await vstate(page))[0]!.src!.endsWith("/clip.webm"));
    assert.ok(requests.indexOf("/missing.webm") < requests.indexOf("/clip.webm"));
    requests.length = 0;
    await mount(page, { type: "panel", children: [video("w", ["gone1.webm", "gone2.webm"])] });
    await until(page, async () => (await vstate(page))[0]!.state === "failed", 8000, "the poster");
    assert.match(await page.locator(".bs-video .bs-media-bar").innerText(), /Preview unavailable/);
    assert.ok(await page.locator(".bs-video .bs-poster").isVisible());
    const n = requests.length;
    await key(page, "Enter");
    await until(page, async () => requests.length >= n + 2, 4000, "the retry");
    await page.waitForTimeout(500);
    const m = requests.length;
    await key(page, "Enter");
    await page.waitForTimeout(800);
    assert.equal(requests.length, m, "only one retry");
    await page.context().close();
  });

  test("a renderer that may not play the host draws the poster and loads nothing from it", async () => {
    const { page, requests } = await openPage(env);
    await mount(page, { type: "panel", children: [video("v", ["clip.webm"])] }, { noVideo: true });
    await page.waitForTimeout(800);
    assert.deepEqual(requests, []);
    assert.equal((await vstate(page))[0]!.present, false);
    assert.ok(await page.locator(".bs-video .bs-poster").isVisible());
    await page.context().close();
  });

  test("DASH (SegmentTemplate, $Number%05d$, AV1) plays through MSE when the page may fetch the video host", async () => {
    const { page, requests } = await openPage(relaxed);
    await mount(page, { type: "panel", children: [video("v", ["missing.webm"], { dash: `${VIDEO_ORIGIN}/dash/trailer.mpd` })] });
    await until(page, async () => ((await vstate(page))[0]!.time ?? 0) > 0.3, 15000, "DASH playback");
    const s = (await vstate(page))[0]!;
    assert.match(s.src!, /^blob:/);
    assert.ok(requests.includes("/dash/trailer.mpd") && requests.includes("/dash/init-0.m4s") && requests.includes("/dash/chunk-0-00001.m4s"), requests.join(" "));
    await page.context().close();
  });

  test("under the web UI's CSP of §8.1 (connect-src 'self', no blob: media) DASH cannot play and the video ends at its poster", async () => {
    const { page } = await openPage(env);
    await mount(page, { type: "panel", children: [video("v", ["missing.webm"], { dash: `${VIDEO_ORIGIN}/dash/trailer.mpd` })] });
    await until(page, async () => (await vstate(page))[0]!.state === "failed", 8000, "the poster");
    const violations = await page.evaluate(() => window.__bs.cspViolations);
    assert.ok(violations.some((v) => v.startsWith("connect-src")), violations.join(", "));
    await page.context().close();
  });
});

describe("gallery video and fullscreen", () => {
  test("a gallery video autoplays muted and advances only when it ends; stills dwell", async () => {
    const { page } = await openPage(env);
    await mount(page, {
      type: "panel",
      children: [
        {
          type: "mediaGallery",
          key: "g",
          dwellMs: 1000,
          items: [
            { kind: "video", key: "t", thumb: "https://cdn.example.com/poster.jpg", poster: "https://cdn.example.com/poster.jpg", sources: [{ url: `${VIDEO_ORIGIN}/short.webm`, type: "video/webm" }], title: "Trailer" },
            { kind: "image", key: "s", thumb: "https://cdn.example.com/shot1.jpg", full: "https://cdn.example.com/shot1.jpg", title: "Shot" },
          ],
          onIndexChange: "h:1",
        },
      ],
    });
    await until(page, async () => (await vstate(page, ".bs-hero"))[0]!.paused === false, 8000, "the trailer playing");
    assert.equal((await vstate(page, ".bs-hero"))[0]!.muted, true);
    const current = (): Promise<number> =>
      page.evaluate(() => [...document.querySelectorAll(".bs-thumb")].findIndex((t) => t.getAttribute("aria-current") === "true"));
    const t0 = Date.now();
    await until(page, async () => (await current()) === 1, 6000, "advance after ended");
    assert.ok(Date.now() - t0 < 4000);
    // The still dwells 1 s, then the carousel returns to the trailer.
    await until(page, async () => (await current()) === 0, 4000, "dwell advance");
    assert.deepEqual(await events(page), [], "advances the user did not choose are not reported with onIndexChange (§6.2)");
    await page.context().close();
  });

  test("video fullscreen: Y fills the renderer (never requestFullscreen), left/right seek, Escape leaves", async () => {
    const { page } = await openPage(env);
    await page.evaluate(() => {
      (window as unknown as { __rf: number }).__rf = 0;
      Element.prototype.requestFullscreen = function () {
        (window as unknown as { __rf: number }).__rf++;
        return Promise.resolve();
      };
    });
    await mount(page, { type: "panel", children: [{ type: "text", text: "above" }, video("v", ["clip.webm"], { loop: true })] });
    await until(page, async () => (await vstate(page))[0]!.paused === false, 8000, "playback");
    await key(page, "y");
    assert.deepEqual(await layers(page), ["surface", "fullscreen"]);
    const r = await page.evaluate(() => document.querySelector(".bs-video")!.getBoundingClientRect().toJSON());
    assert.deepEqual([r.x, r.y, r.width, r.height], [0, 0, 1280, 800]);
    await page.evaluate(() => {
      const v = document.querySelector(".bs-video video") as HTMLVideoElement;
      v.pause();
      v.currentTime = 0;
    });
    await key(page, "ArrowRight");
    const t = await page.evaluate(() => (document.querySelector(".bs-video video") as HTMLVideoElement).currentTime);
    assert.ok(t > 3, `seeked to ${t}`);
    await key(page, "ArrowDown");
    assert.equal(await page.evaluate(() => window.__bs.r!.test.focusedId()), "k:v");
    await key(page, "Escape");
    assert.deepEqual(await layers(page), ["surface"]);
    assert.equal(await page.evaluate(() => (window as unknown as { __rf: number }).__rf), 0);
    await page.context().close();
  });
});

describe("DASH manifests that break §6.4 are refused", () => {
  const mpd = (o: { type?: string; duration?: string; template?: string; base?: string; timeline?: boolean; pad?: number; seg?: number } = {}): string => `<?xml version="1.0"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="${o.type ?? "static"}" mediaPresentationDuration="${o.duration ?? "PT6.0S"}">${"<!-- pad -->".repeat(o.pad ?? 0)}
  ${o.base ? `<BaseURL>${o.base}</BaseURL>` : ""}
  <Period id="0"><AdaptationSet contentType="video">
    <Representation id="0" mimeType="video/mp4" codecs="av01.0.00M.08" bandwidth="120000" height="180">
      <SegmentTemplate timescale="1000000" duration="${o.seg ?? 2000000}" initialization="${o.base ? "init-0.m4s" : "/dash/init-$RepresentationID$.m4s"}" media="${o.template ?? "/dash/chunk-$RepresentationID$-$Number%05d$.m4s"}" startNumber="1">${o.timeline ? '<SegmentTimeline><S t="0" d="2000000" r="2"/></SegmentTimeline>' : ""}</SegmentTemplate>
    </Representation>
  </AdaptationSet></Period>
</MPD>`;
  const cases: [string, string][] = [
    ["a good manifest (control)", mpd()],
    ["dynamic", mpd({ type: "dynamic" })],
    ["longer than 3,600 s", mpd({ duration: "PT1H0M1S" })],
    ["more than 4,000 segments (3,600 s of 0.5 s segments)", mpd({ duration: "PT3600S", seg: 500000 })],
    ["$Number%013d$", mpd({ template: "/dash/chunk-$Number%013d$.m4s" })],
    ["SegmentTimeline", mpd({ timeline: true })],
    ["a segment on another host", mpd({ template: "https://evil.example.test/chunk-$Number%05d$.m4s" })],
    ["a BaseURL on another host", mpd({ base: "https://evil.example.test/dash/" })],
    ["larger than 1 MiB", mpd({ pad: 90000 })],
  ];
  for (const [name, xml] of cases) {
    test(name, async () => {
      const { page } = await openPage(relaxed);
      const hosts = new Set<string>();
      page.on("request", (r) => hosts.add(new URL(r.url()).host));
      await page.route(`${VIDEO_ORIGIN}/bad.mpd`, (route) => route.fulfill({ status: 200, body: xml, headers: { "content-type": "application/dash+xml", "access-control-allow-origin": "*" } }));
      await mount(page, { type: "panel", children: [video("v", ["missing.webm"], { dash: `${VIDEO_ORIGIN}/bad.mpd` })] });
      if (name.startsWith("a good")) {
        await until(page, async () => ((await vstate(page))[0]!.time ?? 0) > 0.2, 15000, "control playback");
      } else {
        await until(page, async () => (await vstate(page))[0]!.state === "failed", 8000, "the poster");
      }
      assert.ok(!hosts.has("evil.example.test"), "nothing is fetched from another host");
      await page.context().close();
    });
  }
});
