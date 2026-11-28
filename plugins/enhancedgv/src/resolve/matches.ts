// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * Saved matches: one storage record per game (`match:<appid>`), so a game is identified once and the
 * user's choices stick. hostd keeps plugin storage across updates and reinstalls (SPEC §4). Writes
 * for one game run one at a time and re-read before writing, so an automatic match found in the
 * background can never overwrite a choice the user made meanwhile.
 */
import { host, type Json } from "@bathysphere/sdk";
import type { Provider, Ref } from "../model/types.js";
import { KeyedMutex } from "../util/async.js";
import { labelOf } from "../util/bounds.js";

/**
 * Bumped whenever automatic matching improves: an automatic match of an older generation is worked
 * out again on the next open. Manual and cleared records are decisions and are never redone.
 */
export const MATCH_GENERATION = 3;

export interface MatchRecord {
  /** A Steam store page… */
  storeAppid?: number;
  /** …or a non-Steam listing. */
  provider?: Exclude<Provider, "steam">;
  providerId?: number;
  platform?: string;
  /** The systems the shortcut's launch command named when the match was made ("A|B"). */
  hint?: string;
  name: string;
  year: string;
  source: "auto" | "manual" | "cleared";
  gen?: number;
  /** Unix ms. */
  ts: number;
}

/** What a game resolves to. */
export interface Resolution {
  status: "content" | "unmatched";
  ref?: Ref;
  name: string;
  year: string;
  source: MatchRecord["source"];
  /** The shortcut's systems (empty when the launch command doesn't say, and for Steam games). */
  systems: string[];
  /** Why there is no content: "cleared", "non-Steam sources disabled", "no store match for title", … */
  reason?: string;
  /** Not saved because a request failed: worth working out again later. */
  transient?: boolean;
}

const keyOf = (appid: number): string => `match:${appid}`;
/** A record as stored JSON (optional fields that are undefined are left out). */
const asJson = (rec: MatchRecord): Json => JSON.parse(JSON.stringify(rec)) as Json;
const lock = new KeyedMutex();

export async function readMatch(appid: number): Promise<MatchRecord | undefined> {
  const raw = await host.storage.get(keyOf(appid));
  return raw && typeof raw === "object" && !Array.isArray(raw) ? (raw as unknown as MatchRecord) : undefined;
}

/** An automatic match from an older resolver. */
export function isStale(rec: MatchRecord): boolean {
  return rec.source === "auto" && (rec.gen ?? 1) < MATCH_GENERATION;
}

/**
 * Whether a saved match should be worked out again: an automatic match from an older resolver, or
 * an automatic non-Steam match made before the shortcut's system was known or under another one.
 * With non-Steam sources off a provider match is left alone (shown as unmatched).
 */
export function needsRedo(rec: MatchRecord, hint: string, nonSteamOn: boolean): boolean {
  if (isStale(rec)) return true;
  return !!hint && rec.source === "auto" && (rec.provider === "hasheous" || rec.provider === "igdb") && (rec.hint ?? "") !== hint && nonSteamOn;
}

export function recordToResolution(rec: MatchRecord, nonSteamOn: boolean, systems: string[]): Resolution {
  // Stored names came from replies, possibly before they were bounded: they are drawn as they are.
  const base = { name: labelOf(rec.name), year: labelOf(rec.year), source: rec.source ?? "auto", systems };
  if (rec.storeAppid) return { ...base, status: "content", ref: { provider: "steam", id: rec.storeAppid } };
  if (rec.provider && rec.providerId !== undefined) {
    // Kept but not shown while the sources are off, so turning them back on restores it.
    if (!nonSteamOn) return { ...base, status: "unmatched", name: "", year: "", reason: "non-Steam sources disabled" };
    return { ...base, status: "content", ref: { provider: rec.provider, id: rec.providerId } };
  }
  return { ...base, status: "unmatched", name: "", year: "", source: "cleared", reason: "cleared" };
}

/**
 * Writes an automatic match unless a record that must not be redone appeared meanwhile; returns the
 * record that stands afterwards.
 */
export function writeAutoMatch(appid: number, rec: MatchRecord, hint: string, nonSteamOn: boolean): Promise<MatchRecord> {
  return lock.run(String(appid), async () => {
    const existing = await readMatch(appid);
    if (existing && !needsRedo(existing, hint, nonSteamOn)) return existing;
    await host.storage.set(keyOf(appid), asJson(rec));
    return rec;
  });
}

/** Drops an automatic match that still needs redoing (a guess from before the system was known). */
export function dropStaleMatch(appid: number, hint: string, nonSteamOn: boolean): Promise<void> {
  return lock.run(String(appid), async () => {
    const existing = await readMatch(appid);
    if (existing && needsRedo(existing, hint, nonSteamOn)) await host.storage.delete(keyOf(appid));
  });
}

export function writeMatch(appid: number, rec: MatchRecord): Promise<void> {
  return lock.run(String(appid), () => host.storage.set(keyOf(appid), asJson(rec)));
}

export function deleteMatch(appid: number): Promise<void> {
  return lock.run(String(appid), () => host.storage.delete(keyOf(appid)));
}
