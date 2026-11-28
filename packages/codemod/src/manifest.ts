// SPDX-License-Identifier: MIT
/**
 * The Bathysphere manifest (SPEC §3.2) of a converted plugin, from plugin.json, package.json and what
 * the conversion found: permissions (§3.3) for each construct that needs one, network hosts from
 * fetch/fetchNoCors URLs, `@steam-media` when the plugin shows Steam's store media, a panel per
 * Decky route. Every field records where it came from and how sure the codemod is.
 */
import { closeSync, openSync, readSync, statSync } from "node:fs";
import { extname, join } from "node:path";
import { hostnameProblem } from "@bathysphere/sdk";
import type { Collector } from "./collect.js";
import type { Confidence } from "./mappings.js";
import type { DeckyProject, JsonObject } from "./project.js";
import { routeId } from "./transform.js";

export const SCHEMA_URL = "https://raw.githubusercontent.com/Featherwolf/bathysphere/main/schemas/manifest.schema.json";
export const API_RANGE = "^1.1";

export interface FieldNote {
  field: string;
  value: string;
  source: string;
  confidence: Confidence;
  todo?: string;
}

export interface PanelPlan {
  id: string;
  title: string;
  /** The Decky route this panel draws; absent for the main panel. */
  route?: string;
  site?: { file: string; line: number };
}

export interface ManifestPlan {
  manifest: JsonObject;
  notes: FieldNote[];
  panels: PanelPlan[];
  /** Package paths of the assets to copy, with their source files (absolute). */
  assets: Array<{ to: string; from: string }>;
  /** Assets left out, with why. */
  skippedAssets: Array<{ path: string; reason: string }>;
  /** Package path of the icon, if one was found. */
  icon?: string;
  license: string;
  /** Licence is an SPDX identifier the codemod recognises. */
  licenseKnown: boolean;
}

export interface ManifestOptions {
  id?: string;
  name?: string;
  /** Add a Quick Access tab (L3) drawing the same content as the main panel. */
  qam?: boolean;
}

const ID_RE = /^[a-z0-9]+(\.[a-z0-9-]+){2,}$/;
const SEMVER_RE = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-((?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*)(?:\.(?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*))*))?(?:\+([0-9a-zA-Z-]+(?:\.[0-9a-zA-Z-]+)*))?$/;
const LICENSE_CHARS = /^[A-Za-z0-9.+:() -]{1,64}$/;
const CATEGORY_RE = /^[a-z0-9][a-z0-9-]{0,31}$/;

const KNOWN_SPDX = new Set([
  "MIT", "MIT-0", "ISC", "0BSD", "BSD-2-Clause", "BSD-3-Clause", "Apache-2.0", "MPL-2.0", "Unlicense", "CC0-1.0", "Zlib",
  "GPL-2.0", "GPL-2.0-only", "GPL-2.0-or-later", "GPL-3.0", "GPL-3.0-only", "GPL-3.0-or-later", "LGPL-2.1", "LGPL-2.1-only",
  "LGPL-2.1-or-later", "LGPL-3.0", "LGPL-3.0-only", "LGPL-3.0-or-later", "AGPL-3.0", "AGPL-3.0-only", "AGPL-3.0-or-later",
  "EUPL-1.2", "WTFPL",
]);

/** Characters a manifest string may not hold (SPEC Conventions: Cc, Cf, Zl, Zp, Co, Cs, Cn). */
export function stripControl(s: string): string {
  return s.replace(/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\p{Co}\p{Cs}\p{Cn}]/gu, " ").replace(/\s+/g, " ").trim();
}

function clampChars(s: string, max: number): string {
  const cps = [...s];
  return cps.length <= max ? s : `${cps.slice(0, max - 1).join("")}…`;
}

function slug(s: string): string {
  return s
    .toLowerCase()
    .normalize("NFKD")
    .replace(/[̀-ͯ]/g, "")
    .replace(/[^a-z0-9-]+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^-+|-+$/g, "");
}

/** `https://github.com/owner/repo` (and its owner/repo) of a package.json repository field. */
export function repositoryUrl(pkg: JsonObject | undefined): { url: string; owner: string; repo: string } | undefined {
  const raw = typeof pkg?.repository === "string" ? pkg.repository : typeof (pkg?.repository as JsonObject | undefined)?.url === "string" ? ((pkg!.repository as JsonObject).url as string) : typeof pkg?.homepage === "string" ? pkg.homepage : undefined;
  if (!raw) return undefined;
  let s = raw.trim().replace(/^git\+/, "").replace(/#.*$/, "").replace(/^ssh:\/\/(?:[^@/]+@)?([^/:]+)(?::\d+)?\//, "https://$1/");
  const ssh = /^git@([^:]+):(.+)$/.exec(s);
  if (ssh) s = `https://${ssh[1]}/${ssh[2]}`;
  const short = /^(github|gitlab):([^/]+)\/(.+)$/.exec(s);
  if (short) s = `https://${short[1]}.com/${short[2]}/${short[3]}`;
  if (/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(s)) s = `https://github.com/${s}`;
  s = s.replace(/^git:\/\//, "https://").replace(/^http:\/\//, "https://").replace(/\.git$/, "").replace(/\/+$/, "");
  const m = /^https:\/\/([^/]+)\/([^/]+)\/([^/#?]+)/.exec(s);
  if (!m) return undefined;
  const url = `https://${m[1]}/${m[2]}/${m[3]}`;
  if (url.length > 512 || !/^[\x21-\x7e]+$/.test(url)) return undefined;
  return { url, owner: m[2]!, repo: m[3]! };
}

function authorName(v: unknown): string | undefined {
  const s = typeof v === "string" ? v : typeof (v as JsonObject | undefined)?.name === "string" ? ((v as JsonObject).name as string) : undefined;
  if (!s) return undefined;
  const clean = stripControl(s.replace(/<[^>]*>/g, "").replace(/\([^)]*\)/g, ""));
  return clean ? clampChars(clean, 64) : undefined;
}

function reservedName(name: string): boolean {
  const f = name.normalize("NFKC").toLowerCase();
  return f.includes("bathysphere") || f.includes("valve") || f === "steam";
}

/** The format of an image file from its first bytes. */
export function imageKind(path: string): "png" | "jpeg" | "webp" | undefined {
  let fd: number | undefined;
  try {
    fd = openSync(path, "r");
    const b = Buffer.alloc(16);
    readSync(fd, b, 0, 16, 0);
    if (b[0] === 0x89 && b.toString("latin1", 1, 4) === "PNG") return "png";
    if (b[0] === 0xff && b[1] === 0xd8 && b[2] === 0xff) return "jpeg";
    if (b.toString("latin1", 0, 4) === "RIFF" && b.toString("latin1", 8, 12) === "WEBP") return "webp";
    return undefined;
  } catch {
    return undefined;
  } finally {
    if (fd !== undefined) closeSync(fd);
  }
}

const ASSET_EXT: Readonly<Record<string, string>> = { ".png": "png", ".jpg": "jpeg", ".jpeg": "jpeg", ".webp": "webp", ".json": "json", ".cube": "cube", ".txt": "txt" };
const SEG_RE = /^[A-Za-z0-9_-][A-Za-z0-9._-]*$/;
const MAX_ASSETS_BYTES = 20 * 1024 * 1024;

export function planAssets(project: DeckyProject, extra: ReadonlyMap<string, string>): { assets: Array<{ to: string; from: string }>; skipped: Array<{ path: string; reason: string }> } {
  const assets: Array<{ to: string; from: string }> = [];
  const skipped: Array<{ path: string; reason: string }> = [];
  let total = 0;
  const consider = (rel: string, abs: string): void => {
    const ext = extname(rel).toLowerCase();
    const kind = ASSET_EXT[ext];
    if (!kind) return skipped.push({ path: rel, reason: `${ext || "no extension"}: assets may be png, jpg, webp, json, cube or txt (SPEC §3.1)` }), undefined;
    if (!rel.split("/").every((s) => SEG_RE.test(s))) return skipped.push({ path: rel, reason: "the name has characters a package path cannot hold" }), undefined;
    if (["png", "jpeg", "webp"].includes(kind) && imageKind(abs) !== kind) return skipped.push({ path: rel, reason: `not a ${kind} file (its bytes say otherwise)` }), undefined;
    let size = 0;
    try {
      size = statSync(abs).size;
    } catch {
      return skipped.push({ path: rel, reason: "unreadable" }), undefined;
    }
    if (total + size > MAX_ASSETS_BYTES) return skipped.push({ path: rel, reason: "over the 20 MiB asset limit" }), undefined;
    total += size;
    assets.push({ to: rel, from: abs });
  };
  for (const rel of project.assets) consider(rel, join(project.root, rel));
  for (const [abs, rel] of extra) if (!assets.some((a) => a.to === rel) && !project.assets.includes(rel)) consider(rel, abs);
  assets.sort((a, b) => (a.to < b.to ? -1 : a.to > b.to ? 1 : 0));
  return { assets, skipped };
}

function licenseFrom(project: DeckyProject): { license: string; known: boolean; source: string } {
  const pkg = typeof project.packageJson?.license === "string" ? project.packageJson.license.trim() : undefined;
  if (pkg && LICENSE_CHARS.test(pkg)) {
    const known = pkg.split(/\s+(?:OR|AND|WITH)\s+|[()]/).filter(Boolean).every((p) => KNOWN_SPDX.has(p.trim()));
    return { license: pkg, known, source: "package.json license" };
  }
  const text = project.license ?? "";
  const guess = /MIT License|Permission is hereby granted, free of charge/i.test(text)
    ? "MIT"
    : /BSD 3-Clause|Redistribution and use in source and binary forms[\s\S]*Neither the name/i.test(text)
      ? "BSD-3-Clause"
      : /GNU GENERAL PUBLIC LICENSE[\s\S]*Version 3/i.test(text)
        ? "GPL-3.0-or-later"
        : /GNU GENERAL PUBLIC LICENSE[\s\S]*Version 2/i.test(text)
          ? "GPL-2.0-or-later"
          : /Apache License[\s\S]*Version 2\.0/i.test(text)
            ? "Apache-2.0"
            : undefined;
  if (guess) return { license: guess, known: false, source: "guessed from the LICENSE file" };
  return { license: "LicenseRef-Unknown", known: false, source: "no licence found" };
}

export function planManifest(project: DeckyProject, collector: Collector, options: ManifestOptions = {}): ManifestPlan {
  const notes: FieldNote[] = [];
  const pj = project.pluginJson;
  const pkg = project.packageJson;
  const repo = repositoryUrl(pkg);

  // id
  let id: string;
  if (options.id) {
    id = options.id;
    notes.push({ field: "id", value: id, source: "--id", confidence: ID_RE.test(id) ? "high" : "none", ...(ID_RE.test(id) ? {} : { todo: "The id given with --id is not reverse-DNS (^[a-z0-9]+(\\.[a-z0-9-]+){2,}$)" }) });
  } else if (repo && /^(github|gitlab|codeberg)\./.test(new URL(repo.url).host)) {
    const host = new URL(repo.url).host.split(".")[0]!;
    const tld = host === "codeberg" ? "org.codeberg" : `io.${host}`;
    id = `${tld}.${slug(repo.owner) || "author"}.${slug(repo.repo) || "plugin"}`;
    notes.push({ field: "id", value: id, source: `the repository URL (${repo.url})`, confidence: "medium", todo: "Check the plugin id: it must stay the same for every release (pass --id to choose it)" });
  } else {
    const author = slug(String(authorName(pj?.author) ?? authorName(pkg?.author) ?? "author")) || "author";
    const nm = slug(String(pj?.name ?? pkg?.name ?? "plugin")) || "plugin";
    id = `io.github.${author}.${nm}`;
    notes.push({ field: "id", value: id, source: "plugin.json author and name", confidence: "low", todo: "Choose the plugin id (reverse-DNS of a domain or repository you control; pass --id)" });
  }
  id = id.slice(0, 128);

  // name
  let name = stripControl(String(options.name ?? pj?.name ?? pkg?.name ?? "Ported plugin"));
  let nameNote: FieldNote = { field: "name", value: name, source: options.name ? "--name" : pj?.name ? "plugin.json name" : "package.json name", confidence: "high" };
  if (!name || reservedName(name)) {
    nameNote = { field: "name", value: "Ported plugin", source: "placeholder", confidence: "none", todo: `The name "${name}" cannot be used (empty, or it contains "Bathysphere"/"Valve" or is "Steam"): choose one` };
    name = "Ported plugin";
  }
  name = clampChars(name, 64);
  nameNote.value = name;
  notes.push(nameNote);

  // version
  const candidates = [pkg?.version, pj?.version].filter((v): v is string => typeof v === "string");
  const version = candidates.find((v) => SEMVER_RE.test(v) && v.length <= 64) ?? "0.1.0";
  notes.push({ field: "version", value: version, source: candidates.includes(version) ? (pkg?.version === version ? "package.json version" : "plugin.json version") : "default", confidence: candidates.includes(version) ? "high" : "medium" });

  // description
  const publish = (pj?.publish ?? {}) as JsonObject;
  const descRaw = typeof publish.description === "string" ? publish.description : typeof pkg?.description === "string" ? pkg.description : `${name}, ported from Decky Loader.`;
  const description = clampChars(stripControl(descRaw), 300) || `${name}, ported from Decky Loader.`;
  notes.push({ field: "description", value: description, source: typeof publish.description === "string" ? "plugin.json publish.description" : typeof pkg?.description === "string" ? "package.json description" : "generated", confidence: "high" });

  // authors
  const authors = [...new Set([authorName(pj?.author), authorName(pkg?.author)].filter((a): a is string => !!a))].slice(0, 1);
  if (authors.length === 0) authors.push("Unknown");
  notes.push({ field: "authors", value: authors.join(", "), source: pj?.author ? "plugin.json author" : pkg?.author ? "package.json author" : "placeholder", confidence: authors[0] === "Unknown" ? "none" : "high", ...(authors[0] === "Unknown" ? { todo: "Fill in manifest authors" } : {}) });

  // license
  const lic = licenseFrom(project);
  notes.push({ field: "license", value: lic.license, source: lic.source, confidence: lic.known ? "high" : "low", ...(lic.known ? {} : { todo: `Check the licence "${lic.license}": manifest license is an SPDX expression` }) });

  // source
  if (repo) notes.push({ field: "source", value: repo.url, source: "package.json repository", confidence: "medium", todo: "Point manifest source at the Bathysphere port's repository once it has one" });

  // categories
  const tags = Array.isArray(publish.tags) ? (publish.tags as unknown[]).filter((t): t is string => typeof t === "string") : [];
  const categories = [...new Set(tags.map(slug).filter((t) => t !== "root" && t !== "decky" && CATEGORY_RE.test(t)))].slice(0, 8);
  if (categories.length) notes.push({ field: "categories", value: categories.join(", "), source: "plugin.json publish.tags", confidence: "medium" });

  // assets and icon
  const { assets, skipped } = planAssets(project, collector.assets);
  const iconCandidates = assets.map((a) => a.to).filter((a) => /\.(png|jpe?g|webp)$/i.test(a) && /(^|\/)(icon|logo)[^/]*\.(png|jpe?g|webp)$/i.test(a)).sort((a, b) => Number(!/icon/i.test(a)) - Number(!/icon/i.test(b)) || a.length - b.length);
  const icon = iconCandidates[0];
  if (icon) notes.push({ field: "icon", value: icon, source: "an image named icon/logo under assets/", confidence: "medium", todo: "Check the icon: a square PNG reads best (it is drawn small next to the plugin's name)" });
  else notes.push({ field: "icon", value: "(none)", source: "no icon or logo image under assets/ (Decky's icon is a React element)", confidence: "none", todo: "Add a square PNG icon under assets/ and set manifest icon" });

  // panels
  const panels: PanelPlan[] = [{ id: "main", title: clampChars(name, 64) }];
  const used = new Set(["main"]);
  for (const r of collector.routes) {
    if (panels.length >= 8) {
      notes.push({ field: "contributes.panels", value: r.path, source: "routerHook.addRoute", confidence: "none", todo: `More than 8 routes: the route ${r.path} has no panel` });
      continue;
    }
    let pid = routeId(r.path);
    for (let i = 2; used.has(pid); i++) pid = `${routeId(r.path).slice(0, 44)}-${i}`;
    used.add(pid);
    const words = pid.split("-").filter(Boolean);
    const title = clampChars(words.length ? words.map((w) => w[0]!.toUpperCase() + w.slice(1)).join(" ") : name, 64);
    panels.push({ id: pid, title, route: r.path, site: r.site });
  }

  // permissions, network, media
  const permissions = new Set(collector.permissions.keys());
  const network = [...collector.network.keys()].filter((h) => !hostnameProblem(h)).sort();
  if (network.length > 16) {
    notes.push({ field: "network", value: network.slice(16).join(", "), source: "fetch URLs", confidence: "none", todo: "More than 16 network hosts: keep the ones the plugin needs" });
    network.length = 16;
  }
  const mediaImages = [...collector.media.keys()].sort();
  const nonGroup = mediaImages.filter((h) => !h.startsWith("@"));
  if (nonGroup.length) permissions.add("network");
  if (network.length) permissions.add("network");

  const contributes: JsonObject = {
    panels: panels.map((p) => ({ id: p.id, title: p.title, ...(icon && p.id === "main" ? { icon } : {}) })),
  };
  if (options.qam) {
    contributes.quickAccessTabs = [{ id: "qam", title: clampChars(name, 64), ...(icon ? { icon } : {}) }];
    notes.push({ field: "contributes.quickAccessTabs", value: "qam", source: "--qam", confidence: "medium", todo: "The Quick Access tab is an L3 point: the store labels the plugin \"May pause after Steam updates\"" });
  }

  const manifest: JsonObject = {
    $schema: SCHEMA_URL,
    manifestVersion: 1,
    id,
    name,
    version,
    description,
    authors,
    license: lic.license,
    ...(repo ? { source: repo.url } : {}),
    api: API_RANGE,
    main: "main.js",
    ...(icon ? { icon } : {}),
    ...(categories.length ? { categories } : {}),
    contributes,
    permissions: [...permissions].sort(),
    ...(network.length ? { network } : {}),
    ...(mediaImages.length ? { media: { images: mediaImages.slice(0, 16) } } : {}),
  };
  for (const p of [...permissions].sort()) {
    notes.push({ field: `permissions: ${p}`, value: p, source: [...(collector.permissions.get(p) ?? new Set(["media hosts"]))].slice(0, 4).join("; "), confidence: "high" });
  }
  if (network.length) notes.push({ field: "network", value: network.join(", "), source: "fetch/fetchNoCors URLs in the source", confidence: "high" });
  if (collector.dynamicFetches.length) {
    notes.push({ field: "network", value: `${collector.dynamicFetches.length} fetch call(s) with computed URLs`, source: collector.dynamicFetches.slice(0, 3).map((s) => `${s.file}:${s.line}`).join(", "), confidence: "low", todo: "Add the hosts of the fetch calls with computed URLs to manifest network" });
  }
  if (mediaImages.length) notes.push({ field: "media.images", value: mediaImages.join(", "), source: "Steam media URLs in the source (store images and videos)", confidence: "medium" });
  return { manifest, notes, panels, assets, skippedAssets: skipped, icon, license: lic.license, licenseKnown: lic.known };
}
