// SPDX-License-Identifier: MIT
/**
 * Converts one Decky source file. Parses it with the TypeScript compiler API, rewrites what has a
 * Bathysphere equivalent with text edits (formatting and comments elsewhere stay as they were) and
 * records every construct it meets for the report.
 *
 * - @decky/ui components in JSX become Bathysphere nodes (`B.Section`, `B.Toggle`, …) by the rules
 *   of mappings.ts; the rest is drawn by the compatibility runtime's stand-ins (src/decky/ui.ts).
 * - `callable`/`call`/`callPluginMethod` become typed stubs in src/decky/backend.ts.
 * - `toaster.toast` → `host.toasts.show`, `fetch`/`fetchNoCors` → `host.net.fetch`,
 *   `showModal(<ConfirmModal/>)` → `host.ui.confirm`, `NavigateToExternalWeb` → `host.ui.openUrl`,
 *   `navigator.clipboard.writeText` → `host.clipboard.write`.
 * - Imports of @decky/*, react, react-dom and react-icons point at the runtime; browser globals
 *   (`window`, `document`, `localStorage`, `SteamClient`, …) at its stand-ins.
 * - Routes, patches, webpack lookups and CSS classes are reported as L3-only.
 */
import { dirname, relative } from "node:path";
import ts from "typescript";
import { hostnameProblem } from "@bathysphere/sdk";
import type { Collector, Construct, Site } from "./collect.js";
import {
  API_EXPORTS,
  BROWSER_GLOBALS,
  closestContribution,
  COMPONENT_RULES,
  DOM_EXPORTS,
  FIELD_LABEL_RULE,
  FIELD_TEXT_RULE,
  iconFor,
  L3_FUNCTIONS,
  PATCH_FUNCTIONS,
  REACT_DOM_EXPORTS,
  REACT_EXPORTS,
  REACT_TYPES,
  ROUTER_MEMBERS,
  RUNTIME_COMPONENTS,
  STEAM_GLOBALS,
  steamMapping,
  UI_EXPORTS,
  UI_TYPES,
  type ComponentRule,
  type Confidence,
  type PropRule,
} from "./mappings.js";
import { resolveImport, toPosix } from "./project.js";
import { Rewriter } from "./rewriter.js";

export type ModuleKind = "ui" | "api" | "react" | "react-dom" | "icons" | "local" | "npm" | "asset" | "css";

interface Binding {
  kind: ModuleKind;
  module: string;
  /** The exported name (`default`, `*` for a namespace import). */
  imported: string;
  local: string;
}

export interface TransformOptions {
  /** Absolute path of the file. */
  file: string;
  /** Relative to the Decky plugin root (for the report). */
  relFile: string;
  /** Output path of the converted file, relative to the output project's root. */
  outFile: string;
  /** Absolute path of the Decky plugin root. */
  root: string;
  collector: Collector;
  /** String constants (`const API = "https://…"`) of every converted file, for host inference. */
  constants: Map<string, string[]>;
  /** Whether an npm package resolves from the output (else it is stubbed, with stubMissingDeps). */
  depAvailable: (pkg: string) => boolean;
  stubMissingDeps: boolean;
  /** Version range of a dependency from the Decky package.json. */
  depVersion: (pkg: string) => string | undefined;
  /** SPDX licence of the plugin (for the header of converted files). */
  license: string;
  /** Output path (relative to the output root) of a local file this file imports, if it is converted or copied. */
  outPathOf: (absFile: string) => string | undefined;
}

export interface TransformResult {
  text: string;
  /** Local source files this file imports (absolute), to convert next. */
  imports: string[];
  /** JSON and other plain files it imports (absolute) to copy beside it. */
  copies: string[];
}

const SDK_IMPORT = "@bathysphere/sdk";
const JSX_EXT = /\.(tsx|jsx)$/;

function moduleKind(spec: string): ModuleKind {
  if (spec === "@decky/ui" || spec.startsWith("@decky/ui/") || spec === "decky-frontend-lib" || spec.startsWith("decky-frontend-lib/")) return "ui";
  if (spec === "@decky/api" || spec.startsWith("@decky/api/")) return "api";
  if (spec === "react" || spec.startsWith("react/")) return "react";
  if (spec === "react-dom" || spec.startsWith("react-dom/")) return "react-dom";
  if (spec.startsWith("react-icons")) return "icons";
  if (/\.(png|jpe?g|webp|gif|svg|bmp|ico|avif)$/i.test(spec)) return "asset";
  if (/\.(css|scss|sass|less)$/i.test(spec)) return "css";
  if (spec.startsWith(".") || spec.startsWith("/")) return "local";
  return "npm";
}

/** The npm package name of a bare specifier (`@scope/pkg/sub` → `@scope/pkg`). */
export function packageName(spec: string): string {
  const parts = spec.split("/");
  return spec.startsWith("@") ? parts.slice(0, 2).join("/") : parts[0]!;
}

function scriptKind(file: string): ts.ScriptKind {
  if (file.endsWith(".tsx")) return ts.ScriptKind.TSX;
  if (file.endsWith(".jsx")) return ts.ScriptKind.JSX;
  if (/\.[mc]?js$/.test(file)) return ts.ScriptKind.JSX;
  return ts.ScriptKind.TS;
}

/** Every name declared anywhere in the file (bindings shadow globals conservatively). */
function declaredNames(sf: ts.SourceFile): Set<string> {
  const out = new Set<string>();
  const addName = (n: ts.BindingName | ts.Identifier | undefined): void => {
    if (!n) return;
    if (ts.isIdentifier(n)) out.add(n.text);
    else if (ts.isObjectBindingPattern(n) || ts.isArrayBindingPattern(n)) {
      for (const el of n.elements) if (!ts.isOmittedExpression(el)) addName(el.name);
    }
  };
  const visit = (node: ts.Node): void => {
    if (ts.isVariableDeclaration(node) || ts.isParameter(node) || ts.isBindingElement(node)) addName(node.name);
    else if ((ts.isFunctionDeclaration(node) || ts.isClassDeclaration(node) || ts.isFunctionExpression(node) || ts.isClassExpression(node) || ts.isEnumDeclaration(node)) && node.name) addName(node.name);
    else if (ts.isImportClause(node) && node.name) addName(node.name);
    else if (ts.isNamespaceImport(node) || ts.isImportSpecifier(node) || ts.isImportEqualsDeclaration(node)) addName(node.name);
    else if (ts.isCatchClause(node) && node.variableDeclaration) addName(node.variableDeclaration.name);
    ts.forEachChild(node, visit);
  };
  visit(sf);
  return out;
}

function isValueReference(id: ts.Identifier): boolean {
  const p = id.parent;
  if (!p) return false;
  if (ts.isPropertyAccessExpression(p) && p.name === id) return false;
  if (ts.isQualifiedName(p) && p.right === id) return false;
  if (ts.isPropertyAssignment(p) && p.name === id) return false;
  if ((ts.isMethodDeclaration(p) || ts.isPropertyDeclaration(p) || ts.isPropertySignature(p) || ts.isMethodSignature(p) || ts.isGetAccessorDeclaration(p) || ts.isSetAccessorDeclaration(p) || ts.isEnumMember(p)) && p.name === id) return false;
  if ((ts.isVariableDeclaration(p) || ts.isFunctionDeclaration(p) || ts.isClassDeclaration(p) || ts.isParameter(p) || ts.isFunctionExpression(p) || ts.isClassExpression(p) || ts.isEnumDeclaration(p) || ts.isInterfaceDeclaration(p) || ts.isTypeAliasDeclaration(p) || ts.isModuleDeclaration(p) || ts.isTypeParameterDeclaration(p)) && p.name === id) return false;
  if (ts.isBindingElement(p) && (p.propertyName === id || p.name === id)) return false;
  if (ts.isImportSpecifier(p) || ts.isImportClause(p) || ts.isNamespaceImport(p) || ts.isExportSpecifier(p) || ts.isImportEqualsDeclaration(p) || ts.isNamespaceExport(p)) return false;
  if (ts.isJsxAttribute(p) && p.name === id) return false;
  if (ts.isLabeledStatement(p) || ts.isBreakOrContinueStatement(p)) return false;
  if (ts.isMetaProperty(p)) return false;
  if (ts.isJsxNamespacedName(p)) return false;
  return true;
}

function inTypePosition(node: ts.Node): boolean {
  for (let n: ts.Node | undefined = node.parent; n; n = n.parent) {
    if (ts.isTypeNode(n) && !ts.isExpressionWithTypeArguments(n)) return true;
    if (ts.isHeritageClause(n)) return n.token === ts.SyntaxKind.ImplementsKeyword;
    if (ts.isInterfaceDeclaration(n) || ts.isTypeAliasDeclaration(n)) return true;
    if (ts.isStatement(n) || ts.isExpression(n) && !ts.isIdentifier(n)) {
      if (ts.isExpressionWithTypeArguments(n)) continue;
      return false;
    }
  }
  return false;
}

const SIMPLE_EXPR = /^(?:[A-Za-z_$][\w$]*(?:\.[A-Za-z_$][\w$]*)*|"(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*'|-?\d+(?:\.\d+)?|true|false|null|undefined)$/;

function paren(s: string): string {
  return SIMPLE_EXPR.test(s.trim()) ? s.trim() : `(${s})`;
}

/**
 * Expands a mapping template: `$` is this prop's expression, `%id` the element's site id, `@name`
 * another prop's expression (`undefined` when absent), and `@a|@b|default` the first of them that
 * is present, else the default (a literal), else `undefined`.
 */
export function expand(tpl: string, self: string | undefined, attr: (n: string) => string | undefined, id: string): string {
  return tpl.replace(/\$|%id|@[A-Za-z_][\w-]*(?:\|(?:@[A-Za-z_][\w-]*|[^,)\s|]+))*/g, (m) => {
    if (m === "$") return self === undefined ? "undefined" : paren(self);
    if (m === "%id") return id;
    for (const alt of m.split("|")) {
      if (alt.startsWith("@")) {
        const v = attr(alt.slice(1));
        if (v !== undefined) return paren(v);
      } else return alt;
    }
    return "undefined";
  });
}

function templateRefs(tpl: string): string[] {
  return [...tpl.matchAll(/@([A-Za-z_][\w-]*)/g)].map((m) => m[1]!);
}

/** The static text of a JSX tree (JsxText and string literals), for titles. */
export function jsxText(node: ts.Node): string {
  const parts: string[] = [];
  const visit = (n: ts.Node): void => {
    if (ts.isJsxText(n)) {
      const t = n.text.replace(/\s+/g, " ").trim();
      if (t) parts.push(t);
    } else if (ts.isStringLiteral(n) || ts.isNoSubstitutionTemplateLiteral(n)) {
      if (n.parent && (ts.isJsxExpression(n.parent) || ts.isJsxAttribute(n.parent) === false)) {
        if (ts.isJsxExpression(n.parent)) parts.push(n.text);
      }
    } else if (ts.isJsxAttributes(n)) {
      return;
    }
    ts.forEachChild(n, visit);
  };
  if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) return node.text;
  visit(node);
  return parts.join(" ").replace(/^"(.*)"$/, "$1").trim();
}

function hasJsx(node: ts.Node): boolean {
  let found = false;
  const visit = (n: ts.Node): void => {
    if (found) return;
    if (ts.isJsxElement(n) || ts.isJsxSelfClosingElement(n) || ts.isJsxFragment(n)) {
      found = true;
      return;
    }
    ts.forEachChild(n, visit);
  };
  visit(node);
  return found;
}

const DOM_TAGS: Readonly<Record<string, { mapping: string; confidence: Confidence }>> = {
  div: { mapping: "its children (a text when it holds only text; a row when display: flex)", confidence: "low" },
  span: { mapping: "text", confidence: "medium" },
  p: { mapping: "wrapping text", confidence: "medium" },
  strong: { mapping: "text (no bold)", confidence: "medium" },
  b: { mapping: "text (no bold)", confidence: "medium" },
  em: { mapping: "text (no italics)", confidence: "medium" },
  i: { mapping: "text (no italics)", confidence: "medium" },
  small: { mapping: "caption text", confidence: "medium" },
  label: { mapping: "text", confidence: "medium" },
  h1: { mapping: "heading text", confidence: "medium" },
  h2: { mapping: "heading text", confidence: "medium" },
  h3: { mapping: "heading text", confidence: "medium" },
  h4: { mapping: "heading text", confidence: "medium" },
  h5: { mapping: "heading text", confidence: "medium" },
  h6: { mapping: "heading text", confidence: "medium" },
  img: { mapping: "image (asset:, https: on media hosts, or data: sources only)", confidence: "medium" },
  br: { mapping: "a line break in text", confidence: "medium" },
  hr: { mapping: "divider", confidence: "high" },
  button: { mapping: "button", confidence: "medium" },
  input: { mapping: "toggle (checkbox) or text field", confidence: "low" },
  ul: { mapping: "list", confidence: "medium" },
  ol: { mapping: "list", confidence: "medium" },
  li: { mapping: "list item", confidence: "medium" },
  pre: { mapping: "code (no Copy button)", confidence: "medium" },
  code: { mapping: "text", confidence: "medium" },
  a: { mapping: "text (links do not open; use host.ui.openUrl in a button)", confidence: "low" },
  table: { mapping: "rows of texts", confidence: "low" },
  tr: { mapping: "row", confidence: "low" },
  td: { mapping: "text", confidence: "low" },
  th: { mapping: "text", confidence: "low" },
  progress: { mapping: "progress", confidence: "medium" },
  section: { mapping: "its children", confidence: "low" },
  style: { mapping: "not drawn: there is no CSS", confidence: "none" },
  svg: { mapping: "not drawn: use an icon name (SPEC §6.7) or a PNG asset", confidence: "none" },
  canvas: { mapping: "not drawn: there is no canvas", confidence: "none" },
  video: { mapping: "not drawn: use the video node (SPEC §6.1, @steam-media sources)", confidence: "none" },
  iframe: { mapping: "not drawn", confidence: "none" },
};

/** The SPEC §3.2 media host group `@steam-media`. */
export const STEAM_MEDIA_HOSTS: ReadonlySet<string> = new Set([
  ...["shared", "cdn", "video", "clan", "store"].flatMap((a) => ["akamai.", "fastly.", "cloudflare.", "edgecast.", ""].map((b) => `${a}.${b}steamstatic.com`)),
  "steamcdn-a.akamaihd.net",
  "steamstore-a.akamaihd.net",
]);

/** Hosts in `https://` URL strings of `text`. */
export function urlHosts(text: string): Array<{ host: string; scheme: string; index: number }> {
  const out: Array<{ host: string; scheme: string; index: number }> = [];
  for (const m of text.matchAll(/\b(https?):\/\/([A-Za-z0-9.-]+)(?::\d+)?/g)) {
    out.push({ scheme: m[1]!, host: m[2]!.toLowerCase().replace(/\.$/, ""), index: m.index ?? 0 });
  }
  return out;
}

export function transformFile(source: string, opts: TransformOptions): TransformResult {
  const c = opts.collector;
  const sf = ts.createSourceFile(opts.file, source, ts.ScriptTarget.Latest, true, scriptKind(opts.file));
  const rw = new Rewriter(source);
  const declared = declaredNames(sf);
  const imports: string[] = [];
  const copies: string[] = [];
  const site = (n: ts.Node): Site => ({ file: opts.relFile, line: sf.getLineAndCharacterOfPosition(n.getStart(sf)).line + 1 });
  const add = (n: ts.Node, x: Omit<Construct, "file" | "line">): void => c.add({ ...site(n), ...x });
  const text = (n: ts.Node): string => rw.text(n.getStart(sf), n.end);

  // Names the converted file needs, unique in this file.
  const taken = new Set(declared);
  const alias = (name: string): string => {
    let a = name;
    for (let i = 1; taken.has(a) && !injected.has(a); i++) a = `${name}$bs${i === 1 ? "" : i}`;
    taken.add(a);
    return a;
  };
  const injected = new Map<string, string>();
  const use = (name: string): string => {
    let a = injected.get(name);
    if (!a) {
      a = alias(name);
      injected.set(name, a);
    }
    return a;
  };
  const DK = (): string => use("dk");
  const B = (): string => use("B");
  const HOST = (): string => use("host");

  // --- imports ---------------------------------------------------------------------------------
  const bindings = new Map<string, Binding>();
  for (const st of sf.statements) {
    if (!ts.isImportDeclaration(st) || !ts.isStringLiteral(st.moduleSpecifier)) continue;
    const spec = st.moduleSpecifier.text;
    const kind = moduleKind(spec);
    const clause = st.importClause;
    if (!clause) continue;
    if (clause.name) bindings.set(clause.name.text, { kind, module: spec, imported: "default", local: clause.name.text });
    const nb = clause.namedBindings;
    if (nb && ts.isNamespaceImport(nb)) bindings.set(nb.name.text, { kind, module: spec, imported: "*", local: nb.name.text });
    if (nb && ts.isNamedImports(nb)) {
      for (const el of nb.elements) bindings.set(el.name.text, { kind, module: spec, imported: (el.propertyName ?? el.name).text, local: el.name.text });
    }
  }
  const bound = (id: ts.Node, kind: ModuleKind, ...names: string[]): boolean => {
    if (!ts.isIdentifier(id)) return false;
    const b = bindings.get(id.text);
    return !!b && b.kind === kind && (names.length === 0 || names.includes(b.imported));
  };
  const boundAny = (id: ts.Node, kinds: ModuleKind[], ...names: string[]): boolean => kinds.some((k) => bound(id, k, ...names));
  const isFree = (name: string): boolean => !declared.has(name);

  // References per binding (value and type positions).
  const refs = new Map<string, number>();
  const typeRefs = new Map<string, number>();
  const consumed = new Map<string, number>();
  const countRefs = (node: ts.Node): void => {
    if (ts.isIdentifier(node) && bindings.has(node.text) && isValueReference(node)) {
      if (inTypePosition(node)) typeRefs.set(node.text, (typeRefs.get(node.text) ?? 0) + 1);
      else refs.set(node.text, (refs.get(node.text) ?? 0) + 1);
    }
    ts.forEachChild(node, countRefs);
  };
  countRefs(sf);
  const consume = (name: string, n = 1): void => {
    consumed.set(name, (consumed.get(name) ?? 0) + n);
  };

  // String constants of this file, for host inference.
  const localConsts = new Map<string, string[]>();
  const noteConst = (name: string, value: string): void => {
    const l = localConsts.get(name) ?? [];
    l.push(value);
    localConsts.set(name, l);
  };
  const collectConsts = (node: ts.Node): void => {
    if (ts.isVariableDeclaration(node) && ts.isIdentifier(node.name) && node.initializer) {
      const v = staticString(node.initializer);
      if (v !== undefined) noteConst(node.name.text, v);
    }
    ts.forEachChild(node, collectConsts);
  };
  collectConsts(sf);

  function staticString(e: ts.Expression): string | undefined {
    if (ts.isStringLiteral(e) || ts.isNoSubstitutionTemplateLiteral(e)) return e.text;
    if (ts.isTemplateExpression(e)) return e.head.text === "" ? undefined : e.head.text;
    if (ts.isBinaryExpression(e) && e.operatorToken.kind === ts.SyntaxKind.PlusToken) return staticString(e.left);
    if (ts.isParenthesizedExpression(e)) return staticString(e.expression);
    if (ts.isAsExpression(e) || ts.isSatisfiesExpression(e)) return staticString(e.expression);
    return undefined;
  }

  function urlCandidates(e: ts.Expression | undefined): string[] {
    if (!e) return [];
    const s = staticString(e);
    if (s !== undefined) return [s];
    if (ts.isIdentifier(e)) return localConsts.get(e.text) ?? opts.constants.get(e.text) ?? [];
    if (ts.isTemplateExpression(e) && e.head.text === "" && e.templateSpans[0] && ts.isIdentifier(e.templateSpans[0].expression)) {
      return urlCandidates(e.templateSpans[0].expression);
    }
    if (ts.isNewExpression(e) && ts.isIdentifier(e.expression) && e.expression.text === "URL") {
      const args = e.arguments ?? ts.factory.createNodeArray();
      return args.length > 1 ? urlCandidates(args[1]) : urlCandidates(args[0]);
    }
    if (ts.isCallExpression(e) && ts.isPropertyAccessExpression(e.expression) && ["toString", "concat", "replace"].includes(e.expression.name.text)) {
      return urlCandidates(e.expression.expression);
    }
    return [];
  }

  function noteFetch(node: ts.Node, urlArg: ts.Expression | undefined, via: string): void {
    const urls = urlCandidates(urlArg).filter((u) => /^https?:\/\//i.test(u));
    let any = false;
    for (const u of urls) {
      for (const h of urlHosts(u)) {
        any = true;
        if (h.scheme !== "https") {
          c.refusedHosts.set(h.host, "http:// URL: Bathysphere fetches https only (SPEC §5.4)");
          continue;
        }
        const problem = hostnameProblem(h.host);
        if (problem) {
          c.refusedHosts.set(h.host, problem);
          continue;
        }
        c.host(c.network, h.host, site(node));
      }
    }
    if (!any) c.dynamicFetches.push(site(node));
    add(node, {
      category: "network",
      name: via,
      mapping: urls.length ? `host.net.fetch (host${urls.length > 1 ? "s" : ""} ${[...new Set(urls.flatMap((u) => urlHosts(u).map((h) => h.host)))].join(", ")} added to manifest network)` : "host.net.fetch (the URL is computed: add its host to manifest network by hand)",
      confidence: urls.length ? "high" : "medium",
      ...(urls.length ? {} : { todo: `Add the host(s) ${via} contacts to manifest \`network\` (the URL is built at run time)` }),
    });
  }

  // --- the visitor -----------------------------------------------------------------------------
  let jsxSeen = false;
  const domSeen = new Map<string, { node: ts.Node; count: number }>();
  const attrSeen = new Map<string, { node: ts.Node; count: number }>();

  const visit = (node: ts.Node): void => {
    ts.forEachChild(node, visit);
    try {
      handle(node);
    } catch (e) {
      c.failures.push({ file: opts.relFile, error: `line ${site(node).line}: ${e instanceof Error ? e.message : String(e)}` });
    }
  };

  function handle(node: ts.Node): void {
    if (ts.isJsxElement(node) || ts.isJsxSelfClosingElement(node) || ts.isJsxFragment(node)) jsxSeen = true;
    if (ts.isJsxElement(node) || ts.isJsxSelfClosingElement(node)) return handleElement(node);
    if (ts.isJsxAttribute(node)) return handleAttribute(node);
    if (ts.isCallExpression(node)) return handleCall(node);
    if (ts.isNewExpression(node)) return handleNew(node);
    if (ts.isPropertyAccessExpression(node)) return handleMember(node);
    if (ts.isIdentifier(node)) return handleIdentifier(node);
    if (ts.isClassDeclaration(node) || ts.isClassExpression(node)) return handleClass(node);
  }

  // JSX ---------------------------------------------------------------------------------------

  function handleElement(el: ts.JsxElement | ts.JsxSelfClosingElement): void {
    const opening = ts.isJsxElement(el) ? el.openingElement : el;
    const tag = opening.tagName;
    if (ts.isIdentifier(tag) && /^[a-z]/.test(tag.text)) {
      const seen = domSeen.get(tag.text);
      if (seen) seen.count++;
      else domSeen.set(tag.text, { node: el, count: 1 });
      return;
    }
    if (!ts.isIdentifier(tag)) return;
    const b = bindings.get(tag.text);
    if (!b || b.kind !== "ui") return;
    const name = b.imported;
    const spreads = opening.attributes.properties.some((p) => ts.isJsxSpreadAttribute(p));
    let rule = COMPONENT_RULES[name];
    if (name === "Field" && rule) {
      const kids = ts.isJsxElement(el) ? el.children : ts.factory.createNodeArray<ts.JsxChild>();
      const elementKids = kids.some((k) => ts.isJsxElement(k) || ts.isJsxSelfClosingElement(k) || ts.isJsxFragment(k) || (ts.isJsxExpression(k) && !!k.expression && hasJsx(k.expression)));
      const anyKids = kids.some((k) => !(ts.isJsxText(k) && k.text.trim() === "") && !(ts.isJsxExpression(k) && !k.expression));
      if (!elementKids) rule = anyKids ? FIELD_TEXT_RULE : FIELD_LABEL_RULE;
    }
    if (!rule) {
      const rt = RUNTIME_COMPONENTS[name];
      add(el, {
        category: "ui",
        name,
        mapping: rt ? `${rt.mapping} (drawn by the compatibility runtime, src/decky/ui.ts)` : UI_EXPORTS.includes(name) ? "drawn by the compatibility runtime (src/decky/ui.ts)" : "not available: a stub that draws nothing (src/decky/missing.ts)",
        confidence: rt?.confidence ?? (UI_EXPORTS.includes(name) ? "low" : "none"),
        ...(UI_EXPORTS.includes(name) ? {} : { todo: `Replace <${name}> with Bathysphere nodes` }),
      });
      return;
    }
    if (spreads) {
      add(el, { category: "ui", name, mapping: `kept as <${name}> for the compatibility runtime (it has spread props, so the codemod cannot map them): ${rule.note}`, confidence: "medium" });
      return;
    }
    rewriteElement(el, opening, name, rule);
  }

  function rewriteElement(el: ts.JsxElement | ts.JsxSelfClosingElement, opening: ts.JsxOpeningElement | ts.JsxSelfClosingElement, deckyName: string, ruleIn: ComponentRule): void {
    let rule = ruleIn;
    const attrs = new Map<string, string>();
    const raw = new Map<string, ts.JsxAttribute>();
    for (const p of opening.attributes.properties) {
      if (!ts.isJsxAttribute(p)) continue;
      const n = p.name.getText(sf);
      raw.set(n, p);
      attrs.set(n, attrExpr(p));
    }
    const hasChildren = ts.isJsxElement(el) && el.children.some((k) => !(ts.isJsxText(k) && k.text.trim() === "") && !(ts.isJsxExpression(k) && !k.expression));
    // Focusable: a row when its children flow horizontally, a card when it takes A itself.
    if (deckyName === "Focusable") {
      const flow = raw.get("flow-children");
      const flowText = flow?.initializer && ts.isStringLiteral(flow.initializer) ? flow.initializer.text : "";
      const styleText = raw.get("style")?.getText(sf) ?? "";
      const horizontal = /horizontal|row/.test(flowText) || (/display\s*:\s*["']flex["']/.test(styleText) && !/flexDirection\s*:\s*["']column["']/.test(styleText));
      const act = attrs.has("onActivate") || attrs.has("onClick") || attrs.has("onOKButton");
      if (act) {
        rule = { ...rule, to: "Card", props: { ...rule.props, onActivate: { to: "onClick" }, onClick: { to: "onClick" }, onOKButton: { to: "onClick" } }, confidence: "low", note: "a card that takes A (a Bathysphere card cannot hold controls: if it does, the card's onClick is dropped)" };
      } else if (horizontal) {
        rule = { ...rule, to: "Row", note: "a row (flow-children=\"horizontal\")" };
      }
    }
    // ButtonItem without children: Decky's label is the button's text.
    if ((deckyName === "ButtonItem") && !hasChildren && attrs.has("label")) {
      rule = { ...rule, props: { ...rule.props, label: { to: "label" } } };
    }
    const keyExpr = attrs.get("key");
    const pos = sf.getLineAndCharacterOfPosition(el.getStart(sf));
    const idBase = JSON.stringify(`${opts.relFile}:${pos.line + 1}:${pos.character + 1}`);
    const id = keyExpr ? `${idBase} + ":" + ${paren(keyExpr)}` : idBase;
    const get = (n: string): string | undefined => attrs.get(n);
    const dk = DK();
    const fix = (tpl: string): string => tpl.replace(/\bdk\./g, `${dk}.`).replace(/<B\./g, `<${B()}.`).replace(/<\/B\./g, `</${B()}.`);

    const out: Array<[string, string]> = [];
    const outNames = new Set<string>();
    const dropped: Record<string, string> = {};
    const before: string[] = [];
    const after: string[] = [];
    const push = (to: string, value: string): void => {
      if (outNames.has(to)) return;
      outNames.add(to);
      out.push([to, value]);
    };
    for (const [n, value] of attrs) {
      if (n === "key") {
        push("key", value);
        continue;
      }
      const r: PropRule | undefined = rule.props[n];
      if (!r) {
        dropped[n] = n.startsWith("on") ? "no such handler on the Bathysphere node" : "no Bathysphere equivalent";
        continue;
      }
      if ("drop" in r) {
        dropped[n] = r.drop;
        continue;
      }
      if ("use" in r) continue;
      if ("caption" in r) {
        (r.caption === "before" ? before : after).push(`{${dk}.caption(${value})}`);
        continue;
      }
      let v = r.tpl ? expand(fix(r.tpl), value, get, id) : value;
      if (rule.uncontrolled && n === rule.uncontrolled.onChange && !attrs.has(rule.uncontrolled.prop)) v = `${dk}.uncontrolledChange(${id}, ${paren(v)})`;
      push(r.to, v);
    }
    if (rule.uncontrolled && !attrs.has(rule.uncontrolled.prop) && !attrs.has(rule.uncontrolled.onChange)) push(rule.uncontrolled.onChange, `${dk}.uncontrolledChange(${id}, undefined)`);
    for (const [k, spec] of Object.entries(rule.extraWhen ?? {})) {
      if (attrs.has(k)) push(spec.attr, expand(fix(spec.tpl), undefined, get, id));
    }
    for (const [k, tpl] of Object.entries(rule.required ?? {})) {
      if (outNames.has(k)) continue;
      push(k, expand(fix(tpl), undefined, get, id));
    }
    // Children.
    let children = "";
    if (ts.isJsxElement(el) && rule.children !== "drop") children = rw.text(el.openingElement.end, el.closingElement.getStart(sf));
    if (rule === FIELD_TEXT_RULE && ts.isJsxElement(el) && hasChildren) {
      push("value", `${dk}.text(<>${rw.text(el.openingElement.end, el.closingElement.getStart(sf))}</>)`);
      children = "";
    }
    const prepend: string[] = [];
    if (rule.prepend && templateRefs(rule.prepend).every((r) => attrs.has(r))) prepend.push(`{${expand(fix(rule.prepend), undefined, get, id)}}`);
    if (rule.content) children = `{${expand(fix(rule.content), undefined, get, id)}}`;

    const attrText = out.map(([n, v]) => (/^"(?:[^"\\]|\\.)*"$/.test(v) && !v.includes("\\") ? `${n}=${v}` : `${n}={${v}}`)).join(" ");
    let elementText: string;
    if (rule.to === null) {
      elementText = `<>${prepend.join("")}${children}</>`;
    } else {
      const tagName = `${B()}.${rule.to}`;
      const inner = prepend.join("") + children;
      elementText = inner.trim() === "" ? `<${tagName}${attrText ? ` ${attrText}` : ""} />` : `<${tagName}${attrText ? ` ${attrText}` : ""}>${inner}</${tagName}>`;
    }
    if (before.length || after.length) elementText = `<>${before.join("")}${elementText}${after.join("")}</>`;
    rw.replace(el.getStart(sf), el.end, elementText);
    consume(opening.tagName.getText(sf), ts.isJsxElement(el) ? 2 : 1);
    add(el, {
      category: "ui",
      name: deckyName,
      mapping: rule.to === null ? `its children (${rule.note})` : `${rule.to}: ${rule.note}`,
      confidence: rule.confidence,
      ...(Object.keys(dropped).length ? { dropped } : {}),
    });
  }

  function attrExpr(a: ts.JsxAttribute): string {
    const init = a.initializer;
    if (!init) return "true";
    if (ts.isStringLiteral(init)) return JSON.stringify(init.text);
    if (ts.isJsxExpression(init)) return init.expression ? text(init.expression) : "undefined";
    return text(init);
  }

  function handleAttribute(a: ts.JsxAttribute): void {
    const n = a.name.getText(sf);
    if (n === "className" || n === "style" || n === "dangerouslySetInnerHTML") {
      const seen = attrSeen.get(n);
      if (seen) seen.count++;
      else attrSeen.set(n, { node: a, count: 1 });
    }
  }

  // Calls ---------------------------------------------------------------------------------------

  function typeArgs(call: ts.CallExpression): [string | undefined, string | undefined] {
    const ta = call.typeArguments;
    if (!ta || ta.length === 0) return [undefined, undefined];
    return [ta[0] ? ta[0].getText(sf) : undefined, ta[1] ? ta[1].getText(sf) : undefined];
  }

  function backendRef(name: string, legacy: boolean): string {
    const obj = use(legacy ? "backendLegacy" : "backend");
    return /^[A-Za-z_$][\w$]*$/.test(name) ? `${obj}.${name}` : `${obj}[${JSON.stringify(name)}]`;
  }

  function memberChain(e: ts.Expression): string[] | undefined {
    const out: string[] = [];
    let cur: ts.Expression = e;
    for (;;) {
      if (ts.isPropertyAccessExpression(cur)) {
        out.unshift(cur.name.text);
        cur = cur.expression;
      } else if (ts.isElementAccessExpression(cur) && ts.isStringLiteral(cur.argumentExpression)) {
        out.unshift(cur.argumentExpression.text);
        cur = cur.expression;
      } else if (ts.isParenthesizedExpression(cur) || ts.isAsExpression(cur) || ts.isNonNullExpression(cur) || ts.isTypeAssertionExpression(cur) || ts.isSatisfiesExpression(cur)) {
        cur = cur.expression;
      } else if (ts.isIdentifier(cur)) {
        out.unshift(cur.text);
        return out;
      } else if (cur.kind === ts.SyntaxKind.ThisKeyword) {
        out.unshift("this");
        return out;
      } else return undefined;
    }
  }

  /** `SteamClient.X.Y` (also through `window.SteamClient`), as `X.Y`. */
  function steamClientMethod(chain: string[] | undefined): string | undefined {
    if (!chain) return undefined;
    let i = 0;
    if ((chain[0] === "window" || chain[0] === "globalThis") && isFree(chain[0])) i = 1;
    if (chain[i] !== "SteamClient" || (i === 0 && !isFree("SteamClient"))) return undefined;
    const rest = chain.slice(i + 1);
    return rest.length >= 2 ? `${rest[0]}.${rest[1]}` : undefined;
  }

  function handleCall(call: ts.CallExpression): void {
    const callee = call.expression;
    const args = call.arguments;
    // callable("name")
    if (bound(callee, "api", "callable")) {
      const [argsType, resultType] = typeArgs(call);
      const a0 = args[0];
      if (a0 && (ts.isStringLiteral(a0) || ts.isNoSubstitutionTemplateLiteral(a0))) {
        c.backendUse(a0.text, false, site(call), argsType, resultType);
        rw.replace(call.getStart(sf), call.end, backendRef(a0.text, false));
        consume((callee as ts.Identifier).text);
        add(call, { category: "backend", name: `callable("${a0.text}")`, mapping: `a stub in src/decky/backend.ts (rejects with ENOTSUP until ported)`, confidence: "none" });
      } else {
        add(call, { category: "backend", name: "callable(<computed name>)", mapping: "the runtime's callable() stand-in (rejects with ENOTSUP)", confidence: "none", todo: "Port the Python method behind this computed callable() name" });
      }
      return;
    }
    // call("name", ...args)
    if (bound(callee, "api", "call")) {
      const [argsType, resultType] = typeArgs(call);
      const a0 = args[0];
      if (a0 && (ts.isStringLiteral(a0) || ts.isNoSubstitutionTemplateLiteral(a0))) {
        c.backendUse(a0.text, false, site(call), argsType, resultType);
        const rest = args.slice(1).map((a) => text(a)).join(", ");
        rw.replace(call.getStart(sf), call.end, `${backendRef(a0.text, false)}(${rest})`);
        consume((callee as ts.Identifier).text);
        add(call, { category: "backend", name: `call("${a0.text}")`, mapping: "a stub in src/decky/backend.ts (rejects with ENOTSUP until ported)", confidence: "none" });
      } else {
        add(call, { category: "backend", name: "call(<computed name>)", mapping: "the runtime's call() stand-in (rejects with ENOTSUP)", confidence: "none", todo: "Port the Python method behind this computed call() name" });
      }
      return;
    }
    if (ts.isPropertyAccessExpression(callee)) {
      const m = callee.name.text;
      // v3 serverAPI.callPluginMethod("name", args)
      if (m === "callPluginMethod") {
        const a0 = args[0];
        if (a0 && (ts.isStringLiteral(a0) || ts.isNoSubstitutionTemplateLiteral(a0))) {
          const [argsType, resultType] = typeArgs(call);
          c.backendUse(a0.text, true, site(call), argsType, resultType);
          const rest = args[1] ? text(args[1]) : "";
          rw.replace(call.getStart(sf), call.end, `${backendRef(a0.text, true)}(${rest})`);
          add(call, { category: "backend", name: `callPluginMethod("${a0.text}")`, mapping: "a stub in src/decky/backend.ts that resolves {success: false} until ported", confidence: "none" });
        } else {
          add(call, { category: "backend", name: "callPluginMethod(<computed name>)", mapping: "the runtime's serverAPI stand-in (resolves {success: false})", confidence: "none", todo: "Port the Python method behind this computed callPluginMethod() name" });
        }
        return;
      }
      if (m === "callServerMethod") {
        add(call, { category: "backend", name: "serverAPI.callServerMethod", mapping: "the runtime's stand-in: http_request → host.net.fetch, other server methods resolve {success: false}", confidence: "low", todo: "Replace callServerMethod with host.net.fetch or a broker method" });
        return;
      }
      // toaster.toast(...)
      const recv = callee.expression;
      const isToaster = m === "toast" && (bound(recv, "api", "toaster") || (ts.isPropertyAccessExpression(recv) && recv.name.text === "toaster"));
      if (isToaster) {
        const arg = args[0] ? text(args[0]) : "{}";
        rw.replace(call.getStart(sf), call.end, `${HOST()}.toasts.show(${DK()}.toast(${arg})).catch(${DK()}.ignore)`);
        if (ts.isIdentifier(recv)) consume(recv.text);
        c.permit("notifications", "toaster.toast → host.toasts.show");
        c.feature("toasts");
        add(call, { category: "dialogs", name: "toaster.toast", mapping: "host.toasts.show({title, body, durationMs}) (1/s, 10/min; title ≤ 64 and body ≤ 300 chars, icons and click handlers are not shown)", confidence: "high" });
        return;
      }
      // routerHook.*
      const isRouterHook = bound(recv, "api", "routerHook") || (ts.isPropertyAccessExpression(recv) && recv.name.text === "routerHook");
      if (isRouterHook) return handleRouterHook(call, m);
      // Navigation.X / Router.X
      if (boundAny(recv, ["ui"], "Navigation", "Router", "NavigationStore")) return handleNavigation(call, m);
      // serverAPI.fetchNoCors (v3: returns {success, result})
      if (m === "fetchNoCors") {
        noteFetch(call, args[0], "serverAPI.fetchNoCors");
        c.permit("network", "fetchNoCors → host.net.fetch");
        c.feature("net");
        return;
      }
      if (["openFilePicker", "openFilePickerV2", "executeInTab", "injectCssIntoTab", "removeCssFromTab"].includes(m) && ts.isPropertyAccessExpression(callee) && /server|api/i.test(callee.expression.getText(sf))) {
        add(call, { category: "l3", name: `serverAPI.${m}`, mapping: m.startsWith("openFile") ? "not supported: plugins only see their own files (host.fs)" : "not supported: plugins cannot run code or CSS inside Steam", confidence: "none", contribution: "not supported", todo: `Remove serverAPI.${m}` });
        return;
      }
      // navigator.clipboard.writeText(x)
      const chain = memberChain(callee);
      if (chain && chain.join(".").match(/^(window\.)?navigator\.clipboard\.writeText$/) && isFree(chain[0]!)) {
        rw.replace(call.getStart(sf), call.end, `${HOST()}.clipboard.write(String(${args[0] ? text(args[0]) : '""'}))`);
        c.permit("clipboard.write", "navigator.clipboard.writeText → host.clipboard.write");
        c.feature("clipboard");
        add(call, { category: "browser", name: "navigator.clipboard.writeText", mapping: "host.clipboard.write (within 2 s of a press, ≤ 64 KiB)", confidence: "high" });
        return;
      }
      if (chain && /^(window\.)?document\.execCommand$/.test(chain.join(".")) && isFree(chain[0]!)) {
        add(call, { category: "browser", name: "document.execCommand", mapping: "nothing (no DOM); copying text is host.clipboard.write (permission clipboard.write)", confidence: "none", todo: "Replace document.execCommand with host.clipboard.write" });
        return;
      }
      if (chain && /^window\.open$/.test(chain.join(".")) && isFree("window")) {
        c.permit("ui.openUrl", "window.open → host.ui.openUrl");
        c.feature("openurl");
        add(call, { category: "browser", name: "window.open", mapping: "host.ui.openUrl (the user confirms; https only)", confidence: "medium" });
        return;
      }
      // SteamClient.X.Y(...)
      const sm = steamClientMethod(chain);
      if (sm) {
        const mp = steamMapping(sm);
        if (mp.permission) c.permit(mp.permission, `SteamClient.${sm}`);
        if (mp.feature) {
          c.feature(mp.feature);
          if (mp.feature === "steam-call") c.permit("steam.shim", `SteamClient.${sm} through steam.call`);
        }
        add(call, { category: "steam", name: `SteamClient.${sm}`, mapping: mp.mapping, confidence: mp.confidence, ...(mp.confidence === "none" || mp.confidence === "low" ? { todo: `Replace SteamClient.${sm}` } : {}) });
        return;
      }
      // React.createElement etc. are fine (the runtime's React).
    }
    if (ts.isIdentifier(callee)) {
      const b = bindings.get(callee.text);
      const name = b?.imported ?? callee.text;
      if (b?.kind === "api" || b?.kind === "ui") {
        if (name === "definePlugin") return handleDefinePlugin(call);
        if (name === "showModal" && b.kind === "ui") return handleShowModal(call);
        if (name === "fetchNoCors" && b.kind === "api") {
          noteFetch(call, args[0], "fetchNoCors");
          rw.replace(call.getStart(sf), call.end, `${HOST()}.net.fetch(${args[0] ? text(args[0]) : '""'}${args[1] ? `, ${DK()}.fetchInit(${text(args[1])})` : ""})`);
          consume(callee.text);
          c.permit("network", "fetchNoCors → host.net.fetch");
          return;
        }
        if (name === "addEventListener" && b.kind === "api") {
          const ev = args[0] && ts.isStringLiteral(args[0]) ? args[0].text : "<computed>";
          add(call, { category: "backend", name: `addEventListener("${ev}")`, mapping: "never fires: the Python backend that emitted it does not run (the stand-in keeps the listener)", confidence: "none", todo: `Move the work behind the backend event "${ev}" into the plugin (timers, host events) and call the listener from there` });
          return;
        }
        if (name === "removeEventListener" && b.kind === "api") return;
        if (["openFilePicker", "openFilePickerV2"].includes(name)) {
          add(call, { category: "l3", name, mapping: "not supported: Bathysphere has no file picker; plugins see only their own files (host.fs)", confidence: "none", contribution: "not supported", todo: `Remove ${name}` });
          return;
        }
        if (["executeInTab", "injectCssIntoTab", "removeCssFromTab"].includes(name)) {
          add(call, { category: "l3", name, mapping: "not supported: plugins cannot run code or CSS inside Steam (SPEC §0)", confidence: "none", contribution: "not supported", todo: `Remove ${name}` });
          return;
        }
        if (name === "useQuickAccessVisible") {
          add(call, { category: "react", name: "useQuickAccessVisible", mapping: "always true: a surface renders only while it is open", confidence: "medium" });
          return;
        }
        if (name === "showContextMenu") {
          add(call, { category: "dialogs", name: "showContextMenu", mapping: "a modal with the menu's items as buttons", confidence: "low" });
          return;
        }
        if (name === "sleep") return;
        if (L3_FUNCTIONS.has(name)) {
          const ctxText = contextText(call);
          const contrib = closestContribution(ctxText);
          add(call, {
            category: "l3",
            name,
            mapping: PATCH_FUNCTIONS.has(name) ? "does nothing: patching Steam's code is L3-only" : "finds nothing (undefined): Steam's webpack modules are L3-only",
            confidence: "none",
            contribution: contrib ?? "not supported",
            todo: contrib ? `Replace ${name}() with a ${contrib} contribution (L3, drawn by shim-l3 from your tree)` : `Remove ${name}(): Steam's internals are not available to plugins`,
          });
          return;
        }
      }
      if (b?.kind === "react-dom" && name === "createPortal") {
        add(call, { category: "react", name: "createPortal", mapping: "draws nothing: there is no DOM to portal into", confidence: "none", todo: "Render the portal's content in the surface tree instead" });
        return;
      }
      if (b?.kind === "react" && name === "createContext") {
        add(call, { category: "react", name: "createContext", mapping: "context through the compatibility runtime (providers work: elements render top-down)", confidence: "medium" });
        return;
      }
      // fetch(url) (the global)
      if (callee.text === "fetch" && isFree("fetch")) {
        noteFetch(call, args[0], "fetch");
        rw.replace(call.getStart(sf), call.end, `${HOST()}.net.fetch(${args[0] ? text(args[0]) : '""'}${args[1] ? `, ${DK()}.fetchInit(${text(args[1])})` : ""})`);
        c.permit("network", "fetch → host.net.fetch");
        return;
      }
      if (callee.text === "require" && isFree("require")) {
        add(call, { category: "deps", name: "require()", mapping: "CommonJS require does not exist in the sandbox; use an import", confidence: "none", todo: "Replace require() with an import" });
      }
    }
    if (call.expression.kind === ts.SyntaxKind.ImportKeyword) {
      add(call, { category: "deps", name: "import()", mapping: "bundled by esbuild into main.js (the runtime has no module loader)", confidence: "medium" });
    }
  }

  function contextText(node: ts.Node): string {
    // The enclosing top-level statement plus the file name: enough to guess what an L3 lookup is for.
    let n: ts.Node = node;
    while (n.parent && n.parent !== sf) n = n.parent;
    return `${opts.relFile}\n${n.getText(sf).slice(0, 4000)}`;
  }

  function handleRouterHook(call: ts.CallExpression, m: string): void {
    const args = call.arguments;
    if (m === "addRoute") {
      const path = args[0] ? urlCandidatesPath(args[0]) : undefined;
      const comp = args[1] ? args[1].getText(sf) : "undefined";
      const exactArg = args[2] && ts.isObjectLiteralExpression(args[2]) ? args[2].properties.find((p) => p.name?.getText(sf) === "exact") : undefined;
      const exact = !(exactArg && ts.isPropertyAssignment(exactArg) && exactArg.initializer.kind === ts.SyntaxKind.FalseKeyword);
      if (path) c.routes.push({ path, component: comp, exact, site: site(call) });
      add(call, {
        category: "navigation",
        name: `routerHook.addRoute(${path ? JSON.stringify(path) : "<computed>"})`,
        mapping: path ? `a page of its own: panel "${routeId(path)}" in Bathysphere Home (L1); Navigate() to it opens it as a modal` : "registered at run time, but no panel was generated (the path is computed)",
        confidence: path ? "medium" : "low",
        contribution: "panels (L1)",
        ...(path ? {} : { todo: "Add a panel for this computed route by hand" }),
      });
      return;
    }
    if (m === "addPatch") {
      const path = args[0] ? urlCandidatesPath(args[0]) ?? "<computed>" : "<computed>";
      const contrib = closestContribution(`${path}\n${contextText(call)}`) ?? (/^\/library\/app/.test(path) ? "gamePageSections" : undefined);
      add(call, {
        category: "l3",
        name: `routerHook.addPatch(${JSON.stringify(path)})`,
        mapping: "does nothing: patching Steam's pages is L3-only",
        confidence: "none",
        contribution: contrib ?? "not supported",
        todo: contrib ? `Replace the ${path} patch with a ${contrib} contribution (shim-l3 draws your tree on Steam's page and in Home)` : `Remove the ${path} patch: Steam's pages cannot be patched`,
      });
      return;
    }
    if (m === "addGlobalComponent") {
      const nm = (args[0] ? urlCandidatesPath(args[0]) : undefined) ?? "<computed>";
      const contrib = closestContribution(contextText(call));
      add(call, { category: "l3", name: `routerHook.addGlobalComponent("${nm}")`, mapping: "not mounted: components inside Steam are L3-only", confidence: "none", contribution: contrib ?? "not supported", todo: contrib ? `Replace the global component with a ${contrib} contribution` : "Remove the global component" });
      return;
    }
    if (["removeRoute", "removePatch", "removeGlobalComponent"].includes(m)) return;
    add(call, { category: "navigation", name: `routerHook.${m}`, mapping: "no equivalent", confidence: "none" });
  }

  function urlCandidatesPath(e: ts.Expression): string | undefined {
    const s = staticString(e);
    if (s !== undefined && (ts.isStringLiteral(e) || ts.isNoSubstitutionTemplateLiteral(e))) return s;
    if (ts.isIdentifier(e)) {
      const v = localConsts.get(e.text) ?? opts.constants.get(e.text);
      if (v && v.length === 1) return v[0];
    }
    return undefined;
  }

  function handleNavigation(call: ts.CallExpression, m: string): void {
    const mp = ROUTER_MEMBERS[m] ?? { mapping: "no equivalent: Steam's navigation is not available to plugins", confidence: "none" as Confidence };
    if (m === "NavigateToExternalWeb" && call.arguments[0]) {
      rw.replace(call.getStart(sf), call.end, `${HOST()}.ui.openUrl(${text(call.arguments[0])}).catch(${DK()}.ignore)`);
      consume((call.expression as ts.PropertyAccessExpression).expression.getText(sf));
      c.permit("ui.openUrl", "Navigation.NavigateToExternalWeb → host.ui.openUrl");
    } else if (mp.permission) {
      c.permit(mp.permission, `Navigation.${m}`);
    }
    if (mp.feature) c.feature(mp.feature);
    const target = m === "Navigate" && call.arguments[0] ? urlCandidatesPath(call.arguments[0]) ?? text(call.arguments[0]) : undefined;
    add(call, { category: "navigation", name: `Navigation.${m}${target !== undefined ? `(${target.startsWith("/") ? JSON.stringify(target) : "…"})` : ""}`, mapping: mp.mapping, confidence: mp.confidence });
  }

  function handleShowModal(call: ts.CallExpression): void {
    const arg = call.arguments[0];
    const inner = arg && (ts.isParenthesizedExpression(arg) ? arg.expression : arg);
    const el = inner && (ts.isJsxElement(inner) ? inner.openingElement : ts.isJsxSelfClosingElement(inner) ? inner : undefined);
    if (inner && el && ts.isIdentifier(el.tagName) && bound(el.tagName, "ui", "ConfirmModal") && !el.attributes.properties.some(ts.isJsxSpreadAttribute)) {
      const attrs = new Map<string, string>();
      for (const p of el.attributes.properties) if (ts.isJsxAttribute(p)) attrs.set(p.name.getText(sf), attrExpr(p));
      const children = ts.isJsxElement(inner) ? rw.text(inner.openingElement.end, inner.closingElement.getStart(sf)) : "";
      const dk = DK();
      const body = attrs.has("strDescription") && children.trim() === "" ? `${dk}.dialogBody(${attrs.get("strDescription")})` : children.trim() !== "" ? `${dk}.dialogBody(<>${attrs.has("strDescription") ? `{${attrs.get("strDescription")}}{"\\n"}` : ""}${children}</>)` : `${dk}.dialogBody(undefined)`;
      const fields = [
        `title: ${dk}.dialogTitle(${attrs.get("strTitle") ?? "undefined"})`,
        `body: ${body}`,
        `ok: ${dk}.buttonText(${attrs.get("strOKButtonText") ?? "undefined"}, "OK")`,
      ];
      if (attrs.has("strCancelButtonText")) fields.push(`cancel: ${dk}.buttonText(${attrs.get("strCancelButtonText")})`);
      if (attrs.has("bDestructiveWarning")) fields.push(`destructive: !!${paren(attrs.get("bDestructiveWarning")!)}`);
      const onOK = attrs.get("onOK");
      const onCancel = attrs.get("onCancel");
      const then = `.then((ok) => (ok ? ${onOK ? `${paren(onOK)}()` : "undefined"} : ${onCancel ? `${paren(onCancel)}()` : "undefined"}))`;
      rw.replace(call.getStart(sf), call.end, `void ${HOST()}.ui.confirm({ ${fields.join(", ")} })${then}.catch(${dk}.reportError)`);
      consume((call.expression as ts.Identifier).text);
      consume(el.tagName.text, ts.isJsxElement(inner) ? 2 : 1);
      const dropped: Record<string, string> = {};
      for (const k of attrs.keys()) {
        if (!["strTitle", "strDescription", "strOKButtonText", "strCancelButtonText", "bDestructiveWarning", "onOK", "onCancel", "key"].includes(k)) dropped[k] = "no equivalent in a host confirm dialog";
      }
      add(call, { category: "dialogs", name: "showModal(<ConfirmModal>)", mapping: "host.ui.confirm({title, body, ok, cancel, destructive}) → onOK/onCancel (the body is plain text, ≤ 4 KiB)", confidence: "high", ...(Object.keys(dropped).length ? { dropped } : {}) });
      return;
    }
    add(call, { category: "dialogs", name: "showModal(<custom>)", mapping: "a Bathysphere modal over the current surface (ui.modal.open) drawing the element; it gets closeModal", confidence: "medium" });
  }

  function handleDefinePlugin(call: ts.CallExpression): void {
    const fn = call.arguments[0];
    const info: NonNullable<Collector["entry"]> = { ...site(call), onDismount: false, alwaysRender: false, serverApi: false, titleControls: false };
    let obj: ts.ObjectLiteralExpression | undefined;
    if (fn && (ts.isArrowFunction(fn) || ts.isFunctionExpression(fn))) {
      info.serverApi = fn.parameters.length > 0;
      if (ts.isArrowFunction(fn) && !ts.isBlock(fn.body)) {
        let b: ts.Expression = fn.body;
        while (ts.isParenthesizedExpression(b)) b = b.expression;
        if (ts.isObjectLiteralExpression(b)) obj = b;
      } else if (ts.isBlock(fn.body)) {
        for (const st of fn.body.statements) {
          if (ts.isReturnStatement(st) && st.expression) {
            let b: ts.Expression = st.expression;
            while (ts.isParenthesizedExpression(b)) b = b.expression;
            if (ts.isObjectLiteralExpression(b)) obj = b;
          }
        }
      }
    } else if (fn && ts.isObjectLiteralExpression(fn)) obj = fn;
    if (obj) {
      for (const p of obj.properties) {
        const key = p.name?.getText(sf);
        const value = ts.isPropertyAssignment(p) ? p.initializer : undefined;
        if (key === "name" && value) info.name = jsxText(value) || value.getText(sf);
        if ((key === "title" || key === "titleView") && value) {
          const t = jsxText(value);
          if (t && (key === "titleView" || !info.title)) info.title = t;
          let controls = false;
          const v = (n: ts.Node): void => {
            if ((ts.isJsxElement(n) || ts.isJsxSelfClosingElement(n)) && ts.isIdentifier((ts.isJsxElement(n) ? n.openingElement : n).tagName)) {
              const nm = bindings.get(((ts.isJsxElement(n) ? n.openingElement : n).tagName as ts.Identifier).text)?.imported;
              if (nm && /Button|Toggle|Dropdown|Slider|Focusable/.test(nm)) controls = true;
            }
            ts.forEachChild(n, v);
          };
          v(value);
          if (controls) info.titleControls = true;
        }
        if (key === "content" && value) info.content = value.getText(sf);
        if (key === "icon" && value) info.icon = value.getText(sf);
        if (key === "onDismount") info.onDismount = true;
        if (key === "alwaysRender") info.alwaysRender = true;
      }
    }
    c.entry = info;
    add(call, { category: "entry", name: "definePlugin", mapping: "Bathysphere definePlugin in src/main.tsx: activate runs the Decky callback, panel \"main\" draws `content`, deactivate calls onDismount", confidence: "high" });
    if (info.content !== undefined) add(call, { category: "entry", name: "content", mapping: "the panel \"main\" (Bathysphere Home, the overlay and the phone; also a Quick Access tab with --qam)", confidence: "high" });
    if (info.title !== undefined) add(call, { category: "entry", name: "titleView", mapping: `the panel title "${info.title}"`, confidence: info.titleControls ? "low" : "high", ...(info.titleControls ? { todo: "titleView held controls (a button?): Bathysphere draws the panel title itself, so put them in the panel" } : {}) });
    if (info.icon !== undefined) add(call, { category: "entry", name: "icon", mapping: "a React icon cannot be a manifest icon: the manifest icon is a PNG/JPEG/WebP under assets/ (see the Manifest section)", confidence: "low" });
    if (info.onDismount) add(call, { category: "entry", name: "onDismount", mapping: "deactivate (2 s timeout)", confidence: "high" });
    if (info.alwaysRender) add(call, { category: "entry", name: "alwaysRender", mapping: "no equivalent: surfaces render while open", confidence: "medium" });
    if (info.serverApi) add(call, { category: "entry", name: "definePlugin((serverApi) => …)", mapping: "decky-frontend-lib v3: the runtime passes a serverAPI stand-in (callPluginMethod → backend stubs, routerHook, toaster, fetchNoCors)", confidence: "medium" });
  }

  function handleNew(n: ts.NewExpression): void {
    if (ts.isIdentifier(n.expression) && (n.expression.text === "WebSocket" || n.expression.text === "EventSource" || n.expression.text === "XMLHttpRequest" || n.expression.text === "Worker") && isFree(n.expression.text)) {
      add(n, { category: "browser", name: `new ${n.expression.text}`, mapping: "not available in the sandbox (only host.net.fetch reaches the network)", confidence: "none", todo: `Replace ${n.expression.text} with host.net.fetch` });
    }
  }

  // Member access: CSS class maps, Router.MainRunningApp ------------------------------------------

  const classUses = new Map<string, { node: ts.Node; count: number }>();
  function handleMember(pa: ts.PropertyAccessExpression): void {
    const recv = pa.expression;
    if (ts.isIdentifier(recv)) {
      const b = bindings.get(recv.text);
      if (b?.kind === "ui" && /Classes$|^classMap$/.test(b.imported)) {
        const k = `${b.imported}`;
        const s = classUses.get(k);
        if (s) s.count++;
        else classUses.set(k, { node: pa, count: 1 });
        return;
      }
      if (b?.kind === "ui" && (b.imported === "Router" || b.imported === "Navigation") && (pa.name.text === "MainRunningApp" || pa.name.text === "RunningApps")) {
        if (ts.isCallExpression(pa.parent) && pa.parent.expression === pa) return;
        const mp = ROUTER_MEMBERS[pa.name.text]!;
        c.permit(mp.permission!, `Router.${pa.name.text}`);
        c.feature(mp.feature!);
        add(pa, { category: "steam", name: `Router.${pa.name.text}`, mapping: mp.mapping, confidence: mp.confidence });
      }
    }
  }

  // Free identifiers: browser and Steam globals ----------------------------------------------------

  const globalUses = new Map<string, { node: ts.Node; count: number }>();
  function handleIdentifier(id: ts.Identifier): void {
    const name = id.text;
    const g = BROWSER_GLOBALS[name];
    const steamGlobal = STEAM_GLOBALS.has(name);
    if (!g && !steamGlobal) return;
    if (!isFree(name) || !isValueReference(id) || inTypePosition(id)) return;
    const p = id.parent;
    if (ts.isPropertyAccessExpression(p) && p.name === id) return;
    const replacement = g ? use(g.to) : `${use("dkSteamGlobals")}.${name}`;
    if (ts.isShorthandPropertyAssignment(p)) rw.replace(id.getStart(sf), id.end, `${name}: ${replacement}`);
    else rw.replace(id.getStart(sf), id.end, replacement);
    if (g?.permission) c.permit(g.permission, `${name} → ${g.mapping}`);
    if (g?.feature) c.feature(g.feature);
    const s = globalUses.get(name);
    if (s) s.count++;
    else globalUses.set(name, { node: id, count: 1 });
  }

  function handleClass(cls: ts.ClassDeclaration | ts.ClassExpression): void {
    const ext = cls.heritageClauses?.find((h) => h.token === ts.SyntaxKind.ExtendsKeyword)?.types[0]?.expression;
    if (!ext) return;
    const t = ext.getText(sf);
    if (/^(React\.)?(Pure)?Component$/.test(t)) {
      add(cls, { category: "react", name: `class ${cls.name?.text ?? "(anonymous)"} extends ${t}`, mapping: "a class component through the compatibility runtime (state, setState, render, componentDidMount/WillUnmount)", confidence: "low", todo: `Rewrite class ${cls.name?.text ?? ""} as a render function` });
    }
  }

  visit(sf);

  // --- aggregated constructs ---------------------------------------------------------------------
  for (const [tag, { node, count }] of domSeen) {
    const d = DOM_TAGS[tag] ?? { mapping: "its children (unknown element)", confidence: "low" as Confidence };
    add(node, { category: "dom", name: `<${tag}>${count > 1 ? ` ×${count}` : ""}`, mapping: `${d.mapping} (the compatibility runtime decides at render time)`, confidence: d.confidence });
  }
  for (const [attr, { node, count }] of attrSeen) {
    const mapping = attr === "dangerouslySetInnerHTML" ? "richText: the host sanitises the HTML (SPEC §6.4)" : attr === "style" ? "ignored, except `display: none` (hides the element) and `display: flex` (a row)" : "ignored: renderers style nodes themselves";
    add(node, { category: "dom", name: `${attr}=${count > 1 ? ` ×${count}` : ""}`, mapping, confidence: attr === "dangerouslySetInnerHTML" ? "medium" : "low" });
  }
  for (const [k, { node, count }] of classUses) {
    const contrib = /^(appDetails|basicAppDetails|playSection|appActionButton|libraryAssetImage|appDetailsSection)/.test(k) ? "gamePageSections" : /^quickAccess/.test(k) ? "quickAccessTabs" : /ContextMenu/.test(k) ? "libraryContextMenu" : undefined;
    add(node, { category: "l3", name: `${k}.*${count > 1 ? ` ×${count}` : ""}`, mapping: "empty strings: Steam's CSS class maps are L3-only (renderers style Bathysphere nodes themselves)", confidence: "none", contribution: contrib ?? "not supported" });
  }
  for (const [name, { node, count }] of globalUses) {
    const g = BROWSER_GLOBALS[name];
    add(node, {
      category: g ? (name === "SteamClient" ? "steam" : "browser") : "steam",
      name: `${name}${count > 1 ? ` ×${count}` : ""}`,
      mapping: g ? `${g.to}: ${g.mapping}` : "dkSteamGlobals: Steam's stores are not available (reads give undefined); use host.steam.* or steam.store.get (SPEC §7.2)",
      confidence: g?.confidence ?? "none",
      ...(g && (g.confidence === "none" || g.confidence === "low") ? { todo: `Remove the ${name} uses (there is no ${name} in the sandbox)` } : !g ? { todo: `Replace ${name} with broker methods` } : {}),
    });
  }

  // SteamClient methods reached in ways the call handler cannot follow (`client()?.Apps?.X?.()`).
  if (/SteamClient/.test(source)) {
    const reported = new Set(c.constructs.filter((x) => x.file === opts.relFile && x.category === "steam").map((x) => x.name));
    const nsRe = /\.(Apps|GameSessions|System|Settings|UI|User|Downloads|Input|Installs|Messaging|Music|Notifications|Overlay|Screenshots|Storage|Streaming|Updates|URL|Window|Auth|Browser|Cloud|Customization|Friends|FriendSettings|GameRecording|Keyboard|Parental|RemotePlay|Stats|Broadcast|ClientNotifications|SharedConnection|Console|WebChat)\??\.([A-Z][A-Za-z0-9_]+)\b/g;
    for (const m of source.matchAll(nsRe)) {
      const method = `${m[1]}.${m[2]}`;
      if (reported.has(`SteamClient.${method}`)) continue;
      reported.add(`SteamClient.${method}`);
      const mp = steamMapping(method);
      if (mp.permission) c.permit(mp.permission, `SteamClient.${method}`);
      if (mp.feature) {
        c.feature(mp.feature);
        if (mp.feature === "steam-call") c.permit("steam.shim", `SteamClient.${method} through steam.call`);
      }
      const line = sf.getLineAndCharacterOfPosition(m.index ?? 0).line + 1;
      c.add({ file: opts.relFile, line, category: "steam", name: `SteamClient.${method}`, mapping: mp.mapping, confidence: mp.confidence, ...(mp.confidence === "none" || mp.confidence === "low" ? { todo: `Replace SteamClient.${method}` } : {}) });
    }
  }

  // Hosts mentioned in strings (media groups, report).
  for (const m of source.matchAll(/https:\/\/([a-z0-9.-]+\.[a-z]{2,})/gi)) {
    const host = m[1]!.toLowerCase();
    const s = { file: opts.relFile, line: sf.getLineAndCharacterOfPosition(m.index ?? 0).line + 1 };
    c.host(c.mentionedHosts, host, s);
    if (STEAM_MEDIA_HOSTS.has(host)) c.host(c.media, "@steam-media", s);
  }

  // --- imports ---------------------------------------------------------------------------------
  const outDir = dirname(opts.outFile);
  const rel = (target: string): string => {
    let r = toPosix(relative(outDir, target));
    if (!r.startsWith(".")) r = `./${r}`;
    return r;
  };
  const runtimeDir = "src/decky";
  const runtimePath = (m: string): string => rel(`${runtimeDir}/${m}`);
  const assetConsts: string[] = [];

  const removeStatement = (st: ts.Node): void => {
    let end = st.end;
    if (source[end] === "\r" && source[end + 1] === "\n") end += 2;
    else if (source[end] === "\n") end += 1;
    rw.remove(st.getStart(sf), end);
  };

  const importSpecs = new Map<string, Array<{ name: string; local: string; type: boolean }>>();
  const addImport = (mod: string, name: string, local: string, type = false): void => {
    const l = importSpecs.get(mod) ?? [];
    if (!l.some((x) => x.local === local)) l.push({ name, local, type });
    importSpecs.set(mod, l);
  };

  for (const st of sf.statements) {
    const isImport = ts.isImportDeclaration(st);
    const isReexport = ts.isExportDeclaration(st) && st.moduleSpecifier !== undefined;
    if (!isImport && !isReexport) continue;
    const specNode = (st as ts.ImportDeclaration | ts.ExportDeclaration).moduleSpecifier;
    if (!specNode || !ts.isStringLiteral(specNode)) continue;
    const spec = specNode.text;
    const kind = moduleKind(spec);
    if (isReexport) {
      const ex = st as ts.ExportDeclaration;
      const target = reexportTarget(spec, kind, ex);
      if (target === null) removeStatement(st);
      else if (target !== spec) rw.replace(specNode.getStart(sf), specNode.end, JSON.stringify(target));
      continue;
    }
    const imp = st as ts.ImportDeclaration;
    const typeOnly = !!imp.importClause?.isTypeOnly;
    if (kind === "local") {
      const resolved = resolveImport(opts.file, spec);
      if (!resolved) {
        add(imp, { category: "deps", name: `import "${spec}"`, mapping: "not found next to the file: left as it is (the build fails until it exists)", confidence: "none", todo: `Fix the import of ${spec}` });
        continue;
      }
      if (/\.(png|jpe?g|webp)$/i.test(resolved)) {
        handleAssetImport(imp, resolved, spec);
        continue;
      }
      const outPath = opts.outPathOf(resolved);
      if (outPath && !/\.(png|jpe?g|webp|svg|gif|bmp|ico|avif|css|scss|sass|less)$/i.test(resolved)) {
        const next = /\.json$/i.test(outPath) ? rel(outPath) : rel(outPath).replace(/\.(d\.ts|tsx|ts|jsx|js|mjs|cjs)$/, "");
        if (next !== spec && next !== spec.replace(/\.(tsx|ts|jsx|js|mjs|cjs)$/, "")) rw.replace(specNode.getStart(sf), specNode.end, JSON.stringify(next));
      }
      if (/\.json$/i.test(resolved)) copies.push(resolved);
      else if (/\.(css|scss|sass|less)$/i.test(resolved)) {
        removeStatement(imp);
        add(imp, { category: "deps", name: `import "${spec}"`, mapping: "removed: there is no CSS in Bathysphere", confidence: "none", todo: `Drop the styles of ${spec}` });
        continue;
      } else if (/\.(svg|gif|bmp|ico|avif)$/i.test(resolved)) {
        handleAssetImport(imp, resolved, spec);
        continue;
      } else imports.push(resolved);
      continue;
    }
    if (kind === "asset") {
      handleAssetImport(imp, spec.startsWith(".") ? resolveImport(opts.file, spec) : undefined, spec);
      continue;
    }
    if (kind === "css") {
      removeStatement(imp);
      add(imp, { category: "deps", name: `import "${spec}"`, mapping: "removed: there is no CSS in Bathysphere", confidence: "none" });
      continue;
    }
    if (kind === "npm") {
      const pkg = packageName(spec);
      const version = opts.depVersion(pkg);
      if (opts.depAvailable(pkg) || !opts.stubMissingDeps) {
        c.deps.set(pkg, version ?? "*");
        add(imp, { category: "deps", name: pkg, mapping: `kept: bundled into main.js (check it needs no DOM, Node or Intl; listed in package.json${opts.depAvailable(pkg) ? "" : ", run npm install"})`, confidence: "medium" });
      } else {
        stubDependency(imp, pkg, spec);
      }
      continue;
    }
    // Runtime modules.
    const clause = imp.importClause;
    if (!clause) {
      removeStatement(imp);
      continue;
    }
    const entries: Array<{ name: string; local: string; type: boolean }> = [];
    if (clause.name) entries.push({ name: "default", local: clause.name.text, type: typeOnly });
    const nb = clause.namedBindings;
    if (nb && ts.isNamespaceImport(nb)) entries.push({ name: "*", local: nb.name.text, type: typeOnly });
    if (nb && ts.isNamedImports(nb)) for (const el of nb.elements) entries.push({ name: (el.propertyName ?? el.name).text, local: el.name.text, type: typeOnly || el.isTypeOnly });
    for (const e of entries) routeRuntimeImport(kind, spec, e, imp);
    removeStatement(imp);
  }

  function reexportTarget(spec: string, kind: ModuleKind, ex: ts.ExportDeclaration): string | null {
    if (kind === "ui") return runtimePath("ui");
    if (kind === "api") return runtimePath("api");
    if (kind === "react" || kind === "react-dom") return runtimePath("compat");
    if (kind === "icons") {
      if (ex.exportClause && ts.isNamedExports(ex.exportClause)) for (const el of ex.exportClause.elements) registerIcon((el.propertyName ?? el.name).text);
      return runtimePath("icons");
    }
    if (kind === "local") {
      const resolved = resolveImport(opts.file, spec);
      if (resolved && !/\.(png|jpe?g|webp|svg|css|json)$/i.test(resolved)) imports.push(resolved);
      const outPath = resolved ? opts.outPathOf(resolved) : undefined;
      if (outPath) {
        const next = rel(outPath).replace(/\.(d\.ts|tsx|ts|jsx|js|mjs|cjs)$/, "");
        if (next !== spec.replace(/\.(tsx|ts|jsx|js|mjs|cjs)$/, "")) return next;
      }
      return spec;
    }
    if (kind === "css" || kind === "asset") return null;
    return spec;
  }

  function registerIcon(name: string): string | undefined {
    const mapped = iconFor(name);
    c.icons.set(name, mapped);
    return mapped;
  }

  function routeRuntimeImport(kind: ModuleKind, spec: string, e: { name: string; local: string; type: boolean }, imp: ts.ImportDeclaration): void {
    const valueRefs = (refs.get(e.local) ?? 0) - (consumed.get(e.local) ?? 0);
    const typeOnlyUse = valueRefs <= 0 && (typeRefs.get(e.local) ?? 0) > 0;
    if (valueRefs <= 0 && !typeOnlyUse) return; // every use was rewritten
    const isType = e.type || typeOnlyUse;
    if (kind === "icons") {
      const mapped = registerIcon(e.name);
      addImport(runtimePath("icons"), e.name, e.local, isType);
      add(imp, { category: "deps", name: `${e.name} (react-icons)`, mapping: mapped ? `as an \`icon\` prop: "${mapped}" (SPEC §6.7); as an element: nothing` : "nothing: no matching icon name (SPEC §6.7 has a fixed set)", confidence: mapped ? "medium" : "low" });
      return;
    }
    if (kind === "react" || kind === "react-dom") {
      const list = kind === "react" ? REACT_EXPORTS : REACT_DOM_EXPORTS;
      if (e.name === "default" || e.name === "*") {
        addImport(runtimePath("compat"), kind === "react" ? "React" : "ReactDOM", e.local, false);
        return;
      }
      if (list.includes(e.name)) addImport(runtimePath("compat"), e.name, e.local, false);
      else if (REACT_TYPES.includes(e.name) || isType) addImport(runtimePath("compat"), REACT_TYPES.includes(e.name) ? e.name : "ReactNode", e.local, true);
      else {
        c.missingName(spec, e.name);
        addImport(runtimePath("missing"), missingExport(spec, e.name), e.local, false);
        add(imp, { category: "react", name: `${e.name} (${spec})`, mapping: "not in the compatibility runtime: a stub", confidence: "none", todo: `Replace ${e.name} from ${spec}` });
      }
      if (kind === "react" && /^use[A-Z]/.test(e.name) && valueRefs > 0) {
        add(imp, { category: "react", name: e.name, mapping: "the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change)", confidence: "medium" });
      }
      return;
    }
    const exportsList = kind === "ui" ? UI_EXPORTS : API_EXPORTS;
    const types = kind === "ui" ? UI_TYPES : [];
    const mod = kind === "ui" ? "ui" : "api";
    if (e.name === "default" || e.name === "*") {
      // `import * as DFL from "decky-frontend-lib"` — the whole stand-in module.
      addImport(runtimePath(mod), "*", e.local, false);
      add(imp, { category: "ui", name: `* as ${e.local} (${spec})`, mapping: `the whole stand-in module (src/decky/${mod}.ts)`, confidence: "low" });
      return;
    }
    if (exportsList.includes(e.name)) addImport(runtimePath(mod), e.name, e.local, false);
    else if (types.includes(e.name) || isType || /Props$|Option$|Options$|Entry$/.test(e.name)) addImport(runtimePath(types.includes(e.name) ? mod : "compat"), types.includes(e.name) ? e.name : "ReactNode", e.local, true);
    else {
      c.missingName(spec, e.name);
      addImport(runtimePath("missing"), missingExport(spec, e.name), e.local, false);
      add(imp, { category: kind === "ui" ? "ui" : "backend", name: `${e.name} (${spec})`, mapping: "not in the compatibility runtime: a stub that does nothing", confidence: "none", todo: `Replace ${e.name} from ${spec}` });
    }
  }

  function handleAssetImport(imp: ts.ImportDeclaration, resolved: string | undefined, spec: string): void {
    const local = imp.importClause?.name?.text;
    removeStatement(imp);
    if (!resolved || !/\.(png|jpe?g|webp)$/i.test(resolved)) {
      if (local) assetConsts.push(`const ${local} = undefined; // ${spec}: only PNG, JPEG and WebP assets can be shown`);
      add(imp, { category: "deps", name: `import "${spec}"`, mapping: "removed: only PNG, JPEG and WebP images under assets/ can be shown (convert it)", confidence: "none", todo: `Convert ${spec} to PNG under assets/` });
      return;
    }
    const relToRoot = toPosix(relative(opts.root, resolved));
    const pkgPath = relToRoot.startsWith("assets/") ? relToRoot : `assets/ported/${relToRoot.replace(/^(\.\.\/)+/, "").replace(/[^A-Za-z0-9._/-]/g, "_")}`;
    c.assets.set(resolved, pkgPath);
    if (local) assetConsts.push(`const ${local} = ${JSON.stringify(`asset:${pkgPath}`)};`);
    add(imp, { category: "deps", name: `import "${spec}"`, mapping: `"asset:${pkgPath}" (an image source; the file is copied into the package)`, confidence: "high" });
  }

  function stubDependency(imp: ts.ImportDeclaration, pkg: string, spec: string): void {
    const clause = imp.importClause;
    const stub = c.stubbedDeps.get(pkg) ?? { default: false, namespace: false, names: new Set<string>() };
    c.stubbedDeps.set(pkg, stub);
    const file = `missing/${pkg.replace(/^@/, "").replace(/[^A-Za-z0-9_-]/g, "_")}`;
    if (clause?.name) stub.default = true;
    const nb = clause?.namedBindings;
    if (nb && ts.isNamespaceImport(nb)) stub.namespace = true;
    if (nb && ts.isNamedImports(nb)) for (const el of nb.elements) stub.names.add((el.propertyName ?? el.name).text);
    rw.replace(imp.moduleSpecifier.getStart(sf), imp.moduleSpecifier.end, JSON.stringify(runtimePath(file)));
    c.deps.set(pkg, opts.depVersion(pkg) ?? "*");
    add(imp, { category: "deps", name: pkg, mapping: `stubbed (src/decky/${file}.ts) because it is not installed; run npm install and point the import back at "${spec}"`, confidence: "low", todo: `npm install ${pkg} and restore the import "${spec}"` });
  }

  function missingExport(module: string, name: string): string {
    return `${module.replace(/^@/, "").replace(/[^A-Za-z0-9_]/g, "_")}__${name}`;
  }

  // --- header --------------------------------------------------------------------------------
  const jsx = jsxSeen || JSX_EXT.test(opts.file);
  const headerImports: string[] = [];
  if (jsx) use("dk");
  for (const [name, local] of injected) {
    if (name === "dk") addImport(runtimePath("compat"), "dk", local);
    else if (name === "B") headerImports.push(`import * as ${local} from ${JSON.stringify(SDK_IMPORT)};`);
    else if (name === "host") addImport(SDK_IMPORT, "host", local);
    else if (name === "backend" || name === "backendLegacy") addImport(runtimePath("backend"), name, local);
    else if (DOM_EXPORTS.includes(name)) addImport(runtimePath("dom"), name, local);
  }
  const moduleOrder = (m: string): number => (m === SDK_IMPORT ? 0 : m.endsWith("/compat") ? 1 : m.includes("/decky/") ? 2 : 3);
  for (const [mod, specs] of [...importSpecs].sort((a, b) => moduleOrder(a[0]) - moduleOrder(b[0]) || (a[0] < b[0] ? -1 : 1))) {
    const ns = specs.find((s) => s.name === "*");
    if (ns) headerImports.push(`import * as ${ns.local} from ${JSON.stringify(mod)};`);
    const named = specs.filter((s) => s.name !== "*");
    if (named.length) {
      headerImports.push(`import { ${named.map((s) => `${s.type ? "type " : ""}${s.name === s.local ? s.name : `${s.name} as ${s.local}`}`).join(", ")} } from ${JSON.stringify(mod)};`);
    }
  }
  const dkLocal = injected.get("dk") ?? "dk";
  let body = rw.toString();
  // A file that names its own licence keeps it: its SPDX line moves into our header (one per file).
  let license = opts.license;
  const ownSpdx = /^((?:[ \t]*(?:\/\/[^\n]*|\/\*[\s\S]*?\*\/)?[ \t]*\n)*?)[ \t]*\/\/[ \t]*SPDX-License-Identifier:[ \t]*([^\n]+?)[ \t]*\n/.exec(body);
  if (ownSpdx && /^[A-Za-z0-9.+\-() :]+$/.test(ownSpdx[2]!)) {
    license = ownSpdx[2]!.trim();
    body = ownSpdx[1]! + body.slice(ownSpdx[0].length);
  }
  const header = [
    `// SPDX-License-Identifier: ${license}`,
    `// Converted from the Decky plugin's ${opts.relFile} by bathys-codemod. See BATHYSPHERE-PORT.md.`,
    "// @ts-nocheck -- converted code keeps its Decky types; remove this line once the file is ported.",
    ...(jsx ? [`/** @jsxRuntime classic */`, `/** @jsx ${dkLocal}.h */`, `/** @jsxFrag ${dkLocal}.Fragment */`] : []),
    ...headerImports,
    ...assetConsts,
  ].join("\n");

  // Keep a leading licence/comment block of the original after our header.
  body = body.replace(/^\s*\n/, "");
  return { text: `${header}\n${body.startsWith("\n") ? "" : "\n"}${body}`, imports, copies };
}

/** A route path as a contribution id (`/animation-manager` → `animation-manager`). */
export function routeId(path: string): string {
  const id = path
    .toLowerCase()
    .replace(/\/:[^/]+\??/g, "")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48)
    .replace(/-+$/, "");
  return /^[a-z0-9]/.test(id) ? id : `route-${id || "page"}`.slice(0, 48);
}
