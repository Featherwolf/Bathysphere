// SPDX-License-Identifier: MIT
// Writes, from Node's own Intl (ICU's CLDR data), src/locales.ts, what src/intl.ts formats dates and numbers with, and
// test/intl.json, what that Intl makes of test/intl-cases.ts: node --experimental-strip-types scripts/locales.mjs
import { readFileSync, writeFileSync } from "node:fs";
import { dates as caseDates, numbers as caseNumbers, TIMES, VALUES } from "../test/intl-cases.ts";

/** Steam's languages as hostd's BCP 47 tags (crates/bathys-hostd/src/steam/apps.rs), European Portuguese, and the English ones plugins ask for by name. */
const TAGS = ["ar", "bg", "cs", "da", "de", "el", "en", "en-AU", "en-CA", "en-GB", "es", "es-419", "fi", "fr", "hu", "id", "it", "ja", "ko", "nb", "nl", "pl", "pt", "pt-PT", "ro", "ru", "sv", "th", "tr", "uk", "vi", "zh", "zh-TW"];
/** The Steam store's currencies, and a few more of its countries'. */
const CURRENCIES = ["AED", "ARS", "AUD", "BGN", "BRL", "CAD", "CHF", "CLP", "CNY", "COP", "CRC", "CZK", "DKK", "EUR", "GBP", "HKD", "HUF", "IDR", "ILS", "INR", "JPY", "KRW", "KWD", "KZT", "MXN", "MYR", "NOK", "NZD", "PEN", "PHP", "PLN", "QAR", "RON", "RUB", "SAR", "SEK", "SGD", "THB", "TRY", "TWD", "UAH", "USD", "UYU", "VND", "ZAR"];
const money = (currency, o) => new Intl.NumberFormat("en", { style: "currency", currency, ...o });
/** The currencies whose decimals are not two. */
const DECIMALS = Object.fromEntries(Intl.supportedValuesOf("currency").map((c) => [c, money(c).resolvedOptions().maximumFractionDigits]).filter(([, n]) => n !== 2));
const NARROW = CURRENCIES.map((c) => money(c, { currencyDisplay: "narrowSymbol" }).formatToParts(1)[0].value);
// a Saturday in April, 05:06:07: each field a number of its own, one digit long
const AT = new Date(Date.UTC(2003, 3, 5, 5, 6, 7));
const DAY = 86_400_000;

const out = {};
const expected = {};
/** `a`, left out when it equals `b`. */
const same = (a, b) => (a.join() === b.join() ? [] : a);
for (const tag of TAGS) {
  const loc = `${tag}-u-nu-latn`;
  const fmt = (o) => new Intl.DateTimeFormat(loc, { timeZone: "UTC", ...o });
  const part = (o, type, at = AT) => fmt(o).formatToParts(at).find((p) => p.type === type)?.value;
  const months = (o) => Array.from({ length: 12 }, (_, i) => part(o, "month", new Date(Date.UTC(2003, i, 5))));
  const days = (weekday, day) => Array.from({ length: 7 }, (_, i) => part({ weekday, day, month: day }, "weekday", new Date(AT.getTime() + (i + 1) * DAY)));
  // month names beside a day, with a year alone and alone (many languages decline them)
  const names = { long: [months({ month: "long", day: "numeric" }), months({ month: "long", year: "numeric" }), months({ month: "long" })], short: [months({ month: "short", day: "numeric" }), months({ month: "short", year: "numeric" }), months({ month: "short" })] };
  /** The pattern of `o`: literals, and %-tokens (an upper-case one is two digits long). */
  const pattern = (o) =>
    fmt(o).formatToParts(AT).map(({ type, value }) => {
      // (format writes a narrow space as a plain one, formatToParts does not)
      if (type === "literal" || type === "era") return value.replaceAll("\u202f", " ");
      if (type === "weekday") return "%e";
      if (type === "dayPeriod") return "%p";
      if (type === "year") return value.length === 2 ? "%Y" : "%y";
      const t = { month: "n", day: "d", hour: "h", minute: "m", second: "s" }[type];
      if (!t) throw new Error(`${tag}: ${type} in ${JSON.stringify(o)}`);
      if (/^\d+$/.test(value)) return `%${value.length === 2 ? t.toUpperCase() : t}`;
      // a name beside a day (%b), with a year (%c) or alone (%a)
      const short = o.month === "short" || o.dateStyle === "medium" || o.dateStyle === "short";
      const written = months(o);
      const alike = names[short ? "short" : "long"].map((l) => l.filter((x, i) => x === written[i]).length);
      return ["%b", "%c", "%a"][alike.indexOf(Math.max(...alike))];
    }).join("");
  // 8 sets of fields (year, then month: none, numeric, short, long), each without and with a day, then with a weekday too
  const [dates, week] = [[], []];
  for (const year of [undefined, "numeric"])
    for (const month of [undefined, "numeric", "short", "long"]) {
      for (const day of [undefined, "numeric"]) dates.push(year || month || day ? pattern({ year, month, day }) : "");
      week.push(pattern({ weekday: "short", year, month, day: "numeric" }));
    }
  // for a 24-hour clock, then a 12-hour one: the hour, with minutes (and seconds), and so with two-digit minutes; then timeStyle's
  const h12 = fmt({ hour: "numeric" }).resolvedOptions().hour12;
  const clock = (c) => [{}, ...["numeric", "2-digit"].flatMap((minute) => [{ minute }, { minute, second: minute }])].map((o) => pattern({ hour: "numeric", ...o, ...(c === h12 ? {} : { hour12: c }) }));
  const times = [...clock(false), ...clock(true), pattern({ timeStyle: "short" }), pattern({ timeStyle: "medium" }), pattern({ minute: "numeric", second: "numeric" })];
  /** How a date (%1) and a time (%2) are put together. */
  const glue = (date, time, day) => {
    const [d, t, all] = [date, time, { ...date, ...time }].map((o) => fmt(o).format(AT.getTime() + (10 * DAY) / 24));
    const joined = all.replace(day ?? d, "%1").replace(t, "%2");
    if (!joined.includes("%1") || !joined.includes("%2")) throw new Error(`${tag}: ${all} is not ${d} and ${t}`);
    return joined;
  };
  const short = { timeStyle: "short" };
  const num = (n, o) => new Intl.NumberFormat(loc, { maximumFractionDigits: 0, ...o }).formatToParts(n);
  const sep = (type, n, o) => num(n, o).find((p) => p.type === type)?.value ?? "";
  const shape = (n, o) => num(n, o).map((p) => ({ currency: "\u00a4", integer: "#" })[p.type] ?? p.value).join("");
  // (a symbol that is no letter: beside a code the engine adds a space of its own)
  const eur = { style: "currency", currency: "EUR", currencyDisplay: "narrowSymbol" };
  /** A currency's symbol, with the mark of direction Arabic has after some. */
  const symbol = (currency, currencyDisplay) => /[^\d\s\u200f][^\d]*\u200f?/.exec(num(1, { style: "currency", currency, currencyDisplay }).filter((p, i, all) => p.type === "currency" || all[i - 1]?.type === "currency").map((p) => p.value).join(""))[0].trim();
  const ampm = [5, 17].map((h) => part({ hour: "numeric", hour12: true }, "dayPeriod", new Date(Date.UTC(2003, 3, 5, h))).replaceAll("\u202f", " "));
  const lines = [
    names.long[0], same(names.long[1], names.long[0]), names.short[0], same(names.short[1], names.short[0]), days("long"), days("short"), same(days("long", "numeric"), days("long")), same(days("short", "numeric"), days("short")), same(names.long[2], names.long[0]), same(names.short[2], names.short[0]),
    Array.from({ length: 12 }, (_, i) => part({ month: "narrow" }, "month", new Date(Date.UTC(2003, i, 5)))), days("narrow"),
    dates, week, times, [...["full", "long", "medium", "short"].map((dateStyle) => pattern({ dateStyle })), pattern({ weekday: "long", year: "numeric", month: "long", day: "numeric" }), pattern({ weekday: "long", month: "long", day: "numeric" })],
    [glue({ year: "numeric", month: "numeric", day: "numeric" }, { hour: "numeric", minute: "numeric" }), glue({ dateStyle: "long" }, short), glue({ dateStyle: "medium" }, short), glue({ weekday: "short" }, { hour: "numeric", minute: "numeric" }, days("short", "numeric")[6])],
    ampm, [h12 ? 1 : 0, part({ year: "numeric" }, "year") - 2003, sep("group", 1234) ? 1 : 2],
    [sep("group", 1e7), sep("decimal", 1.5, { maximumFractionDigits: 1 }), shape(-1).replace("#", ""), shape(0.01, { style: "percent" }), shape(1, eur), shape(-1, eur), sep("nan", NaN)],
    CURRENCIES.map((c) => (symbol(c) === c ? "" : symbol(c))), CURRENCIES.map((c, i) => (symbol(c, "narrowSymbol") === NARROW[i] ? "" : symbol(c, "narrowSymbol"))),
  ];
  if (lines.flat().some((x) => /[|\n]/.test(x))) throw new Error(`${tag}: a separator in the data`);
  out[tag] = lines.map((l) => l.join("|")).join("\n");
  expected[tag] = {
    dates: caseDates.map((o) => TIMES.map((t) => new Intl.DateTimeFormat(loc, { timeZone: "UTC", ...o }).format(t))),
    numbers: caseNumbers.map((o) => VALUES.map((n) => new Intl.NumberFormat(loc, o).format(n))),
  };
}
const at = (p) => new URL(`../${p}`, import.meta.url);
const licence = readFileSync(new URL("../../../LICENSES/Unicode-3.0.txt", import.meta.url), "utf8").trim();
writeFileSync(at("src/locales.ts"), `// SPDX-License-Identifier: MIT AND Unicode-3.0
// Generated by scripts/locales.mjs; do not edit.
/*! Language data from the Unicode CLDR ${process.versions.cldr}, under this licence:

${licence}
*/
export const CURRENCIES = ${JSON.stringify(CURRENCIES)};
/** Their symbols where narrowSymbol asks for the short one, and every currency whose decimals are not two. */
export const NARROW = ${JSON.stringify(NARROW)};
export const DECIMALS: Record<string, number> = ${JSON.stringify(DECIMALS)};
/** Each language's names, patterns and signs, as scripts/locales.mjs lays them out: lines of values joined with "|". */
export const LOCALES: Record<string, string> = ${JSON.stringify(out, null, 2)};
`);
writeFileSync(at("test/intl.json"), `{\n${Object.entries(expected).map(([tag, e]) => `${JSON.stringify(tag)}: ${JSON.stringify(e)}`).join(",\n")}\n}\n`);
