// SPDX-License-Identifier: MIT
// A small JSON Schema validator (draft-07 / 2020-12 subset) so the SDK's tests can check trees
// against schemas/ui-tree.schema.json without a dependency. Supported: $ref (same document),
// type, enum, const, properties, required, additionalProperties, patternProperties,
// propertyNames, min/maxProperties, items, prefixItems, additionalItems, min/maxItems,
// uniqueItems, contains, min/maxLength, pattern, minimum, maximum, exclusiveMinimum/Maximum,
// multipleOf, allOf, anyOf, oneOf, not, if/then/else, dependentRequired. Keywords it does not
// implement are collected in `unsupported` (ignoring them can only make validation looser).

type Schema = boolean | Record<string, any>;

const IGNORED = new Set([
  "$schema", "$id", "$comment", "$defs", "definitions", "title", "description", "default", "examples",
  "format", "readOnly", "writeOnly", "deprecated", "$anchor", "contentEncoding", "contentMediaType",
]);

const IMPLEMENTED = new Set([
  "$ref", "type", "enum", "const", "properties", "required", "additionalProperties", "patternProperties",
  "propertyNames", "minProperties", "maxProperties", "items", "prefixItems", "additionalItems", "minItems",
  "maxItems", "uniqueItems", "contains", "minLength", "maxLength", "pattern", "minimum", "maximum",
  "exclusiveMinimum", "exclusiveMaximum", "multipleOf", "allOf", "anyOf", "oneOf", "not", "if", "then",
  "else", "dependentRequired",
]);

export interface ValidationResult {
  errors: string[];
  unsupported: string[];
}

function typeOf(v: unknown): string {
  if (v === null) return "null";
  if (Array.isArray(v)) return "array";
  return typeof v;
}

function matchesType(v: unknown, t: string): boolean {
  switch (t) {
    case "integer":
      return typeof v === "number" && Number.isInteger(v);
    case "number":
      return typeof v === "number" && Number.isFinite(v);
    default:
      return typeOf(v) === t;
  }
}

function deepEqual(a: unknown, b: unknown): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

function pointer(root: any, ref: string): Schema | undefined {
  const hash = ref.indexOf("#");
  const frag = hash >= 0 ? ref.slice(hash + 1) : "";
  const base = hash >= 0 ? ref.slice(0, hash) : ref;
  if (base !== "" && !(typeof root.$id === "string" && (root.$id === base || root.$id.endsWith(`/${base}`)))) return undefined;
  if (frag === "" || frag === "/") return root;
  if (!frag.startsWith("/")) {
    // $anchor
    let found: Schema | undefined;
    const visit = (s: any): void => {
      if (found || !s || typeof s !== "object") return;
      if (s.$anchor === frag) found = s;
      for (const v of Object.values(s)) visit(v);
    };
    visit(root);
    return found;
  }
  let cur: any = root;
  for (const raw of frag.slice(1).split("/")) {
    const key = decodeURIComponent(raw).replace(/~1/g, "/").replace(/~0/g, "~");
    if (cur === null || typeof cur !== "object" || !(key in cur)) return undefined;
    cur = cur[key];
  }
  return cur as Schema;
}

export function validate(root: Schema, value: unknown): ValidationResult {
  const errors: string[] = [];
  const unsupported = new Set<string>();

  const check = (schema: Schema, v: unknown, path: string, errs: string[], depth: number): void => {
    if (depth > 2000) {
      errs.push(`${path}: schema recursion too deep`);
      return;
    }
    if (schema === true) return;
    if (schema === false) {
      errs.push(`${path}: not allowed`);
      return;
    }
    for (const k of Object.keys(schema)) {
      if (!IMPLEMENTED.has(k) && !IGNORED.has(k)) unsupported.add(k);
    }
    const s = schema;
    if (typeof s.$ref === "string") {
      const target = pointer(root, s.$ref);
      if (target === undefined) unsupported.add(`$ref ${s.$ref}`);
      else check(target, v, path, errs, depth + 1);
    }
    if (s.type !== undefined) {
      const types: string[] = Array.isArray(s.type) ? s.type : [s.type];
      if (!types.some((t) => matchesType(v, t))) errs.push(`${path}: expected ${types.join("|")}, got ${typeOf(v)}`);
    }
    if (Array.isArray(s.enum) && !s.enum.some((e: unknown) => deepEqual(e, v))) errs.push(`${path}: not in enum ${JSON.stringify(s.enum)}`);
    if ("const" in s && !deepEqual(s.const, v)) errs.push(`${path}: expected const ${JSON.stringify(s.const)}`);

    if (typeof v === "string") {
      const len = [...v].length;
      if (typeof s.minLength === "number" && len < s.minLength) errs.push(`${path}: shorter than ${s.minLength}`);
      if (typeof s.maxLength === "number" && len > s.maxLength) errs.push(`${path}: longer than ${s.maxLength}`);
      if (typeof s.pattern === "string" && !new RegExp(s.pattern, "u").test(v)) errs.push(`${path}: does not match ${s.pattern}`);
    }
    if (typeof v === "number") {
      if (typeof s.minimum === "number" && v < s.minimum) errs.push(`${path}: < minimum ${s.minimum}`);
      if (typeof s.maximum === "number" && v > s.maximum) errs.push(`${path}: > maximum ${s.maximum}`);
      if (typeof s.exclusiveMinimum === "number" && v <= s.exclusiveMinimum) errs.push(`${path}: <= exclusiveMinimum`);
      if (typeof s.exclusiveMaximum === "number" && v >= s.exclusiveMaximum) errs.push(`${path}: >= exclusiveMaximum`);
      if (typeof s.multipleOf === "number" && Math.abs(v / s.multipleOf - Math.round(v / s.multipleOf)) > 1e-9) errs.push(`${path}: not a multiple of ${s.multipleOf}`);
    }
    if (Array.isArray(v)) {
      if (typeof s.minItems === "number" && v.length < s.minItems) errs.push(`${path}: fewer than ${s.minItems} items`);
      if (typeof s.maxItems === "number" && v.length > s.maxItems) errs.push(`${path}: more than ${s.maxItems} items`);
      if (s.uniqueItems === true && new Set(v.map((x) => JSON.stringify(x))).size !== v.length) errs.push(`${path}: items not unique`);
      let tupleLen = 0;
      if (Array.isArray(s.prefixItems)) {
        tupleLen = s.prefixItems.length;
        s.prefixItems.forEach((ps: Schema, i: number) => i < v.length && check(ps, v[i], `${path}[${i}]`, errs, depth + 1));
      } else if (Array.isArray(s.items)) {
        tupleLen = s.items.length;
        s.items.forEach((ps: Schema, i: number) => i < v.length && check(ps, v[i], `${path}[${i}]`, errs, depth + 1));
        if (s.additionalItems !== undefined) {
          for (let i = tupleLen; i < v.length; i++) check(s.additionalItems, v[i], `${path}[${i}]`, errs, depth + 1);
        }
      }
      if (s.items !== undefined && !Array.isArray(s.items)) {
        for (let i = tupleLen; i < v.length; i++) check(s.items, v[i], `${path}[${i}]`, errs, depth + 1);
      }
      if (s.contains !== undefined && !v.some((x, i) => tryCheck(s.contains, x, `${path}[${i}]`, depth))) errs.push(`${path}: contains no matching item`);
    }
    if (v !== null && typeof v === "object" && !Array.isArray(v)) {
      const obj = v as Record<string, unknown>;
      const keys = Object.keys(obj);
      if (Array.isArray(s.required)) for (const r of s.required) if (!(r in obj)) errs.push(`${path}: missing required "${r}"`);
      if (typeof s.minProperties === "number" && keys.length < s.minProperties) errs.push(`${path}: fewer than ${s.minProperties} properties`);
      if (typeof s.maxProperties === "number" && keys.length > s.maxProperties) errs.push(`${path}: more than ${s.maxProperties} properties`);
      const props = s.properties && typeof s.properties === "object" ? s.properties : {};
      const patterns: Array<[RegExp, Schema]> = s.patternProperties ? Object.entries(s.patternProperties).map(([p, ps]) => [new RegExp(p, "u"), ps as Schema]) : [];
      for (const k of keys) {
        let matched = false;
        if (k in props) {
          matched = true;
          check(props[k], obj[k], `${path}.${k}`, errs, depth + 1);
        }
        for (const [re, ps] of patterns) {
          if (re.test(k)) {
            matched = true;
            check(ps, obj[k], `${path}.${k}`, errs, depth + 1);
          }
        }
        if (!matched && s.additionalProperties !== undefined) {
          if (s.additionalProperties === false) errs.push(`${path}: unexpected property "${k}"`);
          else check(s.additionalProperties, obj[k], `${path}.${k}`, errs, depth + 1);
        }
        if (s.propertyNames !== undefined) check(s.propertyNames, k, `${path}{${k}}`, errs, depth + 1);
      }
      if (s.dependentRequired && typeof s.dependentRequired === "object") {
        for (const [k, deps] of Object.entries(s.dependentRequired as Record<string, string[]>)) {
          if (k in obj) for (const d of deps) if (!(d in obj)) errs.push(`${path}: "${k}" requires "${d}"`);
        }
      }
    }
    if (Array.isArray(s.allOf)) s.allOf.forEach((sub: Schema) => check(sub, v, path, errs, depth + 1));
    if (Array.isArray(s.anyOf) && !s.anyOf.some((sub: Schema) => tryCheck(sub, v, path, depth))) {
      errs.push(`${path}: matches none of anyOf (${s.anyOf.length})`);
    }
    if (Array.isArray(s.oneOf)) {
      const results = s.oneOf.map((sub: Schema) => {
        const e: string[] = [];
        check(sub, v, path, e, depth + 1);
        return e;
      });
      const n = results.filter((e: string[]) => e.length === 0).length;
      if (n !== 1) {
        const best = results.reduce((a: string[], b: string[]) => (b.length < a.length ? b : a), results[0] ?? []);
        errs.push(`${path}: matches ${n} of oneOf (${s.oneOf.length})${n === 0 ? `; closest: ${best.slice(0, 3).join("; ")}` : ""}`);
      }
    }
    if (s.not !== undefined && tryCheck(s.not, v, path, depth)) errs.push(`${path}: matches "not"`);
    if (s.if !== undefined) {
      if (tryCheck(s.if, v, path, depth)) {
        if (s.then !== undefined) check(s.then, v, path, errs, depth + 1);
      } else if (s.else !== undefined) {
        check(s.else, v, path, errs, depth + 1);
      }
    }
  };

  const tryCheck = (schema: Schema, v: unknown, path: string, depth: number): boolean => {
    const e: string[] = [];
    check(schema, v, path, e, depth + 1);
    return e.length === 0;
  };

  check(root, value, "$", errors, 0);
  return { errors, unsupported: [...unsupported].sort() };
}
