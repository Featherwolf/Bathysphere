// SPDX-License-Identifier: MIT
// src/intl.ts in every language it has data for, against what a browser's engine makes of the same (test/intl.json).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import "./helpers.js";
import { intl } from "../src/intl.js";
import { dates, numbers, TIMES, VALUES } from "./intl-cases.js";

const I = intl as any;
/** What src/intl.ts writes otherwise: Taiwan's finer words for a time of day, and a leading zero beside a weekday. */
const known = (tag: string, o: object, v: number) =>
  (tag === "zh-TW" && "timeStyle" in o && v === TIMES[1]) || (/^(hu|vi)$/.test(tag) && "weekday" in o && "hour" in o && v !== TIMES[0]);
const want = JSON.parse(readFileSync(new URL("../test/intl.json", import.meta.url), "utf8")) as Record<string, { dates: string[][]; numbers: string[][] }>;

test("dates and numbers in every language are the real Intl's", () => {
  const wrong: string[] = [];
  for (const [tag, w] of Object.entries(want)) {
    dates.forEach((o, i) => TIMES.forEach((t, j) => {
      const got = new I.DateTimeFormat(tag, { timeZone: "UTC", ...o }).format(t);
      if (got !== w.dates[i]![j] && !known(tag, o, t)) wrong.push(`${tag} ${JSON.stringify(o)}: ${got}, not ${w.dates[i]![j]}`);
    }));
    numbers.forEach((o, i) => VALUES.forEach((n, j) => {
      const got = new I.NumberFormat(tag, o).format(n);
      if (got !== w.numbers[i]![j] && !known(tag, o, n)) wrong.push(`${tag} ${JSON.stringify(o)} ${n}: ${got}, not ${w.numbers[i]![j]}`);
    }));
  }
  assert.equal(wrong.length, 0, `${wrong.length} differ:\n${wrong.slice(0, Number(process.env["SHOW"] ?? 30)).join("\n")}`);
});
