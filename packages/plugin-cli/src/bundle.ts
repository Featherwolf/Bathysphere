// SPDX-License-Identifier: MIT
/**
 * Bundles a plugin into its one main module (SPEC §3.1, §5.2): one ES2023 module with no imports,
 * JSX through `@bathysphere/sdk`, no dynamic `import()`, no Node built-ins. The runtime evaluates it
 * as an ES module with no module loader, so everything must be inside.
 *
 * The output is not minified (tools/review treats minified bundles as obfuscation) and is
 * deterministic: the same sources and dependencies give the same bytes, so the catalog's release
 * job can rebuild a submission and compare hashes (§9.3). The source map is returned separately and
 * never goes into the package.
 */
import { readFileSync } from "node:fs";
import { builtinModules, createRequire } from "node:module";
import { dirname, join, relative, sep } from "node:path";
import { parse, type Node } from "acorn";
import { build, transform, type BuildFailure, type Loader, type Message, type Metafile, type Plugin, type PluginBuild } from "esbuild";
import { compile } from "sass";
import type { Diagnostic } from "./diagnostics.js";

export interface BundleOptions {
  /** Absolute entry module. */
  entry: string;
  /** Project root (esbuild's working directory: paths in comments and the map are relative to it). */
  root: string;
  /** Package path of the main module (manifest `main`). */
  main: string;
  /** Where the source map will live (its `sources` are relative to this directory). */
  mapDir: string;
  /** Extra esbuild `define`s (e.g. for tests). */
  define?: Record<string, string>;
  /** A Decky fork's frontend, bundled with @bathysphere/decky (see {@link decky}). */
  decky?: boolean;
}

export interface BundleInput {
  path: string;
  bytesInOutput: number;
}

export interface BundleResult {
  ok: boolean;
  code?: Buffer;
  map?: string;
  diagnostics: Diagnostic[];
  /** The inputs that contribute bytes to the output, largest first. */
  inputs: BundleInput[];
  metafile?: Metafile;
  /** `--decky`: images imported from outside assets/, by the package path they are copied to. */
  images?: Map<string, string>;
}

const SDK_RE = /^@bathysphere\/sdk(\/.*)?$/;
const BUILTINS = new Set(builtinModules.flatMap((m) => [m, `node:${m}`]));

function isBuiltin(spec: string): boolean {
  if (spec.startsWith("node:")) return true;
  const base = spec.split("/")[0]!;
  return BUILTINS.has(spec) || (BUILTINS.has(base) && !spec.startsWith("@"));
}

function messageDiag(m: Message, severity: "error" | "warning", root: string, code: string): Diagnostic {
  const d: Diagnostic = { severity, code, message: m.text };
  if (m.location) {
    d.file = m.location.file.startsWith("/") ? relative(root, m.location.file) : m.location.file;
    d.line = m.location.line;
    d.column = m.location.column + 1;
  }
  for (const n of m.notes ?? []) if (n.text) d.message += ` (${n.text})`;
  return d;
}

/** The esbuild plugin that enforces the sandbox's module rules and finds the SDK. */
function sandboxPlugin(diags: Diagnostic[], dynamicImports: boolean): Plugin {
  return {
    name: "bathysphere-sandbox",
    setup(b) {
      b.onResolve({ filter: /.*/ }, async (args) => {
        if (args.pluginData?.bathysSkip) return undefined;
        if (args.kind === "dynamic-import" && !dynamicImports) {
          return { errors: [{ text: `dynamic import() of "${args.path}" is not available in the Bathysphere runtime (SPEC §5.2: no module loader); use a static import` }] };
        }
        if (args.kind === "entry-point") return undefined;
        if (isBuiltin(args.path)) {
          // A bare name like "events" may be an installed npm package (a polyfill); "node:" never is.
          if (!args.path.startsWith("node:")) {
            const r = await b.resolve(args.path, { kind: args.kind, resolveDir: args.resolveDir, importer: args.importer, pluginData: { bathysSkip: true } });
            if (r.errors.length === 0 && /[\\/]node_modules[\\/]/.test(r.path)) return { path: r.path, sideEffects: r.sideEffects };
          }
          return { errors: [{ text: `"${args.path}" is a Node.js built-in module; plugins run in the Bathysphere sandbox, which has no Node APIs (SPEC §5.2 lists the globals it provides)` }] };
        }
        if (/^(https?|data|file):/.test(args.path)) {
          return { errors: [{ text: `"${args.path}": URL imports are not supported; plugins are bundled from local files` }] };
        }
        return undefined;
      });
      // The SDK: the project's own copy, else bathys-plugin's (with a warning).
      b.onResolve({ filter: SDK_RE }, async (args) => {
        if (args.pluginData?.bathysSkip) return undefined;
        const r = await b.resolve(args.path, { kind: args.kind, resolveDir: args.resolveDir, importer: args.importer, pluginData: { bathysSkip: true } });
        if (r.errors.length === 0) return { path: r.path, external: r.external, namespace: r.namespace, sideEffects: r.sideEffects };
        try {
          const path = createRequire(import.meta.url).resolve(args.path);
          if (!diags.some((d) => d.code === "build.sdk-fallback")) {
            diags.push({ severity: "warning", code: "build.sdk-fallback", message: `the project does not install @bathysphere/sdk; using bathys-plugin's own copy (${dirname(path)}). Add it to package.json dependencies so builds are reproducible.` });
          }
          return { path };
        } catch {
          return undefined;
        }
      });
    },
  };
}

/**
 * `build --decky` (SPEC §5.6): a Decky fork's unchanged frontend with @bathysphere/decky. The bundle's
 * entry starts the stand-in's loader with the fork's `definePlugin` callback; `@decky/ui`, `@decky/api`,
 * `decky-frontend-lib` and `react-dom` resolve to the stand-in, `react` and `react/jsx-runtime` to its
 * React and `scheduler` to its microtask scheduler, and their deep `dist/logger` to its Logger; imported
 * images become `asset:` references (one from outside assets/ is copied to assets/<its path>, since the
 * package holds only assets/, §3.1), imported CSS and Sass files (Sass compiled, their `@import`s bundled in) stylesheets added to the
 * stand-ins' `document.head` when their module runs (§6.9), or their text for a default import or a re-export, and other imported files
 * empty strings; JSX follows the fork's tsconfig;
 * `__PLUGIN_NAME__` and `__PLUGIN_VERSION__` come from plugin.json and package.json; dynamic `import()` is
 * bundled in.
 */
function decky(root: string, entry: string) {
  const dir = dirname(createRequire(import.meta.url).resolve("@bathysphere/decky/package.json"));
  const at = createRequire(join(dir, "package.json")).resolve;
  const to: Record<string, string> = { react: at("react"), "react/jsx-runtime": at("react/jsx-runtime"), scheduler: join(dir, "src", "scheduler.ts") };
  const json = (file: string): Record<string, unknown> => {
    try {
      return JSON.parse(readFileSync(join(root, file), "utf8")) as Record<string, unknown>;
    } catch {
      return {};
    }
  };
  const images = new Map<string, string>();
  const plugin: Plugin = {
    name: "bathysphere-decky",
    setup(b) {
      b.onResolve({ filter: /^(@decky\/(ui|api)|decky-frontend-lib|react-dom)(\/.*)?$/ }, (a) => ({ path: join(dir, "src", /\/dist\/logger$/.test(a.path) ? "logger.ts" : "index.ts") }));
      b.onResolve({ filter: /^(react(\/jsx-runtime)?|scheduler)$/ }, (a) => ({ path: to[a.path]! }));
      // A CSS file imported for its text (`import css from "./x.css"`, as rollup's CSS plugins give it, or re-exported)
      // gets only that; one imported for its effect is added to the stand-ins' document.head. The importer's parse says which.
      b.onResolve({ filter: /\.(css|s[ac]ss)$/ }, async (a) => {
        if (a.pluginData === "css" || !a.importer) return undefined;
        const r = await b.resolve(a.path, { kind: a.kind, importer: a.importer, resolveDir: a.resolveDir, pluginData: "css" });
        const loader = (/\.[cm]?([jt]sx?)$/.exec(a.importer)?.[1] ?? "js") as Loader;
        // Decorators lowered (TypeScript's, parameters' too, and JavaScript's), as acorn parses none; a re-export becomes an import.
        const tsconfigRaw = { compilerOptions: { verbatimModuleSyntax: true, experimentalDecorators: true } };
        const { code } = await transform(readFileSync(a.importer, "utf8"), { loader, format: "esm", target: "es2022", tsconfigRaw });
        const bound = (parse(code, { ecmaVersion: "latest", sourceType: "module" }).body as any[]).some((s) => s.source?.value === a.path && s.specifiers?.length);
        return r.errors.length ? { errors: r.errors } : { path: r.path, suffix: bound ? "?text" : "" };
      });
      b.onLoad({ filter: /\.(css|s[ac]ss)$/ }, async (a) => {
        const url = { name: "url", setup: (c: PluginBuild) => c.onResolve({ filter: /.*/ }, (u) => (u.kind === "url-token" ? { external: true } : undefined)) };
        const sass = { name: "sass", setup: (c: PluginBuild) => c.onLoad({ filter: /\.s[ac]ss$/ }, (f) => ({ contents: compile(f.path, { loadPaths: [join(root, "node_modules")] }).css, loader: "css" })) };
        const sheet = await build({ entryPoints: [a.path], bundle: true, write: false, logLevel: "silent", plugins: [url, sass] });
        const css = JSON.stringify(sheet.outputFiles[0]!.text);
        const apply = `const s = document.createElement("style");\ns.textContent = ${css};\ndocument.head.appendChild(s);\n`;
        return { contents: `${a.suffix === "?text" ? "" : apply}export default ${css};\n`, loader: "js" };
      });
      b.onLoad({ filter: /\.[^./\\]+$/ }, (a) => {
        if (/\.([cm]?[jt]sx?|json)$/.test(a.path)) return undefined;
        if (!/\.(png|jpe?g|webp)$/.test(a.path)) return { contents: "", loader: "text" };
        const rel = relative(root, a.path).split(sep).join("/");
        const path = rel.startsWith("assets/") ? rel : `assets/${rel}`;
        if (path !== rel) images.set(path, a.path);
        return { contents: `asset:${path}`, loader: "text" };
      });
    },
  };
  return {
    images,
    stdin: { contents: `import { start } from ${JSON.stringify(join(dir, "src", "loader.ts"))};\nimport plugin from ${JSON.stringify(entry)};\nstart(plugin);\n`, resolveDir: root, sourcefile: "decky-entry.js" },
    define: { __PLUGIN_NAME__: JSON.stringify(json("plugin.json").name ?? ""), __PLUGIN_VERSION__: JSON.stringify(json("package.json").version ?? ""), "process.env.NODE_ENV": '"production"' },
    plugin,
  };
}

/** The globals @bathysphere/decky defines (its globals module), which a `--decky` bundle may use, and of `navigator` and `Intl` only these members; its XMLHttpRequest throws ENOTSUP. `require` has a warning of its own. */
const DECKY_GLOBALS = new Set(["require", "window", "document", "localStorage", "fetch", "navigator.language", "navigator.languages", "Intl.DateTimeFormat", "Intl.NumberFormat"]);
/** A `--decky` bundle, which `pack --no-build` is not told of: esbuild heads the globals module with its path. */
const DECKY_BUNDLE = /^\/\/ .*\bdecky\/src\/globals\.ts$/m;

type AnyNode = Node & Record<string, unknown>;

/** Globals the runtime does not provide (SPEC §5.2), reported when the bundle references them. */
const UNAVAILABLE = new Map<string, string>([
  ["process", "Node.js"],
  ["Buffer", "Node.js"],
  ["require", "CommonJS"],
  ["module", "CommonJS"],
  ["exports", "CommonJS"],
  ["__dirname", "Node.js"],
  ["__filename", "Node.js"],
  ["global", "Node.js"],
  ["setImmediate", "Node.js"],
  ["window", "the browser"],
  ["document", "the browser"],
  ["navigator", "the browser"],
  ["location", "the browser"],
  ["localStorage", "the browser"],
  ["sessionStorage", "the browser"],
  ["XMLHttpRequest", "the browser"],
  ["WebSocket", "the browser"],
  ["Worker", "the browser"],
  ["fetch", "the browser (use host.net.fetch)"],
  ["Intl", "ECMA-402 (format dates and numbers with the `date` and `number` props, SPEC §6.2)"],
  ["WebAssembly", "WebAssembly"],
]);

/**
 * Checks the bundled module: it parses as ES2023, has no `import`/`export … from`/`import()`,
 * no leftover `require` (a warning in a Decky bundle), and which unavailable globals it references (warnings; a `typeof X`
 * check does not count).
 */
export function checkBundle(code: string, file: string): Diagnostic[] {
  const fork = DECKY_BUNDLE.test(code);
  const provided = fork ? DECKY_GLOBALS : new Set<string>();
  const diags: Diagnostic[] = [];
  let program: AnyNode;
  try {
    program = parse(code, { ecmaVersion: 2023, sourceType: "module", locations: true }) as unknown as AnyNode;
  } catch (e) {
    const err = e as { message?: string; loc?: { line: number; column: number } };
    diags.push({ severity: "error", code: "build.not-es2023", file, ...(err.loc ? { line: err.loc.line, column: err.loc.column + 1 } : {}), message: `the bundle is not an ES2023 module: ${err.message ?? String(e)}` });
    return diags;
  }
  const declared = new Set<string>();
  const refs: { name: string; member: string; node: AnyNode; call: boolean }[] = [];
  const bind = (p: AnyNode | null | undefined) => {
    if (!p) return;
    if (p.type === "Identifier") declared.add(p.name as string);
    else if (p.type === "ObjectPattern") for (const prop of p.properties as AnyNode[]) bind((prop.type === "RestElement" ? prop.argument : prop.value) as AnyNode);
    else if (p.type === "ArrayPattern") for (const el of p.elements as (AnyNode | null)[]) bind(el);
    else if (p.type === "RestElement") bind(p.argument as AnyNode);
    else if (p.type === "AssignmentPattern") bind(p.left as AnyNode);
  };
  const at = (n: AnyNode) => {
    const loc = n.loc as { start: { line: number; column: number } };
    return { line: loc.start.line, column: loc.start.column + 1 };
  };
  const visit = (n: AnyNode, parent: AnyNode | undefined, key: string | undefined) => {
    switch (n.type) {
      case "ImportDeclaration":
      case "ExportAllDeclaration":
        diags.push({ severity: "error", code: "build.import", file, ...at(n), message: "the bundle still imports a module; the runtime has no module loader (SPEC §3.1: one module, no imports)" });
        break;
      case "ExportNamedDeclaration":
        if (n.source) diags.push({ severity: "error", code: "build.import", file, ...at(n), message: "the bundle re-exports from another module; the runtime has no module loader" });
        break;
      case "ImportExpression":
        diags.push({ severity: "error", code: "build.dynamic-import", file, ...at(n), message: "the bundle uses dynamic import(); the runtime has no module loader (SPEC §5.2)" });
        break;
      case "MetaProperty":
        diags.push({ severity: "warning", code: "build.import-meta", file, ...at(n), message: "import.meta has no useful value in the Bathysphere runtime" });
        break;
      case "VariableDeclarator":
        bind(n.id as AnyNode);
        break;
      case "FunctionDeclaration":
      case "FunctionExpression":
      case "ArrowFunctionExpression":
        if (n.id) bind(n.id as AnyNode);
        for (const p of n.params as AnyNode[]) bind(p);
        break;
      case "ClassDeclaration":
      case "ClassExpression":
        if (n.id) bind(n.id as AnyNode);
        break;
      case "CatchClause":
        bind(n.param as AnyNode);
        break;
      case "Identifier": {
        const name = n.name as string;
        const isProp = parent && ((parent.type === "MemberExpression" && key === "property" && !parent.computed) || ((parent.type === "Property" || parent.type === "PropertyDefinition" || parent.type === "MethodDefinition") && key === "key" && !parent.computed));
        const isLabel = parent && (parent.type === "LabeledStatement" || parent.type === "BreakStatement" || parent.type === "ContinueStatement");
        const typeofGuard = parent?.type === "UnaryExpression" && parent.operator === "typeof";
        const member = parent?.type === "MemberExpression" && key === "object" && !parent.computed ? `${name}.${(parent.property as AnyNode).name}` : name;
        if (!isProp && !isLabel && !typeofGuard) refs.push({ name, member, node: n, call: !!parent && (parent.type === "CallExpression" || parent.type === "NewExpression") && key === "callee" });
        break;
      }
    }
    for (const [k, v] of Object.entries(n)) {
      if (k === "loc" || k === "start" || k === "end") continue;
      if (Array.isArray(v)) {
        for (const x of v) if (x && typeof x === "object" && typeof (x as AnyNode).type === "string") visit(x as AnyNode, n, k);
      } else if (v && typeof v === "object" && typeof (v as AnyNode).type === "string") visit(v as AnyNode, n, k);
    }
  };
  visit(program, undefined, undefined);
  // Libraries Decky plugins bundle look for require and do without (localforage, moment).
  if (/\bDynamic require of "/.test(code)) {
    diags.push({ severity: fork ? "warning" : "error", code: "build.require", file, message: "the bundle calls require() on a module esbuild could not bundle; the runtime has no CommonJS loader" });
  }
  const reported = new Set<string>();
  for (const r of refs) {
    // Of a global provided only in part (`navigator.language`), each other member used is reported.
    const part = [...provided].filter((p) => p.startsWith(`${r.name}.`));
    const name = part.length ? r.member : r.name;
    if (declared.has(r.name) || reported.has(name) || provided.has(name)) continue;
    const what = UNAVAILABLE.get(r.name);
    let message: string | undefined;
    if (what) message = `"${name}" (${what}) does not exist in the Bathysphere runtime; ${part.length ? `only ${part.join(" and ")} do` : "this code throws a ReferenceError when it runs"}`;
    else if ((r.name === "eval" || r.name === "Function") && r.call) message = `${r.name}() is disabled in the Bathysphere runtime (no code from strings, SPEC §5.2)`;
    if (!message) continue;
    reported.add(name);
    diags.push({ severity: "warning", code: "build.unavailable-global", file, ...at(r.node), message });
  }
  return diags;
}

/** Bundles `opts.entry`; never throws for build errors (they come back as diagnostics). */
export async function bundle(opts: BundleOptions): Promise<BundleResult> {
  const diags: Diagnostic[] = [];
  const outfile = join(opts.mapDir, opts.main);
  const fork = opts.decky ? decky(opts.root, opts.entry) : undefined;
  let result;
  try {
    result = await build({
      ...(fork ? { stdin: fork.stdin } : { entryPoints: [opts.entry], jsx: "automatic", jsxImportSource: "@bathysphere/sdk" }),
      absWorkingDir: opts.root,
      outfile,
      bundle: true,
      write: false,
      format: "esm",
      platform: "neutral",
      target: "es2023",
      mainFields: ["module", "main"],
      conditions: ["module"],
      resolveExtensions: [".tsx", ".ts", ".jsx", ".js", ".mjs", ".json"],
      charset: "utf8",
      sourcemap: "external",
      sourcesContent: true,
      metafile: true,
      treeShaking: true,
      minify: false,
      splitting: false,
      logLevel: "silent",
      define: { ...fork?.define, ...opts.define },
      plugins: [sandboxPlugin(diags, !!fork), ...(fork ? [fork.plugin] : [])],
    });
  } catch (e) {
    const f = e as BuildFailure;
    for (const m of f.errors ?? []) diags.push(messageDiag(m, "error", opts.root, "build.esbuild"));
    for (const m of f.warnings ?? []) diags.push(messageDiag(m, "warning", opts.root, "build.esbuild"));
    if (!f.errors) diags.push({ severity: "error", code: "build.esbuild", message: e instanceof Error ? e.message : String(e) });
    return { ok: false, diagnostics: diags, inputs: [] };
  }
  for (const m of result.warnings) diags.push(messageDiag(m, "warning", opts.root, "build.esbuild"));
  const js = result.outputFiles.find((f) => f.path === outfile);
  const map = result.outputFiles.find((f) => f.path === `${outfile}.map`);
  if (!js) return { ok: false, diagnostics: [...diags, { severity: "error", code: "build.esbuild", message: "esbuild produced no output" }], inputs: [] };
  const code = Buffer.from(js.contents);
  diags.push(...checkBundle(js.text, opts.main));
  const outMeta = result.metafile.outputs[relative(opts.root, outfile).split("\\").join("/")];
  const inputs = Object.entries(outMeta?.inputs ?? {})
    .map(([path, v]) => ({ path, bytesInOutput: v.bytesInOutput }))
    .filter((i) => i.bytesInOutput > 0)
    .sort((a, b) => b.bytesInOutput - a.bytesInOutput || a.path.localeCompare(b.path));
  return { ok: !diags.some((d) => d.severity === "error"), code, ...(map ? { map: map.text } : {}), diagnostics: diags, inputs, metafile: result.metafile, ...(fork?.images.size ? { images: fork.images } : {}) };
}
