// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * Values from a reply, bounded to what a tree may carry (SPEC §6.2, §6.3) where they are parsed:
 * one string, number or id outside a limit makes the host refuse the whole tree.
 */
import { fnv1a64 } from "./hash.js";
import { truncateUtf8 } from "./text.js";

/** SPEC §6.3: any string in a tree is at most 4 KiB. */
export const MAX_TEXT_BYTES = 4 * 1024;
/**
 * Names, titles and labels: short enough that the strings built around them ("Name (2013) · via
 * IGDB", "Label · {}", "Store content unavailable (…)") stay within 4 KiB.
 */
const MAX_LABEL_BYTES = 1024;
/** Entries kept of a reply's list that becomes one node (or one tag) per entry. */
export const MAX_LIST_ITEMS = 64;
/** SPEC §6.2: `date` is integer Unix seconds 0–253,402,300,799 (the end of year 9999). */
const MAX_UNIX_SECONDS = 253_402_300_799;
/** Ids longer than this are hashed before they go into node keys. */
const MAX_ID_CHARS = 64;

/** A string of a reply, at most `maxBytes` (anything else is ""). */
export function textOf(v: unknown, maxBytes = MAX_TEXT_BYTES): string {
  return typeof v === "string" ? truncateUtf8(v, maxBytes) : "";
}

/** A name, title or label of a reply (at most 1 KiB). */
export function labelOf(v: unknown): string {
  return textOf(v, MAX_LABEL_BYTES);
}

/** A list of names: the non-empty strings, each a label, at most 64 of them. */
export function labelsOf(v: unknown): string[] {
  return (Array.isArray(v) ? v : []).filter((x): x is string => typeof x === "string" && x !== "").slice(0, MAX_LIST_ITEMS).map(labelOf);
}

/** A finite number, else 0 (JSON's `1e999` parses to Infinity). */
export function finite(v: unknown): number {
  return typeof v === "number" && Number.isFinite(v) ? v : 0;
}

/** A count or an id: a whole number from 0 that JavaScript holds exactly, else 0. */
export function wholeNumber(v: unknown): number {
  return typeof v === "number" && Number.isSafeInteger(v) && v >= 0 ? v : 0;
}

/** A time a `date` prop can take, else 0 (unknown). */
export function unixSeconds(v: unknown): number {
  return typeof v === "number" && Number.isInteger(v) && v > 0 && v <= MAX_UNIX_SECONDS ? v : 0;
}

/** An id for node keys: as it is when short, else a hash of it (keys are strings within 4 KiB, unique per tree). */
export function keyId(v: unknown): string {
  const s = typeof v === "string" || typeof v === "number" ? String(v) : "";
  return s.length <= MAX_ID_CHARS ? s : `h${fnv1a64(s)}`;
}
