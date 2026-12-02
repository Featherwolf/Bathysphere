// SPDX-License-Identifier: MIT
/**
 * Steam launch options: the host's parser and rewriter for `steam.apps.launchOptions.*` (§5.3),
 * ported from `bathys_proto::launch_options` and tested against
 * `schemas/fixtures/launch-options/cases.json`.
 *
 * With `%command%` the text is split into POSIX shell words (quotes kept as written); exactly one
 * word equals `%command%`. Before it, `NAME=value` words are variables and others wrapper words;
 * an unquoted operator before it is unparsed. Arguments run up to the first unquoted control
 * operator, a digit-only word glued to `<`/`>`, or a `#` starting a word; that and everything
 * after it is the tail, kept verbatim. Without `%command%` the text is split the way Steam splits
 * game arguments. Variable `values` patterns are Rust `regex` syntax in hostd; here they are
 * compiled as JavaScript regular expressions (`^(?:` + values + `)$`, flag `u`), which agree on
 * the anchored character-class patterns the manifest rules and tools/review allow.
 */
import { BrokerError } from "./errors.js";
import { isLaunchValue } from "./rules.js";
import { PROTO_TABLES } from "./tables.js";
import { protoPatternMatches } from "./proto-wasm.js";

export const COMMAND = "%command%";

export type LaunchWarning = "unparsed" | "wrapper" | "tail" | "fromFile";

type HeadWord = { kind: "var"; raw: string; name: string; value: string } | { kind: "wrapper"; raw: string };

interface ArgWord {
  raw: string;
  value: string;
}

export interface Parsed {
  hasCommand: boolean;
  head: HeadWord[];
  args: ArgWord[];
  tail: string | undefined;
  tailGlued: boolean;
}

export interface LaunchOptionsDecl {
  vars?: Array<{ name: string; values: string }>;
  args?: Array<{ value: string }>;
}

class Unparsed extends Error {
  constructor() {
    super("the launch options cannot be parsed (unclosed quote, a misplaced %command% or an operator before it)");
  }
}

const isOp = (c: string): boolean => ";&|()<>\n\r".includes(c);
const isName = (s: string): boolean => /^[A-Za-z_][A-Za-z0-9_]*$/.test(s);

/** Scan one POSIX shell word starting at char index `i`. Returns [end, value]. */
function shellWord(chars: string[], start: number): [number, string] {
  let i = start;
  let value = "";
  while (i < chars.length) {
    const c = chars[i]!;
    if (c === " " || c === "\t" || isOp(c)) break;
    if (c === "'") {
      let close = -1;
      for (let j = i + 1; j < chars.length; j++) {
        if (chars[j] === "'") {
          close = j;
          break;
        }
      }
      if (close < 0) throw new Unparsed();
      value += chars.slice(i + 1, close).join("");
      i = close + 1;
    } else if (c === '"') {
      i++;
      for (;;) {
        const x = chars[i];
        if (x === undefined) throw new Unparsed();
        if (x === '"') break;
        const next = chars[i + 1];
        if (x === "\\" && next !== undefined && "$`\"\\".includes(next)) {
          value += next;
          i += 2;
        } else if (x === "\\" && next === "\n") {
          i += 2;
        } else {
          value += x;
          i++;
        }
      }
      i++;
    } else if (c === "\\") {
      const next = chars[i + 1];
      if (next === undefined) throw new Unparsed();
      if (next !== "\n") value += next;
      i += 2;
    } else {
      value += c;
      i++;
    }
  }
  return [i, value];
}

function count(hay: string, needle: string): number {
  let n = 0;
  let at = hay.indexOf(needle);
  while (at >= 0) {
    n++;
    at = hay.indexOf(needle, at + needle.length);
  }
  return n;
}

function parseShell(text: string): Parsed {
  if (count(text, COMMAND) !== 1) throw new Unparsed();
  const chars = [...text];
  const joined = (a: number, b: number): string => chars.slice(a, b).join("");
  const head: HeadWord[] = [];
  const args: ArgWord[] = [];
  let tail: string | undefined;
  let tailGlued = false;
  let seenCommand = false;
  let i = 0;
  while (i < chars.length) {
    const c = chars[i]!;
    if (c === " " || c === "\t") {
      i++;
      continue;
    }
    const opHere = isOp(c) || c === "#";
    if (!opHere) {
      const [end, value] = shellWord(chars, i);
      const raw = joined(i, end);
      const after = chars[end];
      const ioNumber = /^[0-9]+$/.test(raw) && (after === "<" || after === ">");
      if (!ioNumber) {
        if (!seenCommand) {
          if (raw === COMMAND) seenCommand = true;
          else {
            const eq = raw.indexOf("=");
            const name = eq >= 0 ? raw.slice(0, eq) : "";
            if (eq >= 0 && isName(name)) head.push({ kind: "var", raw, name, value: value.slice(name.length + 1) });
            else head.push({ kind: "wrapper", raw });
          }
        } else {
          args.push({ raw, value });
        }
        i = end;
        continue;
      }
    }
    if (!seenCommand) throw new Unparsed();
    tail = joined(i, chars.length);
    const before = joined(0, i);
    tailGlued = before.length > 0 && !/\s/u.test(before[before.length - 1]!);
    // Quotes in the tail must still balance.
    let j = i;
    while (j < chars.length) {
      const x = chars[j]!;
      if (x === " " || x === "\t" || isOp(x)) {
        j++;
        continue;
      }
      j = shellWord(chars, j)[0];
    }
    break;
  }
  if (!seenCommand) throw new Unparsed();
  return { hasCommand: true, head, args, tail, tailGlued };
}

function parseSteam(text: string): Parsed {
  const args: ArgWord[] = [];
  let raw = "";
  let value = "";
  let inWord = false;
  const chars = [...text];
  for (let i = 0; i < chars.length; i++) {
    const c = chars[i]!;
    if (c === " " || c === "\t" || c === "\r" || c === "\n") {
      if (inWord) {
        args.push({ raw, value });
        raw = "";
        value = "";
        inWord = false;
      }
    } else if (c === "'" || c === '"') {
      inWord = true;
      raw += c;
      for (;;) {
        i++;
        const x = chars[i];
        if (x === undefined) throw new Unparsed();
        raw += x;
        if (x === c) break;
        value += x;
      }
    } else {
      inWord = true;
      raw += c;
      value += c;
    }
  }
  if (inWord) args.push({ raw, value });
  return { hasCommand: false, head: [], args, tail: undefined, tailGlued: false };
}

/** Parse a launch-options string; throws for unparsed text. */
export function parse(text: string): Parsed {
  return text.includes(COMMAND) ? parseShell(text) : parseSteam(text);
}

function warnings(p: Parsed): LaunchWarning[] {
  const w: LaunchWarning[] = [];
  if (p.head.some((h) => h.kind === "wrapper")) w.push("wrapper");
  if (p.tail !== undefined) w.push("tail");
  return w;
}

function varValue(p: Parsed, name: string): string | undefined {
  for (let i = p.head.length - 1; i >= 0; i--) {
    const h = p.head[i]!;
    if (h.kind === "var" && h.name === name) return h.value;
  }
  return undefined;
}

export interface LaunchOptionsInfo {
  text: string;
  managed: { vars: Record<string, string>; args: string[] };
  warnings: LaunchWarning[];
}

/** The `steam.apps.launchOptions.get` result for `text`. */
export function getLaunchOptions(text: string, decl: LaunchOptionsDecl, fromFile: boolean): LaunchOptionsInfo {
  let managed: LaunchOptionsInfo["managed"] = { vars: {}, args: [] };
  let w: LaunchWarning[];
  try {
    const p = parse(text);
    const vars: Record<string, string> = {};
    for (const v of [...(decl.vars ?? [])].sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0))) {
      const value = varValue(p, v.name);
      if (value !== undefined) vars[v.name] = value;
    }
    const args: string[] = [];
    for (const a of p.args) {
      if ((decl.args ?? []).some((d) => d.value === a.value) && !args.includes(a.value)) args.push(a.value);
    }
    managed = { vars, args };
    w = warnings(p);
  } catch (e) {
    if (!(e instanceof Unparsed)) throw e;
    w = ["unparsed"];
  }
  if (fromFile) w.push("fromFile");
  return { text, managed, warnings: w };
}

/** Re-quote a game argument as one shell word. */
export function quoteArg(value: string): string {
  return /^[A-Za-z0-9_./=:,+@%^-]+$/.test(value) ? value : `'${value.replace(/'/g, "'\\''")}'`;
}

const ALLOWLIST = PROTO_TABLES.launchVars as Record<string, { reason: string; values?: string }>;

function compileValues(values: string): RegExp | undefined {
  if (values.length > 256 || !/^[\x20-\x7e]*$/.test(values) || !values.startsWith("^") || !values.endsWith("$") || values.length < 2) {
    return undefined;
  }
  try {
    return new RegExp(`^(?:${values})$`, "u");
  } catch {
    return undefined;
  }
}

/**
 * May hostd write `value` for `name`? It must match the manifest's `values`, the allowlist
 * entry's `values` (if any) and the §3.2 character set. Patterns that do not compile refuse
 * every value (fail closed).
 */
export function valueAllowed(name: string, manifestValues: string, value: string, allowlist = ALLOWLIST): boolean {
  const entry = allowlist[name];
  if (!entry || !isLaunchValue(value)) return false;
  // bathys-proto's Rust regex decides when its wasm is around; JavaScript's RegExp is the fallback.
  const matches = (p: string): boolean => {
    const proto = protoPatternMatches(p, value);
    return proto === undefined ? (compileValues(p)?.test(value) ?? false) : proto === true;
  };
  return matches(manifestValues) && (entry.values === undefined || matches(entry.values));
}

/** Variables in name order, like hostd's BTreeMap. */
function sortedEntries<T>(o: Record<string, T>): Array<[string, T]> {
  return Object.entries(o).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
}

/**
 * Apply a `steam.apps.launchOptions.set` to `text` (§5.3). Unparsed text, a value that fails its
 * patterns, an argument in both `add` and `remove` or a result over 4,096 bytes → `EINVAL`; an
 * undeclared variable or argument → `EPERM`.
 */
export function applyLaunchOptions(
  text: string,
  decl: LaunchOptionsDecl,
  vars: Record<string, string | null>,
  argsChange: { add?: string[]; remove?: string[] },
  allowlist = ALLOWLIST,
): string {
  let p: Parsed;
  try {
    p = parse(text);
  } catch (e) {
    if (e instanceof Unparsed) throw new BrokerError("EINVAL", e.message);
    throw e;
  }
  const add = argsChange.add ?? [];
  const remove = argsChange.remove ?? [];
  const declVar = (n: string) => (decl.vars ?? []).find((v) => v.name === n);
  const declArg = (a: string) => (decl.args ?? []).some((d) => d.value === a);
  const entries = sortedEntries(vars);
  for (const [name] of entries) {
    if (!declVar(name)) throw new BrokerError("EPERM", `variable \`${name}\` is not declared in launchOptions`);
  }
  for (const a of [...add, ...remove]) {
    if (!declArg(a)) throw new BrokerError("EPERM", `argument \`${a}\` is not declared in launchOptions`);
  }
  for (const [name, value] of entries) {
    const d = declVar(name);
    if (value !== null && d && !valueAllowed(name, d.values, value, allowlist)) {
      throw new BrokerError("EINVAL", `value for \`${name}\` does not match its patterns`);
    }
  }
  const both = add.find((a) => remove.includes(a));
  if (both !== undefined) throw new BrokerError("EINVAL", `argument \`${both}\` is both added and removed`);

  let head: HeadWord[] = [...p.head];
  const newVars: HeadWord[] = [];
  for (const [name, value] of entries) {
    const at: number[] = [];
    head.forEach((h, i) => {
      if (h.kind === "var" && h.name === name) at.push(i);
    });
    if (value === null) {
      head = head.filter((h) => !(h.kind === "var" && h.name === name));
    } else {
      const word: HeadWord = { kind: "var", raw: `${name}=${value}`, name, value };
      const last = at[at.length - 1];
      if (last !== undefined) {
        head[last] = word;
        head = head.filter((_, i) => !at.includes(i) || i === last);
      } else newVars.push(word);
    }
  }
  head = [...newVars, ...head];

  let argWords = p.args.filter((a) => !remove.includes(a.value));
  for (const a of add) {
    if (!argWords.some((w) => w.value === a)) argWords = [...argWords, { raw: a, value: a }];
  }

  const headRaw = head.map((h) => h.raw);
  const oldHeadRaw = p.head.map((h) => h.raw);
  const argsRaw = argWords.map((a) => a.raw);
  const oldArgsRaw = p.args.map((a) => a.raw);
  const same = (x: string[], y: string[]) => x.length === y.length && x.every((v, i) => v === y[i]);
  if (same(headRaw, oldHeadRaw) && same(argsRaw, oldArgsRaw)) return text;

  const words = [...headRaw];
  if (p.hasCommand) {
    words.push(COMMAND, ...argsRaw);
    if (p.tail !== undefined) {
      if (p.tailGlued && words.length > 0) words[words.length - 1] += p.tail;
      else words.push(p.tail);
    }
  } else if (words.length > 0) {
    words.push(COMMAND, ...argWords.map((a) => quoteArg(a.value)));
  } else {
    words.push(...argsRaw);
  }
  const out = words.join(" ");
  if (Buffer.byteLength(out, "utf8") > 4096) throw new BrokerError("EINVAL", "the launch options would be longer than 4096 bytes");
  let reparsed: Parsed | undefined;
  try {
    reparsed = parse(out);
  } catch {
    reparsed = undefined;
  }
  if (reparsed === undefined || (!reparsed.hasCommand && out !== "" && head.length > 0)) {
    throw new BrokerError("EINVAL", "an argument would read as `%command%`; fix the launch options first");
  }
  return out;
}
