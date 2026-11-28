// SPDX-License-Identifier: GPL-2.0-or-later
// Small SemVer 2.0 parser and range matcher for manifest `version` and `api` (§3.2). Ranges follow
// the grammar of the Rust `semver` crate that bathys-proto uses (and schemas/manifest.schema.json
// approximates): comma-separated comparators, each `[op] version` where op is = > >= < <= ~ ^ and a
// missing op means ^; versions may be partial or use * / x wildcards. npm-only forms (`||`, hyphen
// ranges, space-separated comparators, a leading `v`) are not valid manifest ranges.

export interface SemVer {
  major: number;
  minor: number;
  patch: number;
  prerelease: string[];
}

const NUM = "0|[1-9]\\d*";
const PRE_ID = `(?:${NUM}|\\d*[a-zA-Z-][0-9a-zA-Z-]*)`;
const SEMVER_RE = new RegExp(
  `^(${NUM})\\.(${NUM})\\.(${NUM})(?:-(${PRE_ID}(?:\\.${PRE_ID})*))?(?:\\+([0-9a-zA-Z-]+(?:\\.[0-9a-zA-Z-]+)*))?$`,
);

export function parseSemver(s: string): SemVer | null {
  const m = SEMVER_RE.exec(s);
  if (!m) return null;
  return { major: +m[1]!, minor: +m[2]!, patch: +m[3]!, prerelease: m[4] ? m[4].split(".") : [] };
}

export function compareSemver(a: SemVer, b: SemVer): number {
  for (const k of ["major", "minor", "patch"] as const) if (a[k] !== b[k]) return a[k] < b[k] ? -1 : 1;
  if (!a.prerelease.length && !b.prerelease.length) return 0;
  if (!a.prerelease.length) return 1;
  if (!b.prerelease.length) return -1;
  for (let i = 0; i < Math.max(a.prerelease.length, b.prerelease.length); i++) {
    const x = a.prerelease[i], y = b.prerelease[i];
    if (x === undefined) return -1;
    if (y === undefined) return 1;
    if (x === y) continue;
    const xn = /^\d+$/.test(x), yn = /^\d+$/.test(y);
    if (xn && yn) return +x < +y ? -1 : 1;
    if (xn) return -1;
    if (yn) return 1;
    return x < y ? -1 : 1;
  }
  return 0;
}

type Cmp = { op: "<" | "<=" | ">" | ">=" | "="; v: SemVer };

/** Partial version like "1", "1.2", "1.x", "*" -> [major, minor, patch] with null for wildcards. */
function partial(s: string): [number | null, number | null, number | null, string[]] | null {
  const t = s.trim();
  if (t === "*" || t.toLowerCase() === "x") return [null, null, null, []];
  const m = /^(0|[1-9]\d*|[xX*])(?:\.(0|[1-9]\d*|[xX*]))?(?:\.(0|[1-9]\d*|[xX*]))?(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/.exec(t);
  if (!m) return null;
  const n = (x: string | undefined) => (x === undefined || /^[xX*]$/.test(x) ? null : +x);
  const maj = n(m[1]), min = n(m[2]), pat = n(m[3]);
  if (maj === null && (min !== null || pat !== null)) return null;
  if (min === null && pat !== null) return null;
  return [maj, min, pat, m[4] ? m[4].split(".") : []];
}

const v = (a: number, b: number, c: number, pre: string[] = []): SemVer => ({ major: a, minor: b, patch: c, prerelease: pre });

function expand(token: string): Cmp[] | null {
  const opm = /^(<=|>=|<|>|=|\^|~>|~)?\s*(.*)$/.exec(token.trim());
  if (!opm) return null;
  const op = opm[1] ?? "";
  const p = partial(opm[2]!);
  if (!p) return null;
  const [maj, min, pat, pre] = p;
  if (maj === null) return op === "<" || op === ">" ? [{ op: "<", v: v(0, 0, 0) }] : [];
  const lo = v(maj, min ?? 0, pat ?? 0, pre);
  switch (op) {
    case "^":
      if (maj > 0 || min === null) return [{ op: ">=", v: lo }, { op: "<", v: v(maj + 1, 0, 0, ["0"]) }];
      if (min > 0 || pat === null) return [{ op: ">=", v: lo }, { op: "<", v: v(0, min + 1, 0, ["0"]) }];
      return [{ op: ">=", v: lo }, { op: "<", v: v(0, 0, pat + 1, ["0"]) }];
    case "~":
    case "~>":
      if (min === null) return [{ op: ">=", v: lo }, { op: "<", v: v(maj + 1, 0, 0, ["0"]) }];
      return [{ op: ">=", v: lo }, { op: "<", v: v(maj, min + 1, 0, ["0"]) }];
    case ">":
      if (min === null) return [{ op: ">=", v: v(maj + 1, 0, 0) }];
      if (pat === null) return [{ op: ">=", v: v(maj, min + 1, 0) }];
      return [{ op: ">", v: lo }];
    case "<":
      return [{ op: "<", v: v(maj, min ?? 0, pat ?? 0, pre.length ? pre : min === null || pat === null ? ["0"] : []) }];
    case ">=":
      return [{ op: ">=", v: lo }];
    case "<=":
      if (min === null) return [{ op: "<", v: v(maj + 1, 0, 0, ["0"]) }];
      if (pat === null) return [{ op: "<", v: v(maj, min + 1, 0, ["0"]) }];
      return [{ op: "<=", v: lo }];
    default:
      if (min === null) return [{ op: ">=", v: lo }, { op: "<", v: v(maj + 1, 0, 0, ["0"]) }];
      if (pat === null) return [{ op: ">=", v: lo }, { op: "<", v: v(maj, min + 1, 0, ["0"]) }];
      return [{ op: "=", v: lo }];
  }
}

/** Parse a manifest `api` range (Rust semver crate grammar, see above). Returns null if invalid. */
export function parseRange(range: string): Cmp[][] | null {
  if (range.length > 64 || range.trim() === "") return null;
  const set: Cmp[] = [];
  for (const raw of range.split(",")) {
    const m = /^\s*(=|>=|<=|>|<|~|\^)?\s*([0-9xX*][0-9A-Za-z.+*-]*)\s*$/.exec(raw);
    if (!m) return null;
    const c = expand((m[1] ?? "^") + m[2]!);
    if (!c) return null;
    set.push(...c);
  }
  return [set];
}

export function satisfies(version: string, range: string): boolean {
  const ver = parseSemver(version);
  const r = parseRange(range);
  if (!ver || !r) return false;
  return r.some((set) =>
    set.every(({ op, v: b }) => {
      const c = compareSemver(ver, b);
      return op === "<" ? c < 0 : op === "<=" ? c <= 0 : op === ">" ? c > 0 : op === ">=" ? c >= 0 : c === 0;
    }),
  );
}
