// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// The user's own IGDB account: the form, the token, IGDB requests and data, Remove, and the
// artwork test (C5, D10, D12, T5, X2, X8).
import assert from "node:assert/strict";
import { test } from "node:test";
import type { FakeHost, NetRequest, WireNode } from "../../../packages/fake-host/dist/index.js";
import {
  HASHEOUS_APP_KEY,
  IGDB_CLIENT_ID,
  IGDB_CLIENT_SECRET,
  IGDB_SECRETS,
  IGDB_SUPER_METROID,
  IGDB_TOKEN,
  igdbRoutes,
  SNES_APPID,
  storeSearchRoute,
  SUPER_METROID,
} from "./fixtures/nonsteam.js";
import { byKey, finish, listFiles, startHost, until } from "./helpers.js";

const SECRETS = [IGDB_CLIENT_ID, IGDB_CLIENT_SECRET, IGDB_TOKEN];
/** What a drawn form must never hold: the Client ID is not secret (it travels in a request header) and is shown once saved. */
const NEVER_DRAWN = [IGDB_CLIENT_SECRET, IGDB_TOKEN];
const SNES = "Super Nintendo Entertainment System";
const metroidCtx = { appid: SNES_APPID, isShortcut: true, name: "Super Metroid", installed: true };
const igdbWorld = {
  search: { "Super Metroid": [{ id: 1103, name: "Super Metroid", first_release_date: 764035200, platforms: [{ id: 19, name: SNES }], category: 0 }] },
  games: { 1103: IGDB_SUPER_METROID },
};
const text = (r: NetRequest) => new TextDecoder().decode(r.body);

async function steps(host: FakeHost, qam: { tree: WireNode; click(q: unknown): Promise<unknown> }): Promise<Array<[string, string, string]>> {
  await qam.click({ key: "artwork-test" });
  await until(host, () => !!byKey(qam.tree, "artwork-steps") && byKey(qam.tree, "artwork-test")?.disabled !== true);
  return (byKey(qam.tree, "artwork-steps")!.children ?? []).map((n) => [String(n.label), String(n.icon), String(n.description ?? "")]);
}

test("Save credentials needs both fields; the saved Client ID stays shown, the secret is never drawn again; Remove erases all three secrets and IGDB data", async () => {
  const host = await startHost({ settings: { nonSteamSources: true } });
  const qam = await host.render("quickAccessTab", "qam", {});
  assert.equal(byKey(qam.tree, "igdb")!.title, "Use my own IGDB account");
  assert.equal(byKey(qam.tree, "igdb-secret")!.secret, true);
  assert.equal(byKey(qam.tree, "igdb-save")!.disabled, true);
  assert.equal(byKey(qam.tree, "igdb-remove"), undefined);
  await qam.change({ key: "igdb-id" }, IGDB_CLIENT_ID);
  await until(host, () => byKey(qam.tree, "igdb-id")?.value === IGDB_CLIENT_ID);
  assert.equal(byKey(qam.tree, "igdb-save")!.disabled, true, "the secret is still missing");
  await qam.change({ key: "igdb-secret" }, IGDB_CLIENT_SECRET);
  await until(host, () => byKey(qam.tree, "igdb-save")?.disabled === false);
  await qam.click({ key: "igdb-save" });
  await until(host, () => byKey(qam.tree, "non-steam-note")?.text === "Credentials saved.");
  assert.equal(host.state.secrets.get("igdbClientId"), IGDB_CLIENT_ID);
  assert.equal(host.state.secrets.get("igdbClientSecret"), IGDB_CLIENT_SECRET);
  assert.equal(byKey(qam.tree, "igdb-id")!.value, IGDB_CLIENT_ID, "the Client ID stays, so a new secret needs no retyping");
  assert.equal(byKey(qam.tree, "igdb-secret")!.value, "");
  assert.equal(byKey(qam.tree, "igdb")!.title, "IGDB account (saved)");
  assert.equal(byKey(qam.tree, "artwork-from")!.value, "Your IGDB account");
  assert.ok(!JSON.stringify(qam.tree).includes(IGDB_CLIENT_SECRET), "a saved secret is never drawn again");

  host.state.secrets.set("igdbToken", JSON.stringify({ clientId: IGDB_CLIENT_ID, accessToken: IGDB_TOKEN, expiresAt: Date.now() + 3_600_000 }));
  await qam.click({ key: "igdb-remove" });
  await until(host, () => String(byKey(qam.tree, "non-steam-note")?.text).startsWith("Credentials erased"));
  assert.deepEqual([...host.state.secrets.keys()], []);
  assert.equal(byKey(qam.tree, "igdb-remove"), undefined);
  assert.equal(byKey(qam.tree, "igdb-id")!.value, "");
  // The typed values were drawn back while typing (a secret field is masked by the host and never
  // reaches the Steam shim, SPEC §6.1/§7.3), so only the problem checks apply here.
  await finish(host);
});

test("Artwork from: each combination of a Hasheous key and an IGDB account", async () => {
  const cases: Array<[Record<string, string>, string]> = [
    [{}, "Hasheous (description and logo)"],
    [IGDB_SECRETS, "Your IGDB account"],
    [{ hasheousKey: HASHEOUS_APP_KEY }, "The Hasheous IGDB proxy (your key)"],
    [{ ...IGDB_SECRETS, hasheousKey: HASHEOUS_APP_KEY }, "The Hasheous IGDB proxy (your key), then your IGDB account"],
  ];
  for (const [secrets, want] of cases) {
    const host = await startHost({ settings: { nonSteamSources: true }, secrets });
    const qam = await host.render("quickAccessTab", "qam", {});
    assert.equal(byKey(qam.tree, "artwork-from")!.value, want);
    await finish(host, [...NEVER_DRAWN, HASHEOUS_APP_KEY]);
  }
});

test("a saved Client ID is in the form when Quick Access opens; the secret never is", async () => {
  const host = await startHost({ settings: { nonSteamSources: true }, secrets: IGDB_SECRETS });
  const qam = await host.render("quickAccessTab", "qam", {});
  assert.equal(byKey(qam.tree, "igdb-id")!.value, IGDB_CLIENT_ID);
  assert.equal(byKey(qam.tree, "igdb-secret")!.value, "");
  // Typing a new secret alone is enough to rotate it.
  await qam.change({ key: "igdb-secret" }, "a-new-secret-value");
  await until(host, () => byKey(qam.tree, "igdb-save")?.disabled === false);
  await qam.click({ key: "igdb-save" });
  await until(host, () => byKey(qam.tree, "non-steam-note")?.text === "Credentials saved.");
  assert.equal(host.state.secrets.get("igdbClientSecret"), "a-new-secret-value");
  assert.equal(host.state.secrets.get("igdbClientId"), IGDB_CLIENT_ID);
  await finish(host, [IGDB_CLIENT_SECRET, IGDB_TOKEN]);
});

test("IGDB with the user's account: a form-encoded token request, Client-ID and Bearer on every query, the token reused", async () => {
  const seen = { token: [] as NetRequest[], api: [] as NetRequest[] };
  const host = await startHost({
    settings: { nonSteamSources: true },
    secrets: IGDB_SECRETS,
    steam: { apps: [SUPER_METROID] },
    net: { routes: [storeSearchRoute({ "Super Metroid": [] }), ...igdbRoutes(igdbWorld, seen)] },
  });
  const s = await host.render("gamePageSection", "store", metroidCtx);
  await until(host, () => !!byKey(s.tree, "media"));
  assert.equal(seen.token.length, 1, "one token for the search and the game query");
  const tok = seen.token[0]!;
  assert.equal(tok.url, "https://id.twitch.tv/oauth2/token");
  assert.equal(tok.headers["content-type"], "application/x-www-form-urlencoded");
  assert.deepEqual(Object.fromEntries(new URLSearchParams(text(tok))), { client_id: IGDB_CLIENT_ID, client_secret: IGDB_CLIENT_SECRET, grant_type: "client_credentials" });
  assert.equal(seen.api.length, 2);
  for (const r of seen.api) {
    assert.equal(r.headers["client-id"] ?? r.headers["Client-ID"], IGDB_CLIENT_ID);
    assert.equal(r.headers.authorization ?? r.headers.Authorization, `Bearer ${IGDB_TOKEN}`);
    assert.ok(!r.url.includes(IGDB_TOKEN) && !r.url.includes(IGDB_CLIENT_SECRET));
  }
  assert.match(text(seen.api[0]!), /^search "Super Metroid"; fields /);
  assert.match(text(seen.api[1]!), /where id = 1103; limit 1;$/);
  const stored = JSON.parse(host.state.secrets.get("igdbToken")!) as { accessToken: string; expiresAt: number };
  assert.equal(stored.accessToken, IGDB_TOKEN);
  assert.ok(stored.expiresAt > Date.now() + 3_600_000);

  // The listing: IGDB's cover, screenshots then artworks at display sizes, companies, platform.
  const rec = host.state.storage.get(`match:${SNES_APPID}`) as Record<string, unknown>;
  assert.deepEqual([rec.provider, rec.providerId, rec.year], ["igdb", 1103, "1994"]);
  const tree = s.tree;
  assert.equal(byKey(tree, "header-source")!.text, "via IGDB");
  const items = byKey(tree, "media")!.items as Array<{ kind: string; full: string; thumb: string }>;
  assert.deepEqual(
    items.map((i) => i.full),
    ["sc10", "sc11", "ar20"].map((h) => `https://images.igdb.com/igdb/image/upload/t_1080p/${h}.jpg`),
  );
  assert.equal(items[0]!.thumb, "https://images.igdb.com/igdb/image/upload/t_screenshot_med/sc10.jpg");
  assert.equal(byKey(tree, "feat-developer")!.value, "Nintendo R&D1");
  assert.equal(byKey(tree, "feat-publisher")!.value, "Nintendo");
  assert.equal(byKey(tree, "feat-released")!.value, "19 Mar, 1994");
  assert.deepEqual(byKey(tree, "feat-tags")!.items, ["Platform", "Adventure", SNES]);
  assert.match(String(byKey(tree, "about-text")!.html), /^<p>The third Metroid game\.<br>Samus lands on Zebes\.<\/p>$/);
  assert.ok(listFiles(host, "cache").some((f) => f.endsWith("/igdb/1103.json")), "the IGDB part is cached on its own");
  await finish(host, SECRETS);
});

test("a stored token is reused until 10 minutes before it expires", async () => {
  const OLD = "testoldtoken-0000111122223333";
  for (const [leftMs, renewed] of [
    [60 * 60_000, false],
    [5 * 60_000, true],
  ] as const) {
    const seen = { token: [] as NetRequest[], api: [] as NetRequest[] };
    const host = await startHost({
      settings: { nonSteamSources: true },
      secrets: { ...IGDB_SECRETS, igdbToken: JSON.stringify({ clientId: IGDB_CLIENT_ID, accessToken: OLD, expiresAt: Date.now() + leftMs }) },
      net: { routes: igdbRoutes(igdbWorld, seen) },
    });
    const qam = await host.render("quickAccessTab", "qam", {});
    const got = await steps(host, qam);
    assert.equal(seen.token.length, renewed ? 1 : 0);
    assert.equal(seen.api[0]!.headers.authorization ?? seen.api[0]!.headers.Authorization, `Bearer ${renewed ? IGDB_TOKEN : OLD}`);
    assert.ok(got.some(([name, icon]) => name === "IGDB game fetched" && icon === "check"));
    await finish(host, [...NEVER_DRAWN, OLD]);
  }
});

test("Test artwork lookup: every step, the known-title probe, and what 401, 429 and a redirect mean", async () => {
  const run = async (world: Parameters<typeof igdbRoutes>[0], secrets: Record<string, string> = IGDB_SECRETS) => {
    const seen = { token: [] as NetRequest[], api: [] as NetRequest[] };
    const host = await startHost({ settings: { nonSteamSources: true }, secrets, net: { routes: igdbRoutes(world, seen) } });
    const qam = await host.render("quickAccessTab", "qam", {});
    const got = await steps(host, qam);
    await finish(host, NEVER_DRAWN);
    return { got, seen };
  };
  const ok = await run(igdbWorld);
  assert.deepEqual(
    ok.got.map(([n, i]) => [n, i]),
    [
      ["Non-Steam sources enabled", "check"],
      ["Credentials present", "check"],
      ["Access token from Twitch", "check"],
      ["This game maps to IGDB", "close"],
      ["IGDB game fetched", "check"],
      ["Screenshots listed", "check"],
      ["Image address resolved", "check"],
    ],
  );
  assert.match(ok.got[3]![2], /testing against a known title/);
  assert.match(text(ok.seen.api[0]!), /where id = 1103;/);
  assert.equal(ok.got[5]![2], "2 found");
  assert.equal(ok.got[6]![2], "https://images.igdb.com/igdb/image/upload/t_screenshot_med/sc10.jpg");

  const denied = await run({ ...igdbWorld, apiStatus: 401 });
  assert.match(denied.got.find(([n]) => n === "IGDB game fetched")![2], /HTTP 401 — IGDB rejected the token or client id/);
  const limited = await run({ ...igdbWorld, apiStatus: 429 });
  assert.match(limited.got.find(([n]) => n === "IGDB game fetched")![2], /over the 4 requests\/second limit/);
  const moved = await run({ ...igdbWorld, apiStatus: 302 });
  assert.match(moved.got.find(([n]) => n === "IGDB game fetched")![2], /api\.igdb\.com answered with a redirect, which was refused/);
  assert.equal(moved.seen.api.length, 1, "a redirect is never followed or re-sent");
  const badPair = await run({ ...igdbWorld, tokenStatus: 401 });
  assert.match(badPair.got.find(([n]) => n === "Access token from Twitch")![2], /Twitch rejected the client id\/secret pair/);
  assert.equal(badPair.got.length, 3);
  const none = await run(igdbWorld, {});
  assert.deepEqual(
    none.got.map(([n, i]) => [n, i]),
    [
      ["Non-Steam sources enabled", "check"],
      ["Credentials present", "close"],
    ],
  );
});

test("Test artwork lookup names the half of the IGDB account that is missing", async () => {
  const cases: Array<[Record<string, string>, string]> = [
    [{}, "missing Client ID and Client Secret, or a Hasheous key"],
    [{ igdbClientId: IGDB_CLIENT_ID }, "missing Client Secret, or a Hasheous key"],
    [{ igdbClientSecret: IGDB_CLIENT_SECRET }, "missing Client ID, or a Hasheous key"],
  ];
  for (const [secrets, want] of cases) {
    const host = await startHost({ settings: { nonSteamSources: true }, secrets });
    const qam = await host.render("quickAccessTab", "qam", {});
    const got = await steps(host, qam);
    assert.deepEqual(got[1], ["Credentials present", "close", want]);
    await finish(host, NEVER_DRAWN);
  }
});
