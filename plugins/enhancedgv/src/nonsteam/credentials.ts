// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * The user's keys, kept only in the host's encrypted secrets store and read when a request needs
 * them: the IGDB client ID and secret, the IGDB access token minted from them, and a Hasheous
 * application key. Nothing here is logged; the UI learns which of them exist, and sees the saved
 * Client ID, which is not secret (it travels in every IGDB request header, and the original showed
 * it), so a new secret can be entered without typing the ID again.
 */
import { host } from "@bathysphere/sdk";

export const SECRET_IGDB_ID = "igdbClientId";
export const SECRET_IGDB_SECRET = "igdbClientSecret";
export const SECRET_IGDB_TOKEN = "igdbToken";
export const SECRET_HASHEOUS_KEY = "hasheousKey";

/** What a Hasheous key looks like (main.py `_HASHEOUS_KEY_RE`). */
export const HASHEOUS_KEY_RE = /^[A-Za-z0-9._~+/=-]{8,512}$/;

export interface Presence {
  /** Both the IGDB client ID and secret are stored. */
  igdb: boolean;
  /** Either half is stored (Remove must show then, even if the pair is incomplete). */
  igdbAny: boolean;
  hasheousKey: boolean;
}

let presence: Presence = { igdb: false, igdbAny: false, hasheousKey: false };
let savedClientId = "";

async function stored(key: string): Promise<string> {
  return ((await host.secrets.get(key).catch(() => null)) ?? "").trim();
}

/** Re-reads which keys exist (at activate, and after a save or a removal). */
export async function refreshPresence(): Promise<Presence> {
  const [{ clientId, clientSecret }, key] = await Promise.all([storedIgdbPair(), stored(SECRET_HASHEOUS_KEY)]);
  presence = { igdb: !!(clientId && clientSecret), igdbAny: !!(clientId || clientSecret), hasheousKey: HASHEOUS_KEY_RE.test(key) };
  savedClientId = clientId;
  return presence;
}

export function credentialPresence(): Presence {
  return presence;
}

/** The saved IGDB Client ID ("" when none), as of the last refresh. */
export function igdbClientIdSaved(): string {
  return savedClientId;
}

/** Both halves of the IGDB account as stored, either of them possibly "". */
export async function storedIgdbPair(): Promise<{ clientId: string; clientSecret: string }> {
  const [clientId, clientSecret] = await Promise.all([stored(SECRET_IGDB_ID), stored(SECRET_IGDB_SECRET)]);
  return { clientId, clientSecret };
}

export async function igdbCredentials(): Promise<{ clientId: string; clientSecret: string } | undefined> {
  const pair = await storedIgdbPair();
  return pair.clientId && pair.clientSecret ? pair : undefined;
}

export async function hasheousKey(): Promise<string> {
  const key = await stored(SECRET_HASHEOUS_KEY);
  return HASHEOUS_KEY_RE.test(key) ? key : "";
}

/** Saves the pair; a changed pair drops the token minted from the old one. */
export async function saveIgdbCredentials(clientId: string, clientSecret: string): Promise<void> {
  const old = await storedIgdbPair();
  await host.secrets.set(SECRET_IGDB_ID, clientId);
  await host.secrets.set(SECRET_IGDB_SECRET, clientSecret);
  if (old.clientId !== clientId || old.clientSecret !== clientSecret) await host.secrets.delete(SECRET_IGDB_TOKEN);
  await refreshPresence();
}

/** Erases the ID, the secret and the token (hostd rewrites its encrypted store atomically). */
export async function removeIgdbCredentials(): Promise<void> {
  await host.secrets.delete(SECRET_IGDB_ID);
  await host.secrets.delete(SECRET_IGDB_SECRET);
  await host.secrets.delete(SECRET_IGDB_TOKEN);
  await refreshPresence();
}

export async function saveHasheousKey(key: string): Promise<void> {
  await host.secrets.set(SECRET_HASHEOUS_KEY, key);
  await refreshPresence();
}

export async function removeHasheousKey(): Promise<void> {
  await host.secrets.delete(SECRET_HASHEOUS_KEY);
  await refreshPresence();
}
