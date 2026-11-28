// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * "Test artwork lookup" (port of `test_igdb`): each step of the IGDB path with what happened, so a
 * user can see where artwork stops. The keys themselves are never shown; only whether they exist.
 */
import { nonSteamSourcesOn } from "../model/settings.js";
import { FetchError } from "../net/http.js";
import { readMatch } from "../resolve/matches.js";
import { hasheousKey, storedIgdbPair } from "./credentials.js";
import { fetchHasheousGame } from "./hasheous.js";
import { igdbGame, igdbToken } from "./igdb.js";
import { IGDB_SIZE_THUMB, igdbImg, igdbList, igdbPick, type Obj } from "./igdbShape.js";
import { hasheousIgdbGame } from "./proxy.js";

export interface TestStep {
  name: string;
  ok: boolean;
  detail: string;
}

/** Super Metroid: a public IGDB mapping to test access against when the open game has none. */
const PROBE_IGDB_ID = 1103;

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

export async function runArtworkTest(gameAppid: number | undefined): Promise<TestStep[]> {
  const steps: TestStep[] = [];
  const step = (name: string, ok: boolean, detail = ""): void => void steps.push({ name, ok, detail: detail.slice(0, 200) });

  const on = nonSteamSourcesOn();
  step("Non-Steam sources enabled", on, on ? "on" : "turn it on above");
  const pair = await storedIgdbPair();
  const creds = pair.clientId && pair.clientSecret ? pair : undefined;
  const key = await hasheousKey();
  // The Hasheous proxy answers first; the user's own account is the fallback. The test follows that order.
  const own = !!creds && !key;
  if (key) step("IGDB access", true, `through the Hasheous IGDB proxy with your key${creds ? ", your IGDB account as fallback" : ""}`);
  else if (creds) step("Credentials present", true, "client id + secret saved");
  else {
    // Naming the missing half tells a user whose save half-failed to remove and enter both again.
    const missing = [!pair.clientId && "Client ID", !pair.clientSecret && "Client Secret"].filter(Boolean).join(" and ");
    step("Credentials present", false, `missing ${missing}, or a Hasheous key`);
    return steps;
  }

  let token = "";
  if (creds) {
    const name = own ? "Access token from Twitch" : "Your IGDB account (fallback)";
    try {
      token = await igdbToken(creds.clientId, creds.clientSecret);
      step(name, true, "token obtained");
    } catch (e) {
      let detail = message(e);
      if (e instanceof FetchError && e.status !== undefined && [400, 401, 403].includes(e.status)) detail += " — Twitch rejected the client id/secret pair";
      step(name, false, detail);
      if (own) return steps;
    }
  }

  let igdbId = 0;
  let label = "";
  const rec = gameAppid ? await readMatch(gameAppid).catch(() => undefined) : undefined;
  if (rec?.provider === "igdb" && rec.providerId) {
    igdbId = rec.providerId;
    label = rec.name;
  } else if (rec?.provider === "hasheous" && rec.providerId) {
    const listing = await fetchHasheousGame(rec.providerId);
    if (listing.ok) {
      igdbId = listing.igdbId;
      label = listing.name;
    } else step("Look up this game on Hasheous", false, listing.error);
  }
  if (igdbId) step("This game maps to IGDB", true, `${label} -> IGDB ${igdbId}`);
  else {
    igdbId = PROBE_IGDB_ID;
    label = "Super Metroid (fallback probe)";
    step("This game maps to IGDB", false, "no IGDB mapping for this game; testing against a known title");
  }

  let game: Obj | undefined;
  try {
    game = own ? await igdbGame(igdbId, creds!.clientId, token) : await hasheousIgdbGame(igdbId, key);
    step("IGDB game fetched", !!game, game ? String(igdbPick(game, "name") ?? label) : "no game returned for that id");
  } catch (e) {
    let detail = message(e);
    const status = e instanceof FetchError ? e.status : undefined;
    if (status === 401 || status === 403) detail += own ? " — IGDB rejected the token or client id" : " — Hasheous rejected your key";
    else if (status === 429) detail += own ? " — over the 4 requests/second limit" : " — Hasheous is rate limiting; try again shortly";
    step("IGDB game fetched", false, detail);
    return steps;
  }
  if (!game) return steps;
  const shots = igdbList(game, "screenshots");
  step("Screenshots listed", shots.length > 0, `${shots.length} found`);
  if (shots.length) {
    const sample = igdbImg(igdbPick(shots[0], "image_id"), IGDB_SIZE_THUMB);
    step("Image address resolved", !!sample, sample || "no image_id on the expanded screenshot");
  }
  return steps;
}
