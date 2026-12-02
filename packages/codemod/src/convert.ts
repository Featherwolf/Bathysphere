// SPDX-License-Identifier: MIT
/**
 * `convert({input, output})`: reads a Decky plugin, converts its frontend (from the entry, following
 * local imports), plans the manifest, writes the Bathysphere project and the report. The input is
 * only read. The output appears in one rename; an existing output is replaced only with `force` and
 * only when it is an earlier bathys-codemod output.
 */
import { callableModule, loadPluginCallable } from "./callable.js";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { basename, dirname, extname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";
import { Collector } from "./collect.js";
import { backendTs, FEATURE_PERMISSIONS, iconsTs, mainTsx, missingTs, packageJson, readme, smokeTest, stubDepTs, TEST_TSCONFIG, TSCONFIG } from "./emit.js";
import { bathysphereSpecs, type DepsMode } from "./checkout.js";
import { planManifest, type ManifestPlan } from "./manifest.js";
import { readProject, resolveImport, SOURCE_EXTENSIONS, toPosix, type DeckyProject } from "./project.js";
import { analyzePython, type PythonReport } from "./python.js";
import { renderJson, renderMarkdown, todos, type CheckResult, type ReportInput } from "./report.js";
import { packageName, transformFile } from "./transform.js";

export interface ConvertOptions {
  /** The Decky plugin directory (read only). */
  input: string;
  /** The directory to write the Bathysphere project to (must not exist, be empty, or be an earlier output with `force`). */
  output: string;
  /** Manifest id (default: from the repository URL, else plugin.json). */
  id?: string;
  /** Manifest name (default: plugin.json name). */
  name?: string;
  /** Also contribute a Quick Access tab (L3) with the same content as the main panel. */
  qam?: boolean;
  /** Replace an earlier bathys-codemod output at `output`. */
  force?: boolean;
  /** Stub npm packages that do not resolve from the output (so it builds before `npm install`). */
  stubMissingDeps?: boolean;
  /** How the report names the input (default: the input directory's name). */
  inputName?: string;
  /** Results of a check run to put into the report. */
  check?: CheckResult[];
  /**
   * How package.json names `@bathysphere/sdk`, `fake-host` and `plugin-cli`: `registry` (version
   * ranges), `checkout` (`file:` paths to the Bathysphere checkout this tool runs from) or `auto`
   * (the default: `checkout` when there is one).
   */
  deps?: DepsMode;
}

export interface ConvertResult {
  output: string;
  manifest: Record<string, unknown>;
  plan: ManifestPlan;
  python: PythonReport;
  collector: Collector;
  report: string;
  reportJson: string;
  todos: number;
  /** Files written, relative to the output. */
  files: string[];
  /** `checkout` when package.json links the Bathysphere packages from a source checkout. */
  deps: "checkout" | "registry";
  /** Rewrites the report files with check results. */
  addCheck(check: CheckResult[]): void;
}

export const REPORT_MD = "BATHYSPHERE-PORT.md";
export const REPORT_JSON = "bathysphere-port.json";

const here = dirname(fileURLToPath(import.meta.url));

/** The compatibility runtime's sources (dist/runtime/ in the package, src/runtime/ in a checkout). */
export function runtimeDir(): string {
  for (const d of [join(here, "runtime"), join(here, "..", "src", "runtime")]) {
    if (existsSync(join(d, "compat.ts"))) return d;
  }
  throw new Error("the compatibility runtime (runtime/compat.ts) is missing from @bathysphere/codemod");
}

function ownVersion(): string {
  try {
    return (JSON.parse(readFileSync(join(here, "..", "package.json"), "utf8")) as { version: string }).version;
  } catch {
    return "0.0.0";
  }
}

function sdkVersion(): string {
  try {
    const req = createRequire(import.meta.url);
    return (JSON.parse(readFileSync(req.resolve("@bathysphere/sdk/package.json"), "utf8")) as { version: string }).version;
  } catch {
    return "0.1.0";
  }
}

function within(parent: string, child: string): boolean {
  const r = relative(parent, child);
  return r === "" || (!r.startsWith("..") && !isAbsolute(r));
}

function isEmptyDir(p: string): boolean {
  try {
    return readdirSync(p).length === 0;
  } catch {
    return false;
  }
}

function hasJsxSyntax(file: string, text: string): boolean {
  const sf = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, false, ts.ScriptKind.JSX);
  let found = false;
  const visit = (n: ts.Node): void => {
    if (found) return;
    if (ts.isJsxElement(n) || ts.isJsxSelfClosingElement(n) || ts.isJsxFragment(n)) found = true;
    else ts.forEachChild(n, visit);
  };
  visit(sf);
  return found;
}

/** Local source files reachable from the entry, in a stable order. */
function moduleGraph(entry: string): string[] {
  const seen = new Set<string>();
  const order: string[] = [];
  const queue = [entry];
  while (queue.length) {
    const f = queue.shift()!;
    if (seen.has(f)) continue;
    seen.add(f);
    order.push(f);
    let text: string;
    try {
      text = readFileSync(f, "utf8");
    } catch {
      continue;
    }
    const info = ts.preProcessFile(text, true, true);
    for (const imp of info.importedFiles) {
      if (!imp.fileName.startsWith(".")) continue;
      const r = resolveImport(f, imp.fileName);
      if (r && SOURCE_EXTENSIONS.includes(extname(r)) && !r.endsWith(".d.ts") && !seen.has(r)) queue.push(r);
    }
  }
  return order;
}

/** Top-level string constants of a file (`const API = "https://…"`), for network host inference. */
function constantsOf(file: string, text: string, into: Map<string, string[]>): void {
  const sf = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, false);
  for (const st of sf.statements) {
    if (!ts.isVariableStatement(st)) continue;
    for (const d of st.declarationList.declarations) {
      if (!ts.isIdentifier(d.name) || !d.initializer) continue;
      const init = d.initializer;
      const v = ts.isStringLiteral(init) || ts.isNoSubstitutionTemplateLiteral(init) ? init.text : ts.isTemplateExpression(init) ? init.head.text : undefined;
      if (v === undefined) continue;
      const l = into.get(d.name.text) ?? [];
      l.push(v);
      into.set(d.name.text, l);
    }
  }
}

/** The SPDX identifier for source headers: the manifest licence when it is a known SPDX expression, else a LicenseRef. */
function spdxOf(plan: ManifestPlan): string {
  if (plan.licenseKnown) return plan.license;
  return `LicenseRef-${plan.license.replace(/^LicenseRef-/, "").replace(/[^A-Za-z0-9.-]+/g, "-").replace(/^-+|-+$/g, "") || "Unknown"}`;
}

function npmName(project: DeckyProject, id: string): string {
  const n = typeof project.packageJson?.name === "string" ? project.packageJson.name : "";
  if (/^(@[a-z0-9-~][a-z0-9-._~]*\/)?[a-z0-9-~][a-z0-9-._~]*$/.test(n) && n.length <= 214) return n;
  return id.split(".").pop() ?? "bathysphere-plugin";
}

export async function convert(opts: ConvertOptions): Promise<ConvertResult> {
  const input = resolve(opts.input);
  const output = resolve(opts.output);
  if (within(input, output)) throw new Error(`the output (${opts.output}) must not be inside the Decky plugin directory`);
  if (within(output, input)) throw new Error(`the output (${opts.output}) must not contain the Decky plugin directory`);
  if (existsSync(output) && !isEmptyDir(output)) {
    if (!opts.force) throw new Error(`${opts.output} exists and is not empty (pass --force to replace an earlier bathys-codemod output)`);
    if (!existsSync(join(output, REPORT_JSON))) throw new Error(`${opts.output} is not a bathys-codemod output (no ${REPORT_JSON}); refusing to replace it`);
  }
  const project = readProject(input);
  const collector = new Collector();
  const rootFlag = project.flags.includes("root") || project.flags.includes("_root");
  const entry = project.entry;
  const srcRoot = entry ? dirname(entry) : join(input, "src");

  // Where each converted file goes.
  const graph = entry ? moduleGraph(entry) : [];
  const graphSet = new Set(graph);
  const texts = new Map<string, string>();
  for (const f of graph) {
    try {
      texts.set(f, readFileSync(f, "utf8"));
    } catch (e) {
      collector.failures.push({ file: toPosix(relative(input, f)), error: String(e) });
    }
  }
  const outPathOf = (abs: string): string | undefined => {
    const isSource = graphSet.has(abs);
    const isJson = extname(abs).toLowerCase() === ".json";
    if (!isSource && !isJson) return undefined;
    let rel = within(srcRoot, abs) ? toPosix(relative(srcRoot, abs)) : within(input, abs) ? `_root/${toPosix(relative(input, abs))}` : `_outside/${basename(abs)}`;
    if (isSource && /\.(js|mjs|cjs)$/.test(rel) && hasJsxSyntax(abs, texts.get(abs) ?? "")) rel = rel.replace(/\.(js|mjs|cjs)$/, ".jsx");
    return `src/ported/${rel}`;
  };
  const constants = new Map<string, string[]>();
  for (const [f, t] of texts) constantsOf(f, t, constants);

  const outReq = createRequire(join(output, "package.json"));
  const depAvailable = (pkg: string): boolean => {
    try {
      outReq.resolve(`${pkg}/package.json`);
      return true;
    } catch {
      try {
        outReq.resolve(pkg);
        return true;
      } catch {
        return false;
      }
    }
  };
  const allDeps = { ...(project.packageJson?.devDependencies as Record<string, string> | undefined), ...(project.packageJson?.dependencies as Record<string, string> | undefined) };
  const depVersion = (pkg: string): string | undefined => (typeof allDeps[pkg] === "string" ? allDeps[pkg] : undefined);

  // A first pass for the licence (used in the headers): the plan is computed again at the end.
  const licensePlan = planManifest(project, new Collector(), opts);
  const license = spdxOf(licensePlan);

  const converted: Array<{ from: string; to: string }> = [];
  const copies = new Set<string>();
  for (const f of graph) {
    const text = texts.get(f);
    if (text === undefined) continue;
    const relFile = toPosix(relative(input, f));
    const outFile = outPathOf(f)!;
    try {
      const r = transformFile(text, {
        file: f,
        relFile,
        outFile,
        root: input,
        collector,
        constants,
        depAvailable,
        stubMissingDeps: !!opts.stubMissingDeps,
        depVersion,
        license,
        outPathOf,
      });
      collector.files.set(outFile, r.text);
      for (const c of r.copies) copies.add(c);
      converted.push({ from: relFile, to: outFile });
    } catch (e) {
      collector.failures.push({ file: relFile, error: e instanceof Error ? e.message : String(e) });
      collector.files.set(outFile, `// SPDX-License-Identifier: ${license}\n// bathys-codemod could not convert ${relFile}: ${String(e).replace(/\n/g, " ")}\n// The original is kept below, commented out.\n${text.split("\n").map((l) => `// ${l}`).join("\n")}\nexport {};\n`);
      converted.push({ from: relFile, to: outFile });
    }
  }
  for (const c of copies) {
    const to = outPathOf(c);
    if (to) {
      try {
        collector.files.set(to, readFileSync(c, "utf8"));
        converted.push({ from: toPosix(relative(input, c)), to });
      } catch {
        /* reported by the build */
      }
    }
  }

  // The Python backend.
  const pyModules = new Map<string, string>();
  for (const f of project.files) {
    if (!f.endsWith(".py") || f === "main.py" || /(^|\/)(tests?|__tests__)\//.test(f)) continue;
    if (!(f.startsWith("py_modules/") || f.startsWith("backend/") || !f.includes("/"))) continue;
    try {
      const st = statSync(join(input, f));
      if (st.size > 2 * 1024 * 1024) continue;
      const name = basename(f, ".py") === "__init__" ? basename(dirname(f)) : basename(f, ".py");
      pyModules.set(name, `${pyModules.get(name) ?? ""}\n${readFileSync(join(input, f), "utf8")}`);
    } catch {
      /* unreadable: skipped */
    }
  }
  const python = analyzePython(project.mainPy, rootFlag, pyModules);
  for (const b of collector.backend.values()) {
    const m = python.methods.find((x) => x.name === b.name);
    if (m?.storage && !b.legacy) collector.permit("storage", `the Python method ${b.name}() read or wrote a setting (host.storage)`);
  }
  for (const u of python.urls) {
    const h = /^https?:\/\/([^/:?#]+)/.exec(u)?.[1]?.toLowerCase();
    if (h && /(^|\.)steamstatic\.com$|^steamcdn-a\.akamaihd\.net$|^steamstore-a\.akamaihd\.net$/.test(h)) collector.host(collector.media, "@steam-media", { file: "main.py", line: 0 });
  }

  const plan = planManifest(project, collector, opts);
  const manifest = plan.manifest;
  const features = [...collector.features].filter((f) => FEATURE_PERMISSIONS[f] && (manifest.permissions as string[]).includes(FEATURE_PERMISSIONS[f]!)).sort();

  // Unreached sources under srcRoot.
  const unreached = project.files
    .filter((f) => within(srcRoot, join(input, f)) && SOURCE_EXTENSIONS.includes(extname(f)) && !f.endsWith(".d.ts") && !graphSet.has(join(input, f)) && !/(^|\/)(__tests__|tests?)\/|\.(test|spec)\.[jt]sx?$/.test(f))
    .sort();

  const bathysphere = bathysphereSpecs(output, opts.deps ?? "auto", sdkVersion());
  const files = new Map<string, string | { copy: string }>();
  files.set("manifest.json", `${JSON.stringify(manifest, null, 2)}\n`);
  files.set(
    "package.json",
    packageJson({
      name: npmName(project, String(manifest.id)),
      version: String(manifest.version),
      description: String(manifest.description),
      author: (manifest.authors as string[])[0] ?? "Unknown",
      license,
      deps: collector.deps,
      sdkVersion: sdkVersion(),
      bathysphere: bathysphere.specs,
    }),
  );
  files.set("tsconfig.json", TSCONFIG);
  files.set(".gitignore", "node_modules/\ndist/\n.bathys/\n*.bpk\n");
  files.set("test/tsconfig.json", TEST_TSCONFIG);
  files.set("test/main.test.ts", smokeTest(license, plan.panels, !!opts.qam));
  if (project.license) files.set("LICENSE", project.license);
  if (project.changelog) files.set("CHANGELOG.md", project.changelog);
  const entryOut = entry ? outPathOf(entry) : undefined;
  const entryImport = entryOut ? `./${entryOut.replace(/^src\//, "").replace(/\.(tsx|ts|jsx|js|mjs|cjs)$/, "")}` : undefined;
  files.set("src/main.tsx", mainTsx({ license, name: String(manifest.name), entryImport, panels: plan.panels, features, qam: !!opts.qam }));
  const rt = runtimeDir();
  for (const f of ["compat.ts", "ui.ts", "api.ts", "steam.ts", "dom.ts"]) files.set(`src/decky/${f}`, { copy: join(rt, f) });
  // The plugin-callable list hostd compiles in (bathys-proto's export), not a copy kept by hand.
  files.set("src/decky/callable.ts", callableModule(loadPluginCallable()));
  for (const f of features) files.set(`src/decky/features/${f}.ts`, { copy: join(rt, "features", `${f}.ts`) });
  files.set("src/decky/backend.ts", backendTs(license, collector, python));
  files.set("src/decky/icons.ts", iconsTs(license, collector.icons));
  files.set("src/decky/missing.ts", missingTs(license, collector.missing));
  for (const [pkg, dep] of collector.stubbedDeps) files.set(`src/decky/missing/${pkg.replace(/^@/, "").replace(/[^A-Za-z0-9_-]/g, "_")}.ts`, stubDepTs(license, pkg, dep));
  for (const [path, text] of collector.files) files.set(path, text);
  for (const a of plan.assets) files.set(a.to, { copy: a.from });

  const generated = [...files.keys()].filter((f) => !f.startsWith("src/ported/") && !f.startsWith("assets/")).concat([REPORT_MD, REPORT_JSON]).sort();
  const reportInput: ReportInput = {
    project,
    collector,
    python,
    plan,
    inputName: opts.inputName ?? basename(input),
    version: ownVersion(),
    converted: converted.sort((a, b) => (a.from < b.from ? -1 : 1)),
    unreached: unreached.map((f) => f),
    generated,
    ...(opts.check ? { check: opts.check } : {}),
  };
  const report = renderMarkdown(reportInput);
  const reportJson = renderJson(reportInput);
  files.set(
    "README.md",
    readme({ name: String(manifest.name), license, deckyName: String(project.pluginJson?.name ?? basename(input)), panels: plan.panels, todos: todos(reportInput).length, deps: [...collector.deps.keys()].sort() }),
  );
  files.set(REPORT_MD, report);
  files.set(REPORT_JSON, reportJson);

  // Write into a temporary sibling, then rename into place.
  mkdirSync(dirname(output), { recursive: true });
  const tmp = mkdtempSync(join(dirname(output), `.${basename(output)}.tmp-`));
  try {
    for (const [path, content] of files) {
      const to = join(tmp, ...path.split("/"));
      mkdirSync(dirname(to), { recursive: true });
      if (typeof content === "string") writeFileSync(to, content);
      else copyFileSync(content.copy, to);
    }
    if (existsSync(output)) {
      const old = `${tmp}.old`;
      renameSync(output, old);
      renameSync(tmp, output);
      rmSync(old, { recursive: true, force: true });
    } else {
      renameSync(tmp, output);
    }
  } catch (e) {
    rmSync(tmp, { recursive: true, force: true });
    throw e;
  }

  const result: ConvertResult = {
    output,
    manifest,
    plan,
    python,
    collector,
    report,
    reportJson,
    todos: todos(reportInput).length,
    files: [...files.keys()].sort(),
    deps: bathysphere.deps,
    addCheck(check: CheckResult[]) {
      const withCheck = { ...reportInput, check };
      result.report = renderMarkdown(withCheck);
      result.reportJson = renderJson(withCheck);
      writeFileSync(join(output, REPORT_MD), result.report);
      writeFileSync(join(output, REPORT_JSON), result.reportJson);
    },
  };
  return result;
}

/** Every file below `dir` (relative), for tests and the CLI summary. */
export function listFiles(dir: string): string[] {
  const out: string[] = [];
  const walk = (d: string): void => {
    for (const n of readdirSync(d).sort()) {
      const p = join(d, n);
      if (statSync(p).isDirectory()) walk(p);
      else out.push(relative(dir, p).split(sep).join("/"));
    }
  };
  walk(dir);
  return out;
}

export { packageName };
