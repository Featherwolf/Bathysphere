// SPDX-License-Identifier: MIT
/**
 * `bathys-plugin create <dir>`: a new plugin project from the template, with substitutions.
 *
 * The template (`dist/template/`, copied at build time from the repository's `template/`,
 * BSD-3-Clause like the projects made from it):
 *
 * ```
 * template.json        optional: {"variants": {"<name>": ["<dir>", …]}}: the directories copied,
 *                      in order, for each variant (later ones overwrite earlier files)
 * common/              without template.json: copied first for every variant (if present)
 * <variant>/           without template.json: copied over common/
 * ```
 *
 * A template with neither `template.json` nor variant directories is one project, used for the
 * default variant only. In text files, `{{id}}`, `{{name}}`, `{{description}}`, `{{author}}`,
 * `{{year}}`, `{{packageName}}`, `{{sdkVersion}}`, `{{fakeHostVersion}}` and
 * `{{pluginCliVersion}}` are replaced (JSON-escaped inside `.json`, `.ts`, `.tsx`, `.js` and
 * `.jsx` files); a file named `_gitignore` becomes `.gitignore`. Afterwards `manifest.json` gets
 * the id, name, description, author and `source` (`--source`, else the git `origin` remote of
 * the repository it is created in, else a placeholder `validate` reports) even if the template
 * spelled them differently, and
 * `package.json` its name, author and the Bathysphere packages: version ranges, or, when this CLI
 * runs from a Bathysphere source checkout, `file:` paths to that checkout's packages. The new
 * manifest is validated with bathys-proto before anything is written; the project appears in one
 * rename.
 */
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, renameSync, rmdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { createRequire } from "node:module";
import { userInfo } from "node:os";
import { basename, dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { CliError, type Diagnostic } from "./diagnostics.js";
import { protoValidateManifest } from "./proto.js";

export const TEMPLATE_VARIANTS = ["panel", "game-page", "hardware"] as const;

/** The start of the placeholder `source` a new project gets when no repository is known; `validate` explains it. */
export const SOURCE_PLACEHOLDER = "https://github.com/your-github-name/";

/**
 * An https URL for a git remote (`git@host:owner/repo.git`, `ssh://git@host/owner/repo`,
 * `https://user:token@host/owner/repo.git`), without credentials or `.git`; undefined when it is
 * not one.
 */
export function remoteToHttps(remote: string): string | undefined {
  const r = remote.trim();
  let host: string | undefined;
  let path: string | undefined;
  let m = /^[A-Za-z0-9._-]+@([A-Za-z0-9.-]+):(.+)$/.exec(r);
  if (m) [host, path] = [m[1], m[2]];
  else if ((m = /^(?:ssh|git\+ssh|https?|git):\/\/(?:[^@/]+@)?([A-Za-z0-9.-]+)(?::\d+)?\/(.+)$/.exec(r))) [host, path] = [m[1], m[2]];
  if (!host || !path || !host.includes(".")) return undefined;
  path = path.replace(/\/+$/, "").replace(/\.git$/, "");
  if (!/^[A-Za-z0-9._~\/-]+$/.test(path) || path.split("/").some((x) => x === "" || x === "." || x === "..")) return undefined;
  return `https://${host.toLowerCase()}/${path}`;
}

/** The `origin` remote of the git repository `dir` would be created in, as an https URL. */
function gitSource(dir: string): string | undefined {
  let d = dirname(dir);
  while (!existsSync(d)) {
    const up = dirname(d);
    if (up === d) return undefined;
    d = up;
  }
  const r = spawnSync("git", ["-C", d, "remote", "get-url", "origin"], { encoding: "utf8", timeout: 5000 });
  return r.status === 0 ? remoteToHttps(r.stdout) : undefined;
}
export type TemplateVariant = (typeof TEMPLATE_VARIANTS)[number];

export interface CreateOptions {
  template?: TemplateVariant;
  id?: string;
  name?: string;
  author?: string;
  description?: string;
  /** Template directory (default: `BATHYS_TEMPLATE_DIR`, then the bundled one). */
  templateDir?: string;
  /**
   * The manifest's `source` (the https URL of the source repository the store builds from).
   * Default: the `origin` remote of the git repository the new directory is created in, else
   * {@link SOURCE_PLACEHOLDER} and the directory name, which `validate` reports until it is replaced.
   */
  source?: string;
  /** For tests: the year in LICENSE. */
  year?: number;
  /**
   * Where the project's package.json gets `@bathysphere/sdk`, `fake-host` and `plugin-cli`:
   * `registry` writes version ranges, `checkout` writes `file:` paths to the Bathysphere source
   * checkout this CLI runs from, and `auto` (the default) picks `checkout` when there is one.
   */
  deps?: "auto" | "registry" | "checkout";
}

export interface CreateResult {
  dir: string;
  id: string;
  name: string;
  template: TemplateVariant;
  templateDir: string;
  files: string[];
  /** `checkout` when package.json links the Bathysphere packages from a source checkout. */
  deps: "registry" | "checkout";
}

const TEXT_EXT = /\.(json|tsx?|jsx?|mjs|cjs|mts|cts|md|txt|ya?ml|toml|html|css|cube)$|^(LICENSE|CHANGELOG|README|_gitignore|\.gitignore|gitignore|\.npmignore)$/;
const JSON_ESCAPED = /\.(json|tsx?|jsx?|mjs|cjs|mts|cts)$/;
const SKIP = new Set(["node_modules", "dist", ".bathys", ".git", ".test-out", "template.json", ".source"]);

export function templateDir(env: NodeJS.ProcessEnv = process.env): string {
  if (env.BATHYS_TEMPLATE_DIR) return resolve(env.BATHYS_TEMPLATE_DIR);
  const here = dirname(fileURLToPath(import.meta.url));
  const candidates = [join(here, "template"), join(here, "..", "dist", "template")];
  const found = candidates.find((d) => existsSync(d) && statSync(d).isDirectory());
  if (!found) throw new CliError("the plugin template is missing (rebuild @bathysphere/plugin-cli, or set BATHYS_TEMPLATE_DIR)");
  return found;
}

/** The template directories to copy for `variant`, in order. */
export function variantDirs(root: string, variant: TemplateVariant): string[] {
  const cfgPath = join(root, "template.json");
  if (existsSync(cfgPath)) {
    const cfg = JSON.parse(readFileSync(cfgPath, "utf8")) as { variants?: Record<string, string[]> };
    const dirs = cfg.variants?.[variant];
    if (!Array.isArray(dirs) || dirs.length === 0) throw new CliError(`the template has no "${variant}" variant (template.json lists ${Object.keys(cfg.variants ?? {}).join(", ") || "none"})`);
    return dirs.map((d) => {
      const p = resolve(root, d);
      if (relative(root, p).startsWith("..") || !existsSync(p)) throw new CliError(`template.json names a missing directory ${d}`);
      return p;
    });
  }
  const anyVariant = TEMPLATE_VARIANTS.some((v) => existsSync(join(root, v)));
  if (anyVariant) {
    if (!existsSync(join(root, variant))) throw new CliError(`the template has no "${variant}" variant`);
    return [...(existsSync(join(root, "common")) ? [join(root, "common")] : []), join(root, variant)];
  }
  if (variant !== "panel") throw new CliError(`the template has no variants; only --template panel works with it`);
  return [root];
}

function walk(dir: string, rel = ""): string[] {
  const out: string[] = [];
  for (const name of readdirSync(join(dir, rel)).sort()) {
    if (SKIP.has(name) && rel === "") continue;
    if (name === "node_modules" || name === ".git") continue;
    const r = rel ? `${rel}/${name}` : name;
    if (statSync(join(dir, r)).isDirectory()) out.push(...walk(dir, r));
    else out.push(r);
  }
  return out;
}

function slug(s: string): string {
  return s
    .normalize("NFKD")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 40)
    .replace(/-+$/g, "");
}

function titleCase(s: string): string {
  return s
    .split(/[-_.\s]+/)
    .filter(Boolean)
    .map((w) => w[0]!.toUpperCase() + w.slice(1))
    .join(" ");
}

function ownVersion(pkg: string): string | undefined {
  try {
    const req = createRequire(import.meta.url);
    return (JSON.parse(readFileSync(req.resolve(`${pkg}/package.json`), "utf8")) as { version?: string }).version;
  } catch {
    return undefined;
  }
}

function cliVersion(): string {
  try {
    const here = dirname(fileURLToPath(import.meta.url));
    return (JSON.parse(readFileSync(join(here, "..", "package.json"), "utf8")) as { version: string }).version;
  } catch {
    return "0.1.0";
  }
}

/**
 * The Bathysphere packages of the source checkout this CLI runs from (`packages/sdk`,
 * `packages/fake-host` and this package), or undefined when it was installed from a registry
 * (it then lives under a `node_modules` directory) or the siblings are missing.
 */
export function checkoutPackages(): { sdk: string; fakeHost: string; pluginCli: string } | undefined {
  try {
    const here = realpathSync(join(dirname(fileURLToPath(import.meta.url)), ".."));
    if (here.split(sep).includes("node_modules")) return undefined;
    const sibling = (dir: string, name: string) => {
      const p = join(here, "..", dir);
      return (JSON.parse(readFileSync(join(p, "package.json"), "utf8")) as { name?: string }).name === name ? p : undefined;
    };
    const sdk = sibling("sdk", "@bathysphere/sdk");
    const fakeHost = sibling("fake-host", "@bathysphere/fake-host");
    if (!sdk || !fakeHost || (JSON.parse(readFileSync(join(here, "package.json"), "utf8")) as { name?: string }).name !== "@bathysphere/plugin-cli") return undefined;
    return { sdk, fakeHost, pluginCli: here };
  } catch {
    return undefined;
  }
}

/** A `file:` dependency on `target` from the project directory `from` (always with `/`). */
function fileSpec(from: string, target: string): string {
  const rel = relative(from, target).split(sep).join("/");
  return `file:${rel.startsWith(".") ? rel : `./${rel}`}`;
}

function substitute(text: string, vars: Record<string, string>, jsonEscape: boolean): string {
  return text.replace(/\{\{\s*([A-Za-z]+)\s*\}\}/g, (all, key: string) => {
    const v = vars[key];
    if (v === undefined) return all;
    return jsonEscape ? JSON.stringify(v).slice(1, -1) : v;
  });
}

export async function createProject(dirArg: string, opts: CreateOptions = {}): Promise<CreateResult> {
  const dir = resolve(dirArg);
  if (existsSync(dir) && (!statSync(dir).isDirectory() || readdirSync(dir).length > 0)) throw new CliError(`${dir} already exists and is not an empty directory`);
  const variant = opts.template ?? "panel";
  const tdir = opts.templateDir ? resolve(opts.templateDir) : templateDir();
  const dirs = variantDirs(tdir, variant);

  const base = basename(dir);
  let author = opts.author;
  if (author === undefined) {
    try {
      author = userInfo().username;
    } catch {
      author = "";
    }
  }
  author = author.trim() || "Plugin Author";
  const dirSlug = slug(base) || "plugin";
  const id = opts.id ?? `io.github.${slug(author).replace(/-/g, "") || "example"}.${dirSlug}`;
  const name = opts.name ?? (titleCase(base) || "My Plugin");
  const description = opts.description ?? `${name}: a Bathysphere plugin.`;
  const range = (v: string | undefined) => `^${v ?? "0.1.0"}`;
  const checkout = opts.deps === "registry" ? undefined : checkoutPackages();
  if (opts.deps === "checkout" && !checkout) throw new CliError("--deps checkout: this bathys-plugin does not run from a Bathysphere source checkout");
  const vars: Record<string, string> = {
    id,
    name,
    description,
    author,
    year: String(opts.year ?? new Date().getFullYear()),
    packageName: dirSlug,
    sdkVersion: checkout ? fileSpec(dir, checkout.sdk) : range(ownVersion("@bathysphere/sdk")),
    fakeHostVersion: checkout ? fileSpec(dir, checkout.fakeHost) : range(ownVersion("@bathysphere/fake-host")),
    pluginCliVersion: checkout ? fileSpec(dir, checkout.pluginCli) : range(cliVersion()),
  };

  // Collect the files (later directories overwrite earlier ones).
  const files = new Map<string, Buffer>();
  for (const d of dirs) {
    for (const rel of walk(d)) {
      const target = rel.replace(/(^|\/)(_gitignore|gitignore)$/, "$1.gitignore");
      let data = readFileSync(join(d, rel));
      const baseName = rel.split("/").pop()!;
      if (TEXT_EXT.test(baseName)) data = Buffer.from(substitute(data.toString("utf8"), vars, JSON_ESCAPED.test(baseName)), "utf8");
      files.set(target, data);
    }
  }
  if (!files.has("manifest.json")) throw new CliError(`the template (${tdir}) has no manifest.json for the ${variant} variant`);

  // Semantic fixes: the manifest and package.json carry the requested values whatever the template wrote.
  const manifest = JSON.parse(files.get("manifest.json")!.toString("utf8")) as Record<string, unknown>;
  let changed = false;
  for (const [k, v] of Object.entries({ id, name, description }) as [string, string][]) {
    if (manifest[k] !== v) {
      manifest[k] = v;
      changed = true;
    }
  }
  if (!Array.isArray(manifest.authors) || manifest.authors.length !== 1 || manifest.authors[0] !== author) {
    manifest.authors = [author];
    changed = true;
  }
  const source = opts.source ?? gitSource(dir) ?? `${SOURCE_PLACEHOLDER}${dirSlug}`;
  if (manifest.source !== source) {
    manifest.source = source;
    changed = true;
  }
  let manifestText = files.get("manifest.json")!.toString("utf8");
  if (changed) manifestText = `${JSON.stringify(manifest, null, 2)}\n`;
  files.set("manifest.json", Buffer.from(manifestText, "utf8"));
  const pj = files.get("package.json");
  if (pj) {
    const p = JSON.parse(pj.toString("utf8")) as Record<string, unknown>;
    p.name = vars.packageName;
    p.author = author;
    for (const sect of ["dependencies", "devDependencies"]) {
      const deps = p[sect] as Record<string, string> | undefined;
      if (!deps) continue;
      if ("@bathysphere/sdk" in deps) deps["@bathysphere/sdk"] = vars.sdkVersion!;
      if ("@bathysphere/fake-host" in deps) deps["@bathysphere/fake-host"] = vars.fakeHostVersion!;
      if ("@bathysphere/plugin-cli" in deps) deps["@bathysphere/plugin-cli"] = vars.pluginCliVersion!;
    }
    files.set("package.json", Buffer.from(`${JSON.stringify(p, null, 2)}\n`, "utf8"));
  }

  // The manifest must be valid before anything is written.
  const check = protoValidateManifest(manifestText);
  if (!check.ok) {
    const diags: Diagnostic[] = check.issues.map((i) => ({ severity: "error", code: `manifest.${i.kind}`, file: "manifest.json", pointer: i.pointer, message: i.message }));
    throw new CliError("the new project's manifest would be invalid (check --id, --name, --author and --description)", diags);
  }

  const parent = dirname(dir);
  mkdirSync(parent, { recursive: true });
  const stage = mkdtempSync(join(parent, `.${base}-create-`));
  try {
    for (const [rel, data] of files) {
      const to = join(stage, rel);
      mkdirSync(dirname(to), { recursive: true });
      writeFileSync(to, data);
    }
    chmodSync(stage, 0o755); // mkdtemp makes it 0700
    if (existsSync(dir)) rmdirSync(dir);
    renameSync(stage, dir);
  } catch (e) {
    rmSync(stage, { recursive: true, force: true });
    throw e;
  }
  return { dir, id, name, template: variant, templateDir: tdir, files: [...files.keys()].sort(), deps: checkout ? "checkout" : "registry" };
}
