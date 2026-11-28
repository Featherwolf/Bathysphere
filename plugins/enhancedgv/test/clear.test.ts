// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// Quick Access → Troubleshooting → Clear cached store data (T2).
import assert from "node:assert/strict";
import { test } from "node:test";
import { steamRoutes } from "./fixtures/steam.js";
import { byKey, fetchedUrls, finish, listFiles, startHost, until } from "./helpers.js";

test("Clear cached store data: a toast with the count, the files gone, the next view fetched again", async () => {
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570 }) } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => byKey(s.tree, "news")?.subtitle === "2" && byKey(s.tree, "reviews")?.subtitle === "Very Positive" && !!byKey(s.tree, "deck-badge"));
  await host.settle();
  const files = listFiles(host, "cache/v1-0").filter((f) => !f.endsWith("index.json"));
  assert.equal(files.length, 7);

  const details = () => fetchedUrls(host).filter((u) => u.includes("/api/appdetails")).length;
  const before = details();
  const qam = await host.render("quickAccessTab", "qam", {});
  await qam.click({ key: "clear-cache" });
  await until(host, () => host.toasts.length === 1);
  assert.deepEqual(
    host.toasts.map((t) => [t.title, t.body]),
    [["EnhancedGV", "Cleared 7 cached file(s)"]],
  );
  assert.equal(host.state.storage.get("cacheGen"), 1);
  await until(host, () => listFiles(host, "cache/v1-0").length === 0, 10000);

  // The open section is drawn again after the press and fetches its data anew.
  await s.rerender();
  await until(host, () => details() === before + 1 && !!byKey(s.tree, "short"));
  await until(host, () => listFiles(host, "cache/v1-1").some((f) => f.includes("appdetails")));
  await finish(host);
});
