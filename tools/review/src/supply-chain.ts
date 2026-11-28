// SPDX-License-Identifier: GPL-2.0-or-later
// Build-machine supply chain (SPEC §9.3: CI runs `npm ci` and the build on the store's machine).
// Only relevant when the reviewed directory is a source checkout with package.json; a .bpk has none.

import type { LoadedPackage, RawFinding } from "./types.js";

const POPULAR_NPM = [
  "react", "react-dom", "lodash", "axios", "moment", "dayjs", "date-fns", "uuid", "classnames", "clsx", "zustand", "redux",
  "immer", "zod", "yup", "i18next", "tslib", "typescript", "rollup", "esbuild", "vite", "webpack", "chalk", "debug", "express",
  "node-fetch", "cross-fetch", "ky", "qs", "query-string", "marked", "dompurify", "sanitize-html", "chart.js", "d3", "preact",
  "colord", "tinycolor2", "fuse.js", "lru-cache", "p-limit", "p-queue", "nanoid", "semver", "lz-string", "pako", "fflate",
  "crypto-js", "eventemitter3", "mitt", "rxjs", "luxon", "numeral", "pretty-bytes", "ms", "eslint", "prettier", "vitest", "jest",
  "@bathysphere/sdk", "@bathysphere/plugin-cli", "@bathysphere/fake-host", "@types/node",
];
const LIFECYCLE = ["preinstall", "install", "postinstall", "prepare", "prepublish", "prepublishOnly", "prepack", "postpack", "preprepare", "postprepare"];

function lev(a: string, b: string): number {
  const m: number[][] = Array.from({ length: a.length + 1 }, (_, i) => [i, ...Array<number>(b.length).fill(0)]);
  for (let j = 1; j <= b.length; j++) m[0]![j] = j;
  for (let i = 1; i <= a.length; i++) for (let j = 1; j <= b.length; j++) {
    m[i]![j] = Math.min(m[i - 1]![j]! + 1, m[i]![j - 1]! + 1, m[i - 1]![j - 1]! + (a[i - 1] === b[j - 1] ? 0 : 1));
  }
  return m[a.length]![b.length]!;
}

export function checkBuildManifest(pkg: LoadedPackage): RawFinding[] {
  const out: RawFinding[] = [];
  const buf = pkg.files.get("package.json");
  if (!buf) return out;
  const text = buf.toString("utf8");
  const lines = text.split("\n");
  const lineOf = (s: string) => Math.max(1, lines.findIndex((l) => l.includes(s)) + 1);
  const add = (severity: RawFinding["severity"], rule: string, line: number, message: string, evidence: string) =>
    out.push({ rule, severity, category: "supply-chain", file: "package.json", line, message, evidence: evidence.slice(0, 200) });
  let pj: { scripts?: Record<string, unknown>; dependencies?: Record<string, unknown>; devDependencies?: Record<string, unknown>; optionalDependencies?: Record<string, unknown> };
  try {
    pj = JSON.parse(text) as typeof pj;
  } catch (e) {
    add("medium", "supply.package-json-invalid", 1, `package.json is not valid JSON: ${(e as Error).message}`, "");
    return out;
  }
  for (const k of LIFECYCLE) {
    const v = pj.scripts?.[k];
    if (v !== undefined) add("critical", "supply.lifecycle-script", lineOf(`"${k}"`), `npm lifecycle script "${k}" runs on the store's build machine during npm ci`, String(v));
  }
  for (const [k, v] of Object.entries(pj.scripts ?? {})) {
    if (/\b(curl|wget|nc|ncat)\b|node\s+-e|bash\s+-c|\|\s*(ba)?sh\b|base64\s+-d|eval\s|https?:\/\//.test(String(v))) {
      add("high", "supply.script-downloads", lineOf(`"${k}"`), `build script "${k}" downloads or evaluates code`, String(v));
    }
  }
  const deps: [string, unknown, string][] = [];
  for (const [field, obj] of [["dependencies", pj.dependencies], ["devDependencies", pj.devDependencies], ["optionalDependencies", pj.optionalDependencies]] as const) {
    for (const [n, v] of Object.entries(obj ?? {})) deps.push([n, v, field]);
  }
  for (const [name, ver] of deps) {
    const spec = String(ver);
    const line = lineOf(`"${name}"`);
    if (/^(git\+|git:|github:|gitlab:|bitbucket:|https?:|file:|link:|\.{0,2}\/)/.test(spec) || /^[\w-]+\/[\w.-]+(#.*)?$/.test(spec)) {
      add("high", "supply.non-registry-dep", line, `dependency "${name}" comes from ${spec} instead of the npm registry (not pinned by the lockfile's integrity check)`, `${name}@${spec}`);
      continue;
    }
    if (POPULAR_NPM.includes(name)) continue;
    const bare = name.replace(/^@[^/]+\//, "");
    const near = POPULAR_NPM.find((p) => {
      const pb = p.replace(/^@[^/]+\//, "");
      const d = lev(name, p);
      return (d > 0 && d <= 2 && p.length >= 5) || (bare === pb && name !== p) || (name.replace(/[-_.]/g, "") === p.replace(/[-_.]/g, "") && name !== p);
    });
    if (near) add("high", "supply.typosquat", line, `dependency "${name}" looks like a typosquat of "${near}"`, `${name}@${spec}`);
    else add("info", "supply.uncommon-dep", line, `dependency "${name}": check it on the registry (age, maintainers, install scripts)`, `${name}@${spec}`);
  }
  const lock = pkg.files.get("package-lock.json");
  if (lock) {
    try {
      const lj = JSON.parse(lock.toString("utf8")) as { packages?: Record<string, { resolved?: string; hasInstallScript?: boolean }> };
      for (const [p, info] of Object.entries(lj.packages ?? {})) {
        if (info.resolved && !/^https:\/\/registry\.npmjs\.org\//.test(info.resolved)) {
          out.push({ rule: "supply.lock-foreign-registry", severity: "high", category: "supply-chain", file: "package-lock.json", line: 0, message: `${p || "(root)"} resolves outside registry.npmjs.org`, evidence: info.resolved.slice(0, 200) });
        }
        if (info.hasInstallScript && p) {
          out.push({ rule: "supply.lock-install-script", severity: "medium", category: "supply-chain", file: "package-lock.json", line: 0, message: `${p} has an install script that runs during npm ci on the build machine`, evidence: p });
        }
      }
    } catch {
      out.push({ rule: "supply.lock-invalid", severity: "low", category: "supply-chain", file: "package-lock.json", line: 0, message: "package-lock.json is not valid JSON", evidence: "" });
    }
  } else if (deps.length) {
    add("low", "supply.no-lockfile", 1, "no package-lock.json: the build cannot use npm ci with pinned integrity hashes", "");
  }
  return out;
}
