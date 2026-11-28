// SPDX-License-Identifier: MIT
/**
 * Which broker methods a plugin's own source calls, for the "permissions vs used host.* calls"
 * check of `bathys-plugin validate` (a warning, never an error: a static scan cannot see every
 * call). Each source file is transformed with esbuild (TypeScript and JSX to JavaScript, with a
 * source map for the original line numbers) and parsed with acorn. Recognised:
 *
 * - `host.<path>` member chains on the `host` export of `@bathysphere/sdk` (also through
 *   `import * as sdk`, `const s = host.storage` and `const { storage } = host`);
 * - `call("<method>", …)`, `host.call("<method>", …)` and `__bathys.call("<method>", …)`;
 * - `host.events.on/once("<event>")` and `host.events.subscribe(["<event>", …])` (each event's
 *   own permission, §5.2).
 *
 * tools/review's deterministic stage does the deeper analysis (dead code, aliases through
 * functions); `validate` and `pack` use its permission table when it is available (`review.ts`).
 */
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { extname, join, relative } from "node:path";
import { parse, type Node } from "acorn";
import { transform } from "esbuild";
import { EVENT_WRAPPERS, methodForHostPath, RAW_CALLS } from "./hostmap.js";

export interface Use {
  /** Broker method (`storage.get`) or `event:<name>` for an event listener. */
  method: string;
  /** How the source spelled it, e.g. `host.storage.get` or `call("storage.get")`. */
  via: string;
  file: string;
  line: number;
  column: number;
}

const SOURCE_EXT = new Set([".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"]);
const SDK = "@bathysphere/sdk";

/** Source files of the plugin (not tests, declarations, node_modules or build output). */
export function sourceFiles(root: string, dirs: string[], skip: string[] = []): string[] {
  const out: string[] = [];
  const visit = (dir: string) => {
    if (!existsSync(dir)) return;
    for (const name of readdirSync(dir).sort()) {
      if (name.startsWith(".") || name === "node_modules") continue;
      const p = join(dir, name);
      if (skip.some((s) => p === s)) continue;
      const st = statSync(p);
      if (st.isDirectory()) visit(p);
      else if (SOURCE_EXT.has(extname(name)) && !/\.d\.[mc]?ts$/.test(name) && !/\.(test|spec)\.[^.]+$/.test(name)) out.push(p);
    }
  };
  for (const d of dirs) visit(join(root, d));
  return [...new Set(out)];
}

// --- source maps -------------------------------------------------------------------------------

const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/** Generated line (1-based) → [generated column, original line (1-based), original column] segments. */
function decodeMappings(mappings: string): Map<number, [number, number, number][]> {
  const out = new Map<number, [number, number, number][]>();
  let srcLine = 0;
  let srcCol = 0;
  let src = 0;
  let name = 0;
  mappings.split(";").forEach((lineText, li) => {
    let genCol = 0;
    const segs: [number, number, number][] = [];
    for (const seg of lineText.split(",")) {
      if (!seg) continue;
      const vals: number[] = [];
      let v = 0;
      let shift = 0;
      for (const ch of seg) {
        const d = B64.indexOf(ch);
        v += (d & 31) << shift;
        if (d & 32) shift += 5;
        else {
          vals.push(v & 1 ? -(v >>> 1) : v >>> 1);
          v = 0;
          shift = 0;
        }
      }
      genCol += vals[0] ?? 0;
      if (vals.length >= 4) {
        src += vals[1]!;
        srcLine += vals[2]!;
        srcCol += vals[3]!;
        if (vals.length >= 5) name += vals[4]!;
        segs.push([genCol, srcLine + 1, srcCol + 1]);
      }
    }
    out.set(li + 1, segs);
  });
  void src;
  void name;
  return out;
}

function originalPos(map: Map<number, [number, number, number][]>, line: number, column: number): { line: number; column: number } {
  const segs = map.get(line) ?? [];
  let best: [number, number, number] | undefined;
  for (const s of segs) if (s[0] <= column) best = s;
  best ??= segs[0];
  return best ? { line: best[1], column: best[2] } : { line, column: column + 1 };
}

// --- AST walk ------------------------------------------------------------------------------------

type AnyNode = Node & Record<string, unknown>;

function isNode(v: unknown): v is AnyNode {
  return !!v && typeof v === "object" && typeof (v as { type?: unknown }).type === "string";
}

function children(n: AnyNode): AnyNode[] {
  const out: AnyNode[] = [];
  for (const [k, v] of Object.entries(n)) {
    if (k === "loc" || k === "start" || k === "end" || k === "range") continue;
    if (Array.isArray(v)) {
      for (const x of v) if (isNode(x)) out.push(x);
    } else if (isNode(v)) out.push(v);
  }
  return out;
}

/** `a.b.c` of a non-computed member chain (string-literal computed keys count), else undefined. */
function chain(n: AnyNode): string[] | undefined {
  if (n.type === "Identifier") return [n.name as string];
  if (n.type === "ChainExpression") return chain(n.expression as AnyNode);
  if (n.type === "MemberExpression") {
    const obj = chain(n.object as AnyNode);
    if (!obj) return undefined;
    const prop = n.property as AnyNode;
    if (!n.computed && prop.type === "Identifier") return [...obj, prop.name as string];
    if (n.computed && prop.type === "Literal" && typeof prop.value === "string") return [...obj, prop.value];
    return undefined;
  }
  return undefined;
}

function stringArg(n: AnyNode | undefined): string | undefined {
  if (!n) return undefined;
  if (n.type === "Literal" && typeof n.value === "string") return n.value;
  if (n.type === "TemplateLiteral" && (n.expressions as unknown[]).length === 0) {
    const q = (n.quasis as AnyNode[])[0];
    return (q?.value as { cooked?: string } | undefined)?.cooked;
  }
  return undefined;
}

/** Scans one module's JavaScript for broker uses. `pos` maps generated positions to the source. */
function scanProgram(program: AnyNode, methods: ReadonlySet<string>, file: string, pos: (n: AnyNode) => { line: number; column: number }): Use[] {
  const uses: Use[] = [];
  /** Local name → the `host.` path it stands for ("" = host itself). */
  const hostAlias = new Map<string, string>();
  const callNames = new Set<string>();
  const sdkNamespaces = new Set<string>();

  for (const stmt of program.body as AnyNode[]) {
    if (stmt.type !== "ImportDeclaration" || (stmt.source as AnyNode).value !== SDK) continue;
    for (const s of stmt.specifiers as AnyNode[]) {
      const local = (s.local as AnyNode).name as string;
      if (s.type === "ImportNamespaceSpecifier") sdkNamespaces.add(local);
      else if (s.type === "ImportSpecifier") {
        const imported = (s.imported as AnyNode).name ?? (s.imported as AnyNode).value;
        if (imported === "host") hostAlias.set(local, "");
        if (imported === "call") callNames.add(local);
      }
    }
  }

  /** The `host.` path of a chain, if its root is host (or an alias of a part of it). */
  const hostPath = (c: string[]): string | undefined => {
    const [root, ...rest] = c;
    if (root === undefined) return undefined;
    if (sdkNamespaces.has(root)) {
      if (rest[0] === "host") return rest.slice(1).join(".");
      return undefined;
    }
    const base = hostAlias.get(root);
    if (base === undefined) return undefined;
    return [base, ...rest].filter((s) => s !== "").join(".");
  };

  const record = (method: string, via: string, at: AnyNode) => {
    const p = pos(at);
    uses.push({ method, via, file, line: p.line, column: p.column });
  };

  // Aliases first (one pass over declarations), so later uses resolve regardless of order.
  const collectAliases = (n: AnyNode) => {
    if (n.type === "VariableDeclarator" && n.init) {
      const c = chain(n.init as AnyNode);
      const hp = c ? hostPath(c) : undefined;
      if (hp !== undefined) {
        const id = n.id as AnyNode;
        if (id.type === "Identifier") hostAlias.set(id.name as string, hp);
        else if (id.type === "ObjectPattern") {
          for (const prop of id.properties as AnyNode[]) {
            if (prop.type !== "Property" || prop.computed) continue;
            const key = (prop.key as AnyNode).name ?? (prop.key as AnyNode).value;
            const val = prop.value as AnyNode;
            const local = val.type === "Identifier" ? val.name : val.type === "AssignmentPattern" ? (val.left as AnyNode).name : undefined;
            if (typeof key === "string" && typeof local === "string") hostAlias.set(local, hp ? `${hp}.${key}` : key);
          }
        }
      }
    }
    for (const c of children(n)) collectAliases(c);
  };
  collectAliases(program);

  const visit = (n: AnyNode, parent: AnyNode | undefined) => {
    if (n.type === "CallExpression") {
      const callee = n.callee as AnyNode;
      const args = n.arguments as AnyNode[];
      const c = chain(callee);
      if (c) {
        const hp = hostPath(c);
        const first = stringArg(args[0]);
        const isRaw =
          (c.length === 1 && callNames.has(c[0]!)) ||
          (hp !== undefined && RAW_CALLS.has(hp)) ||
          (c.length >= 2 && c[c.length - 1] === "call" && c[c.length - 2] === "__bathys") ||
          (c.length === 3 && sdkNamespaces.has(c[0]!) && c[1] === "call");
        if (isRaw && first !== undefined && methods.has(first)) record(first, `call("${first}")`, n);
        if (hp !== undefined && EVENT_WRAPPERS.has(hp) && first !== undefined) record(`event:${first}`, `host.${hp}("${first}")`, n);
        if (hp === "events.subscribe" && args[0]?.type === "ArrayExpression") {
          for (const el of args[0].elements as AnyNode[]) {
            const name = stringArg(el);
            if (name !== undefined) record(`event:${name}`, `host.events.subscribe("${name}")`, el);
          }
        }
      }
    }
    if (n.type === "MemberExpression" && !(parent?.type === "MemberExpression" && parent.object === n)) {
      const c = chain(n);
      const hp = c ? hostPath(c) : undefined;
      if (hp !== undefined && hp !== "" && !RAW_CALLS.has(hp)) {
        const m = methodForHostPath(hp, methods);
        if (m) record(m, `host.${hp}`, n);
      }
    }
    for (const c of children(n)) visit(c, n);
  };
  visit(program, undefined);
  return uses;
}

/** Scans `files` (absolute paths) and returns every broker use found, with source positions. */
export async function scanUses(root: string, files: string[], methods: ReadonlySet<string>): Promise<{ uses: Use[]; failures: { file: string; message: string }[] }> {
  const uses: Use[] = [];
  const failures: { file: string; message: string }[] = [];
  for (const abs of files) {
    const rel = relative(root, abs).split("\\").join("/");
    const ext = extname(abs).slice(1);
    const loader = ext === "tsx" ? "tsx" : ext === "jsx" ? "jsx" : ext.endsWith("ts") ? "ts" : "js";
    try {
      const code = readFileSync(abs, "utf8");
      const out = await transform(code, { loader, format: "esm", target: "es2023", jsx: "automatic", jsxImportSource: SDK, sourcemap: "external", sourcefile: rel, logLevel: "silent" });
      const map = decodeMappings((JSON.parse(out.map) as { mappings: string }).mappings);
      const program = parse(out.code, { ecmaVersion: "latest", sourceType: "module", locations: true, allowHashBang: true }) as unknown as AnyNode;
      const pos = (n: AnyNode) => {
        const loc = n.loc as { start: { line: number; column: number } };
        return originalPos(map, loc.start.line, loc.start.column);
      };
      uses.push(...scanProgram(program, methods, rel, pos));
    } catch (e) {
      failures.push({ file: rel, message: e instanceof Error ? e.message.split("\n")[0]! : String(e) });
    }
  }
  return { uses, failures };
}
