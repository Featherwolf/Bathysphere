#!/usr/bin/env node
// SPDX-License-Identifier: GPL-2.0-or-later
//
// schema-agreement.mjs <bathysphere checkout>
//
// Runs every case in tests/submission-cases.json through ci/validate-submission.mjs and through
// schemas/submission.schema.json (Ajv, draft 2020-12, from the Bathysphere checkout's
// node_modules, where tools/review installs it), and fails when either disagrees with the case's
// expected verdict. Cases the schema cannot see (duplicate keys, the file name) say so with
// `schemaValid`.

import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { validateSubmission } from "../ci/validate-submission.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const bathysphere = process.argv[2];
if (!bathysphere) { process.stderr.write("usage: schema-agreement.mjs <bathysphere checkout>\n"); process.exit(2); }
const require = createRequire(path.join(path.resolve(bathysphere), "tools/review/package.json"));
const Ajv2020 = require("ajv/dist/2020").default;
const ajv = new Ajv2020({ strict: true, allErrors: true });
const schema = JSON.parse(fs.readFileSync(path.join(here, "../schemas/submission.schema.json"), "utf8"));
const validate = ajv.compile(schema);
const { cases } = JSON.parse(fs.readFileSync(path.join(here, "submission-cases.json"), "utf8"));

let failed = 0;
for (const c of cases) {
  const v = validateSubmission(Buffer.from(c.text, "utf8"), c.path);
  const validatorOk = v.errors.length === 0;
  let schemaOk;
  try { schemaOk = validate(JSON.parse(c.text)); } catch { schemaOk = false; }
  const wantSchema = c.schemaValid ?? c.valid;
  const ok = validatorOk === c.valid && schemaOk === wantSchema;
  if (!ok) {
    failed++;
    process.stderr.write(`FAIL ${c.name}: validator ${validatorOk} (want ${c.valid}), schema ${schemaOk} (want ${wantSchema})` +
      `${v.errors.length ? `; validator: ${v.errors.join("; ")}` : ""}${validate.errors ? `; schema: ${ajv.errorsText(validate.errors)}` : ""}\n`);
  }
}
process.stdout.write(`submission cases: ${cases.length - failed} of ${cases.length} agree\n`);
process.exit(failed ? 1 : 0);
