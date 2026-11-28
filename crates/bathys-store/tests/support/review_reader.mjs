// SPDX-License-Identifier: GPL-2.0-or-later
// Differential-test helper for crates/bathys-store/tests/archive.rs: reads .bpk files with
// tools/review's own loader (compiled from tools/review/src by the test into a scratch dir) and
// prints, per file, the archive-level problems the review reports and the files it saw.
//
//   node review_reader.mjs <compiled tools/review dir> <file.bpk>...

import crypto from "node:crypto";
import path from "node:path";
import { pathToFileURL } from "node:url";

const [jsDir, ...files] = process.argv.slice(2);
const load = (m) => import(pathToFileURL(path.join(jsDir, "src", m)).href);
const { loadPackage } = await load("pkg.js");
const { checkPackage } = await load("check.js");

// Findings that mean "the store refuses this archive" (pkg.ts, plus check.ts's 20 MiB assets rule).
const ARCHIVE_RULES = new Set([
  "package.corrupt",
  "package.ambiguous-archive",
  "package.too-large",
  "package.bad-path",
  "package.special-entry",
  "package.duplicate-entry",
  "package.too-many-entries",
  "size.assets",
]);

const out = [];
for (const file of files) {
  const pkg = await loadPackage(file);
  const problems = pkg.problems.filter((p) => ARCHIVE_RULES.has(p.rule) && p.severity === "high").map((p) => `${p.rule}: ${p.message}`);
  let checkError = null;
  try {
    const { report } = checkPackage(pkg, null, { schemaPath: null });
    for (const f of report.findings) if (f.rule === "size.assets" && f.severity === "high") problems.push(`${f.rule}: ${f.message}`);
  } catch (e) {
    checkError = String(e).slice(0, 200);
  }
  const seen = {};
  for (const [p, d] of pkg.files) seen[p] = crypto.createHash("sha256").update(d).digest("hex");
  out.push({ file: path.basename(file), problems: [...new Set(problems)], files: seen, checkError });
}
process.stdout.write(JSON.stringify(out));
