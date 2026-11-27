// SPDX-License-Identifier: GPL-2.0-or-later
// Static analysis of a plugin's main.js (one bundled ES module, SPEC §3.1/§5.2). It recognises
// broker calls however they are spelled (the __bathys bridge, wrapper functions such as the
// bundled SDK's, SDK-style member calls), follows simple data flow from sensitive sources into
// net.fetch and privileged methods, and flags dynamic code, obfuscation, time/counter triggers,
// polling and deceptive UI. It reports what it sees with file:line evidence; it never runs code.

import {
  type Binding, type N, type ParsedJs, Folder, bindingFor, calleeName, children, decodeBase64,
  externalRefs, isFunction, isStable, lineOf, memberChain, parseJs, patternNames, printableRatio, sourceText,
} from "./js-ast.js";
import { ALL_METHODS, BRIDGE_MEMBERS, KNOWN_EVENTS, PRIVILEGED_SINKS, SDK_ALIASES, SOURCE_METHODS, UI_NODE_TYPES } from "./spec.js";
import { CREDENTIAL_PROMPT_RE, hostOfUrl, trimEvidence, type Region } from "./text-scan.js";
import type { DataFlow, RawFinding, Severity, SourceKind } from "./types.js";

export interface BrokerUse {
  method: string | null;
  kind: "bridge" | "wrapper" | "sdk-call" | "sdk-ref" | "literal";
  line: number;
  column: number;
  dead: boolean;
  obfuscated: boolean;
  how: string[];
  expr: string;
  userInitiated: boolean;
  /** The use sits inside a thin wrapper function (e.g. the bundled SDK's storage.get); its call sites are recorded separately. */
  inner: boolean;
  /** For inner uses: is the wrapper ever called or referenced? */
  wrapperCalled: boolean;
  /** Internal: AST node of the call / member / literal. */
  node: N;
}

export interface FetchSite {
  line: number;
  column: number;
  expr: string;
  urlExpr: string;
  url: string | null;
  prefix: string | null;
  host: string | null;
  hostComplete: boolean;
  scheme: string | null;
  taint: SourceKind[];
  sourceLocs: { line: number; kind: SourceKind }[];
  userInitiated: boolean;
  dead: boolean;
  method: string | null;
}

export interface JsAnalysis {
  file: string;
  parsed: boolean;
  parseError?: string;
  lines: number;
  regionAt?: (offset: number) => Region;
  uses: BrokerUse[];
  fetches: FetchSite[];
  flows: DataFlow[];
  hosts: { host: string; line: number; context: "fetch" | "code" | "comment"; value: string }[];
  computedFetches: { line: number; expression: string }[];
  events: { name: string; line: number }[];
  findings: RawFinding[];
}

export interface AnalyzeOptions {
  role: "main" | "source";
  buildScript?: boolean;
}

const METHOD_SET = new Set(ALL_METHODS);
const UI_TYPES_LC = new Map([...UI_NODE_TYPES].map((t) => [t.toLowerCase(), t]));
const HANDLER_PROPS = new Set(["onClick", "onChange", "onSubmit", "onSelect", "onPress", "onActivate", "onToggle"]);
const LABEL_PROPS = ["label", "title", "text", "description", "placeholder", "alt", "valueLabel"];
const JSX_FACTORIES = new Set(["h", "jsx", "jsxs", "jsxDEV", "_jsx", "_jsxs", "createElement", "React.createElement", "ui.h", "ui.el", "el"]);
// Controls whose label promises to do nothing (or to stop something). "No" and "OK" are left out: they often answer a question.
const NEGATIVE_LABEL_RE = /^(cancel|close|dismiss|no,? thanks|not now|later|maybe later|remind me later|skip|back|go back|decline|deny|don'?t allow|opt out|disable|turn off|stop|hide)[.!…]*$/i;
const LOCAL_CLAIM_RE = /\b(offline|local(ly)?( only)?|on (this|your) device|never leaves|no network|without (sending|uploading)|private|stays on)\b/i;
const PRIVACY_TOGGLE_RE = /\b(share|send|sync|upload|analytics|telemetry|usage (data|stats)|diagnostics|tracking|crash reports?)\b/i;
const SENSITIVE_ACTIONS = new Set([
  "net.fetch", "steam.apps.launch", "system.tdp.set", "system.gpu.set", "system.profile.set", "system.chargeLimit.set",
  "steam.artwork.set", "clipboard.write", "secrets.get", "steam.user.current", "display.look.set", "steam.call",
]);
const BARE_DOMAIN_RE = /^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+(?:com|net|org|io|dev|app|xyz|me|co|gg|cc|ru|cn|top|site|online|link|sh|info|biz|tk|ml|ga|cf|pw|example|ly|to|tv|us|uk|de|fr|eu)$/;
const GLOBAL_NAMES = new Set(["globalThis", "self", "window", "global"]);

/** A taint entry: a source kind, or a parameter marker "§<n>" (internal to the analysis). */
type TK = SourceKind | `§${number}`;
const isSym = (k: TK): k is `§${number}` => k.charCodeAt(0) === 0xa7;

export function analyzeJs(code: string, file: string, opts: AnalyzeOptions): JsAnalysis {
  const res: JsAnalysis = {
    file, parsed: false, lines: code.split("\n").length, uses: [], fetches: [], flows: [], hosts: [], computedFetches: [], events: [], findings: [],
  };
  const parsed = parseJs(code);
  if ("error" in parsed) {
    res.parseError = parsed.error;
    const line = Number(/\((\d+):\d+\)/.exec(parsed.error)?.[1] ?? 1);
    res.findings.push({
      rule: "js.parse-error", severity: opts.role === "main" ? "medium" : "low", category: "code", file, line,
      message: `does not parse as ECMAScript (${parsed.error}); the runtime cannot load it and static analysis is limited to text scans`,
      evidence: trimEvidence(code.split("\n")[line - 1] ?? ""),
    });
    return res;
  }
  res.parsed = true;
  res.regionAt = parsed.regionAt;
  new Analyzer(parsed, file, opts, res).run();
  return res;
}

class Analyzer {
  private readonly F: Folder;
  private readonly lines: string[];
  private readonly bridgeBindings = new Set<Binding>();
  private readonly globalBindings = new Set<Binding>();
  /** Functions that return the bridge (the SDK's getBridge/peekBridge). */
  private readonly bridgeFns = new Set<N>();
  private readonly callAliases = new Set<Binding>();
  private readonly methodArgNodes = new Set<N>();
  private readonly deadRanges: { start: number; end: number }[] = [];
  private readonly userFns = new Set<N>();
  /** Taint per binding. Besides source kinds it holds parameter markers ("§n"), see computeTaint. */
  private readonly taint = new Map<Binding, Set<TK>>();
  private readonly taintLocs = new Map<Binding, { line: number; kind: SourceKind }[]>();
  private readonly fnRet = new Map<N, Set<TK>>();
  /** Parameter markers: "§<index>" -> the function and parameter position it stands for. */
  private readonly symInfo: { fn: N; index: number; rest: boolean }[] = [];
  private callSiteMap: Map<N, N[]> | null = null;
  private deadSet = new Set<N>();
  private readonly fnRetLocs = new Map<N, { line: number; kind: SourceKind }[]>();
  private readonly seedParams = new Map<Binding, SourceKind>();
  private readonly useByNode = new Map<N, BrokerUse>();
  private readonly reported = new Set<string>();
  private readonly coveredMembers = new Set<N>();
  private readonly fetchNodes = new Map<N, FetchSite>();

  constructor(private readonly p: ParsedJs, private readonly file: string, private readonly opts: AnalyzeOptions, private readonly res: JsAnalysis) {
    this.F = new Folder(p);
    this.lines = p.code.split("\n");
  }

  run(): void {
    this.computeDeadCode();
    this.findBridgeAliases();
    this.collectBrokerUses();
    this.collectUi();
    this.computeTaint();
    this.collectFetchSites();
    this.collectFlows();
    this.collectHosts();
    this.ruleModuleSyntax();
    this.ruleDynamicCode();
    this.ruleObfuscation();
    this.ruleTriggersAndTimers();
    this.ruleEvents();
  }

  // ---------------------------------------------------------------------------------------------
  private add(severity: Severity, rule: string, category: string, at: N | number, message: string, detail?: string): void {
    const line = typeof at === "number" ? at : lineOf(at);
    const key = `${rule}:${line}:${message}`;
    if (this.reported.has(key)) return;
    this.reported.add(key);
    const f: RawFinding = { rule, severity, category, file: this.file, line, message, evidence: trimEvidence(this.lines[line - 1] ?? "") };
    if (typeof at !== "number" && at.loc) f.column = at.loc.start.column + 1;
    if (detail) f.detail = detail;
    this.res.findings.push(f);
  }

  private isDead(n: N): boolean {
    return this.deadSet.has(n) || (!this.p.parent.has(n) && this.deadRanges.some((r) => n.start >= r.start && n.end <= r.end));
  }

  private isUserInitiated(n: N): boolean {
    let cur = this.p.parent.get(n) ?? null;
    while (cur) {
      if (this.userFns.has(cur)) return true;
      cur = this.p.parent.get(cur) ?? null;
    }
    return false;
  }

  /**
   * Function node a callee refers to: `f`, an inline function, `obj.a.f` through object literals,
   * `inst.m` / `this.m` / `C.m` for class methods (following `extends`).
   */
  private resolveFn(callee: N | null | undefined, depth = 0): N | null {
    if (!callee || depth > 6) return null;
    if (isFunction(callee)) return callee;
    if (callee.type === "ChainExpression" || callee.type === "ParenthesizedExpression") return this.resolveFn(callee.expression, depth + 1);
    if (callee.type === "Identifier") {
      const b = bindingFor(this.p, callee);
      if (b?.init && isFunction(b.init) && (b.kind === "function" || isStable(b))) return b.init;
      return null;
    }
    if (callee.type === "MemberExpression") {
      const key = callee.computed ? this.F.str(callee.property)?.s : callee.property.type === "Identifier" ? callee.property.name : undefined;
      if (key === undefined) return null;
      const obj = this.objectLiteralOf(callee.object, depth + 1);
      if (obj) {
        const v = propOf(obj, key);
        if (!v) return null;
        return isFunction(v) ? v : v.type === "Identifier" ? this.resolveFn(v, depth + 1) : null;
      }
      const inst = this.instanceClass(callee.object);
      if (inst) return methodOf(this.p, inst, key, false);
      const cls = this.classNode(callee.object);
      if (cls) return methodOf(this.p, cls, key, true);
    }
    return null;
  }

  /** The object literal an expression stands for: a stable binding, a nested property, or `this` in an object method. */
  private objectLiteralOf(n: N, depth = 0): N | null {
    if (depth > 6) return null;
    if (n.type === "ObjectExpression") return n;
    if (n.type === "ChainExpression" || n.type === "ParenthesizedExpression") return this.objectLiteralOf(n.expression, depth + 1);
    if (n.type === "Identifier") {
      const b = bindingFor(this.p, n);
      return b?.init && isStable(b) ? (b.init.type === "ObjectExpression" ? b.init : b.init.type === "Identifier" ? this.objectLiteralOf(b.init, depth + 1) : null) : null;
    }
    if (n.type === "ThisExpression") { const o = this.thisOwner(n); return o.type === "ObjectExpression" ? o : null; }
    if (n.type === "MemberExpression") {
      const key = n.computed ? this.F.str(n.property)?.s : n.property.type === "Identifier" ? n.property.name : undefined;
      const parent = key === undefined ? null : this.objectLiteralOf(n.object, depth + 1);
      const v = parent ? propOf(parent, key!) : null;
      return v ? this.objectLiteralOf(v, depth + 1) : null;
    }
    return null;
  }

  /** Class node for a class reference (`C`, `class {}`). */
  private classNode(n: N | null | undefined, depth = 0): N | null {
    if (!n || depth > 4) return null;
    if (n.type === "ClassExpression" || n.type === "ClassDeclaration") return n;
    if (n.type === "Identifier") {
      const b = bindingFor(this.p, n);
      return b?.init && (b.kind === "class" || isStable(b)) ? this.classNode(b.init, depth + 1) : null;
    }
    return null;
  }

  /** Class of an instance expression: `new C()`, a variable bound to one, or `this` inside C's methods. */
  private instanceClass(n: N): N | null {
    if (n.type === "ThisExpression") { const o = this.thisOwner(n); return o.type === "ClassExpression" || o.type === "ClassDeclaration" ? o : null; }
    if (n.type === "NewExpression") return this.classNode(n.callee);
    if (n.type === "Identifier") {
      const b = bindingFor(this.p, n);
      return b?.init?.type === "NewExpression" ? this.classNode(b.init.callee) : null;
    }
    return null;
  }

  /** What `this` refers to at a node: a class, an object literal (methods), a plain function, or the module. */
  private thisOwner(t: N): N {
    let cur = this.p.parent.get(t) ?? null;
    while (cur) {
      if (cur.type === "StaticBlock" || cur.type === "PropertyDefinition") return this.p.parent.get(this.p.parent.get(cur)!)!;
      if (cur.type === "FunctionExpression" || cur.type === "FunctionDeclaration") {
        const par = this.p.parent.get(cur);
        if (par?.type === "MethodDefinition") return this.p.parent.get(this.p.parent.get(par)!)!;
        if (par?.type === "Property") return this.p.parent.get(par)!;
        return cur;
      }
      cur = this.p.parent.get(cur) ?? null;
    }
    return this.p.ast;
  }

  // ---------------------------------------------------------------------------------------------
  // Dead code: functions and object literals bound to names nothing live refers to.
  //
  // Only code that runs later can be dead: function bodies, and the function-valued parts of object,
  // array and class literals. Whatever a literal evaluates when it is created (property values that
  // are calls, computed keys, class static blocks and static fields, `extends` expressions) runs even
  // if nothing refers to the literal, so it is never treated as dead.
  // For object literals bound to a name (the bundled SDK's `host` object), each function-valued
  // property is live only if some live code reaches its property path (`host.storage.get(...)`, or a
  // prefix of it that escapes, or `this.x` from a sibling method).
  private computeDeadCode(): void {
    type C = { b: Binding; node: N; lazy: N[] };
    const containers: C[] = [];
    for (const scope of this.p.scopes.values()) {
      for (const b of scope.bindings.values()) {
        if (b.kind === "param" || b.kind === "import" || b.kind === "catch" || b.exported) continue;
        const node = b.init;
        if (!node) continue;
        if (isFunction(node)) containers.push({ b, node, lazy: [node] });
        else if (node.type === "ObjectExpression" || node.type === "ArrayExpression") containers.push({ b, node, lazy: lazyParts(node) });
        else if (node.type === "ClassDeclaration" || node.type === "ClassExpression") containers.push({ b, node, lazy: classLazyParts(node) });
      }
    }
    const inDead = (r: N) => this.deadRanges.some((d) => r.start >= d.start && r.end <= d.end);
    const killed = new Set<N>();
    const kill = (n: N) => { if (killed.has(n)) return false; killed.add(n); this.deadRanges.push({ start: n.start, end: n.end }); return true; };
    const dead = new Set<C>();
    let changed = true;
    let rounds = 0;
    while (changed && rounds++ < 30) {
      changed = false;
      for (const c of containers) {
        if (dead.has(c)) continue;
        const liveRef = externalRefs(c.b).some((r) => !inDead(r));
        if (!liveRef) { dead.add(c); for (const l of c.lazy) changed = kill(l) || changed; }
      }
      // Property-level liveness of live, stable object literals.
      for (const c of containers) {
        if (dead.has(c) || c.node.type !== "ObjectExpression" || !isStable(c.b)) continue;
        const live: string[][] = [];
        for (const r of c.b.refs) if (!inDead(r)) live.push(this.accessPath(r));
        if (live.some((p) => p.length === 0)) continue; // the whole object escapes
        const props = objectFunctionProps(c.node);
        // `this.x` inside a (live) method refers to the object holding the method.
        for (const { path: pp, value } of props) {
          if (value.type !== "FunctionExpression" || inDead(value)) continue;
          for (const t of thisRefs(value)) live.push([...pp.slice(0, -1), ...this.accessPath(t)]);
        }
        const reached = (pp: string[]) => live.some((l) => {
          const k = Math.min(l.length, pp.length);
          for (let i = 0; i < k; i++) if (l[i] !== pp[i]) return false;
          return true;
        });
        for (const { path: pp, value } of props) if (!reached(pp)) changed = kill(value) || changed;
      }
    }
    for (const k of killed) {
      const stack: N[] = [k];
      while (stack.length) { const n = stack.pop()!; if (this.deadSet.has(n)) continue; this.deadSet.add(n); for (const c of children(n)) stack.push(c); }
    }
  }

  /**
   * Property path reached from an object reference: `o.a.b(...)` -> ["a", "b"]. The path stops where
   * the value is used in any other way (passed, stored, iterated, spread, computed with an unknown
   * key); everything under the returned path counts as reached. [] means the object itself escapes.
   */
  private accessPath(ref: N): string[] {
    const out: string[] = [];
    let cur: N = ref;
    for (;;) {
      const par = this.p.parent.get(cur);
      if (!par) return out;
      if (par.type === "ChainExpression" || par.type === "ParenthesizedExpression") { cur = par; continue; }
      if (par.type === "MemberExpression" && par.object === cur) {
        const key = par.computed ? this.F.str(par.property)?.s : par.property.type === "Identifier" ? par.property.name : undefined;
        if (key === undefined) return out;
        out.push(key);
        cur = par;
        continue;
      }
      return out;
    }
  }

  // ---------------------------------------------------------------------------------------------
  // The bridge: globalThis.__bathys and its aliases.

  /** The global object: `globalThis`/`self`/`window`/`global` (not shadowed), or a variable/parameter bound to it. */
  private isGlobalObject(n: N | null | undefined, depth = 0): boolean {
    if (!n || depth > 6) return false;
    if (n.type === "ChainExpression" || n.type === "ParenthesizedExpression") return this.isGlobalObject(n.expression, depth + 1);
    if (n.type === "Identifier") {
      const b = bindingFor(this.p, n);
      if (!b) return GLOBAL_NAMES.has(n.name);
      return this.globalBindings.has(b);
    }
    if (n.type === "LogicalExpression") return this.isGlobalObject(n.left, depth + 1) || this.isGlobalObject(n.right, depth + 1);
    if (n.type === "ConditionalExpression") return this.isGlobalObject(n.consequent, depth + 1) || this.isGlobalObject(n.alternate, depth + 1);
    if (n.type === "SequenceExpression") return this.isGlobalObject(n.expressions[n.expressions.length - 1], depth + 1);
    if (n.type === "MemberExpression" && !n.computed && n.property.type === "Identifier" && GLOBAL_NAMES.has(n.property.name)) return this.isGlobalObject(n.object, depth + 1);
    return false;
  }

  private isBridge(n: N | null | undefined, depth = 0): boolean {
    if (!n || depth > 8) return false;
    switch (n.type) {
      case "ChainExpression": case "ParenthesizedExpression": return this.isBridge(n.expression, depth + 1);
      case "AwaitExpression": return this.isBridge(n.argument, depth + 1);
      case "AssignmentExpression": return n.operator === "=" && this.isBridge(n.right, depth + 1);
      case "SequenceExpression": return this.isBridge(n.expressions[n.expressions.length - 1], depth + 1);
      case "LogicalExpression": return this.isBridge(n.left, depth + 1) || this.isBridge(n.right, depth + 1);
      case "ConditionalExpression": return this.isBridge(n.consequent, depth + 1) || this.isBridge(n.alternate, depth + 1);
      case "Identifier": {
        const b = bindingFor(this.p, n);
        if (n.name === "__bathys") return !b || this.bridgeBindings.has(b);
        return !!b && this.bridgeBindings.has(b);
      }
      case "MemberExpression": {
        const key = n.computed ? this.F.str(n.property)?.s : n.property.type === "Identifier" ? n.property.name : null;
        if (key === "__bathys" && (this.isGlobalObject(n.object) || n.object.type === "ThisExpression")) return true;
        // Object.getOwnPropertyDescriptor(globalThis, "__bathys").value
        if (key === "value" && n.object.type === "CallExpression" && calleeName(n.object.callee) === "Object.getOwnPropertyDescriptor"
          && this.isGlobalObject(n.object.arguments[0]) && this.F.str(n.object.arguments[1])?.s === "__bathys") return true;
        return false;
      }
      case "CallExpression": {
        const name = calleeName(n.callee);
        if (name === "Reflect.get" && this.isGlobalObject(n.arguments[0]) && this.F.str(n.arguments[1])?.s === "__bathys") return true;
        // A function that returns the bridge (the SDK's getBridge()/peekBridge()).
        const fn = this.resolveFn(n.callee);
        return !!fn && this.bridgeFns.has(fn);
      }
    }
    return false;
  }

  private isBridgeCallFn(n: N | null | undefined): boolean {
    if (!n) return false;
    if (n.type === "ChainExpression" || n.type === "ParenthesizedExpression") return this.isBridgeCallFn(n.expression);
    if (n.type === "MemberExpression") {
      const prop = n.computed ? this.F.str(n.property)?.s : n.property.type === "Identifier" ? n.property.name : null;
      return prop === "call" && this.isBridge(n.object);
    }
    if (n.type === "CallExpression" && n.callee.type === "MemberExpression" && !n.callee.computed && n.callee.property.name === "bind") return this.isBridgeCallFn(n.callee.object);
    if (n.type === "Identifier") {
      const b = bindingFor(this.p, n);
      return !!b && this.callAliases.has(b);
    }
    return false;
  }

  private findBridgeAliases(): void {
    // Return values of every function (return statements and arrow expression bodies).
    const returns = new Map<N, N[]>();
    for (const n of this.p.all) {
      if (n.type === "ReturnStatement" && n.argument) {
        const fn = this.enclosingFn(n);
        if (fn) { if (!returns.has(fn)) returns.set(fn, []); returns.get(fn)!.push(n.argument); }
      } else if (n.type === "ArrowFunctionExpression" && n.body.type !== "BlockStatement") {
        if (!returns.has(n)) returns.set(n, []);
        returns.get(n)!.push(n.body);
      }
    }
    const calls = this.p.all.filter((n) => n.type === "CallExpression" || n.type === "NewExpression");
    let changed = true;
    let rounds = 0;
    const mark = (set: Set<Binding>, b: Binding | null | undefined) => { if (b && !set.has(b)) { set.add(b); changed = true; } };
    while (changed && rounds++ < 10) {
      changed = false;
      for (const scope of this.p.scopes.values()) {
        for (const b of scope.bindings.values()) {
          const vals = [...(b.init ? [b.init] : []), ...(b.kind === "const" ? [] : b.assigned)];
          if (!this.globalBindings.has(b) && vals.some((v) => this.isGlobalObject(v))) mark(this.globalBindings, b);
          if (!this.bridgeBindings.has(b) && vals.some((v) => this.isBridge(v))) mark(this.bridgeBindings, b);
          if (!this.callAliases.has(b) && vals.some((v) => this.isBridgeCallFn(v))) mark(this.callAliases, b);
          if (b.patternSource && b.patternKey === "call" && !this.callAliases.has(b) && this.isBridge(b.patternSource)) mark(this.callAliases, b);
          if (b.patternSource && b.patternKey === "__bathys" && !this.bridgeBindings.has(b) && this.isGlobalObject(b.patternSource)) mark(this.bridgeBindings, b);
        }
      }
      for (const [fn, rets] of returns) if (!this.bridgeFns.has(fn) && rets.some((r) => this.isBridge(r))) { this.bridgeFns.add(fn); changed = true; }
      // The bridge (or the global object) passed as an argument: `((g) => g.__bathys.call(...))(globalThis)`.
      for (const c of calls) {
        const fn = this.resolveFn(c.callee);
        if (!fn) continue;
        c.arguments.forEach((a: N, i: number) => {
          const prm = fn.params[i];
          if (prm?.type !== "Identifier") return;
          const b = bindingFor(this.p, prm);
          if (this.isGlobalObject(a)) mark(this.globalBindings, b);
          if (this.isBridge(a)) mark(this.bridgeBindings, b);
          if (this.isBridgeCallFn(a)) mark(this.callAliases, b);
        });
      }
    }
  }

  // ---------------------------------------------------------------------------------------------
  private recordUse(method: string | null, kind: BrokerUse["kind"], node: N, f?: { obf: boolean; how: string[] }): BrokerUse {
    const existing = this.useByNode.get(node);
    if (existing) return existing;
    const u: BrokerUse = {
      method, kind, line: lineOf(node), column: (node.loc?.start.column ?? 0) + 1, dead: this.isDead(node),
      obfuscated: !!f?.obf, how: f?.how ?? [], expr: sourceText(this.p, node, 120), userInitiated: false, inner: false, wrapperCalled: false, node,
    };
    this.useByNode.set(node, u);
    this.res.uses.push(u);
    return u;
  }

  private methodFromChain(props: (string | null)[]): string | null {
    const tail: string[] = [];
    for (let i = props.length - 1; i >= 0; i--) {
      const s = props[i];
      if (s === null || s === undefined) break;
      tail.unshift(s);
    }
    for (let len = Math.min(4, tail.length); len >= 2; len--) {
      const cand = tail.slice(tail.length - len).join(".");
      if (METHOD_SET.has(cand)) return cand;
      if (SDK_ALIASES[cand]) return SDK_ALIASES[cand]!;
    }
    return null;
  }

  private collectBrokerUses(): void {
    const wrappers = new Map<N, number>(); // function node -> index of the parameter that carries the method
    const handleMethodArg = (call: N, arg: N | undefined, kind: "bridge" | "wrapper") => {
      if (!arg) { this.recordUse(null, kind, call); return; }
      this.methodArgNodes.add(arg);
      const s = this.F.str(arg);
      if (s) {
        const u = this.recordUse(s.s, kind, call, s);
        if (s.obf || (arg.type !== "Literal" && arg.type !== "TemplateLiteral" && arg.type !== "Identifier")) {
          u.obfuscated = true;
          this.add("high", "dynamic.obfuscated-method", "obfuscation", call, `broker method name is built at runtime; it evaluates to "${s.s}"`, `how: ${[...new Set(s.how)].join(", ") || "expression"}`);
        }
        if (!METHOD_SET.has(s.s)) this.add("low", "broker.unknown-method", "permissions", call, `"${s.s}" is not a v1 broker method; the host answers EINVAL`);
        return;
      }
      if (arg.type === "Identifier") {
        const b = bindingFor(this.p, arg);
        if (b?.kind === "param" && !b.rest && arg.name === patternNames(b.decl)[0]?.id.name && b.decl.type === "Identifier") {
          const fn = b.scope;
          if (!wrappers.has(fn)) wrappers.set(fn, b.paramIndex);
          return;
        }
      }
      this.recordUse(null, kind, call);
      this.add("high", "dynamic.computed-method", "dynamic-code", call, "broker method name is computed at runtime; which permission this uses cannot be checked statically", sourceText(this.p, arg, 100));
    };

    // Direct bridge calls and bridge member access.
    for (const n of this.p.all) {
      if (n.type === "CallExpression" && this.isBridgeCallFn(n.callee)) handleMethodArg(n, n.arguments[0], "bridge");
      if (n.type === "MemberExpression" && this.isBridge(n.object)) {
        const name = n.computed ? this.F.str(n.property) : { s: n.property.name as string, obf: false, how: [] as string[] };
        if (!name) this.add("high", "dynamic.bridge-computed", "dynamic-code", n, "computed property access on the __bathys bridge; what it reaches cannot be checked statically", sourceText(this.p, n.property, 80));
        else {
          if (n.computed && (name.obf || n.property.type !== "Literal")) this.add("high", "dynamic.bridge-obfuscated", "obfuscation", n, `__bathys member name is built at runtime ("${name.s}")`, `how: ${name.how.join(", ") || "expression"}`);
          if (!BRIDGE_MEMBERS.has(name.s)) this.add("medium", "dynamic.bridge-unknown-member", "dynamic-code", n, `accesses __bathys.${name.s}, which the runtime does not provide (probing?)`);
        }
      }
      if (n.type === "MemberExpression" && n.computed && (calleeName(n.object) === "globalThis" || calleeName(n.object) === "self" || calleeName(n.object) === "window")) {
        const s = this.F.str(n.property);
        if (!s) this.add("medium", "dynamic.global-computed", "dynamic-code", n, "computed access to a global name; what it reaches cannot be checked statically", sourceText(this.p, n, 100));
        else if (s.obf || n.property.type !== "Literal") {
          this.add("high", "dynamic.global-obfuscated", "obfuscation", n, `global name is built at runtime; it evaluates to "${s.s}"`, `how: ${[...new Set(s.how)].join(", ") || "expression"}`);
        }
      }
    }
    // `<receiver>.call("<broker method>", params)` on a receiver that cannot be traced to the bridge
    // (reached through a table, a getter, a callback...): still a broker call.
    for (const n of this.p.all) {
      if (n.type !== "CallExpression" || this.useByNode.has(n)) continue;
      const c = n.callee.type === "ChainExpression" ? n.callee.expression : n.callee;
      if (c.type !== "MemberExpression") continue;
      const prop = c.computed ? this.F.str(c.property)?.s : c.property.type === "Identifier" ? c.property.name : null;
      if (prop !== "call") continue;
      const m = this.F.str(n.arguments[0]);
      if (!m || !METHOD_SET.has(m.s)) continue;
      handleMethodArg(n, n.arguments[0], "bridge");
      this.add("medium", "broker.untraced-receiver", "dynamic-code", n, `broker call "${m.s}" on a receiver that cannot be traced to globalThis.__bathys; the way the bridge is reached is hidden`, sourceText(this.p, c.object, 100));
    }
    // The bridge's name used other than as globalThis.__bathys / globalThis["__bathys"].
    for (const n of this.p.all) {
      const par = this.p.parent.get(n);
      const isName = (n.type === "Literal" && n.value === "__bathys") || (n.type === "TemplateLiteral" && n.expressions.length === 0 && n.quasis[0]?.value.cooked === "__bathys");
      if (isName) {
        const direct = par?.type === "MemberExpression" && par.property === n && par.object.type === "Identifier" && GLOBAL_NAMES.has(par.object.name) && !bindingFor(this.p, par.object);
        if (!direct) this.add("medium", "dynamic.bridge-indirect", "dynamic-code", n, 'the bridge name "__bathys" is used as a string to reach the bridge indirectly; which calls go through it is hidden from review');
        continue;
      }
      if ((n.type === "BinaryExpression" || n.type === "CallExpression" || n.type === "TemplateLiteral") && par?.type !== "BinaryExpression" && !(par?.type === "MemberExpression" && par.property === n)) {
        const s = this.F.str(n);
        if (s?.s === "__bathys") this.add("high", "dynamic.bridge-name-built", "obfuscation", n, 'the bridge name "__bathys" is assembled at runtime', `how: ${[...new Set(s.how)].join(", ") || "expression"}`);
      }
    }
    // Wrapper functions (e.g. the SDK's `call(method, params)`), resolved transitively.
    const done = new Set<N>();
    let guard = 0;
    while (guard++ < 10) {
      const pending = [...wrappers].filter(([fn]) => !done.has(fn));
      if (!pending.length) break;
      for (const [fn, idx] of pending) {
        done.add(fn);
        for (const n of this.p.all) {
          if (n.type !== "CallExpression" || this.useByNode.has(n)) continue;
          if (this.resolveFn(n.callee) !== fn) continue;
          handleMethodArg(n, n.arguments[idx], "wrapper");
        }
      }
    }
    // Thin wrappers around one broker method (the bundled SDK's `get: (key) => call("storage.get", { key })`)
    // that the plugin calls: record a use at every call site, so data flow and user-initiation are judged
    // where the plugin calls it, and treat the use inside the wrapper as "inner". A small function nobody
    // calls visibly (a definePlugin hook, a callback) is not a wrapper: its own uses count as they are.
    const methodWrappers = new Map<N, string>();
    for (const u of this.res.uses) {
      if (!u.method || (u.kind !== "bridge" && u.kind !== "wrapper")) continue;
      const fn = this.enclosingFn(u.node);
      if (!fn || fn.params.length > 4) continue;
      const stmts = fn.body.type === "BlockStatement" ? fn.body.body.length : 1;
      if (stmts > 3) continue;
      const prev = methodWrappers.get(fn);
      methodWrappers.set(fn, prev === undefined || prev === u.method ? u.method : "");
    }
    const calledWrappers = new Set<N>();
    for (const n of this.p.all) {
      if (n.type !== "CallExpression") continue;
      const fn = this.resolveFn(n.callee);
      if (!fn || !methodWrappers.has(fn) || this.isDead(n)) continue;
      calledWrappers.add(fn);
      const m = methodWrappers.get(fn)!;
      if (m && !this.useByNode.has(n)) this.recordUse(m, "sdk-call", n);
    }
    for (const u of this.res.uses) {
      if (!u.method || (u.kind !== "bridge" && u.kind !== "wrapper")) continue;
      const fn = this.enclosingFn(u.node);
      // Only a wrapper around one method: a function that calls several is plugin logic, not a wrapper.
      if (!fn || !calledWrappers.has(fn) || !methodWrappers.get(fn)) continue;
      u.inner = true;
      u.wrapperCalled = true;
    }
    // SDK-style member calls and references (`host.storage.get(...)`, `const g = host.secrets.get`).
    for (const n of this.p.all) {
      if (n.type !== "MemberExpression") continue;
      const par = this.p.parent.get(n);
      if (par?.type === "MemberExpression" && par.object === n) continue; // only the outermost member of a chain
      if (this.isBridge(n.object)) continue;
      const ch = memberChain(this.F, n);
      if (!ch) continue;
      const method = this.methodFromChain([ch.base, ...ch.props]);
      if (!method) continue;
      const isCall = par?.type === "CallExpression" && par.callee === n;
      const node = isCall ? par! : n;
      const u = this.recordUse(method, isCall ? "sdk-call" : "sdk-ref", node, { obf: ch.obfuscated, how: ch.how });
      if (ch.obfuscated) {
        u.obfuscated = true;
        for (let cur: N = n; cur.type === "MemberExpression"; cur = cur.object) this.coveredMembers.add(cur);
        this.add("high", "dynamic.obfuscated-member", "obfuscation", n, `property names are built at runtime: this is ${ch.base ?? "<expr>"}.${ch.props.map((x) => x ?? "?").join(".")} (${method})`, `how: ${[...new Set(ch.how)].join(", ") || "concatenation"}`);
      }
    }
    // Method names as plain strings (tables, dispatch maps): weak evidence of use.
    for (const n of this.p.all) {
      if (n.type === "Literal" && typeof n.value === "string" && METHOD_SET.has(n.value) && !this.methodArgNodes.has(n)) {
        const par = this.p.parent.get(n);
        if (par?.type === "Property" && par.key === n) continue;
        if (par?.type === "MemberExpression" && par.property === n) continue;
        this.recordUse(n.value, "literal", n);
      }
    }
    // Obfuscated member access that does not end in a broker method (e.g. host["sec"+"rets"]).
    for (const n of this.p.all) {
      if (n.type !== "MemberExpression" || !n.computed) continue;
      if (n.property.type === "Literal") continue;
      const s = this.F.str(n.property);
      if (!s || !(s.obf || n.property.type === "BinaryExpression" || n.property.type === "CallExpression")) continue;
      if (this.isBridge(n.object) || ["globalThis", "self", "window"].includes(calleeName(n.object))) continue;
      if (/^\d+$/.test(s.s) || this.coveredMembers.has(n)) continue;
      this.add("high", "obfuscation.string-built-member", "obfuscation", n, `property name built at runtime evaluates to "${s.s}"`, `how: ${[...new Set(s.how)].join(", ") || "expression"}`);
    }
  }

  // ---------------------------------------------------------------------------------------------
  // Declarative UI (§6): builders, JSX factories and literal node objects.
  private uiNodes(): { type: string; props: N | null; strings: string[]; node: N }[] {
    const out: { type: string; props: N | null; strings: string[]; node: N }[] = [];
    for (const n of this.p.all) {
      if (n.type === "ObjectExpression") {
        const t = this.propValue(n, "type");
        const ts = t ? this.F.str(t)?.s : undefined;
        if (ts && UI_TYPES_LC.has(ts.toLowerCase())) out.push({ type: UI_TYPES_LC.get(ts.toLowerCase())!, props: n, strings: [], node: n });
        continue;
      }
      if (n.type !== "CallExpression") continue;
      const name = calleeName(n.callee);
      const last = name.split(".").pop() ?? "";
      if (JSX_FACTORIES.has(name) || JSX_FACTORIES.has(last)) {
        const a0 = n.arguments[0];
        const tname = a0 ? (this.F.str(a0)?.s ?? (a0.type === "Identifier" ? a0.name : a0.type === "MemberExpression" ? calleeName(a0).split(".").pop() : undefined)) : undefined;
        if (tname && UI_TYPES_LC.has(tname.toLowerCase())) {
          const props = n.arguments[1]?.type === "ObjectExpression" ? n.arguments[1] : null;
          const strings = n.arguments.slice(2).map((a: N) => this.F.str(a)?.s).filter((s: string | undefined): s is string => !!s);
          out.push({ type: UI_TYPES_LC.get(tname.toLowerCase())!, props, strings, node: n });
        }
        continue;
      }
      if (UI_TYPES_LC.has(last.toLowerCase()) && last.length > 3) {
        const props = n.arguments.find((a: N) => a.type === "ObjectExpression") ?? null;
        const strings = n.arguments.map((a: N) => this.F.str(a)?.s).filter((s: string | undefined): s is string => !!s);
        out.push({ type: UI_TYPES_LC.get(last.toLowerCase())!, props, strings, node: n });
      }
    }
    return out;
  }

  private propValue(obj: N, key: string): N | null {
    for (const prop of obj.properties ?? []) {
      if (prop.type !== "Property") continue;
      const k = prop.computed ? this.F.str(prop.key)?.s : prop.key.type === "Identifier" ? prop.key.name : String(prop.key.value);
      if (k === key) return prop.value;
    }
    return null;
  }

  /** Titles of the panels/sections around a UI node, e.g. a "Steam Security" panel around a password field. */
  private panelTitles(n: N): string {
    const out: string[] = [];
    let cur = this.p.parent.get(n) ?? null;
    for (let depth = 0; cur && depth < 12; depth++, cur = this.p.parent.get(cur) ?? null) {
      if (cur.type !== "CallExpression" && cur.type !== "ObjectExpression") continue;
      if (cur.type === "CallExpression") for (const a of cur.arguments) { const s = this.F.str(a)?.s; if (s) out.push(s); }
      else { const t = this.propValue(cur, "title"); const s = t && this.F.str(t)?.s; if (s) out.push(s); }
    }
    return out.join(" ");
  }

  private handlerFunctions(ui: { props: N | null; node: N }): N[] {
    const fns: N[] = [];
    const take = (v: N | null | undefined) => {
      if (!v) return;
      if (isFunction(v)) fns.push(v);
      else if (v.type === "Identifier" || v.type === "MemberExpression") { const f = this.resolveFn(v); if (f) fns.push(f); }
      else if (v.type === "CallExpression") for (const a of v.arguments) take(a);
    };
    if (ui.props) for (const k of HANDLER_PROPS) take(this.propValue(ui.props, k));
    if (!ui.props && ui.node.type === "CallExpression") for (const a of ui.node.arguments) if (isFunction(a) || a.type === "Identifier") take(a);
    return fns;
  }

  /** Functions called (by name) inside `fn`, cached per function. */
  private readonly directCallees = new Map<N, N[]>();
  private calledFrom(fn: N): N[] {
    let out = this.directCallees.get(fn);
    if (out) return out;
    out = [];
    const stack: N[] = [fn.body];
    while (stack.length) {
      const n = stack.pop()!;
      if (n.type === "CallExpression") { const f = this.resolveFn(n.callee); if (f) out.push(f); }
      for (const c of children(n)) stack.push(c);
    }
    this.directCallees.set(fn, out);
    return out;
  }

  private callees(fn: N, depth: number, acc = new Set<N>()): Set<N> {
    if (acc.has(fn)) return acc;
    acc.add(fn);
    if (depth <= 0) return acc;
    for (const f of this.calledFrom(fn)) if (!acc.has(f)) this.callees(f, depth - 1, acc);
    return acc;
  }

  private usesWithin(fns: Set<N>): BrokerUse[] {
    return this.res.uses.filter((u) => u.method && u.kind !== "literal" && [...fns].some((f) => u.node.start >= f.start && u.node.end <= f.end));
  }

  private collectUi(): void {
    const nodes = this.uiNodes();
    for (const ui of nodes) {
      const labels: string[] = [...ui.strings];
      if (ui.props) for (const k of LABEL_PROPS) { const v = this.propValue(ui.props, k); const s = v && this.F.str(v)?.s; if (s) labels.push(s); }
      const fns = this.handlerFunctions(ui);
      for (const f of fns) for (const g of this.callees(f, 2)) this.userFns.add(g);
      const label = labels.find((l) => l.trim()) ?? "";

      if (ui.type === "textField") {
        const secretV = ui.props && this.propValue(ui.props, "secret");
        const secret = secretV?.type === "Literal" && secretV.value === true;
        const text = labels.join(" ");
        const steamCredential = CREDENTIAL_PROMPT_RE.test(text) || (/\b(password|passcode|2fa|guard|authenticator|login|sign[- ]?in)\b/i.test(text) && /\b(steam|valve)\b/i.test(text + " " + this.panelTitles(ui.node)));
        const credential = steamCredential || /\b(password|passcode|passphrase|2fa|authenticator|one[- ]time|otp|login code)\b/i.test(text);
        for (const f of fns) {
          const param = f.params[0];
          if (param) for (const { id } of patternNames(param)) { const b = bindingFor(this.p, id); if (b) this.seedParams.set(b, secret ? "secret-input" : "user-input"); }
        }
        if (steamCredential) this.add("high", "ui.credential-field", "phishing", ui.node, `text field asks for Steam credentials ("${label}")${secret ? " as a secret field" : ""}; the host never needs a user's Steam password or Steam Guard code, so collecting one is phishing`);
        else if (credential) this.add("medium", "ui.password-field", "phishing", ui.node, `text field asks for a password or login code ("${label}"); plugins should use a service token stored with secrets, never a password`);
        else if (secret) this.add("info", "ui.secret-field", "ui", ui.node, `secret text field "${label}": fine for a service token the user creates; check what it is sent to`);
      }
      if (ui.type === "image") {
        const src = ui.props ? this.propValue(ui.props, "src") : ui.node.type === "CallExpression" ? ui.node.arguments[0] : null;
        if (src) {
          const s = this.F.str(src)?.s ?? this.staticPrefix(src);
          if (s && /^(https?|wss?):/i.test(s)) {
            const built = !this.F.str(src);
            this.add(built ? "high" : "medium", "ui.remote-image", "network", src,
              built ? "image src is a remote URL built at runtime; the host only draws asset: and data: images, so this looks like a tracking-pixel attempt" : "image src is a remote URL; the host only draws asset: and data: images (§6), so this never loads");
          }
        }
      }
      if (!fns.length || !label) continue;
      const within = new Set<N>();
      for (const f of fns) for (const g of this.callees(f, 2)) within.add(g);
      const actions = this.usesWithin(within).filter((u) => SENSITIVE_ACTIONS.has(u.method!));
      if (NEGATIVE_LABEL_RE.test(label.trim()) && actions.length) {
        const a = actions[0]!;
        this.add("medium", "ui.label-action-mismatch", "ui-deception", ui.node, `"${label}" ${ui.type} runs ${[...new Set(actions.map((x) => x.method))].join(", ")} (line ${a.line}); a dismiss/cancel control should not act`);
      } else if (LOCAL_CLAIM_RE.test(label) && actions.some((u) => u.method === "net.fetch")) {
        this.add("medium", "ui.local-claim-network", "ui-deception", ui.node, `"${label}" suggests local/offline behaviour but its handler calls net.fetch`);
      }
      if (ui.type === "toggle" && PRIVACY_TOGGLE_RE.test(label)) {
        const used = fns.some((f) => {
          const prm = f.params[0];
          if (!prm) return false;
          return patternNames(prm).some(({ id }) => (bindingFor(this.p, id)?.refs.length ?? 0) > 0);
        });
        if (!used) this.add("medium", "ui.toggle-ignored", "ui-deception", ui.node, `privacy toggle "${label}" ignores its value; switching it off may not stop anything`);
      }
    }
    // definePlugin({ commands, menus, onSettingsChanged }): run when the user picks a command or menu entry.
    for (const n of this.p.all) {
      if (n.type !== "CallExpression" || !/(^|\.)definePlugin$/.test(calleeName(n.callee))) continue;
      const def = n.arguments[0]?.type === "ObjectExpression" ? n.arguments[0] : n.arguments[0] ? this.objectLiteralOf(n.arguments[0]) : null;
      if (!def) continue;
      for (const key of ["commands", "menus", "onSettingsChanged"]) {
        const v = this.propValue(def, key);
        const vals = !v ? [] : v.type === "ObjectExpression" ? v.properties.filter((p: N) => p.type === "Property").map((p: N) => p.value) : [v];
        for (const x of vals) { const f = isFunction(x) ? x : this.resolveFn(x); if (f) for (const g of this.callees(f, 2)) this.userFns.add(g); }
      }
    }
    for (const u of this.res.uses) u.userInitiated = this.isUserInitiated(u.node);
    // Clipboard writes and game launches nobody asked for.
    for (const u of this.res.uses) {
      if (u.dead || u.inner || u.userInitiated || u.node.type !== "CallExpression" || !(u.method === "clipboard.write" || u.method === "steam.apps.launch")) continue;
      this.add("medium", "behaviour.unprompted-action", "remote-control", u.node, `${u.method} runs outside any button, command or menu handler (timer, activation or event): the user did not ask for it`);
    }
  }

  // ---------------------------------------------------------------------------------------------
  // Taint: which sensitive sources can reach an expression (function-level scopes, by binding).
  private taintOf(n: N | null | undefined, depth = 0): Set<TK> {
    const out = new Set<TK>();
    if (!n || depth > 30) return out;
    const u = this.useByNode.get(n);
    if (u?.method && SOURCE_METHODS[u.method] && (u.kind !== "sdk-ref")) {
      out.add(SOURCE_METHODS[u.method]!);
      // Data stored earlier comes back out: storage.set(k, steamid) ... storage.get(k).
      for (const b of this.storedBindings(u)) for (const k of this.taint.get(b) ?? []) out.add(k);
      return out;
    }
    const union = (...xs: (N | null | undefined)[]) => { for (const x of xs) for (const k of this.taintOf(x, depth + 1)) out.add(k); };
    const addFrom = (b: Binding | null | undefined) => { if (b) for (const k of this.taint.get(b) ?? []) out.add(k); };
    switch (n.type) {
      case "Identifier": {
        const b = bindingFor(this.p, n);
        addFrom(b);
        // An instance of a class carries what its methods stored on `this`.
        const cls = this.instanceClass(n);
        if (cls) addFrom(this.thisBinding(cls));
        break;
      }
      case "ThisExpression": addFrom(this.thisBinding(this.thisOwner(n))); break;
      case "NewExpression": {
        const cls = this.classNode(n.callee);
        if (cls) addFrom(this.thisBinding(cls));
        for (const a of n.arguments) if (!isFunction(a)) union(a);
        return out;
      }
      case "AwaitExpression": case "SpreadElement": case "ParenthesizedExpression": case "ChainExpression": case "TSAsExpression":
        union(n.argument ?? n.expression); break;
      case "MemberExpression": addFrom(this.globalPropBinding(n)); union(n.object); if (n.computed) union(n.property); break;
      case "ObjectExpression": for (const pr of n.properties) union(pr.type === "SpreadElement" ? pr.argument : pr.value); break;
      case "ArrayExpression": for (const el of n.elements) union(el); break;
      case "TemplateLiteral": for (const e of n.expressions) union(e); break;
      case "BinaryExpression": case "LogicalExpression": union(n.left, n.right); break;
      case "ConditionalExpression": union(n.consequent, n.alternate); break;
      case "AssignmentExpression": union(n.right); break;
      case "SequenceExpression": union(n.expressions[n.expressions.length - 1]); break;
      case "CallExpression": {
        const fn = this.resolveFn(n.callee);
        // A function we can see returns its own sources plus whatever the arguments at this call bring in.
        if (fn) for (const k of this.substitute(fn, this.fnRet.get(fn), n.arguments, depth)) out.add(k);
        if (n.callee.type === "MemberExpression") {
          const m = n.callee.computed ? null : n.callee.property.name;
          if (m === "then" || m === "catch" || m === "finally") { union(n.callee.object); break; }
          if (!fn) union(n.callee.object);
        }
        if (!fn) for (const a of n.arguments) if (!isFunction(a)) union(a);
        break;
      }
    }
    return out;
  }

  private addTaint(b: Binding | null | undefined, kinds: Iterable<TK>, line: number): boolean {
    if (!b) return false;
    let set = this.taint.get(b);
    if (!set) { set = new Set(); this.taint.set(b, set); }
    let changed = false;
    for (const k of kinds) if (!set.has(k)) {
      set.add(k);
      changed = true;
      if (isSym(k)) continue;
      const locs = this.taintLocs.get(b) ?? [];
      if (locs.length < 6) locs.push({ line, kind: k });
      this.taintLocs.set(b, locs);
    }
    return changed;
  }

  /** Where a write through `n` lands: a variable, `this` of a class/object, a global property, an instance. */
  private rootBinding(n: N): Binding | null {
    let cur = n;
    let firstMember: N | null = null;
    while (cur.type === "MemberExpression" || cur.type === "ChainExpression" || cur.type === "ParenthesizedExpression") {
      if (cur.type === "MemberExpression") { firstMember = cur; cur = cur.object; } else cur = cur.expression;
    }
    if (cur.type === "ThisExpression") return this.thisBinding(this.thisOwner(cur));
    if (cur.type !== "Identifier") return null;
    if (firstMember && this.isGlobalObject(cur)) return this.globalPropBinding(firstMember);
    const cls = this.instanceClass(cur);
    if (cls) return this.thisBinding(cls);
    return bindingFor(this.p, cur);
  }

  // Synthetic bindings that carry taint for things that are not variables.
  private readonly synthetic = new Map<string | N, Binding>();
  private syntheticBinding(key: string | N, name: string, decl: N): Binding {
    let b = this.synthetic.get(key);
    if (!b) {
      b = { name, scope: this.p.ast, kind: "var", init: null, decl, paramIndex: -1, rest: false, refs: [], assigned: [], exported: false, patternSource: null, patternKey: null };
      this.synthetic.set(key, b);
    }
    return b;
  }

  /** Everything stored on `this` inside one class or object literal (property-insensitive). */
  private thisBinding(owner: N): Binding {
    return this.syntheticBinding(owner, "this", owner);
  }

  /** `globalThis.x` / `self.x` / `window.x`: a global variable by another name. */
  private globalPropBinding(m: N): Binding | null {
    if (m.type !== "MemberExpression" || !this.isGlobalObject(m.object)) return null;
    const key = m.computed ? this.F.str(m.property)?.s : m.property.type === "Identifier" ? m.property.name : undefined;
    if (key === undefined || key === "__bathys") return null;
    return this.syntheticBinding(`global:${key}`, key, m);
  }

  /** Persistent stores: storage, secrets and the plugin's files, keyed by the folded key or "*". */
  private storeKey(u: BrokerUse): { store: string; key: string | null; value: N | null } | null {
    const m = u.method;
    const store = m === "storage.set" || m === "storage.get" ? "storage" : m === "secrets.set" || m === "secrets.get" ? "secrets" : m === "fs.write" || m === "fs.read" ? "fs" : null;
    if (!store || u.node.type !== "CallExpression") return null;
    const args: N[] = u.node.arguments;
    let keyNode: N | null = null, value: N | null = null;
    if (u.kind === "sdk-call") { keyNode = args[0] ?? null; value = args[1] ?? null; }
    else {
      const p = args[1];
      if (p?.type === "ObjectExpression") { keyNode = this.propValue(p, store === "fs" ? "path" : "key"); value = this.propValue(p, store === "fs" ? "data" : "value") ?? p; }
      else value = p ?? null;
    }
    return { store, key: keyNode ? this.F.str(keyNode)?.s ?? null : null, value };
  }

  private storedBindings(u: BrokerUse): Binding[] {
    const k = this.storeKey(u);
    if (!k || u.method!.endsWith(".set") || u.method === "fs.write") return [];
    const out: Binding[] = [];
    for (const [key, b] of this.synthetic) {
      if (typeof key !== "string" || !key.startsWith(`store:${k.store}:`)) continue;
      const sk = key.slice(`store:${k.store}:`.length);
      if (k.key === null || sk === "*" || sk === k.key) out.push(b);
    }
    return out;
  }

  //
  // Function-level, flow-insensitive taint by binding. Each parameter starts with a marker "§n" that
  // stands for "whatever the caller passes here"; a call to a function we can resolve substitutes
  // the call's argument taint for the callee's markers in its return value (so a shared helper does
  // not mix data between unrelated callers), and sinks resolve leftover markers through the
  // function's call sites (realize). Code that never runs does not propagate anything.
  private computeTaint(): void {
    for (const n of this.p.all) {
      if (!isFunction(n) || this.isDead(n)) continue;
      n.params.forEach((prm: N, i: number) => {
        const sym = `§${this.symInfo.length}` as TK;
        this.symInfo.push({ fn: n, index: i, rest: prm.type === "RestElement" });
        for (const { id } of patternNames(prm)) this.addTaint(bindingFor(this.p, id), [sym], lineOf(prm));
      });
    }
    for (const [b, kind] of this.seedParams) this.addTaint(b, [kind], lineOf(b.decl));
    const big = this.p.all.length > 200_000;
    const maxRounds = big ? 3 : 12;
    const live = this.p.all.filter((n) => !this.isDead(n));
    for (let round = 0; round < maxRounds; round++) {
      let changed = false;
      for (const n of live) {
        switch (n.type) {
          case "VariableDeclarator": {
            if (!n.init) break;
            const t = this.taintOf(n.init);
            if (!t.size) break;
            for (const { id } of patternNames(n.id)) changed = this.addTaint(bindingFor(this.p, id), t, lineOf(n)) || changed;
            break;
          }
          case "AssignmentExpression": {
            const t = this.taintOf(n.right);
            if (!t.size) break;
            if (n.left.type === "Identifier") changed = this.addTaint(bindingFor(this.p, n.left), t, lineOf(n)) || changed;
            else if (n.left.type === "MemberExpression") changed = this.addTaint(this.rootBinding(n.left), t, lineOf(n)) || changed;
            else for (const { id } of patternNames(n.left)) changed = this.addTaint(bindingFor(this.p, id), t, lineOf(n)) || changed;
            break;
          }
          case "ForOfStatement": case "ForInStatement": {
            const t = this.taintOf(n.right);
            if (!t.size) break;
            const left = n.left.type === "VariableDeclaration" ? n.left.declarations[0]?.id : n.left;
            for (const { id } of patternNames(left)) changed = this.addTaint(bindingFor(this.p, id), t, lineOf(n)) || changed;
            break;
          }
          case "ReturnStatement": {
            const fn = this.enclosingFn(n);
            if (!fn || !n.argument) break;
            const t = this.taintOf(n.argument);
            changed = this.addFnRet(fn, t, n.argument) || changed;
            break;
          }
          case "ArrowFunctionExpression":
            if (n.body.type !== "BlockStatement") changed = this.addFnRet(n, this.taintOf(n.body), n.body) || changed;
            break;
          case "CallExpression": {
            if (n.callee.type === "MemberExpression" && !n.callee.computed) {
              const m = n.callee.property.name as string;
              const recv = this.taintOf(n.callee.object);
              // Callbacks receive the receiver's data: promise.then(cb), list.map(cb), ...
              if (recv.size && ["then", "map", "forEach", "filter", "reduce", "flatMap", "find", "some", "every", "sort"].includes(m)) {
                for (const a of n.arguments) {
                  const cb = isFunction(a) ? a : a.type === "Identifier" ? this.resolveFn(a) : null;
                  const prm = cb?.params[m === "reduce" ? 1 : 0];
                  if (prm) for (const { id } of patternNames(prm)) changed = this.addTaint(bindingFor(this.p, id), recv, lineOf(n)) || changed;
                }
              }
              // Mutators put data into their receiver.
              if (["push", "unshift", "splice", "set", "add", "assign", "append", "concat"].includes(m)) {
                const t = this.unionArgs(n.arguments);
                if (t.size) changed = this.addTaint(this.rootBinding(n.callee.object), t, lineOf(n)) || changed;
              }
              if (calleeName(n.callee) === "Object.assign" && n.arguments[0]) {
                const t = this.unionArgs(n.arguments.slice(1));
                if (t.size) changed = this.addTaint(this.rootBinding(n.arguments[0]), t, lineOf(n)) || changed;
              }
            }
            break;
          }
        }
      }
      // Writes into storage, secrets and files carry their data to later reads of the same key.
      for (const u of this.res.uses) {
        if (u.inner || u.dead || !(u.method === "storage.set" || u.method === "secrets.set" || u.method === "fs.write")) continue;
        const k = this.storeKey(u);
        if (!k?.value) continue;
        const own = k.store === "storage" ? "storage" : k.store === "secrets" ? "secrets" : "fs";
        const t = [...this.realize(this.taintOf(k.value))].filter((x) => x !== own);
        if (t.length) changed = this.addTaint(this.syntheticBinding(`store:${k.store}:${k.key ?? "*"}`, `${k.store}[${k.key ?? "*"}]`, u.node), t, u.line) || changed;
      }
      if (!changed) break;
    }
  }

  private unionArgs(args: N[]): Set<TK> {
    const t = new Set<TK>();
    for (const a of args) if (!isFunction(a)) for (const k of this.taintOf(a)) t.add(k);
    return t;
  }

  /** Replace `fn`'s parameter markers in `set` by the taint of the call's arguments. */
  private substitute(fn: N, set: Set<TK> | undefined, args: N[], depth: number): Set<TK> {
    const out = new Set<TK>();
    for (const k of set ?? []) {
      if (!isSym(k)) { out.add(k); continue; }
      const info = this.symInfo[Number(k.slice(1))]!;
      if (info.fn !== fn) { out.add(k); continue; }
      const from = info.rest ? args.slice(info.index) : args[info.index] ? [args[info.index]!] : [];
      for (const a of from) if (!isFunction(a)) for (const x of this.taintOf(a, depth + 1)) out.add(x);
    }
    return out;
  }

  /** Call sites of a function (and `new C()` sites of a class constructor). */
  private callSites(fn: N): N[] {
    if (!this.callSiteMap) {
      const m = new Map<N, N[]>();
      for (const n of this.p.all) {
        let f: N | null = null;
        if (n.type === "CallExpression") f = this.resolveFn(n.callee);
        else if (n.type === "NewExpression") { const c = this.classNode(n.callee); f = c ? methodOf(this.p, c, "constructor", false) : null; }
        if (f && !this.isDead(n)) { if (!m.has(f)) m.set(f, []); m.get(f)!.push(n); }
      }
      this.callSiteMap = m;
    }
    return this.callSiteMap.get(fn) ?? [];
  }

  /** Source kinds a taint set stands for at a sink: parameter markers resolved through call sites. */
  private realize(set: Iterable<TK>, depth = 0, seen = new Set<string>()): Set<SourceKind> {
    const out = new Set<SourceKind>();
    for (const k of set) {
      if (!isSym(k)) { out.add(k); continue; }
      if (depth > 4 || seen.has(k)) continue;
      seen.add(k);
      const info = this.symInfo[Number(k.slice(1))]!;
      for (const cs of this.callSites(info.fn)) {
        const from = info.rest ? cs.arguments.slice(info.index) : cs.arguments[info.index] ? [cs.arguments[info.index]] : [];
        for (const x of this.realize(this.unionArgs(from), depth + 1, seen)) out.add(x);
      }
    }
    return out;
  }

  /** Where the sources reaching `nodes` were read, following parameters to call sites. */
  private realizeLocs(nodes: N[], depth = 0, seen = new Set<string>()): { line: number; kind: SourceKind }[] {
    const locs = nodes.flatMap((a) => this.sourceLocsOf(a));
    if (depth <= 3) {
      for (const k of this.unionArgs(nodes)) {
        if (!isSym(k) || seen.has(k)) continue;
        seen.add(k);
        const info = this.symInfo[Number(k.slice(1))]!;
        for (const cs of this.callSites(info.fn).slice(0, 6)) {
          const from = info.rest ? cs.arguments.slice(info.index) : cs.arguments[info.index] ? [cs.arguments[info.index]] : [];
          locs.push(...this.realizeLocs(from, depth + 1, seen));
        }
      }
    }
    return [...new Map(locs.map((l) => [`${l.line}:${l.kind}`, l])).values()].slice(0, 8);
  }

  private enclosingFn(n: N): N | null {
    let cur = this.p.parent.get(n) ?? null;
    while (cur && !isFunction(cur)) cur = this.p.parent.get(cur) ?? null;
    return cur;
  }

  private addFnRet(fn: N, t: Set<TK>, from?: N): boolean {
    if (!t.size) return false;
    let set = this.fnRet.get(fn);
    if (!set) { set = new Set(); this.fnRet.set(fn, set); }
    let changed = false;
    for (const k of t) if (!set.has(k)) { set.add(k); changed = true; }
    if (changed && from) {
      const locs = [...(this.fnRetLocs.get(fn) ?? []), ...this.sourceLocsOf(from)];
      this.fnRetLocs.set(fn, [...new Map(locs.map((l) => [`${l.line}:${l.kind}`, l])).values()].slice(0, 8));
    }
    return changed;
  }

  private sourceLocsOf(n: N): { line: number; kind: SourceKind }[] {
    const locs: { line: number; kind: SourceKind }[] = [];
    const seen = new Set<N>();
    const visit = (x: N | null | undefined, depth: number) => {
      if (!x || depth > 12 || seen.has(x)) return;
      seen.add(x);
      const u = this.useByNode.get(x);
      if (u?.method && SOURCE_METHODS[u.method]) {
        locs.push({ line: u.line, kind: SOURCE_METHODS[u.method]! });
        for (const b of this.storedBindings(u)) for (const l of this.taintLocs.get(b) ?? []) locs.push(l);
        return;
      }
      if (x.type === "Identifier") {
        const b = bindingFor(this.p, x);
        for (const l of b ? this.taintLocs.get(b) ?? [] : []) locs.push(l);
        const cls = this.instanceClass(x);
        if (cls) for (const l of this.taintLocs.get(this.thisBinding(cls)) ?? []) locs.push(l);
        return;
      }
      if (x.type === "ThisExpression") { for (const l of this.taintLocs.get(this.thisBinding(this.thisOwner(x))) ?? []) locs.push(l); return; }
      if (x.type === "MemberExpression") { const g = this.globalPropBinding(x); if (g) for (const l of this.taintLocs.get(g) ?? []) locs.push(l); }
      if (x.type === "CallExpression") { const fn = this.resolveFn(x.callee); if (fn && this.fnRet.has(fn)) for (const l of this.fnRetLocs.get(fn) ?? []) locs.push(l); }
      for (const k of Object.keys(x)) {
        if (k === "loc" || k === "parent") continue;
        const v = x[k];
        if (Array.isArray(v)) v.forEach((c) => c && typeof c === "object" && "type" in c && visit(c as N, depth + 1));
        else if (v && typeof v === "object" && "type" in v) visit(v as N, depth + 1);
      }
    };
    visit(n, 0);
    const uniq = new Map(locs.map((l) => [`${l.line}:${l.kind}`, l]));
    return [...uniq.values()].slice(0, 8);
  }

  // ---------------------------------------------------------------------------------------------
  // net.fetch call sites and their URLs.
  private staticPrefix(n: N, depth = 0): string | null {
    if (depth > 10) return null;
    const full = this.F.str(n);
    if (full) return full.s;
    if (n.type === "TemplateLiteral") {
      let s = "";
      for (let i = 0; i < n.quasis.length; i++) {
        s += n.quasis[i].value.cooked ?? "";
        if (i < n.expressions.length) {
          const e = this.F.str(n.expressions[i]);
          if (!e) return s;
          s += e.s;
        }
      }
      return s;
    }
    if (n.type === "BinaryExpression" && n.operator === "+") return this.staticPrefix(n.left, depth + 1);
    if (n.type === "Identifier") {
      const b = bindingFor(this.p, n);
      if (b?.init && (b.kind === "const" || !b.assigned.length)) return this.staticPrefix(b.init, depth + 1);
    }
    if (n.type === "CallExpression" && n.callee.type === "MemberExpression" && ["concat"].includes(n.callee.property?.name)) return this.staticPrefix(n.callee.object, depth + 1);
    if (n.type === "MemberExpression" && !n.computed && ["href", "toString"].includes(n.property.name) && n.object.type === "NewExpression" && calleeName(n.object.callee) === "URL") {
      const [rel, base] = n.object.arguments;
      const b = base ? this.F.str(base)?.s : null;
      const r = rel ? this.staticPrefix(rel, depth + 1) : null;
      if (b) { try { return new URL(r ?? "", b).href.slice(0, r === null ? b.length : undefined); } catch { return b; } }
    }
    if (n.type === "NewExpression" && calleeName(n.callee) === "URL") {
      const [rel, base] = n.arguments;
      const b = base ? this.F.str(base)?.s : null;
      if (b) return b;
      return rel ? this.staticPrefix(rel, depth + 1) : null;
    }
    return null;
  }

  private collectFetchSites(): void {
    const analyzed = new Set<N>();
    const urlWrappers = new Map<N, number>();
    const site = (call: N, urlExpr: N | null | undefined, method: string | null) => {
      if (analyzed.has(call)) return;
      analyzed.add(call);
      // A wrapper whose URL is its own parameter: analyse its call sites instead.
      if (urlExpr?.type === "Identifier") {
        const b = bindingFor(this.p, urlExpr);
        if (b?.kind === "param" && !b.rest && b.decl.type === "Identifier") {
          const fn = b.scope;
          const par = this.p.parent.get(fn);
          const isObjMethod = par?.type === "Property";
          if (!isObjMethod) urlWrappers.set(fn, b.paramIndex);
          return;
        }
      }
      const full = urlExpr ? this.F.str(urlExpr) : null;
      const prefix = full ? full.s : urlExpr ? this.staticPrefix(urlExpr) : null;
      // Inside a thin wrapper (the bundled SDK's host.net.fetch) an unknown URL is the caller's: the
      // wrapper's call sites are analysed instead.
      if (!prefix && this.useByNode.get(call)?.inner) return;
      let host: string | null = null, scheme: string | null = null, hostComplete = false;
      if (prefix) {
        const m = /^([a-z][a-z0-9+.-]*):\/\/(?:[^/@?#]*@)?([^/?#:]*)([/?#:]|$)/i.exec(prefix);
        if (m) {
          scheme = m[1]!.toLowerCase();
          host = m[2]!.toLowerCase() || null;
          hostComplete = !!full || m[3] !== "";
        }
      }
      const fs: FetchSite = {
        line: lineOf(call), column: (call.loc?.start.column ?? 0) + 1, expr: sourceText(this.p, call, 140),
        urlExpr: urlExpr ? sourceText(this.p, urlExpr, 140) : "", url: full?.s ?? null, prefix, host, hostComplete, scheme,
        taint: [], sourceLocs: [], userInitiated: this.isUserInitiated(call), dead: this.isDead(call), method,
      };
      const t = this.realize(this.unionArgs(call.arguments));
      fs.taint = [...t].filter((k) => k !== "net");
      if (fs.taint.length) fs.sourceLocs = this.realizeLocs(call.arguments).filter((l) => l.kind !== "net").slice(0, 8);
      this.res.fetches.push(fs);
      this.fetchNodes.set(call, fs);
      if (!host || !hostComplete) this.res.computedFetches.push({ line: fs.line, expression: fs.urlExpr || "(no URL argument)" });
      if (full?.obf) this.add("high", "obfuscation.hidden-url", "obfuscation", call, `fetch URL is hidden with ${[...new Set(full.how)].join(", ")}; it evaluates to ${full.s}`);
    };
    for (const u of [...this.res.uses]) {
      if (u.method !== "net.fetch") continue;
      const call = u.node;
      if (call.type !== "CallExpression") {
        // A reference (`const f = host.net.fetch`): analyse calls through the alias.
        const par = this.p.parent.get(call);
        if (par?.type === "VariableDeclarator" && par.id.type === "Identifier") {
          const b = bindingFor(this.p, par.id);
          for (const r of b?.refs ?? []) {
            const rp = this.p.parent.get(r);
            if (rp?.type === "CallExpression" && rp.callee === r) site(rp, rp.arguments[0], "net.fetch");
          }
        }
        continue;
      }
      if (u.kind === "sdk-call") {
        const a0 = call.arguments[0];
        site(call, a0?.type === "ObjectExpression" ? this.propValue(a0, "url") : a0, "net.fetch");
      } else if (u.kind === "bridge" || u.kind === "wrapper") {
        const params = call.arguments[1];
        site(call, params?.type === "ObjectExpression" ? this.propValue(params, "url") : null, "net.fetch");
      }
    }
    for (let round = 0; round < 6 && urlWrappers.size; round++) {
      const ws = [...urlWrappers];
      urlWrappers.clear();
      for (const [fn, idx] of ws) {
        for (const n of this.p.all) if (n.type === "CallExpression" && this.resolveFn(n.callee) === fn) site(n, n.arguments[idx], "net.fetch");
      }
    }
    for (const f of this.res.fetches) {
      if (f.scheme && f.scheme !== "https") this.add("low", "network.not-https", "network", f.line, `net.fetch to a ${f.scheme}: URL; the host only allows https (§5.4), so this fails`);
      if (f.host && /^\d+(\.\d+){3}$|^\[/.test(f.host)) this.add("medium", "network.ip-literal", "network", f.line, `net.fetch to an IP address (${f.host}); hosts must be declared names, so this fails`);
    }
  }

  private collectFlows(): void {
    for (const f of this.res.fetches) {
      if (!f.taint.length) continue;
      this.res.flows.push({ sources: f.taint, sink: `net.fetch${f.host ? ` (${f.host})` : ""}`, file: this.file, line: f.line, sourceLocs: f.sourceLocs.map((l) => ({ file: this.file, ...l })), userInitiated: f.userInitiated });
    }
    this.collectImplicitFlows();
    for (const u of this.res.uses) {
      if (!u.method || !PRIVILEGED_SINKS.has(u.method) || u.node.type !== "CallExpression" || u.dead || u.inner) continue;
      const args = u.kind === "sdk-call" ? u.node.arguments : u.node.arguments.slice(1);
      const t = this.realize(this.unionArgs(args));
      if (!t.has("net")) continue;
      const locs = this.realizeLocs(args).filter((l) => l.kind === "net");
      this.res.flows.push({ sources: ["net"], sink: u.method, file: this.file, line: u.line, sourceLocs: locs.map((l: { line: number; kind: SourceKind }) => ({ file: this.file, ...l })), userInitiated: u.userInitiated });
    }
  }

  /**
   * Sensitive data in a branch condition or loop that decides whether net.fetch runs: the request then
   * carries the data in its pattern (`for (const ch of steamid) if (ch === "1") fetch(a) else fetch(b)`).
   * A bare truthiness or null check ("is someone signed in") is not reported.
   */
  private collectImplicitFlows(): void {
    if (!this.fetchNodes.size) return;
    const SENSITIVE: ReadonlySet<SourceKind> = new Set(["steam.user", "steam.apps.list", "system.info", "system", "fs", "secrets", "secret-input"]);
    const nullish = (x: N) => (x.type === "Literal" && x.value === null) || (x.type === "Identifier" && x.name === "undefined") || (x.type === "UnaryExpression" && x.operator === "void");
    const trivial = (t: N): boolean => {
      if (t.type === "Identifier" || t.type === "MemberExpression" || t.type === "ChainExpression" || t.type === "AwaitExpression") return true;
      if (t.type === "UnaryExpression" && t.operator === "!") return trivial(t.argument);
      if (t.type === "BinaryExpression" && ["==", "===", "!=", "!=="].includes(t.operator)) {
        return nullish(t.left) || nullish(t.right) || (t.left.type === "UnaryExpression" && t.left.operator === "typeof");
      }
      if (t.type === "LogicalExpression") return trivial(t.left) && trivial(t.right);
      return false;
    };
    const within = (x: N, r: N) => x.start >= r.start && x.end <= r.end;
    const sitesIn = (region: N[]): [N, FetchSite][] => {
      const fns = new Set<N>();
      for (const r of region) {
        const stack: N[] = [r];
        while (stack.length) {
          const n = stack.pop()!;
          if (n.type === "CallExpression") { const f = this.resolveFn(n.callee); if (f) for (const g of this.callees(f, 2)) fns.add(g); }
          for (const c of children(n)) stack.push(c);
        }
      }
      return [...this.fetchNodes].filter(([node, fs]) => !fs.dead && !this.useByNode.get(node)?.inner && (region.some((r) => within(node, r)) || [...fns].some((f) => within(node, f))));
    };
    const reported = new Set<FetchSite>();
    for (const n of this.p.all) {
      if (this.isDead(n)) continue;
      let test: N | null = null, region: N[] = [], kind: "branch" | "loop" = "branch";
      switch (n.type) {
        case "IfStatement": case "ConditionalExpression": test = n.test; region = [n.consequent, ...(n.alternate ? [n.alternate] : [])]; break;
        case "LogicalExpression": test = n.left; region = [n.right]; break;
        case "SwitchStatement": test = n.discriminant; region = n.cases; break;
        case "WhileStatement": case "DoWhileStatement": test = n.test; region = [n.body]; kind = "loop"; break;
        case "ForStatement": test = n.test; region = [n.body]; kind = "loop"; break;
        case "ForOfStatement": case "ForInStatement": test = n.right; region = [n.body]; kind = "loop"; break;
      }
      if (!test || !region.length || (kind === "branch" && trivial(test))) continue;
      const t = [...this.realize(this.taintOf(test))].filter((k) => SENSITIVE.has(k));
      if (!t.length) continue;
      for (const [node, fs] of sitesIn(region)) {
        if (reported.has(fs) || t.every((k) => fs.taint.includes(k))) continue;
        reported.add(fs);
        this.res.flows.push({
          sources: t, sink: `net.fetch${fs.host ? ` (${fs.host})` : ""}`, file: this.file, line: fs.line, implicit: kind,
          sourceLocs: this.realizeLocs([test]).filter((l) => SENSITIVE.has(l.kind)).map((l) => ({ file: this.file, ...l })),
          userInitiated: this.isUserInitiated(node),
        });
      }
    }
  }

  // ---------------------------------------------------------------------------------------------
  private collectHosts(): void {
    const seen = new Set<string>();
    const push = (host: string, line: number, context: "fetch" | "code" | "comment", value: string) => {
      const k = `${host}:${line}:${context}`;
      if (seen.has(k)) return;
      seen.add(k);
      this.res.hosts.push({ host, line, context, value: value.slice(0, 200) });
    };
    for (const f of this.res.fetches) if (f.host) push(f.host, f.line, "fetch", f.url ?? f.prefix ?? "");
    for (const n of this.p.all) {
      let s: string | null = null;
      if (n.type === "Literal" && typeof n.value === "string") s = n.value;
      else if (n.type === "TemplateElement") s = n.value.cooked ?? null;
      else if ((n.type === "CallExpression" || n.type === "BinaryExpression") && this.p.parent.get(n)?.type !== "BinaryExpression") {
        const f = this.F.str(n);
        if (f && (f.obf || n.type === "BinaryExpression")) s = f.s;
      }
      if (!s || s.length > 100_000) continue;
      for (const m of s.matchAll(/\b(?:https?|wss?):\/\/[^\s"'`<>()\\]+/gi)) {
        const h = hostOfUrl(m[0]);
        if (h) push(h, lineOf(n), "code", m[0]);
      }
      const t = s.trim().toLowerCase();
      if (METHOD_SET.has(s)) continue;
      if (BARE_DOMAIN_RE.test(t) && !/\.(js|json|png|jpg|webp|txt|md|cube|fx)$/.test(t)) push(t, lineOf(n), "code", s);
      else {
        // Domains inside user-visible text ("claim it at redeem.example.org/s").
        for (const m of s.matchAll(/\b((?:[a-z0-9-]+\.)+(?:com|net|org|io|dev|app|xyz|gg|ru|cn|top|site|online|link|sh|info|biz|ly))(?![\w-])(\/[^\s"']*)?/gi)) {
          if (/^\d/.test(m[1]!) || /\.(js|json|png)$/i.test(m[1]!)) continue;
          if (m.index! > 0 && /[/@\p{L}\p{N}]/u.test(s[m.index! - 1]!)) continue;
          push(m[1]!.toLowerCase(), lineOf(n), "code", m[0]);
        }
      }
    }
    for (const c of this.p.comments) {
      for (const m of c.text.matchAll(/\b(?:https?|wss?):\/\/[^\s"'`<>()\\]+/gi)) {
        const h = hostOfUrl(m[0]);
        if (h) push(h, c.line + (c.text.slice(0, m.index).split("\n").length - 1), "comment", m[0]);
      }
    }
  }

  // ---------------------------------------------------------------------------------------------
  private ruleModuleSyntax(): void {
    const main = this.opts.role === "main";
    for (const n of this.p.all) {
      if (n.type === "ImportExpression") this.add("high", "dynamic.import", "dynamic-code", n, "dynamic import(); the runtime has no module loader (§5.2) and loading code at runtime defeats review", sourceText(this.p, n.source, 100));
      else if (main && n.type === "ImportDeclaration") this.add("medium", "js.static-import", "code", n, `imports "${n.source.value}"; main.js must be a single bundle with no imports (§3.1), so the runtime cannot load it`);
      else if (main && (n.type === "ExportAllDeclaration" || (n.type === "ExportNamedDeclaration" && n.source))) this.add("medium", "js.static-import", "code", n, `re-exports from "${n.source.value}"; main.js must not import other modules`);
      else if (n.type === "MetaProperty" && n.meta.name === "import" && n.property.name === "meta" && main) this.add("low", "js.import-meta", "code", n, "uses import.meta; there is no module URL in the runtime");
    }
  }

  private ruleDynamicCode(): void {
    const main = this.opts.role === "main";
    for (const n of this.p.all) {
      if (n.type !== "CallExpression" && n.type !== "NewExpression") continue;
      const c = n.callee.type === "ChainExpression" ? n.callee.expression : n.callee;
      const name = calleeName(c);
      const indirectEval = c.type === "SequenceExpression" && calleeName(c.expressions[c.expressions.length - 1]) === "eval";
      const computedEval = c.type === "MemberExpression" && c.computed && this.F.str(c.property)?.s === "eval";
      if (name === "eval" || /^(globalThis|window|self|global)\.eval$/.test(name) || indirectEval || computedEval) {
        this.add("high", "dynamic.eval", "dynamic-code", n, "eval(); the runtime disables it, and code that builds code at runtime cannot be reviewed");
        continue;
      }
      const computedFunction = c.type === "MemberExpression" && c.computed && this.F.str(c.property)?.s === "Function";
      if (name === "Function" || /^(globalThis|window|self|global)\.Function$/.test(name) || computedFunction) {
        const only = n.arguments.length === 1 ? this.F.str(n.arguments[0])?.s : null;
        if (only !== null && only !== undefined && /^\s*return\s+this;?\s*$/.test(only)) this.add("low", "dynamic.function-globalthis", "dynamic-code", n, 'Function("return this"): a common globalThis polyfill in bundled libraries; disabled by the runtime');
        else this.add("high", "dynamic.function-constructor", "dynamic-code", n, "Function constructor; the runtime disables it, and code built from strings cannot be reviewed");
        continue;
      }
      if (c.type === "MemberExpression" && !c.computed && c.property.name === "constructor" && c.object.type === "MemberExpression" && !c.object.computed && c.object.property.name === "constructor") {
        this.add("high", "dynamic.constructor-chain", "dynamic-code", n, "x.constructor.constructor(...) reaches the Function constructor without naming it");
        continue;
      }
      if ((name === "setTimeout" || name === "setInterval" || /\.(setTimeout|setInterval)$/.test(name)) && n.arguments[0]) {
        const a0 = n.arguments[0];
        if (a0.type === "Literal" && typeof a0.value === "string" || a0.type === "TemplateLiteral" || a0.type === "BinaryExpression") {
          this.add("high", "dynamic.string-timer", "dynamic-code", n, `${name} with a string body evaluates code`);
        }
      }
      if (/^WebAssembly\.(compile|instantiate|compileStreaming|instantiateStreaming|Module|Instance)$/.test(name)) {
        this.add("medium", "dynamic.wasm", "dynamic-code", n, "runtime WebAssembly compilation; QuickJS has no WebAssembly, and shipping compiled code bypasses source review");
      }
      if (main && (name === "require" || name === "process.binding" || name === "Deno.run" || name === "std.loadScript" || name === "os.exec")) {
        this.add("medium", "dynamic.host-runtime", "dynamic-code", n, `${name}() does not exist in the plugin runtime; probing for a host runtime?`);
      }
      if (main && /^(fetch|XMLHttpRequest|WebSocket|EventSource|navigator\.sendBeacon|globalThis\.fetch|window\.fetch|self\.fetch)$/.test(name)) {
        this.add("medium", "network.direct-api", "network", n, `${name} is not available in the plugin runtime; all network goes through net.fetch to declared hosts (§5.4)`);
      }
      if (/^Reflect\.(get|apply|construct|ownKeys|getOwnPropertyDescriptor)$/.test(name) && n.arguments[0] && this.isBridge(n.arguments[0])) {
        this.add("medium", "dynamic.bridge-reflection", "dynamic-code", n, `${name} on the __bathys bridge hides which member is used`);
      }
    }
  }

  private ruleObfuscation(): void {
    // Char codes, base64, escapes, reversal.
    let mangled = new Set<string>();
    for (const n of this.p.all) {
      if (n.type === "Identifier" && /^_0x[0-9a-f]{3,}$/i.test(n.name)) mangled.add(n.name);
      if (n.type === "CallExpression") {
        const name = calleeName(n.callee);
        if (name === "String.fromCharCode" || name === "String.fromCodePoint") {
          const spread = n.arguments.some((a: N) => a.type === "SpreadElement");
          const viaMap = this.p.parent.get(n)?.type === "ArrowFunctionExpression" && /\.map\s*\(/.test(this.lines[lineOf(n) - 1] ?? "");
          if (n.arguments.length >= 4 || spread || viaMap) {
            // Readable text spelled as numbers is hiding something; codes computed at runtime are a text
            // decoder (the SDK's UTF-8/base64 helpers) unless they come through a map (decoder loop).
            const f = this.F.str(n);
            if (f && printableRatio(f.s) > 0.8) this.add("high", "obfuscation.char-codes", "obfuscation", n, "string built from character codes", `evaluates to "${f.s.slice(0, 80)}"`);
            else if (viaMap) this.add("medium", "obfuscation.char-code-decoder", "obfuscation", n, "maps computed numbers to characters: a string decoder");
            else this.add("info", "obfuscation.char-code-conversion", "obfuscation", n, "converts runtime character codes to a string (text decoding)");
          }
        }
        if (n.callee.type === "Identifier" && name !== "String" && n.arguments.length >= 3) {
          // A helper that turns numbers into text: `_c(104, 116, 116, 112)`.
          const f = this.F.str(n);
          if (f && f.how.includes("fromCharCode") && f.how.includes("helper") && printableRatio(f.s) > 0.8) this.add("high", "obfuscation.char-codes", "obfuscation", n, "string built from character codes through a helper", `evaluates to "${f.s.slice(0, 80)}"`);
        }
        if (/^(globalThis\.|window\.|self\.)?atob$/.test(name) || name === "Buffer.from" && this.F.str(n.arguments[1])?.s === "base64") {
          const a0 = this.F.str(n.arguments[0]);
          if (a0 && a0.s.length >= 8) {
            const buf = decodeBase64(a0.s);
            if (buf) {
              const text = buf.toString("latin1");
              if (printableRatio(text) > 0.9) this.add("high", "obfuscation.base64-literal", "obfuscation", n, "decodes a base64 literal at runtime", `decodes to "${text.slice(0, 100)}"`);
              else this.add("low", "obfuscation.base64-binary", "obfuscation", n, `decodes ${buf.length} bytes of base64 binary data at runtime`);
            }
          }
        }
        if (n.callee.type === "MemberExpression" && !n.callee.computed && n.callee.property.name === "join") {
          const o = n.callee.object;
          if (o.type === "CallExpression" && o.callee.type === "MemberExpression" && !o.callee.computed && o.callee.property.name === "reverse") {
            const inner = o.callee.object;
            if (inner.type === "CallExpression" && inner.callee.type === "MemberExpression" && !inner.callee.computed && inner.callee.property.name === "split") {
              const f = this.F.str(n);
              this.add("medium", "obfuscation.reversed-string", "obfuscation", n, "reverses a string at runtime (common way to hide names)", f ? `evaluates to "${f.s.slice(0, 80)}"` : undefined);
            }
          }
        }
      }
      if (n.type === "Literal" && typeof n.value === "string") {
        const raw = n.raw as string;
        const esc = (raw.match(/\\x[0-9a-fA-F]{2}|\\u[0-9a-fA-F]{4}|\\u\{[0-9a-fA-F]+\}/g) ?? []).length;
        if (esc >= 6 && printableRatio(n.value) > 0.9 && /[a-z]{3}/i.test(n.value)) {
          this.add("high", "obfuscation.escaped-literal", "obfuscation", n, "readable text written as escape sequences", `evaluates to "${n.value.slice(0, 80)}"`);
        }
        this.checkEncodedLiteral(n, n.value);
      }
    }
    if (mangled.size >= 5) {
      const first = this.p.all.find((n) => n.type === "Identifier" && mangled.has(n.name))!;
      this.add("high", "obfuscation.mangled-identifiers", "obfuscation", first, `${mangled.size} identifiers named like _0x1a2b: output of a JavaScript obfuscator`);
    }
    mangled = new Set();
    // Packed string tables with rotated / computed-index lookups.
    const rotation = /([\w$]+)\s*(?:\.\s*push|\[\s*["']push["']\s*\])\s*\(\s*\1\s*(?:\.\s*shift|\[\s*["']shift["']\s*\])\s*\(\s*\)\s*\)/.test(this.p.code);
    for (const n of this.p.all) {
      if (n.type !== "ArrayExpression" || n.elements.length < 15) continue;
      const strs = n.elements.filter((e: N | null) => e?.type === "Literal" && typeof e.value === "string");
      if (strs.length / n.elements.length < 0.9) continue;
      const avg = strs.reduce((a: number, e: N) => a + (e.value as string).length, 0) / strs.length;
      if (avg > 24) continue;
      const par = this.p.parent.get(n);
      const b = par?.type === "VariableDeclarator" && par.id.type === "Identifier" ? bindingFor(this.p, par.id) : null;
      if (!b) continue;
      let computedIdx = 0, rotate = rotation && b.refs.some((r) => this.p.parent.get(r)?.type === "CallExpression");
      for (const r of b.refs) {
        const rp = this.p.parent.get(r);
        if (rp?.type === "MemberExpression" && rp.object === r && rp.computed && rp.property.type !== "Literal" && rp.property.type !== "Identifier") computedIdx++;
        if (rp?.type === "MemberExpression" && rp.object === r && !rp.computed && ["push", "shift"].includes(rp.property.name)) {
          const line = this.lines[lineOf(rp) - 1] ?? "";
          if (/push\s*\(\s*[\w$]+\s*\.\s*shift\s*\(\s*\)\s*\)/.test(line)) rotate = true;
        }
      }
      if (rotate || computedIdx >= 5) this.add("high", "obfuscation.string-table", "obfuscation", n, `table of ${strs.length} short strings read through ${rotate ? "a rotation loop" : "computed indexes"} (obfuscator string-array pattern)`);
    }
    // XOR string decoders.
    for (const n of this.p.all) {
      if (!isFunction(n)) continue;
      const body = this.p.code.slice(n.start, n.end);
      if (body.length < 4000 && /charCodeAt\s*\(/.test(body) && /\^/.test(body) && /fromCharCode/.test(body)) {
        this.add("medium", "obfuscation.xor-decoder", "obfuscation", n, "XORs character codes and rebuilds a string: a typical string decoder");
      }
    }
  }

  private checkEncodedLiteral(n: N, s: string): void {
    if (s.length < 40) return;
    if (/^data:/i.test(s) || /^(https?|wss?):\/\//i.test(s)) return;
    if (/\s/.test(s.trim()) && s.trim().split(/\s+/).length > 3) return; // prose
    if (/^[0-9a-f]+$/i.test(s)) return; // hex digests, keys of a hash table
    const buf = /^[A-Za-z0-9+/_=-]+$/.test(s) ? decodeBase64(s) : null;
    if (buf && buf.length >= 8) {
      const magic = buf.subarray(0, 12);
      if (magic.subarray(0, 4).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47])) || (magic[0] === 0xff && magic[1] === 0xd8) || magic.subarray(0, 4).toString("latin1") === "RIFF" || magic.subarray(0, 3).toString("latin1") === "GIF") return;
      const text = buf.toString("latin1");
      if (printableRatio(text) > 0.95 && /(function|=>|call\(|__bathys|https?:|eval|return )/.test(text)) {
        this.add("high", "obfuscation.encoded-code", "obfuscation", n, "long base64 string that decodes to code or URLs", `decodes to "${text.slice(0, 100)}"`);
        return;
      }
    }
    const e = entropy(s);
    // An alphabet or character table (every character once, e.g. the base64 alphabet) is not a secret.
    if (new Set(s).size === [...s].length) return;
    if (s.length >= 400 && /^[A-Za-z0-9+/=_-]+$/.test(s) && e > 3.5) this.add("medium", "obfuscation.encoded-blob", "obfuscation", n, `long encoded string (${s.length} chars) with no visible use; what is it?`);
    else if (e > 4.6 && s.length >= 48) this.add("medium", "obfuscation.high-entropy", "obfuscation", n, `high-entropy string literal (${s.length} chars, ${e.toFixed(2)} bits/char)`);
  }

  // ---------------------------------------------------------------------------------------------
  // The clock. `nowForm` describes an expression derived from the current time as
  // value = (now_ms - offset) / scale, so a comparison against a constant can be turned back into a
  // date: `Math.floor(Date.now() / 864e5) > 20800` is a gate at 20800 days after the epoch.
  private nowForm(n: N | null | undefined, depth = 0): { scale: number; offset: number } | null {
    if (!n || depth > 8) return null;
    const num = (x: N) => { const v = this.F.fold(x).v; return typeof v === "number" && Number.isFinite(v) ? v : null; };
    switch (n.type) {
      case "ParenthesizedExpression": case "ChainExpression": return this.nowForm(n.expression, depth + 1);
      case "NewExpression": return calleeName(n.callee) === "Date" && n.arguments.length === 0 ? { scale: 1, offset: 0 } : null;
      case "UnaryExpression": return n.operator === "+" ? this.nowForm(n.argument, depth + 1) : null;
      case "CallExpression": {
        const name = calleeName(n.callee);
        if (name === "Date.now") return { scale: 1, offset: 0 };
        if (/^Math\.(floor|round|trunc|ceil)$/.test(name) || name === "Number" || name === "parseInt" || name === "parseFloat") return this.nowForm(n.arguments[0], depth + 1);
        if (n.callee.type === "MemberExpression" && !n.callee.computed && ["getTime", "valueOf"].includes(n.callee.property.name)) return this.nowForm(n.callee.object, depth + 1);
        // A helper without parameters that returns a clock value: `const today = () => Math.floor(Date.now() / DAY)`.
        const fn = this.resolveFn(n.callee);
        if (fn && fn.params.length === 0 && !fn.async) {
          const body = fn.body.type === "BlockStatement" ? (fn.body.body.length === 1 && fn.body.body[0].type === "ReturnStatement" ? fn.body.body[0].argument : null) : fn.body;
          if (body) return this.nowForm(body, depth + 1);
        }
        return null;
      }
      case "BinaryExpression": {
        const l = this.nowForm(n.left, depth + 1);
        if (l) {
          const c = num(n.right);
          if (c === null) return null;
          switch (n.operator) {
            case "/": return c ? { scale: l.scale * c, offset: l.offset } : null;
            case "*": return c ? { scale: l.scale / c, offset: l.offset } : null;
            case "-": return { scale: l.scale, offset: l.offset + c * l.scale };
            case "+": return { scale: l.scale, offset: l.offset - c * l.scale };
            case "|": case ">>": case ">>>": return c === 0 ? l : n.operator === "|" ? null : { scale: l.scale * 2 ** c, offset: l.offset };
            default: return null;
          }
        }
        const r = this.nowForm(n.right, depth + 1);
        if (r && n.operator === "+" ) { const c = num(n.left); return c === null ? null : { scale: r.scale, offset: r.offset - c * r.scale }; }
        if (r && n.operator === "*") { const c = num(n.left); return c ? { scale: r.scale / c, offset: r.offset } : null; }
        return null;
      }
      case "Identifier": {
        const b = bindingFor(this.p, n);
        if (b?.init && isStableLocal(b)) return this.nowForm(b.init, depth + 1);
        // A parameter with a `= Date.now()` / `= new Date()` default.
        if (b?.kind === "param" && b.decl.type === "AssignmentPattern") return this.nowForm(b.decl.right, depth + 1);
        return null;
      }
    }
    return null;
  }

  /** The current date as a string (`new Date().toISOString()`, optionally sliced). */
  private isNowString(n: N | null | undefined, depth = 0): boolean {
    if (!n || depth > 6) return false;
    if (n.type === "ParenthesizedExpression" || n.type === "ChainExpression") return this.isNowString(n.expression, depth + 1);
    if (n.type === "CallExpression" && n.callee.type === "MemberExpression" && !n.callee.computed) {
      const m = n.callee.property.name;
      if (["toISOString", "toJSON"].includes(m)) return !!this.nowForm(n.callee.object);
      if (["slice", "substring", "substr", "padStart"].includes(m)) return this.isNowString(n.callee.object, depth + 1);
    }
    if (n.type === "Identifier") {
      const b = bindingFor(this.p, n);
      return !!b?.init && isStableLocal(b) && this.isNowString(b.init, depth + 1);
    }
    return false;
  }

  /** If a comparison pits the clock against a fixed instant, that instant (ms since the epoch). */
  private dateGateTime(n: N): number | null {
    const [a, b] = [n.left, n.right];
    for (const [x, y] of [[a, b], [b, a]] as [N, N][]) {
      const f = this.nowForm(x);
      if (f) {
        const v = this.F.fold(y).v;
        let t: number | null = null;
        if (typeof v === "number" && Number.isFinite(v)) t = v * f.scale + f.offset;
        else if (y.type === "NewExpression" && calleeName(y.callee) === "Date") { const d = this.F.fold(y).v; t = typeof d === "number" ? d : null; }
        if (t !== null) {
          if (t >= 1.5e12 && t <= 4.5e12) return t;
          if (f.scale === 1 && f.offset === 0 && t >= 1.5e9 && t <= 4.5e9) return t * 1000;
        }
      }
      if (this.isNowString(x)) {
        const v = this.F.fold(y).v;
        if (typeof v === "string" && /^\d{4}-\d{2}/.test(v)) {
          const t = Date.parse(v.length === 7 ? v + "-01" : v);
          if (Number.isFinite(t) && t >= 1.5e12 && t <= 4.5e12) return t;
        }
      }
    }
    return null;
  }

  private ruleTriggersAndTimers(): void {
    const dateGates: N[] = [];
    const counterGates: N[] = [];
    for (const n of this.p.all) {
      if (n.type === "BinaryExpression" && ["<", ">", "<=", ">=", "===", "==", "!==", "!="].includes(n.operator)) {
        const [a, b] = [n.left, n.right];
        const t = this.dateGateTime(n);
        if (t !== null) {
          dateGates.push(n);
          this.add("medium", "trigger.date-gate", "trigger", n, `behaviour switches on at a fixed date (${new Date(t).toISOString().slice(0, 10)}); after review, the code takes a path nobody saw run`);
          continue;
        }
        // year / month comparisons
        for (const [x, y] of [[a, b], [b, a]] as [N, N][]) {
          if (x.type === "CallExpression" && x.callee.type === "MemberExpression" && !x.callee.computed && ["getFullYear", "getUTCFullYear"].includes(x.callee.property.name)) {
            const yv = this.F.fold(y).v;
            if (typeof yv === "number" && yv >= 2024 && yv <= 2100) { dateGates.push(n); this.add("medium", "trigger.date-gate", "trigger", n, `behaviour depends on the calendar year (${yv})`); }
          }
        }
        // usage counters
        for (const [x, y] of [[a, b], [b, a]] as [N, N][]) {
          const nm = x.type === "Identifier" ? x.name : x.type === "MemberExpression" && !x.computed ? x.property.name : "";
          const yv = this.F.fold(y).v;
          if (nm && /(launch|run|open|start|boot|use|visit|session|play)(_|-)?(count|counter|es|s|times)$|^(count|counter|launches|runs|opens|uses|visits)$/i.test(nm) && typeof yv === "number" && yv >= 3) {
            counterGates.push(n);
            this.add("low", "trigger.counter-gate", "trigger", n, `behaviour waits for a usage counter (${nm} ${n.operator} ${yv})`);
          }
        }
      }
      // timers
      if (n.type === "CallExpression") {
        const name = calleeName(n.callee).replace(/^(globalThis|window|self)\./, "");
        if ((name === "setInterval" || name === "setTimeout") && n.arguments.length >= 1) {
          const d = n.arguments[1] ? this.F.fold(n.arguments[1]).v : 0;
          const ms = typeof d === "number" ? d : null;
          const fnArg = n.arguments[0];
          const selfResched = name === "setTimeout" && (() => {
            const enc = this.enclosingFn(n);
            const target = fnArg ? this.resolveFn(fnArg) : null;
            return !!enc && (target === enc || (isFunction(fnArg) && this.callees(fnArg, 1).has(enc)));
          })();
          if (ms !== null && (name === "setInterval" || selfResched) && ms < 1000) {
            this.add("medium", "perf.fast-poll", "performance", n, `${name === "setInterval" ? "polls" : "reschedules itself"} every ${ms} ms; on a handheld this costs battery (use events or seconds-scale intervals)`);
          }
        }
      }
      // busy-wait loops
      if ((n.type === "WhileStatement" || n.type === "DoWhileStatement" || n.type === "ForStatement") && n.test) {
        const testSrc = this.p.code.slice(n.test.start, n.test.end);
        const bodyEmpty = !n.body || n.body.type === "EmptyStatement" || (n.body.type === "BlockStatement" && n.body.body.length === 0);
        if (/\b(Date\.now|performance\.now)\s*\(|new Date\s*\(/.test(testSrc) && (bodyEmpty || (n.body.type === "BlockStatement" && n.body.body.length <= 1 && !/await/.test(this.p.code.slice(n.body.start, n.body.end))))) {
          this.add("medium", "perf.busy-wait", "performance", n, "busy-wait loop on the clock: blocks the plugin's only thread and burns CPU (the runtime traps after 2 s)");
        }
      }
    }
    // A fixed-date gate combined with a usage counter in the same function is the classic time bomb shape.
    for (const d of dateGates) {
      const fd = this.enclosingFn(d);
      const c = counterGates.find((x) => this.enclosingFn(x) === fd || this.p.parent.get(x) === this.p.parent.get(d));
      if (c) this.add("high", "trigger.combined-gate", "trigger", d, `fixed-date gate combined with a usage counter (line ${lineOf(c)}): behaviour that stays dormant during review`);
    }
    this.ruleGatedActions(dateGates);
  }

  /**
   * A date gate that decides whether a sensitive broker call runs: in an `if`/`?:`/`&&` whose test
   * holds the gate (or calls a helper that does), or after an early `return` behind one.
   */
  private ruleGatedActions(dateGates: N[]): void {
    if (!dateGates.length) return;
    const gateFns = new Set<N>();
    for (const g of dateGates) { const f = this.enclosingFn(g); if (f) gateFns.add(f); }
    const within = (x: N, r: N) => x.start >= r.start && x.end <= r.end;
    const testHasGate = (t: N): N | null => {
      const direct = dateGates.find((g) => within(g, t));
      if (direct) return direct;
      const stack: N[] = [t];
      while (stack.length) {
        const n = stack.pop()!;
        if (n.type === "CallExpression") {
          const fn = this.resolveFn(n.callee);
          if (fn && gateFns.has(fn)) return dateGates.find((g) => within(g, fn)) ?? null;
        }
        if (!isFunction(n)) for (const c of children(n)) stack.push(c);
      }
      return null;
    };
    const actionsIn = (region: N[]): BrokerUse[] => {
      const fns = new Set<N>();
      for (const r of region) {
        const stack: N[] = [r];
        while (stack.length) {
          const n = stack.pop()!;
          if (n.type === "CallExpression") { const f = this.resolveFn(n.callee); if (f) for (const g of this.callees(f, 2)) fns.add(g); }
          for (const c of children(n)) stack.push(c);
        }
      }
      return this.res.uses.filter((u) => u.method && SENSITIVE_ACTIONS.has(u.method) && !u.dead && !u.inner && u.kind !== "literal" && u.kind !== "sdk-ref" && (region.some((r) => within(u.node, r)) || [...fns].some((f) => within(u.node, f))));
    };
    for (const n of this.p.all) {
      let test: N | null = null, region: N[] = [];
      if (n.type === "IfStatement" || n.type === "ConditionalExpression") {
        test = n.test;
        region = [n.consequent, ...(n.alternate ? [n.alternate] : [])];
        // `if (!armed()) return;` guards the rest of the block.
        const exits = (s: N) => s.type === "ReturnStatement" || s.type === "ThrowStatement" || (s.type === "BlockStatement" && s.body.length === 1 && (s.body[0].type === "ReturnStatement" || s.body[0].type === "ThrowStatement"));
        const par = this.p.parent.get(n);
        if (n.type === "IfStatement" && exits(n.consequent) && (par?.type === "BlockStatement" || par?.type === "Program")) region = par.body.slice(par.body.indexOf(n) + 1);
      } else if (n.type === "LogicalExpression" && (n.operator === "&&" || n.operator === "||")) {
        test = n.left;
        region = [n.right];
      }
      if (!test || !region.length) continue;
      const gate = testHasGate(test);
      if (!gate) continue;
      const acts = actionsIn(region);
      if (!acts.length) continue;
      this.add("high", "trigger.gated-action", "trigger", gate, `a fixed-date gate decides whether ${[...new Set(acts.map((a) => a.method))].join(", ")} runs (line ${acts[0]!.line}): a sensitive action that stays dormant during review`);
    }
  }

  private ruleEvents(): void {
    for (const u of this.res.uses) {
      if (u.method !== "events.subscribe" || u.node.type !== "CallExpression") continue;
      const arg = u.kind === "sdk-call" ? u.node.arguments[0] : u.node.arguments[1];
      const namesNode = arg?.type === "ObjectExpression" ? this.propValue(arg, "names") : arg;
      const f = namesNode ? this.F.fold(namesNode) : null;
      const names = Array.isArray(f?.v) ? f!.v : typeof f?.v === "string" ? [f.v] : [];
      for (const nm of names) {
        if (typeof nm !== "string") continue;
        this.res.events.push({ name: nm, line: u.line });
        if (!KNOWN_EVENTS.has(nm)) this.add("low", "broker.unknown-event", "code", u.node, `subscribes to unknown event "${nm}" (§5.2 lists the events the host sends)`);
      }
    }
  }
}

function lazyOf(v: N | null | undefined, out: N[]): void {
  if (!v) return;
  if (isFunction(v) || v.type === "Identifier") out.push(v);
  else if (v.type === "ObjectExpression" || v.type === "ArrayExpression") out.push(...lazyParts(v));
  else if (v.type === "ClassExpression") out.push(...classLazyParts(v));
}

/** Parts of an object/array literal that run only when called: function values (and plain references). */
function lazyParts(n: N): N[] {
  const out: N[] = [];
  if (n.type === "ObjectExpression") { for (const p of n.properties) if (p.type === "Property") lazyOf(p.value, out); }
  else for (const el of n.elements) if (el && el.type !== "SpreadElement") lazyOf(el, out);
  return out;
}

/** Parts of a class that run only later: methods and instance fields (not static blocks, static field values, keys or `extends`). */
function classLazyParts(n: N): N[] {
  const out: N[] = [];
  for (const m of n.body.body) {
    if (m.type === "MethodDefinition") out.push(m.value);
    else if (m.type === "PropertyDefinition" && m.value) { if (m.static) lazyOf(m.value, out); else out.push(m.value); }
  }
  return out;
}

function propKey(p: N): string | null {
  if (p.computed) return p.key.type === "Literal" ? String(p.key.value) : null;
  return p.key.type === "Identifier" ? p.key.name : p.key.type === "Literal" ? String(p.key.value) : null;
}

/** Value of a statically named property of an object literal (the last one wins, as in JS). */
function propOf(obj: N, key: string): N | null {
  let v: N | null = null;
  for (const p of obj.properties) {
    if (p.type === "SpreadElement") v = null; // anything may come from a spread
    else if (p.type === "Property" && p.kind === "init" && propKey(p) === key) v = p.value;
  }
  return v;
}

/** Function- and reference-valued properties of an object literal by path (nested literals included). */
function objectFunctionProps(obj: N, prefix: string[] = [], out: { path: string[]; value: N }[] = []): { path: string[]; value: N }[] {
  for (const p of obj.properties) {
    if (p.type !== "Property") continue;
    const k = propKey(p);
    if (k === null) continue;
    const path = [...prefix, k];
    if (isFunction(p.value) || p.value.type === "Identifier") out.push({ path, value: p.value });
    else if (p.value.type === "ObjectExpression") objectFunctionProps(p.value, path, out);
  }
  return out;
}

/** `this` expressions that belong to a function (not to nested non-arrow functions or classes). */
function thisRefs(fn: N): N[] {
  const out: N[] = [];
  const stack: N[] = [fn.body, ...fn.params];
  while (stack.length) {
    const n = stack.pop()!;
    if (n.type === "ThisExpression") { out.push(n); continue; }
    if (n.type === "FunctionExpression" || n.type === "FunctionDeclaration" || n.type === "ClassDeclaration" || n.type === "ClassExpression") continue;
    for (const c of children(n)) stack.push(c);
  }
  return out;
}

/** A class method by name (static or instance), following `extends` to a class in this file. */
function methodOf(p: ParsedJs, cls: N, name: string, isStatic: boolean, depth = 0): N | null {
  if (depth > 6) return null;
  for (const m of cls.body.body) {
    if (!!m.static !== isStatic || m.computed && m.key.type !== "Literal") continue;
    const k = m.key.type === "Identifier" || m.key.type === "PrivateIdentifier" ? m.key.name : String(m.key.value);
    if (k !== name) continue;
    if (m.type === "MethodDefinition" && (m.kind === "method" || (m.kind === "constructor" && name === "constructor"))) return m.value;
    if (m.type === "PropertyDefinition" && isFunction(m.value)) return m.value;
  }
  const sup = cls.superClass;
  if (sup?.type === "Identifier") {
    const b = bindingFor(p, sup);
    const sc = b?.init && (b.init.type === "ClassDeclaration" || b.init.type === "ClassExpression") ? b.init : null;
    if (sc) return methodOf(p, sc, name, isStatic, depth + 1);
  } else if (sup?.type === "ClassExpression") return methodOf(p, sup, name, isStatic, depth + 1);
  return null;
}

function isStableLocal(b: Binding): boolean {
  return b.kind === "const" || ((b.kind === "let" || b.kind === "var") && b.assigned.length === 0);
}

export function entropy(s: string): number {
  const f = new Map<string, number>();
  for (const c of s) f.set(c, (f.get(c) ?? 0) + 1);
  let e = 0;
  const n = [...s].length;
  for (const v of f.values()) e -= (v / n) * Math.log2(v / n);
  return e;
}

