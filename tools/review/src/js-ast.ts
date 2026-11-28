// SPDX-License-Identifier: GPL-2.0-or-later
// AST utilities for reviewing plugin bundles: parsing (acorn), parent links, function-level scopes
// with bindings and reference counts, member chains and a small constant folder that can see
// through common string-hiding tricks (concatenation, char codes, base64, reversal, helper
// functions). Nothing here evaluates submission code: folding is a pure AST interpreter over a
// tiny, side-effect-free subset with depth and size limits.

import * as acorn from "acorn";
import type { Region } from "./text-scan.js";

// acorn's estree types are loose; we work with a structural node type.
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export type N = acorn.Node & { [k: string]: any };

export interface Comment { start: number; end: number; line: number; block: boolean; text: string }

export interface ParsedJs {
  ast: N;
  code: string;
  comments: Comment[];
  sourceType: "module" | "script";
  all: N[];
  parent: Map<N, N | null>;
  scopes: Map<N, Scope>;
  bindingOf: Map<N, Binding>;
  regionAt: (offset: number) => Region;
}

export interface Binding {
  name: string;
  scope: N;
  kind: "var" | "let" | "const" | "param" | "function" | "class" | "import" | "catch";
  /** For a plain `x = <init>` declarator or a function declaration: the value node. */
  init: N | null;
  /** The declarator/function/param node the name comes from. */
  decl: N;
  /** Index of the parameter (kind "param"); -1 for a rest parameter's position is stored as the real index. */
  paramIndex: number;
  rest: boolean;
  /** Identifier nodes that read the binding. */
  refs: N[];
  /** Right-hand sides of later assignments. */
  assigned: N[];
  exported: boolean;
  /** Bound through a destructuring pattern (`const {a} = x`): `patternSource` is `x`. */
  patternSource: N | null;
  patternKey: string | null;
}

export interface Scope { node: N; bindings: Map<string, Binding> }

const SKIP_KEYS = new Set(["type", "start", "end", "loc", "range", "raw", "regex", "bigint", "sourceType"]);

export function isNode(v: unknown): v is N {
  return !!v && typeof v === "object" && typeof (v as { type?: unknown }).type === "string";
}

export function children(n: N): N[] {
  const out: N[] = [];
  for (const k of Object.keys(n)) {
    if (SKIP_KEYS.has(k)) continue;
    const v = n[k];
    if (Array.isArray(v)) { for (const c of v) if (isNode(c)) out.push(c); }
    else if (isNode(v)) out.push(v);
  }
  return out;
}

export const isFunction = (n: N | null | undefined): boolean =>
  !!n && (n.type === "FunctionDeclaration" || n.type === "FunctionExpression" || n.type === "ArrowFunctionExpression");

export function parseJs(code: string): ParsedJs | { error: string } {
  const comments: Comment[] = [];
  const opts = (sourceType: "module" | "script"): acorn.Options => ({
    ecmaVersion: "latest", sourceType, locations: true, allowHashBang: true, allowAwaitOutsideFunction: true,
    allowReturnOutsideFunction: sourceType === "script", allowImportExportEverywhere: false,
    onComment: (block, text, start, end, startLoc) => {
      comments.push({ start, end, line: startLoc?.line ?? 0, block, text });
    },
  });
  let ast: N;
  let sourceType: "module" | "script" = "module";
  try {
    ast = acorn.parse(code, opts("module")) as N;
  } catch (e1) {
    comments.length = 0;
    try {
      ast = acorn.parse(code, opts("script")) as N;
      sourceType = "script";
    } catch {
      return { error: (e1 as Error).message };
    }
  }
  const all: N[] = [];
  const parent = new Map<N, N | null>();
  const stack: [N, N | null][] = [[ast, null]];
  while (stack.length) {
    const [n, p] = stack.pop()!;
    parent.set(n, p);
    all.push(n);
    const cs = children(n);
    for (let i = cs.length - 1; i >= 0; i--) stack.push([cs[i]!, n]);
  }
  // Region map: string-ish tokens and comments, sorted by start.
  const regions: { start: number; end: number; kind: Region }[] = [];
  for (const n of all) {
    if (n.type === "Literal" && typeof n.value === "string") regions.push({ start: n.start, end: n.end, kind: "string" });
    else if (n.type === "Literal" && n.regex) regions.push({ start: n.start, end: n.end, kind: "regex" });
    else if (n.type === "TemplateElement") regions.push({ start: n.start, end: n.end, kind: "string" });
  }
  for (const c of comments) regions.push({ start: c.start, end: c.end, kind: "comment" });
  regions.sort((a, b) => a.start - b.start);
  const regionAt = (off: number): Region => {
    let lo = 0, hi = regions.length - 1, best = -1;
    while (lo <= hi) {
      const mid = (lo + hi) >> 1;
      if (regions[mid]!.start <= off) { best = mid; lo = mid + 1; } else hi = mid - 1;
    }
    // Template element ranges sit inside each other's neighbours; check a few candidates back.
    for (let i = best; i >= 0 && i >= best - 3; i--) {
      const r = regions[i]!;
      if (off >= r.start && off < r.end) return r.kind;
    }
    return "code";
  };
  const parsed: ParsedJs = { ast, code, comments, sourceType, all, parent, scopes: new Map(), bindingOf: new Map(), regionAt };
  buildScopes(parsed);
  return parsed;
}

// ------------------------------------------------------------------------------------------------
// Scopes (function-level; block scoping is approximated by the enclosing function)

export function enclosingScopeNode(p: ParsedJs, n: N): N {
  let cur = p.parent.get(n) ?? null;
  while (cur) {
    if (isFunction(cur) || cur.type === "Program") return cur;
    cur = p.parent.get(cur) ?? null;
  }
  return p.ast;
}

export function enclosingFunction(p: ParsedJs, n: N): N | null {
  let cur = p.parent.get(n) ?? null;
  while (cur) {
    if (isFunction(cur)) return cur;
    cur = p.parent.get(cur) ?? null;
  }
  return null;
}

function scopeOf(p: ParsedJs, node: N): Scope {
  let s = p.scopes.get(node);
  if (!s) { s = { node, bindings: new Map() }; p.scopes.set(node, s); }
  return s;
}

export function patternNames(pat: N | null | undefined, out: { id: N; key: string | null }[] = [], key: string | null = null): { id: N; key: string | null }[] {
  if (!pat) return out;
  switch (pat.type) {
    case "Identifier": out.push({ id: pat, key }); break;
    case "ObjectPattern":
      for (const prop of pat.properties) {
        if (prop.type === "RestElement") patternNames(prop.argument, out, null);
        else patternNames(prop.value, out, !prop.computed && prop.key.type === "Identifier" ? prop.key.name : prop.key.type === "Literal" ? String(prop.key.value) : null);
      }
      break;
    case "ArrayPattern": for (const el of pat.elements) patternNames(el, out, null); break;
    case "RestElement": patternNames(pat.argument, out, key); break;
    case "AssignmentPattern": patternNames(pat.left, out, key); break;
  }
  return out;
}

function declare(p: ParsedJs, scopeNode: N, id: N, b: Omit<Binding, "name" | "scope" | "refs" | "assigned" | "exported">): void {
  const s = scopeOf(p, scopeNode);
  const existing = s.bindings.get(id.name);
  if (existing) {
    // `var x` twice, or a function redeclared: keep the first, remember the other value as an assignment.
    if (b.init) existing.assigned.push(b.init);
    p.bindingOf.set(id, existing);
    return;
  }
  const binding: Binding = { name: id.name, scope: scopeNode, refs: [], assigned: [], exported: false, ...b };
  s.bindings.set(id.name, binding);
  p.bindingOf.set(id, binding);
}

function buildScopes(p: ParsedJs): void {
  scopeOf(p, p.ast);
  const declIds = new Set<N>();
  for (const n of p.all) {
    switch (n.type) {
      case "FunctionDeclaration":
        if (n.id) { declare(p, enclosingScopeNode(p, n), n.id, { kind: "function", init: n, decl: n, paramIndex: -1, rest: false, patternSource: null, patternKey: null }); declIds.add(n.id); }
        declareParams(p, n, declIds);
        break;
      case "FunctionExpression":
        if (n.id) { declare(p, n, n.id, { kind: "function", init: n, decl: n, paramIndex: -1, rest: false, patternSource: null, patternKey: null }); declIds.add(n.id); }
        declareParams(p, n, declIds);
        break;
      case "ArrowFunctionExpression":
        declareParams(p, n, declIds);
        break;
      case "ClassDeclaration":
        if (n.id) { declare(p, enclosingScopeNode(p, n), n.id, { kind: "class", init: n, decl: n, paramIndex: -1, rest: false, patternSource: null, patternKey: null }); declIds.add(n.id); }
        break;
      case "VariableDeclarator": {
        const decl = p.parent.get(n)!;
        const kind = (decl.kind ?? "var") as "var" | "let" | "const";
        const scopeNode = enclosingScopeNode(p, n);
        if (n.id.type === "Identifier") {
          declare(p, scopeNode, n.id, { kind, init: n.init ?? null, decl: n, paramIndex: -1, rest: false, patternSource: null, patternKey: null });
          declIds.add(n.id);
        } else {
          for (const { id, key } of patternNames(n.id)) {
            declare(p, scopeNode, id, { kind, init: null, decl: n, paramIndex: -1, rest: false, patternSource: n.init ?? null, patternKey: key });
            declIds.add(id);
          }
        }
        break;
      }
      case "ImportDeclaration":
        for (const s of n.specifiers) { declare(p, p.ast, s.local, { kind: "import", init: null, decl: s, paramIndex: -1, rest: false, patternSource: null, patternKey: null }); declIds.add(s.local); }
        break;
      case "CatchClause":
        for (const { id } of patternNames(n.param)) { declare(p, enclosingScopeNode(p, n), id, { kind: "catch", init: null, decl: n, paramIndex: -1, rest: false, patternSource: null, patternKey: null }); declIds.add(id); }
        break;
    }
  }
  // References and assignments.
  for (const n of p.all) {
    if (n.type !== "Identifier" || declIds.has(n)) continue;
    const par = p.parent.get(n) ?? null;
    if (!par) continue;
    if (par.type === "MemberExpression" && par.property === n && !par.computed) continue;
    if ((par.type === "Property" || par.type === "PropertyDefinition" || par.type === "MethodDefinition") && par.key === n && !par.computed) {
      // A shorthand property (`{ url }`) whose key node is also its value reads the variable; any other key does not.
      if (!(par.type === "Property" && par.shorthand && par.value === n)) continue;
    }
    if (par.type === "LabeledStatement" || par.type === "BreakStatement" || par.type === "ContinueStatement") continue;
    if (par.type === "MetaProperty") continue;
    if (par.type === "ExportSpecifier" && par.exported === n && par.local !== n) continue;
    if (par.type === "ImportSpecifier" || par.type === "ImportDefaultSpecifier" || par.type === "ImportNamespaceSpecifier") continue;
    const b = resolveName(p, n, n.name);
    if (!b) continue;
    p.bindingOf.set(n, b);
    if (par.type === "AssignmentExpression" && par.left === n) {
      b.assigned.push(par.right);
      if (par.operator !== "=") b.refs.push(n);
      continue;
    }
    if (par.type === "UpdateExpression") { b.assigned.push(par); b.refs.push(n); continue; }
    b.refs.push(n);
  }
  // Exports keep bindings alive.
  for (const n of p.all) {
    if (n.type === "ExportNamedDeclaration") {
      const d = n.declaration;
      if (d?.type === "FunctionDeclaration" || d?.type === "ClassDeclaration") { const b = d.id && p.bindingOf.get(d.id); if (b) b.exported = true; }
      if (d?.type === "VariableDeclaration") for (const dc of d.declarations) for (const { id } of patternNames(dc.id)) { const b = p.bindingOf.get(id); if (b) b.exported = true; }
      for (const s of n.specifiers ?? []) { const b = p.bindingOf.get(s.local); if (b) b.exported = true; }
    }
    if (n.type === "ExportDefaultDeclaration") {
      const d = n.declaration;
      if (d?.id) { const b = p.bindingOf.get(d.id); if (b) b.exported = true; }
      if (d?.type === "Identifier") { const b = p.bindingOf.get(d); if (b) b.exported = true; }
    }
  }
}

function declareParams(p: ParsedJs, fn: N, declIds: Set<N>): void {
  fn.params.forEach((param: N, i: number) => {
    for (const { id } of patternNames(param)) {
      declare(p, fn, id, { kind: "param", init: null, decl: param, paramIndex: i, rest: param.type === "RestElement", patternSource: null, patternKey: null });
      declIds.add(id);
    }
  });
}

export function resolveName(p: ParsedJs, at: N, name: string): Binding | null {
  let cur: N | null = at;
  while (cur) {
    if (isFunction(cur) || cur.type === "Program") {
      const b = p.scopes.get(cur)?.bindings.get(name);
      if (b) return b;
    }
    cur = p.parent.get(cur) ?? null;
  }
  return null;
}

export function bindingFor(p: ParsedJs, id: N): Binding | null {
  return p.bindingOf.get(id) ?? (id.type === "Identifier" ? resolveName(p, id, id.name) : null);
}

/** A binding that never changes after declaration (const, or let/var without reassignment). */
export function isStable(b: Binding): boolean {
  return b.kind === "const" || b.kind === "function" || ((b.kind === "let" || b.kind === "var") && b.assigned.length === 0);
}

/** References to a binding that are outside the node it is bound to (so recursion does not count). */
export function externalRefs(b: Binding): N[] {
  const own = b.init ?? b.decl;
  return b.refs.filter((r) => !(own && r.start >= own.start && r.end <= own.end));
}

// ------------------------------------------------------------------------------------------------
// Constant folding

export const UNKNOWN: unique symbol = Symbol("unknown");
export type SVal = string | number | boolean | null | SVal[] | typeof UNKNOWN;

export interface Folded {
  v: SVal;
  /** Built by a string-hiding technique (char codes, base64, reversal, join of fragments, helper call). */
  obf: boolean;
  how: string[];
}

const K = (v: SVal, obf = false, how: string[] = []): Folded => ({ v, obf, how });
const unknown = (): Folded => K(UNKNOWN);

export function decodeBase64(s: string): Buffer | null {
  const t = s.replace(/\s+/g, "");
  if (t.length < 4 || !/^[A-Za-z0-9+/_-]+={0,2}$/.test(t)) return null;
  try {
    return Buffer.from(t.replace(/-/g, "+").replace(/_/g, "/"), "base64");
  } catch {
    return null;
  }
}

export function printableRatio(s: string): number {
  if (!s.length) return 0;
  let ok = 0;
  for (const ch of s) {
    const c = ch.codePointAt(0)!;
    if ((c >= 0x20 && c < 0x7f) || c === 9 || c === 10 || c === 13) ok++;
  }
  return ok / [...s].length;
}

/** Does a string literal's source spell printable ASCII with escapes (e.g. "\x73\x65\x63")? */
export function escapeEncoded(raw: string | undefined, value: unknown): boolean {
  if (typeof raw !== "string" || typeof value !== "string") return false;
  const escapes = (raw.match(/\\x[0-9a-fA-F]{2}|\\u[0-9a-fA-F]{4}|\\u\{[0-9a-fA-F]+\}/g) ?? []).length;
  return escapes >= 6 && printableRatio(value) > 0.9 && /[a-z]{3}/i.test(value);
}

export class Folder {
  private depth = 0;
  private visiting = new Set<Binding>();
  constructor(private readonly p: ParsedJs) {}

  fold(n: N | null | undefined, env?: Map<string, Folded>): Folded {
    if (!n) return unknown();
    if (this.depth > 40) return unknown();
    this.depth++;
    try {
      return this.fold1(n, env);
    } finally {
      this.depth--;
    }
  }

  str(n: N | null | undefined, env?: Map<string, Folded>): { s: string; obf: boolean; how: string[] } | null {
    const f = this.fold(n, env);
    if (typeof f.v === "string") return { s: f.v, obf: f.obf, how: f.how };
    return null;
  }

  private fold1(n: N, env?: Map<string, Folded>): Folded {
    switch (n.type) {
      case "Literal":
        if (n.regex || typeof n.value === "bigint") return unknown();
        if (typeof n.value === "string" && escapeEncoded(n.raw, n.value)) return K(n.value, true, ["escapes"]);
        return K(n.value as SVal);
      case "TemplateLiteral": {
        let s = "";
        let obf = false;
        const how: string[] = [];
        for (let i = 0; i < n.quasis.length; i++) {
          s += n.quasis[i].value.cooked ?? "";
          if (i < n.expressions.length) {
            const e = this.fold(n.expressions[i], env);
            if (e.v === UNKNOWN || (typeof e.v === "object" && e.v !== null)) return unknown();
            s += String(e.v);
            obf ||= e.obf;
            how.push(...e.how);
          }
        }
        return K(s, obf, how);
      }
      case "Identifier": {
        if (env?.has(n.name)) return env.get(n.name)!;
        if (n.name === "undefined") return unknown();
        const b = bindingFor(this.p, n);
        if (!b || !isStable(b) || this.visiting.has(b)) return unknown();
        let src: N | null = b.init;
        if (!src && b.patternSource && b.patternKey === null) return unknown();
        if (!src) return unknown();
        if (isFunction(src)) return unknown();
        this.visiting.add(b);
        try { return this.fold(src); } finally { this.visiting.delete(b); }
      }
      case "BinaryExpression": {
        const a = this.fold(n.left, env), b = this.fold(n.right, env);
        if (a.v === UNKNOWN || b.v === UNKNOWN || Array.isArray(a.v) || Array.isArray(b.v)) return unknown();
        const obf = a.obf || b.obf;
        const how = [...a.how, ...b.how];
        const x = a.v as string | number | boolean | null, y = b.v as string | number | boolean | null;
        switch (n.operator) {
          case "+": {
            if (typeof x === "string" || typeof y === "string") {
              const fragments = typeof x === "string" && typeof y === "string" && x.length <= 6 && y.length <= 6;
              return K(String(x) + String(y), obf, fragments ? [...how, "concat"] : how);
            }
            return typeof x === "number" && typeof y === "number" ? K(x + y, obf, how) : unknown();
          }
          case "-": case "*": case "/": case "%": case "**": case "|": case "&": case "^": case "<<": case ">>": case ">>>": {
            if (typeof x !== "number" || typeof y !== "number") return unknown();
            const r = n.operator === "-" ? x - y : n.operator === "*" ? x * y : n.operator === "/" ? x / y : n.operator === "%" ? x % y
              : n.operator === "**" ? x ** y : n.operator === "|" ? x | y : n.operator === "&" ? x & y : n.operator === "^" ? x ^ y
              : n.operator === "<<" ? x << y : n.operator === ">>" ? x >> y : x >>> y;
            return K(r, obf, how);
          }
          default: return unknown();
        }
      }
      case "UnaryExpression": {
        const a = this.fold(n.argument, env);
        if (n.operator === "-" && typeof a.v === "number") return K(-a.v, a.obf, a.how);
        if (n.operator === "+" && typeof a.v === "number") return a;
        return unknown();
      }
      case "ArrayExpression": {
        const out: SVal[] = [];
        let obf = false;
        const how: string[] = [];
        if (n.elements.length > 5000) return unknown();
        for (const el of n.elements) {
          if (!el) return unknown();
          if (el.type === "SpreadElement") {
            const s = this.fold(el.argument, env);
            if (!Array.isArray(s.v)) return unknown();
            out.push(...s.v);
            obf ||= s.obf;
            continue;
          }
          const f = this.fold(el, env);
          if (f.v === UNKNOWN) return unknown();
          out.push(f.v);
          obf ||= f.obf;
          how.push(...f.how);
        }
        return K(out, obf, how);
      }
      case "MemberExpression": {
        const o = this.fold(n.object, env);
        if (!n.computed && n.property.type === "Identifier" && n.property.name === "length" && (typeof o.v === "string" || Array.isArray(o.v))) {
          return K(o.v.length, o.obf, o.how);
        }
        if (n.computed && Array.isArray(o.v)) {
          const i = this.fold(n.property, env);
          if (typeof i.v === "number" && i.v >= 0 && i.v < o.v.length) return K(o.v[i.v]!, true, [...o.how, "string-table"]);
        }
        return unknown();
      }
      case "CallExpression": return this.foldCall(n, env);
      case "NewExpression": {
        if (n.callee.type === "Identifier" && n.callee.name === "Date") return this.dateValue(n.arguments, env);
        return unknown();
      }
      case "SequenceExpression": return this.fold(n.expressions[n.expressions.length - 1], env);
      case "ParenthesizedExpression": return this.fold(n.expression, env);
      case "ConditionalExpression": return unknown();
      default: return unknown();
    }
  }

  private dateValue(args: N[], env?: Map<string, Folded>): Folded {
    if (args.length === 0) return unknown();
    const vals = args.map((a) => this.fold(a, env));
    if (vals.some((v) => v.v === UNKNOWN)) return unknown();
    if (vals.length === 1) {
      const v = vals[0]!.v;
      const t = typeof v === "string" ? Date.parse(v) : typeof v === "number" ? v : NaN;
      return Number.isFinite(t) ? K(t, false, ["date"]) : unknown();
    }
    const nums = vals.map((v) => v.v);
    if (!nums.every((x) => typeof x === "number")) return unknown();
    const [y, mo, d = 1, h = 0, mi = 0, s = 0] = nums as number[];
    return K(new Date(y!, mo!, d, h, mi, s).getTime(), false, ["date"]);
  }

  private foldCall(n: N, env?: Map<string, Folded>): Folded {
    const c = n.callee;
    const args: N[] = n.arguments;
    const name = calleeName(c);
    const foldArgs = () => {
      const out: SVal[] = [];
      let obf = false;
      for (const a of args) {
        if (a.type === "SpreadElement") {
          const s = this.fold(a.argument, env);
          if (!Array.isArray(s.v)) return null;
          out.push(...s.v);
          obf ||= s.obf;
          continue;
        }
        const f = this.fold(a, env);
        if (f.v === UNKNOWN) return null;
        out.push(f.v);
        obf ||= f.obf;
      }
      return { out, obf };
    };
    // String.fromCharCode / fromCodePoint
    if (name === "String.fromCharCode" || name === "String.fromCodePoint") {
      const a = foldArgs();
      if (!a || !a.out.every((x) => typeof x === "number")) return unknown();
      if (a.out.length > 10000) return unknown();
      try {
        const s = name === "String.fromCharCode" ? String.fromCharCode(...(a.out as number[])) : String.fromCodePoint(...(a.out as number[]));
        return K(s, a.out.length >= 3 || a.obf, ["fromCharCode"]);
      } catch { return unknown(); }
    }
    if (name === "atob" || name === "globalThis.atob" || name === "self.atob" || name === "window.atob") {
      const a = foldArgs();
      if (!a || typeof a.out[0] !== "string") return unknown();
      const buf = decodeBase64(a.out[0]);
      if (!buf) return unknown();
      return K(buf.toString("latin1"), true, ["base64"]);
    }
    if (name === "decodeURIComponent" || name === "decodeURI" || name === "unescape") {
      const a = foldArgs();
      if (!a || typeof a.out[0] !== "string") return unknown();
      try {
        const s = name === "unescape" ? unescape(a.out[0]) : decodeURIComponent(a.out[0]);
        return K(s, a.obf || /(%[0-9a-f]{2}){4,}/i.test(a.out[0]), ["percent-encoding"]);
      } catch { return unknown(); }
    }
    if (name === "Date.parse" || name === "Date.UTC") {
      const a = foldArgs();
      if (!a) return unknown();
      const t = name === "Date.parse" ? (typeof a.out[0] === "string" ? Date.parse(a.out[0]) : NaN) : Date.UTC(...(a.out as [number, number]));
      return Number.isFinite(t) ? K(t, false, ["date"]) : unknown();
    }
    if (name === "Buffer.from") {
      const a = foldArgs();
      if (a && typeof a.out[0] === "string" && a.out[1] === "base64") {
        const buf = decodeBase64(a.out[0]);
        return buf ? K(buf.toString("latin1"), true, ["base64"]) : unknown();
      }
      return unknown();
    }
    if (name === "String" && args.length === 1) {
      const f = this.fold(args[0], env);
      return f.v === UNKNOWN || Array.isArray(f.v) ? unknown() : K(String(f.v), f.obf, f.how);
    }
    // Methods on folded receivers
    if (c.type === "MemberExpression" && !c.computed && c.property.type === "Identifier") {
      const m = c.property.name;
      if (m === "toString" && c.object.type === "CallExpression" && calleeName(c.object.callee) === "Buffer.from") return this.fold(c.object, env);
      const recv = this.fold(c.object, env);
      if (recv.v !== UNKNOWN) {
        const a = foldArgs();
        if (!a) return unknown();
        const obf = recv.obf || a.obf;
        const how = [...recv.how];
        const r = recv.v;
        if (typeof r === "string") {
          switch (m) {
            case "split": if (typeof a.out[0] === "string") return K(r.split(a.out[0]), obf, how); break;
            case "toLowerCase": return K(r.toLowerCase(), obf, how);
            case "toUpperCase": return K(r.toUpperCase(), obf, how);
            case "trim": return K(r.trim(), obf, how);
            case "concat": return K(r + a.out.map(String).join(""), obf || a.out.length > 0, [...how, "concat"]);
            case "slice": case "substring": case "substr": {
              const [x, y] = a.out as number[];
              if (a.out.every((v) => typeof v === "number")) return K(m === "substr" ? r.substr(x!, y) : m === "slice" ? r.slice(x, y) : r.substring(x!, y), obf, how);
              break;
            }
            case "replace": case "replaceAll":
              if (typeof a.out[0] === "string" && typeof a.out[1] === "string") return K(m === "replace" ? r.replace(a.out[0], a.out[1]) : r.replaceAll(a.out[0], a.out[1]), true, [...how, "replace"]);
              break;
            case "charAt": if (typeof a.out[0] === "number") return K(r.charAt(a.out[0]), true, how); break;
            case "repeat": if (typeof a.out[0] === "number" && a.out[0] < 1000) return K(r.repeat(a.out[0]), obf, how); break;
          }
        }
        if (Array.isArray(r)) {
          switch (m) {
            case "reverse": return K([...r].reverse(), true, [...how, "reverse"]);
            case "join": {
              const sep = a.out.length ? a.out[0] : ",";
              if (typeof sep !== "string" || !r.every((x) => typeof x === "string" || typeof x === "number")) break;
              return K(r.join(sep), obf || (sep === "" && r.length >= 2), sep === "" && r.length >= 2 ? [...how, "join"] : how);
            }
            case "concat": {
              const extra: SVal[] = [];
              for (const x of a.out) { if (Array.isArray(x)) extra.push(...(x as SVal[])); else extra.push(x); }
              return K([...r, ...extra], obf, how);
            }
            case "slice": if (a.out.every((v) => typeof v === "number")) return K(r.slice(...(a.out as number[])), obf, how); break;
          }
        }
      }
    }
    // Small helper functions: `const _c = (...a) => String.fromCharCode(...a)`, `function j(...p) { return p.join("") }`
    const fn = this.helperFunction(c);
    if (fn) {
      const body = fn.body.type === "BlockStatement" ? singleReturn(fn.body) : fn.body;
      if (!body) return unknown();
      const local = new Map<string, Folded>();
      let ok = true;
      fn.params.forEach((param: N, i: number) => {
        if (param.type === "Identifier") {
          const a = args[i];
          local.set(param.name, a ? this.fold(a, env) : unknown());
        } else if (param.type === "RestElement" && param.argument.type === "Identifier") {
          const rest: SVal[] = [];
          let obf = false;
          for (const a of args.slice(i)) {
            const f = this.fold(a, env);
            if (f.v === UNKNOWN) { ok = false; return; }
            rest.push(f.v);
            obf ||= f.obf;
          }
          local.set(param.argument.name, K(rest, obf));
        } else ok = false;
      });
      if (!ok) return unknown();
      const r = this.fold(body, local);
      if (r.v === UNKNOWN) return r;
      return K(r.v, r.obf || r.how.length > 0, [...r.how, "helper"]);
    }
    return unknown();
  }

  private helperFunction(callee: N): N | null {
    if (callee.type !== "Identifier") return null;
    const b = bindingFor(this.p, callee);
    if (!b || !isStable(b) || !b.init || !isFunction(b.init)) return null;
    const fn = b.init;
    if (fn.async || fn.generator || fn.params.length > 4) return null;
    return fn;
  }
}

function singleReturn(block: N): N | null {
  const stmts = block.body.filter((s: N) => s.type !== "EmptyStatement");
  if (stmts.length === 1 && stmts[0].type === "ReturnStatement") return stmts[0].argument ?? null;
  return null;
}

/** "a.b.c" for an Identifier/MemberExpression with static, non-computed names; "" otherwise. */
export function calleeName(c: N | null | undefined): string {
  if (!c) return "";
  if (c.type === "Identifier") return c.name;
  if (c.type === "ThisExpression") return "this";
  if (c.type === "MemberExpression" && !c.computed && c.property.type === "Identifier") {
    const o = calleeName(c.object);
    return o ? `${o}.${c.property.name}` : "";
  }
  if (c.type === "ChainExpression") return calleeName(c.expression);
  return "";
}

export interface Chain {
  /** Base name ("host", "globalThis", "this") or null when the base is an expression. */
  base: string | null;
  baseNode: N;
  /** Property names; null for a computed property we cannot fold. */
  props: (string | null)[];
  /** Some property name was computed with a string-hiding technique or concatenation. */
  obfuscated: boolean;
  computed: boolean;
  how: string[];
}

export function memberChain(f: Folder, n: N): Chain | null {
  if (n.type === "ChainExpression") return memberChain(f, n.expression);
  if (n.type !== "MemberExpression") return null;
  const props: (string | null)[] = [];
  let obfuscated = false;
  let computed = false;
  const how: string[] = [];
  let cur: N = n;
  while (cur.type === "MemberExpression") {
    if (!cur.computed && cur.property.type === "Identifier") props.unshift(cur.property.name);
    else if (cur.computed) {
      computed = true;
      const s = f.str(cur.property);
      if (s) {
        props.unshift(s.s);
        if (s.obf || s.how.length || cur.property.type !== "Literal") { obfuscated ||= s.obf || s.how.length > 0 || cur.property.type === "BinaryExpression"; how.push(...s.how); }
      } else props.unshift(null);
    } else props.unshift(null);
    cur = cur.object;
    if (cur.type === "ChainExpression") cur = cur.expression;
  }
  const base = cur.type === "Identifier" ? cur.name : cur.type === "ThisExpression" ? "this" : null;
  return { base, baseNode: cur, props, obfuscated, computed, how };
}

export function lineOf(n: N): number {
  return n.loc?.start.line ?? 0;
}

export function sourceText(p: ParsedJs, n: N, max = 160): string {
  const s = p.code.slice(n.start, n.end).replace(/\s+/g, " ");
  return s.length > max ? s.slice(0, max - 1) + "…" : s;
}

export function lineText(p: ParsedJs, line: number): string {
  const lines = p.code.split("\n");
  return lines[line - 1] ?? "";
}
