// SPDX-License-Identifier: MIT
/**
 * `schemas/manifest.schema.json` (draft 2020-12) through Ajv. The schema mirrors bathys-proto and
 * is never stricter than it (schemas/README.md); the rules it cannot express are bathys-proto's
 * (`x-rust-only`), which `proto.ts` runs.
 */
import { existsSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

export interface SchemaError {
  pointer: string;
  message: string;
  keyword: string;
}

type Validator = ((v: unknown) => boolean) & { errors?: { instancePath: string; message?: string; keyword: string }[] | null };

/** `BATHYS_MANIFEST_SCHEMA`, the copy in `dist/schemas/`, or the repository's `schemas/`. */
export function manifestSchemaPath(env: NodeJS.ProcessEnv = process.env): string | undefined {
  if (env.BATHYS_MANIFEST_SCHEMA) return env.BATHYS_MANIFEST_SCHEMA;
  const here = dirname(fileURLToPath(import.meta.url));
  const candidates = [join(here, "schemas", "manifest.schema.json"), join(here, "..", "dist", "schemas", "manifest.schema.json")];
  let dir = here;
  for (let k = 0; k < 6; k++) {
    candidates.push(join(dir, "schemas", "manifest.schema.json"));
    dir = dirname(dir);
  }
  return candidates.find((p) => existsSync(p));
}

let cached: { path: string; validate: Validator } | undefined;

function compile(path: string): Validator {
  if (cached?.path === path) return cached.validate;
  const require = createRequire(import.meta.url);
  const mod = require("ajv/dist/2020") as { default?: unknown };
  const Ajv = (mod.default ?? mod) as new (o: object) => { compile(s: object): Validator };
  const ajv = new Ajv({ allErrors: true, strict: false, unicodeRegExp: true });
  const validate = ajv.compile(JSON.parse(readFileSync(path, "utf8")) as object);
  cached = { path, validate };
  return validate;
}

/** Validates a parsed manifest against the JSON schema. Throws when the schema cannot be loaded. */
export function schemaValidate(doc: unknown, path = manifestSchemaPath()): { ok: boolean; errors: SchemaError[]; schemaPath: string } {
  if (!path) throw new Error("schemas/manifest.schema.json was not found (set BATHYS_MANIFEST_SCHEMA)");
  const validate = compile(path);
  const ok = validate(doc);
  const errors = (validate.errors ?? []).map((e) => ({ pointer: e.instancePath, message: e.message ?? "invalid", keyword: e.keyword }));
  return { ok, errors, schemaPath: path };
}
