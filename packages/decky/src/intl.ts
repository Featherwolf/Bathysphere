// SPDX-License-Identifier: MIT
/**
 * `Intl.DateTimeFormat` and `Intl.NumberFormat` for the sandbox, whose engine has no `Intl` (SPEC §5.6), and the
 * `toLocale…String` methods on them: Steam's languages (src/locales.ts), the init `locale` by default, the device's
 * time zone or UTC. Another member of `Intl`, time zone, number style or notation throws ENOTSUP.
 */
import { CURRENCIES, DECIMALS, LOCALES, NARROW } from "./locales.js";
import { bridge, unsupported } from "./renderer.js";

type Options = Record<string, any>;
type Part = { type: string; value: string };

const no = (what: string): never => (unsupported(`Intl: ${what}`) as () => never)();
/** The lines of a language in src/locales.ts; `…Date` and `…Year` are names beside those, left out when they are the plain ones. */
const LINES = ["monthsLong", "monthsLongYear", "monthsShort", "monthsShortYear", "daysLong", "daysShort", "daysLongDate", "daysShortDate", "monthsLongAlone", "monthsShortAlone", "monthsNarrow", "daysNarrow", "dates", "weekDates", "times", "styles", "joins", "ampm", "facts", "number", "symbols", "narrow"] as const;
type Line = (typeof LINES)[number];
const read = new Map<string, Record<Line, string[]>>();
function data(tag: string): Record<Line, string[]> {
  if (!read.has(tag)) {
    const lines = LOCALES[tag]!.split("\n").map((l) => l.split("|"));
    read.set(tag, Object.fromEntries(LINES.map((name, i) => [name, lines[i]!])) as Record<Line, string[]>);
  }
  return read.get(tag)!;
}

/** The language of src/locales.ts nearest to `tag`. */
function near(tag: string): string | undefined {
  const known = Object.keys(LOCALES).find((t) => t.toLowerCase() === tag.toLowerCase());
  if (known) return known;
  const [lang, ...sub] = tag.split("-u-")[0]!.split("-");
  const l = lang!.toLowerCase();
  const has = (re: RegExp) => sub.some((x) => re.test(x));
  const region = has(/^[a-z]{2}$/i);
  if (l === "zh") return has(/^(hant|tw|hk|mo)$/i) && !has(/^hans$/i) ? "zh-TW" : "zh";
  if (l === "es") return (region && !has(/^es$/i)) || has(/^419$/) ? "es-419" : "es";
  if (l === "pt") return region && !has(/^br$/i) ? "pt-PT" : "pt";
  if (l === "en") return has(/^(in|nz)$/i) ? "en-AU" : region && !has(/^(us|ph)$/i) ? "en-GB" : "en";
  return l === "no" || l === "nn" ? "nb" : LOCALES[l] && l;
}

/** The first of `locales` there is data for, else the init `locale`, else English: as asked, and its data's tag. */
function pick(locales: unknown): [string, string] {
  const asked = (locales === undefined ? [] : [locales].flat()).map(String);
  for (const t of asked) if (!/^[a-z]{2,8}(-[a-z0-9]{1,8})*$/i.test(t)) throw new RangeError(`Incorrect locale information provided: ${t}`);
  for (const t of [...asked, bridge().locale ?? "en"]) if (near(t)) return [t, near(t)!];
  return ["en", "en"];
}

const two = (v: number) => `${v}`.padStart(2, "0");
/** The minutes of a UTC offset (`+05:30`), 0 for UTC; NaN for a zone by name, which the sandbox knows nothing of. */
const offset = (zone: string): number => {
  const m = /^([+-])([01]\d|2[0-3])(?::?([0-5]\d))?$/.exec(zone);
  return m ? (m[1] === "-" ? -1 : 1) * (Number(m[2]) * 60 + Number(m[3] ?? 0)) : /^(UTC|GMT|Etc\/(UTC|GMT))$/i.test(zone) ? 0 : NaN;
};
const zoneOf = (min: number) => `${min < 0 ? "-" : "+"}${two(Math.floor(Math.abs(min) / 60))}:${two(Math.abs(min) % 60)}`;

/** The device's time zone as `resolvedOptions` gives it: its offset now. Asked for again, it is the device's zone, summer time too. */
const deviceZone = () => zoneOf(-new Date().getTimezoneOffset());

const DATE = ["weekday", "year", "month", "day"];
const TIME = ["hour", "minute", "second"];

/** `Intl.DateTimeFormat`; `need` and `all` are the toLocale methods' defaults: which fields must be there, which are added. */
function dateFormat(locales?: unknown, options: Options = {}, need = [...DATE, ...TIME], all = DATE.slice(1)) {
  const [locale, tag] = pick(locales);
  const d = data(tag);
  const o: Options = { ...options };
  for (const f of ["era", "dayPeriod", "fractionalSecondDigits"]) if (o[f]) no(f);
  if (o["timeZoneName"] && o["timeZoneName"] !== "short") no(`timeZoneName ${o["timeZoneName"]}`);
  if (/^h(11|24)$/.test(o["hourCycle"])) no(`hourCycle ${o["hourCycle"]}`);
  const min = o["timeZone"] === undefined || o["timeZone"] === deviceZone() ? null : offset(`${o["timeZone"]}`);
  if (Number.isNaN(min)) no(`the time zone ${o["timeZone"]}`);
  const { dateStyle, timeStyle } = o;
  const styles = ["full", "long", "medium", "short"];
  if ([dateStyle, timeStyle].some((x) => x !== undefined && !styles.includes(x))) throw new RangeError("dateStyle and timeStyle are full, long, medium or short");
  if ((dateStyle || timeStyle) && [...DATE, ...TIME, "timeZoneName"].some((f) => o[f])) throw new TypeError("dateStyle and timeStyle take no field beside them");
  if (!dateStyle && !timeStyle && !need.some((f) => o[f])) for (const f of all) o[f] = "numeric";
  if (timeStyle) Object.assign(o, { hour: "numeric", minute: "numeric", second: timeStyle === "short" ? undefined : "numeric" });
  const h12 = o["hour12"] ?? (o["hourCycle"] ? /^h1/.test(o["hourCycle"]) : d.facts[0] === "1");
  const style = styles.indexOf(dateStyle);

  let date = "";
  if (style >= 0) date = d.styles[style]!;
  else if (o["weekday"] === "long" && o["month"] === "long" && o["day"]) date = d.styles[o["year"] ? 4 : 5]!;
  else if (o["year"] || o["month"] || o["day"]) {
    const i = (o["year"] ? 4 : 0) + (!o["month"] ? 0 : /^(numeric|2-digit)$/.test(o["month"]) ? 1 : o["month"] === "long" ? 3 : 2);
    date = o["weekday"] && o["day"] ? d.weekDates[i]! : `${o["weekday"] ? "%e, " : ""}${d.dates[2 * i + (o["day"] ? 1 : 0)]}`;
  } else if (o["weekday"]) date = "%e";
  let time = "";
  if (timeStyle && o["hour12"] === undefined && !o["hourCycle"]) time = d.times[timeStyle === "short" ? 10 : 11]!;
  else if (o["hour"]) time = d.times[(h12 ? 5 : 0) + (o["minute"] ? (o["minute"] === "2-digit" && date !== "%e" ? 3 : 1) + (o["second"] ? 1 : 0) : 0)]!;
  else if (o["minute"] || o["second"]) time = o["minute"] && o["second"] ? d.times[12]! : o["minute"] ? "%m" : "%s";
  if (/^(full|long)$/.test(timeStyle) || (time && o["timeZoneName"])) time += " %z";
  else if (o["timeZoneName"]) date += ", %z";
  const long = style >= 0 ? style < 2 : o["month"] === "long";
  const joined = d.joins[date === "%e" ? 3 : long ? 1 : style === 2 || o["month"] === "short" ? 2 : 0]!;
  const pattern = date && time ? joined.replace(/%[12]/g, (x) => (x === "%1" ? date : time)) : date + time;

  const names = (width: string | undefined, longs: string[], shorts: string[], i: number) =>
    (width ? width === "long" : long) ? longs[i]! : shorts[i]!;
  /** Line `i`, or `j` when it is left out as the same (a weekday alone is `j` too). */
  const or = (i: Line, j: Line) => (d[i].length > 1 && pattern !== "%e" ? d[i] : d[j]);
  const parts = (at?: unknown): Part[] => {
    const t = at === undefined ? new Date() : typeof (at as Date | null)?.getTimezoneOffset === "function" ? (at as Date) : new Date(Number(at));
    if (Number.isNaN(t.getTime())) throw new RangeError("Invalid time value");
    const off = min ?? -t.getTimezoneOffset();
    const w = new Date(t.getTime() + off * 60_000);
    const num = (v: number, pad: boolean, width?: string) => (pad || width === "2-digit" ? two(v) : `${v}`);
    const hour = w.getUTCHours();
    const token = (c: string): Part => {
      const pad = c < "a";
      if (/[abc]/.test(c) && o["month"] === "narrow") return { type: "month", value: d.monthsNarrow[w.getUTCMonth()]! };
      switch (c.toLowerCase()) {
        case "e":
          return { type: "weekday", value: o["weekday"] === "narrow" ? d.daysNarrow[w.getUTCDay()]! : names(o["weekday"] ?? (style === 0 ? "long" : "short"), style === 0 || date === d.styles[5] ? d.daysLong : or("daysLongDate", "daysLong"), or("daysShortDate", "daysShort"), w.getUTCDay()) };
        case "y": {
          const y = w.getUTCFullYear() + Number(d.facts[1]);
          return { type: "year", value: pad || o["year"] === "2-digit" ? two(y % 100) : `${y}` };
        }
        case "n":
          return { type: "month", value: num(w.getUTCMonth() + 1, pad, o["month"]) };
        case "b":
          return { type: "month", value: names(o["month"], d.monthsLong, d.monthsShort, w.getUTCMonth()) };
        case "c":
          return { type: "month", value: names(o["month"], or("monthsLongYear", "monthsLong"), or("monthsShortYear", "monthsShort"), w.getUTCMonth()) };
        case "a":
          return { type: "month", value: names(o["month"], or("monthsLongAlone", "monthsLong"), or("monthsShortAlone", "monthsShort"), w.getUTCMonth()) };
        case "d":
          return { type: "day", value: num(w.getUTCDate(), pad, o["day"]) };
        case "h":
          return { type: "hour", value: num(h12 ? hour % 12 || 12 : hour, pad, o["hour"]) };
        case "m":
          return { type: "minute", value: num(w.getUTCMinutes(), pad) };
        case "s":
          return { type: "second", value: num(w.getUTCSeconds(), pad) };
        case "p":
          return { type: "dayPeriod", value: d.ampm[hour < 12 ? 0 : 1]! };
        default:
          return { type: "timeZoneName", value: min === 0 ? "UTC" : `GMT${off ? zoneOf(off).replace(/([+-])0/, "$1").replace(":00", "") : ""}` };
      }
    };
    return pattern.split(/(%[a-zA-Z])/).filter(Boolean).map((x) => (/^%[a-z]$/i.test(x) ? token(x[1]!) : { type: "literal", value: x }));
  };
  return {
    format: (at?: unknown) => parts(at).map((p) => p.value).join(""),
    formatToParts: parts,
    resolvedOptions: () => ({ ...o, locale, calendar: "gregory", numberingSystem: "latn", timeZone: min === null ? deviceZone() : min ? zoneOf(min) : "UTC", ...(o["hour"] ? { hour12: h12, hourCycle: h12 ? "h12" : "h23" } : {}) }),
  };
}

/** `v` as a whole number and how many of its digits are decimals (negative: zeros to add), as it is written: 0.4 is 4 and 1. */
function digits(v: number | bigint): [bigint, number] {
  const [m, e = "0"] = `${v}`.split("e");
  const [i, f = ""] = m!.split(".");
  return [BigInt(i! + f), f.length - Number(e)];
}

/** `Intl.NumberFormat`. */
function numberFormat(locales?: unknown, options: Options = {}) {
  const [locale, tag] = pick(locales);
  const d = data(tag);
  const { style = "decimal", currency, currencyDisplay = "symbol", useGrouping = "auto", minimumIntegerDigits = 1 } = options;
  if (!/^(decimal|percent|currency)$/.test(style)) no(`the number style ${style}`);
  for (const [name, only] of Object.entries({ notation: "standard", signDisplay: "auto", currencySign: "standard", roundingMode: "halfExpand", roundingIncrement: 1, roundingPriority: "auto", trailingZeroDisplay: "auto" }))
    if ((options[name] ?? only) !== only) no(`${name} ${options[name]}`);
  if (currencyDisplay === "name") no("currencyDisplay name");
  if (style === "currency" && !/^[a-z]{3}$/i.test(`${currency}`)) throw new TypeError("Currency code is required with currency style.");
  const code = `${currency}`.toUpperCase();
  const usual = style === "currency" ? (DECIMALS[code] ?? 2) : 0;
  const { minimumFractionDigits: lo, maximumFractionDigits: hi, minimumSignificantDigits: sigLo, maximumSignificantDigits: sigHi = sigLo && 21 } = options;
  const least = lo ?? Math.min(usual, hi ?? usual);
  const most = hi ?? Math.max(style === "decimal" ? 3 : usual, least);
  if (!(least >= 0 && least <= most && most <= 100) || (sigHi && !((sigLo ?? 1) >= 1 && (sigLo ?? 1) <= sigHi && sigHi <= 21))) throw new RangeError("the number of digits is out of range");
  const [group, point, minus, percent, plus, minusShape, nanName] = d.number;
  // the digits a whole number needs before its first separator: 4, or 5 in some languages
  const least4 = !useGrouping || useGrouping === "false" ? Infinity : useGrouping === "min2" ? 5 : useGrouping === "auto" ? 3 + Number(d.facts[2]) : 4;

  const parts = (value?: unknown): Part[] => {
    const v = typeof value === "bigint" ? value : Number(value);
    const neg = v < 0 || Object.is(v, -0);
    let out: Part[];
    if (typeof v === "number" && !Number.isFinite(v)) out = [Number.isNaN(v) ? { type: "nan", value: nanName! } : { type: "infinity", value: "∞" }];
    else {
      let [n, scale] = digits(v);
      if (n < 0n) n = -n;
      if (style === "percent") scale -= 2;
      const whole = () => `${n}`.length - scale;
      const to = sigHi ? sigHi - (n ? whole() : 1) : most;
      if (scale > to) [n, scale] = [(n / 10n ** BigInt(scale - to - 1) + 5n) / 10n, to];
      if (scale < 0) [n, scale] = [n * 10n ** BigInt(-scale), 0];
      const s = `${n}`.padStart(scale + 1, "0");
      const int = s.slice(0, s.length - scale).padStart(minimumIntegerDigits, "0");
      const f = s.slice(s.length - scale).replace(/0+$/, "").padEnd(sigHi ? (sigLo ?? 1) - (n ? whole() : 1) : least, "0");
      out = (int.length >= least4 ? int.replace(/\B(?=(\d{3})+$)/g, ",").split(",") : [int]).flatMap((x, j) => [...(j ? [{ type: "group", value: group! }] : []), { type: "integer", value: x }]);
      if (f && scale + f.length) out.push({ type: "decimal", value: point! }, { type: "fraction", value: f });
    }
    const shape = style === "currency" ? (neg ? minusShape! : plus!) : `${neg ? minus : ""}${style === "percent" ? percent : "#"}`;
    const at = CURRENCIES.indexOf(code);
    const symbol = (currencyDisplay === "code" ? "" : currencyDisplay === "narrowSymbol" ? d.narrow[at] || NARROW[at] : d.symbols[at]) || code;
    return shape
      // (a space between a letter and a digit, as in CHF 5)
      .replace(/¤(?=#)/, /[a-z]$/i.test(symbol) && out[0]!.type === "integer" ? "¤\u00a0" : "¤")
      .split(/([#¤\u2212-])/)
      .filter(Boolean)
      .flatMap((x): Part[] => (x === "#" ? out : [{ type: x === "¤" ? "currency" : /^[\u2212-]$/.test(x) ? "minusSign" : x.includes("%") ? "percentSign" : "literal", value: x === "¤" ? symbol : x }]));
  };
  return {
    format: (v?: unknown) => parts(v).map((p) => p.value).join(""),
    formatToParts: parts,
    resolvedOptions: () => ({ ...options, locale, numberingSystem: "latn", style, notation: "standard", signDisplay: "auto", useGrouping, minimumIntegerDigits, minimumFractionDigits: least, maximumFractionDigits: most }),
  };
}

const supportedLocalesOf = (locales?: unknown) => [locales ?? []].flat().filter((t) => near(`${t}`));
/** A constructor that works with and without `new`. */
const ctor = (name: string, make: (l?: unknown, o?: Options) => object) => {
  const F: any = function (l?: unknown, o?: Options) {
    return Object.assign(Object.create(F.prototype), make(l, o), { formatRange: unsupported(`Intl.${name}.formatRange`) });
  };
  return Object.assign(F, { supportedLocalesOf });
};
const members: Record<string, unknown> = { DateTimeFormat: ctor("DateTimeFormat", (l, o) => dateFormat(l, o)), NumberFormat: ctor("NumberFormat", numberFormat) };
/** `Intl`: what it has, and ENOTSUP for another of its members (named in capitals, as ECMA-402's are). */
export const intl = new Proxy(members, { get: (m, name) => m[name as string] ?? (/^[A-Z]/.test(String(name)) ? unsupported(`Intl.${String(name)}`) : undefined) });

/** The `toLocale…String` methods of dates and numbers. */
export const dateMethods = {
  toLocaleString: (d: Date, l?: unknown, o?: Options) => dateFormat(l, o, undefined, [...DATE.slice(1), ...TIME]).format(d),
  toLocaleDateString: (d: Date, l?: unknown, o?: Options) => dateFormat(l, o, DATE).format(d),
  toLocaleTimeString: (d: Date, l?: unknown, o?: Options) => dateFormat(l, o, TIME, TIME).format(d),
};
export const numberString = (n: unknown, l?: unknown, o?: Options) => numberFormat(l, o).format(n);
