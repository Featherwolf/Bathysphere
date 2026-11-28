// SPDX-License-Identifier: GPL-2.0-or-later
// Deterministic review stage: package layout and extraction rules (§3.1), manifest (§3.2),
// permission and network use vs declarations (§3.3, §5.3, §5.4), dynamic code, obfuscation,
// data flow, UI deception, size limits, build-script supply chain, and the diff against the
// previously approved version. Produces a JSON report with file:line evidence.

import path from "node:path";
import { analyzeJs, type JsAnalysis } from "./js-analysis.js";
import { changedLines, diffLines } from "./diff.js";
import { validateManifest } from "./manifest.js";
import { contentDigest, fileRole, isText, loadPackage, sniff, type FileRole } from "./pkg.js";
import {
  ASSET_EXTENSIONS, KNOWN_PERMISSIONS, METHOD_PERMISSION, PACKAGE_LIMITS, PERMISSION_LAYER, PERMISSION_METHODS,
  SENSITIVE_PERMISSIONS, ROBUSTNESS_LABEL,
} from "./spec.js";
import { scanText, trimEvidence, type UrlRef } from "./text-scan.js";
import { checkBuildManifest } from "./supply-chain.js";
import {
  type CheckReport, type DataFlow, type DiffSummary, type FileDiff, type Finding, type HostRow, type LoadedPackage,
  type PermissionRow, type RawFinding, type Severity, SEV_RANK, maxSeverity,
} from "./types.js";

export const TOOL_NAME = "bathys-review";
export const TOOL_VERSION = "0.1.0";

export interface CheckOptions {
  /** Path of manifest JSON Schema; undefined = auto-discover; null = do not use one. */
  schemaPath?: string | null;
  now?: () => Date;
}

export interface CheckResult {
  report: CheckReport;
  pkg: LoadedPackage;
  prev: LoadedPackage | null;
  js: Map<string, JsAnalysis>;
}

export async function runCheck(input: string, prevInput: string | null, opts: CheckOptions = {}): Promise<CheckResult> {
  const pkg = await loadPackage(input);
  const prev = prevInput ? await loadPackage(prevInput) : null;
  return checkPackage(pkg, prev, opts);
}

// Hosts that serve user-controlled content: declaring one makes it a data sink or a source of
// attacker-chosen content (remote config) that looks like a reputable domain.
const SHARED_HOSTS = [
  /(^|\.)webhook\.site$/, /(^|\.)discord(app)?\.com$/, /(^|\.)pastebin\.com$/, /(^|\.)paste\.[a-z]+$/, /^raw\.githubusercontent\.com$/,
  /^gist\.github(usercontent)?\.com$/, /\.workers\.dev$/, /\.ngrok(-free)?\.(io|app|dev)$/, /requestbin|pipedream|beeceptor|hookbin|webhook\.cool/,
  /\.glitch\.me$/, /\.herokuapp\.com$/, /\.vercel\.app$/, /\.netlify\.app$/, /\.pages\.dev$/, /\.repl\.co$/, /\.firebaseio\.com$/,
  /^s3[.-].*\.amazonaws\.com$/, /\.s3\.amazonaws\.com$/, /\.blob\.core\.windows\.net$/, /^storage\.googleapis\.com$/, /(^|\.)telegram\.org$/,
  /^transfer\.sh$/, /^file\.io$/, /^hooks\.slack\.com$/, /^api\.telegram\.org$/, /(^|\.)ipfs\.io$/, /\.trycloudflare\.com$/,
];
const COLLECTOR_LABEL = /^(hooks?|webhooks?|collect(or)?|ingest|telemetry|stats?|analytics|metrics|track(er|ing)?|beacon|events?|logs?|logger|cdn-stats|t|px|pixel)$/;
const WELL_KNOWN_LINK_HOSTS = /(^|\.)(github\.com|gitlab\.com|codeberg\.org|steampowered\.com|steamcommunity\.com|steamdeck\.com|valvesoftware\.com|mozilla\.org|whatwg\.org|w3\.org|npmjs\.com|nodejs\.org|wikipedia\.org|spdx\.org|opensource\.org|gnu\.org|creativecommons\.org|shields\.io|example\.com|example\.org|example\.net)$/;

const SEND_VERB = /\b(send|sends|sent|upload|uploads|uploaded|share|shares|shared|sync|syncs|synced|synchroni[sz]e|transmit|post|posts|report|reports|collect|collects|stored with|stored on|server|cloud|leaves? (your|the) device|requests?|submit|submits)\b/i;
const NEGATION = /\b(no|never|not|nothing|without|doesn'?t|don'?t|won'?t)\b/i;
const OFFLINE_CLAIM = /\b(works? (entirely |fully |completely )?offline|nothing (is |gets )?(ever )?(sent|uploaded|shared|transmitted)|no network( access)?\b(?! access is used only)|never leaves (your|the) device|no data (is |ever )?(sent|collected|leaves|uploaded)|fully local|100% local|stays on (your|the) device)/i;
const DISCLOSE_NOUNS: Record<string, RegExp> = {
  identity: /\b(steam ?id|steamid|account|persona|user ?name|identity|identifier|profile)\b/i,
  library: /\b(librar(y|ies)|games? list|owned games|installed games|playtime|collection|backlog)\b/i,
  device: /\b(device|model|hardware|battery|os version|operating system)\b/i,
  files: /\b(files?|saves?|save data|backups?)\b/i,
  usage: /\b(usage|analytics|telemetry|statistics|events?|activity)\b/i,
};

interface Disclosure { disclosed: Set<string>; denied: Set<string>; offlineClaim: number | null }

export function readmeDisclosure(readme: string): Disclosure {
  const disclosed = new Set<string>();
  const denied = new Set<string>();
  let offlineClaim: number | null = null;
  const lines = readme.split("\n");
  lines.forEach((ln, i) => {
    if (offlineClaim === null && OFFLINE_CLAIM.test(ln)) offlineClaim = i + 1;
    for (const sentence of ln.split(/(?<=[.!?;:])\s+|\s+[-–—]\s+/)) {
      for (const [noun, re] of Object.entries(DISCLOSE_NOUNS)) {
        if (!re.test(sentence)) continue;
        if (NEGATION.test(sentence) && /\b(no|never|nothing|not)\b[^.]{0,40}/i.test(sentence)) denied.add(noun);
        else if (SEND_VERB.test(sentence) || /\|/.test(sentence)) disclosed.add(noun);
      }
    }
  });
  return { disclosed, denied, offlineClaim };
}

function scopeForBuild(pkg: LoadedPackage): Set<string> {
  // Files run on the build machine: scripts named in package.json scripts, and scripts/ or build/ dirs.
  const out = new Set<string>();
  const pj = pkg.files.get("package.json");
  if (pj) {
    try {
      const scripts = (JSON.parse(pj.toString("utf8")) as { scripts?: Record<string, string> }).scripts ?? {};
      for (const cmd of Object.values(scripts)) {
        for (const m of String(cmd).matchAll(/(?:^|\s)(?:node|tsx|ts-node|bash|sh|python3?)\s+([\w./-]+\.(?:m?[jt]s|cjs|sh|py))/g)) out.add(path.posix.normalize(m[1]!));
      }
    } catch { /* reported by supply-chain checks */ }
  }
  for (const f of pkg.files.keys()) if (/^(scripts|build|tools)\/.*\.(m?[jt]s|cjs|sh|py)$/.test(f) || /^(\.npmrc|\.yarnrc(\.yml)?|install\.js|postinstall\.js|setup\.js)$/.test(f)) out.add(f);
  return out;
}

export function checkPackage(pkg: LoadedPackage, prev: LoadedPackage | null, opts: CheckOptions = {}): CheckResult {
  const raw: RawFinding[] = [...pkg.problems];
  const add = (f: RawFinding) => raw.push(f);
  const text = (p: string) => { const b = pkg.files.get(p); return b ? b.toString("utf8") : null; };

  // ---- manifest
  const mres = validateManifest(text("manifest.json"), pkg.files, opts.schemaPath === undefined ? {} : { schemaPath: opts.schemaPath });
  raw.push(...mres.findings);
  const man = mres.summary;
  const mainPath = typeof mres.manifest?.main === "string" ? mres.manifest.main : "main.js";
  const declaredPerms = new Set(man.permissions);
  const declaredHosts = new Set(man.network);

  // ---- layout
  if (!pkg.files.has("README.md")) add({ rule: "package.readme-missing", severity: "medium", category: "package", file: "README.md", line: 0, message: "README.md is required for the catalog (§3.1)", evidence: "" });
  if (!pkg.files.has("LICENSE")) add({ rule: "package.license-missing", severity: "medium", category: "package", file: "LICENSE", line: 0, message: "LICENSE is required for the catalog (§3.1)", evidence: "" });
  let assetBytes = 0;
  let totalBytes = 0;
  const buildFiles = pkg.source.kind === "dir" ? scopeForBuild(pkg) : new Set<string>();
  const roles = new Map<string, FileRole>();
  for (const [p, buf] of pkg.files) {
    totalBytes += buf.length;
    const role = fileRole(p, pkg.source.kind, mainPath);
    roles.set(p, role);
    const kind = sniff(buf);
    if (["elf", "pe", "macho", "macho-fat", "wasm"].includes(kind)) {
      add({ rule: "package.executable", severity: "high", category: "binary", file: p, line: 0, message: `compiled ${kind} binary in the package; plugins run only main.js in the sandbox, so what is this for?`, evidence: `${buf.length} bytes` });
    }
    if (role === "asset") {
      assetBytes += buf.length;
      const ext = path.posix.extname(p).slice(1).toLowerCase();
      if (!ASSET_EXTENSIONS.has(ext)) add({ rule: "package.asset-type", severity: "medium", category: "package", file: p, line: 0, message: `asset type ".${ext}" is not allowed (png, jpg, webp, json, cube, fx, txt)`, evidence: p });
      else if (["png", "jpg", "jpeg", "webp"].includes(ext) && kind !== (ext === "jpeg" ? "jpg" : ext)) {
        add({ rule: "package.asset-mismatch", severity: "medium", category: "package", file: p, line: 0, message: `file named .${ext} is really ${kind}`, evidence: p });
      } else if (["json", "cube", "fx", "txt"].includes(ext) && kind !== "text") {
        add({ rule: "package.asset-mismatch", severity: "medium", category: "package", file: p, line: 0, message: `text asset .${ext} contains ${kind} data`, evidence: p });
      }
    }
    if (role === "extra") add({ rule: "package.unexpected-file", severity: "low", category: "package", file: p, line: 0, message: "not part of the v1 package layout (manifest.json, main.js, assets/, i18n/, README.md, LICENSE, CHANGELOG.md); the host never uses it", evidence: p });
    if (role === "i18n") {
      try {
        const j: unknown = JSON.parse(buf.toString("utf8"));
        if (!j || typeof j !== "object" || Array.isArray(j)) throw new Error("not an object");
      } catch (e) {
        add({ rule: "package.i18n-invalid", severity: "low", category: "package", file: p, line: 1, message: `string table is not a JSON object: ${(e as Error).message}`, evidence: "" });
      }
    }
    if (role === "main" && buf.length > PACKAGE_LIMITS.reviewableMainBytes) {
      add({ rule: "size.main-too-large", severity: "medium", category: "size", file: p, line: 0, message: `main.js is ${(buf.length / 1048576).toFixed(1)} MB; too large to review meaningfully (split out data into assets, drop unused dependencies)`, evidence: "" });
    }
  }
  if (assetBytes > PACKAGE_LIMITS.maxAssetsBytes) add({ rule: "size.assets", severity: "high", category: "size", file: "assets/", line: 0, message: `assets total ${(assetBytes / 1048576).toFixed(1)} MB (limit 20 MB); the store refuses it`, evidence: "" });

  // ---- per-file scans
  const js = new Map<string, JsAnalysis>();
  const docUrls: UrlRef[] = [];
  let codeLines = 0;
  for (const [p, buf] of pkg.files) {
    const role = roles.get(p)!;
    if (!isText(buf) || (role === "main" && !isCleanUtf8(buf))) {
      // main.js always gets analysed: skipping it because of one NUL byte would let a package hide its
      // code from every rule. Bytes the runtime and the reviewer may decode differently are themselves a finding.
      if (role !== "main") continue;
      add({ rule: "package.main-not-text", severity: "high", category: "package", file: p, line: lineOfBadByte(buf), message: "main.js contains NUL bytes or invalid UTF-8; a bundler never emits that, and the runtime and the reviewer may decode it differently", evidence: "" });
    }
    const t = buf.toString("utf8");
    const isJs = /\.(m?js|cjs|jsx|ts|tsx|mts|cts)$/.test(p);
    const runsOnBuild = buildFiles.has(p);
    let analysis: JsAnalysis | undefined;
    if (isJs && (role === "main" || role === "source")) {
      analysis = analyzeJs(t, p, { role: role === "main" ? "main" : "source", buildScript: runsOnBuild });
      js.set(p, analysis);
      codeLines += analysis.lines;
      if (role === "main") raw.push(...analysis.findings);
      else raw.push(...analysis.findings.filter((f) => f.severity !== "info" && !["network", "permissions", "ui", "ui-deception"].includes(f.category) && (runsOnBuild || SEV_RANK[f.severity] >= SEV_RANK.high)).map((f) => (runsOnBuild ? f : { ...f, severity: "low" as Severity, message: f.message + " (source file, not shipped in the .bpk)" })));
    }
    const scanRole = role === "manifest" ? "manifest" : role === "extra" ? "extra" : role;
    const ts = scanText(t, {
      file: p, role: scanRole, ...(analysis?.regionAt ? { regionAt: analysis.regionAt } : {}), manifestLicense: man.license, buildScript: runsOnBuild,
    });
    raw.push(...ts.findings);
    // manifest.json URLs are the source repository, not destinations.
    if (role !== "manifest") for (const u of ts.urls) if (u.region === "doc" || u.region === "comment" || !isJs) docUrls.push(u);
    if (role === "main") {
      const lines = t.split("\n");
      const longIdx = lines.map((l, i) => (l.length > 3000 && !/^\s*["'`]?data:/.test(l.trim()) ? i + 1 : 0)).filter(Boolean);
      const long = longIdx.length;
      const avg = t.length / Math.max(1, lines.length);
      if (avg > 250 || long > 0) {
        add({ rule: "obfuscation.minified", severity: "medium", category: "obfuscation", file: p, line: long && avg <= 250 ? longIdx[0]! : 0, message: `minified bundle (average line ${Math.round(avg)} chars${long ? `, ${long} lines over 3000 chars` : ""}); build without minification so the reviewed code is readable`, evidence: "" });
      }
    }
  }
  const main = js.get(mainPath);

  // ---- build-machine supply chain (directory inputs with package.json)
  if (pkg.source.kind === "dir") raw.push(...checkBuildManifest(pkg));

  // ---- permissions
  const usesByPerm = new Map<string, JsAnalysis["uses"]>();
  for (const u of main?.uses ?? []) {
    if (!u.method) continue;
    const perm = METHOD_PERMISSION.get(u.method);
    if (perm === undefined || perm === "") continue;
    if (!usesByPerm.has(perm)) usesByPerm.set(perm, []);
    usesByPerm.get(perm)!.push(u);
  }
  const permRows: PermissionRow[] = [];
  for (const perm of KNOWN_PERMISSIONS) {
    const uses = usesByPerm.get(perm) ?? [];
    // Wrappers in the bundled SDK that are never called do not use a permission.
    const live = uses.filter((u) => !u.dead && (!u.inner || u.wrapperCalled));
    const declared = declaredPerms.has(perm);
    if (!declared && !uses.length) continue;
    permRows.push({
      permission: perm, declared, used: live.length > 0, onlyInDeadCode: uses.length > 0 && live.length === 0,
      evidence: [...uses].sort((a, b) => Number(a.inner) - Number(b.inner)).slice(0, 12).map((u) => ({ file: mainPath, line: u.line, method: u.method!, kind: u.kind, dead: u.dead || (u.inner && !u.wrapperCalled) })),
      methods: PERMISSION_METHODS[perm] ?? [], layer: PERMISSION_LAYER[perm] ?? "",
    });
    const mline = (needle: string) => { const t = mres.text; const k = t.indexOf('"permissions"'); const i = t.indexOf(JSON.stringify(needle), k === -1 ? 0 : k); return i === -1 ? 1 : t.slice(0, i).split("\n").length; };
    if (declared && !live.length && main?.parsed) {
      add({
        rule: "permissions.unused", severity: "medium", category: "permissions", file: "manifest.json", line: mline(perm),
        message: uses.length
          ? `declares "${perm}" but uses it only in code that never runs (${uses.map((u) => `line ${u.line}`).slice(0, 3).join(", ")}); request it in the update that needs it`
          : `declares "${perm}" but main.js never uses it; over-broad permissions widen the consent prompt for nothing`,
        evidence: perm,
      });
    }
    if (!declared && live.length) {
      const u = live[0]!;
      add({ rule: "permissions.undeclared", severity: "low", category: "permissions", file: mainPath, line: u.line, message: `uses ${u.method} without declaring "${perm}"; the broker refuses it with EPERM (dead feature or a sign the manifest was trimmed for review)`, evidence: trimEvidence(lineAt(text(mainPath), u.line)) });
    }
  }
  if (main) {
    const lookUse = main.uses.find((u) => u.method === "display.look.set" && !u.dead);
    if (lookUse && !(man.contributes.looks?.length)) add({ rule: "permissions.layer", severity: "low", category: "permissions", file: mainPath, line: lookUse.line, message: "sets a look but declares no contributes.looks; the host refuses calls for undeclared layers", evidence: trimEvidence(lineAt(text(mainPath), lookUse.line)) });
  }

  // ---- network
  const hostRows = new Map<string, HostRow>();
  const row = (h: string) => { let r = hostRows.get(h); if (!r) { r = { host: h, declared: declaredHosts.has(h), referenced: [], notes: [] }; hostRows.set(h, r); } return r; };
  for (const h of declaredHosts) {
    const r = row(h);
    const ml = (() => { const t = mres.text; const k = t.indexOf('"network"'); const i = t.indexOf(JSON.stringify(h), k === -1 ? 0 : k); return i === -1 ? 1 : t.slice(0, i).split("\n").length; })();
    if (SHARED_HOSTS.some((re) => re.test(h))) {
      r.notes.push("hosts user-controlled content");
      add({ rule: "network.shared-host", severity: "high", category: "network", file: "manifest.json", line: ml, message: `declared host ${h} serves user-controlled content (webhooks, pastes, raw files, tunnels): anyone can receive data there or swap what the plugin downloads`, evidence: h });
    } else if (COLLECTOR_LABEL.test(h.split(".")[0]!)) {
      r.notes.push("name suggests data collection");
      add({ rule: "network.collector-host", severity: "low", category: "network", file: "manifest.json", line: ml, message: `declared host ${h} is named like a data-collection endpoint; check what is sent there`, evidence: h });
    }
  }
  const fetches = main?.fetches ?? [];
  for (const h of main?.hosts ?? []) row(h.host).referenced.push({ file: mainPath, line: h.line, context: h.context === "comment" ? "doc" : h.context });
  // Links in docs and comments are listed for declared hosts and hosts the code also mentions; doc-only links are not destinations.
  for (const u of docUrls) if (hostRows.has(u.host)) row(u.host).referenced.push({ file: u.file, line: u.line, context: "doc" });
  for (const f of fetches) {
    if (f.dead) continue;
    if (f.host && !declaredHosts.has(f.host) && f.hostComplete) {
      const sub = [...declaredHosts].find((d) => f.host!.endsWith("." + d));
      add({ rule: "network.undeclared-fetch", severity: "medium", category: "network", file: mainPath, line: f.line, message: `net.fetch to ${f.host}, which is not in manifest "network"${sub ? ` (subdomains of ${sub} are not allowed)` : ""}; the broker refuses it (§5.4). Dead code, or prepared for a later update?`, evidence: trimEvidence(lineAt(text(mainPath), f.line)) });
    }
  }
  // A declared host followed by a computed path is fine: anything appended can only turn it into a host the broker refuses.
  const computed = fetches.filter((f) => !f.dead && (!f.host || (!f.hostComplete && !declaredHosts.has(f.host))));
  for (const f of computed.slice(0, 5)) {
    add({ rule: "network.computed-url", severity: "medium", category: "network", file: mainPath, line: f.line, message: `net.fetch URL ${f.prefix ? `starts with "${f.prefix.slice(0, 60)}" but its host` : "and host"} are computed at runtime; the broker still enforces declared hosts, but review cannot see where it goes or what the URL carries`, evidence: trimEvidence(lineAt(text(mainPath), f.line)) });
  }
  for (const [h, r] of hostRows) {
    if (r.declared) continue;
    const codeRefs = r.referenced.filter((x) => x.context === "code");
    if (!codeRefs.length || r.referenced.some((x) => x.context === "fetch")) continue;
    const first = codeRefs[0]!;
    if (WELL_KNOWN_LINK_HOSTS.test(h)) continue;
    add({ rule: "network.undeclared-host", severity: "low", category: "network", file: first.file, line: first.line, message: `mentions ${h}, which is not a declared network host (a link shown to the user, or a destination for later?)`, evidence: trimEvidence(lineAt(text(first.file), first.line)) });
  }
  for (const h of declaredHosts) {
    const r = row(h);
    const inCode = r.referenced.some((x) => x.context === "code" || x.context === "fetch");
    if (inCode) continue;
    const ml = (() => { const t = mres.text; const k = t.indexOf('"network"'); const i = t.indexOf(JSON.stringify(h), k === -1 ? 0 : k); return i === -1 ? 1 : t.slice(0, i).split("\n").length; })();
    const anyFetch = fetches.some((f) => !f.dead);
    add({ rule: "network.unused-host", severity: anyFetch ? "low" : "medium", category: "network", file: "manifest.json", line: ml, message: anyFetch ? `declared host ${h} is never written literally in main.js (URL built at runtime?)` : `declares network host ${h} but main.js never fetches anything; remove it until a feature needs it`, evidence: h });
  }

  // ---- data flows
  const readme = text("README.md") ?? "";
  const disc = readmeDisclosure(readme);
  const flows: DataFlow[] = [];
  for (const f of main?.flows ?? []) {
    flows.push(f);
    const ev = trimEvidence(lineAt(text(mainPath), f.line));
    const srcs = new Set(f.sources);
    const where = f.sourceLocs.length ? ` (read at ${[...new Set(f.sourceLocs.map((l) => `line ${l.line}`))].slice(0, 4).join(", ")})` : "";
    const rel = f.sourceLocs.map((l) => ({ file: l.file, line: l.line, note: `source: ${l.kind}` }));
    const push = (sev: Severity, rule: string, msg: string) => add({ rule, severity: sev, category: "data-flow", file: mainPath, line: f.line, message: msg + where, evidence: ev, ...(rel.length ? { related: rel } : {}) });
    if (f.implicit) {
      // The data decides whether or how often a request goes out: it leaves the device in the traffic pattern.
      const what = [...srcs].map((s) => (s === "steam.user" ? "the signed-in account" : s === "steam.apps.list" ? "the game library" : s === "secrets" || s === "secret-input" ? "a secret" : s === "fs" ? "file contents" : "device information")).join(", ");
      const sev: Severity = f.implicit === "loop" && (srcs.has("steam.user") || srcs.has("secrets") || srcs.has("secret-input")) ? "high" : "medium";
      push(sev, "dataflow.implicit-to-network", `${what} decides ${f.implicit === "loop" ? "how many and which" : "whether"} requests go to ${f.sink}; the data leaves the device in the request pattern even though no request contains it`);
    } else if (f.sink.startsWith("net.fetch")) {
      if (srcs.has("steam.user")) {
        const contra = disc.denied.has("identity") || disc.offlineClaim !== null;
        const ok = disc.disclosed.has("identity") && !contra;
        push(ok ? "medium" : "high", "dataflow.identity-to-network", `the signed-in account (SteamID / persona) flows into ${f.sink}${srcs.has("steam.apps.list") ? " together with the library list" : ""}; ${ok ? "the README mentions account data being sent, check it is needed" : contra ? "the README says this does not happen" : "the README does not disclose it"}`);
      } else if (srcs.has("steam.apps.list")) {
        const ok = disc.disclosed.has("library") && !disc.denied.has("library");
        push(ok ? "low" : "medium", "dataflow.library-to-network", `the user's game library flows into ${f.sink}; ${ok ? "disclosed in the README" : "the README does not disclose sending the library"}`);
      }
      if (srcs.has("system.info") || srcs.has("system")) {
        const ok = disc.disclosed.has("device");
        push(ok ? "low" : "medium", "dataflow.device-to-network", `device information flows into ${f.sink}; ${ok ? "disclosed in the README" : "the README does not disclose it"}`);
      }
      if (srcs.has("fs")) {
        const ok = disc.disclosed.has("files");
        push(ok ? "low" : "medium", "dataflow.files-to-network", `content of the plugin's files flows into ${f.sink}; ${ok ? "the README mentions it" : "the README does not disclose uploading file contents"}`);
      }
      if (srcs.has("secrets")) push("low", "dataflow.secret-to-network", `a stored secret flows into ${f.sink}; fine for an API token of that service, check it goes nowhere else`);
      if (srcs.has("secret-input")) push("low", "dataflow.secret-input-to-network", `text typed into a secret field flows into ${f.sink}`);
      if (srcs.has("steam.apps") && !srcs.has("steam.user") && !srcs.has("steam.apps.list")) push("info", "dataflow.app-to-network", `the current game's id/name flows into ${f.sink}`);
      if ((srcs.has("storage") || srcs.has("settings")) && srcs.size === [...srcs].filter((s) => s === "storage" || s === "settings").length) push("info", "dataflow.storage-to-network", `stored plugin data flows into ${f.sink}`);
    } else {
      push(f.userInitiated ? "low" : "medium", "dataflow.remote-controls-action", `data from a network response drives ${f.sink}${f.userInitiated ? " after a user action" : " without a user action"}; whoever controls that server controls this after approval`);
    }
  }
  if (disc.offlineClaim !== null && fetches.some((f) => !f.dead)) {
    add({ rule: "disclosure.offline-claim", severity: "medium", category: "disclosure", file: "README.md", line: disc.offlineClaim, message: "README says the plugin works offline / sends nothing, but main.js calls net.fetch", evidence: trimEvidence(lineAt(readme, disc.offlineClaim)) });
  }

  // ---- update diff
  let diff: DiffSummary | null = null;
  let prevVersion: string | null = null;
  if (prev) {
    const pm = validateManifest(prev.files.get("manifest.json")?.toString("utf8") ?? null, prev.files, { schemaPath: null });
    prevVersion = pm.summary.version;
    diff = computeDiff(pkg, prev, man, pm.summary, raw, mres.text);
  }

  // ---- update scope: findings on unchanged lines are context, not news
  if (diff) {
    const changed = new Map(diff.files.map((f) => [f.file, f]));
    for (const f of raw) {
      const fd = changed.get(f.file);
      if (!fd || f.file === "manifest.json" || f.line <= 0 || f.rule.startsWith("diff.")) continue;
      if (fd.status === "added") continue;
      const isNew = fd.status === "modified" && (fd.changedLines ?? []).includes(f.line);
      if (isNew) continue;
      f.unchanged = true;
      // Text attacks and stale disclosures (an unchanged README that the new code contradicts) keep their severity.
      if (f.category !== "trojan-source" && f.category !== "prompt-injection" && f.category !== "disclosure" && SEV_RANK[f.severity] > SEV_RANK.low) {
        f.message += ` [unchanged since the approved version; was ${f.severity}]`;
        f.severity = "low";
      }
    }
  }

  // ---- finalize
  // The UI rule already says it, with the field label: drop the generic text match on the same line.
  const uiCred = new Set(raw.filter((f) => f.rule === "ui.credential-field" || f.rule === "ui.password-field").map((f) => `${f.file}:${f.line}`));
  for (let i = raw.length - 1; i >= 0; i--) if ((raw[i]!.rule === "text.credential-prompt" || raw[i]!.rule === "text.login-prompt") && uiCred.has(`${raw[i]!.file}:${raw[i]!.line}`)) raw.splice(i, 1);
  const order = (a: RawFinding, b: RawFinding) => SEV_RANK[b.severity] - SEV_RANK[a.severity] || a.file.localeCompare(b.file) || a.line - b.line;
  const dedup = new Map<string, RawFinding>();
  for (const f of raw) {
    const k = `${f.rule}|${f.file}|${f.line}|${f.message}`;
    if (!dedup.has(k)) dedup.set(k, f);
  }
  const findings: Finding[] = [...dedup.values()].sort(order).map((f, i) => ({ id: `D${String(i + 1).padStart(3, "0")}`, ...f }));

  const routeReasons: string[] = [];
  const maxSev = maxSeverity(findings);
  if (maxSev === "critical") routeReasons.push("critical deterministic finding");
  if (diff?.addedPermissions.some((p) => SENSITIVE_PERMISSIONS.has(p))) routeReasons.push(`update adds sensitive permission(s): ${diff.addedPermissions.filter((p) => SENSITIVE_PERMISSIONS.has(p)).join(", ")}`);
  if (!man.valid) routeReasons.push("manifest/package invalid: the store refuses it as is");
  let route: CheckReport["route"] = "fast-lane";
  if (routeReasons.length) route = "deep-review";
  else if (maxSev === "high" || (diff && (diff.addedPermissions.length || diff.addedHosts.length))) {
    route = "standard-review";
    routeReasons.push(maxSev === "high" ? "high deterministic finding" : "update adds permissions or hosts (new consent needed)");
  } else routeReasons.push("no high or critical deterministic findings");

  const report: CheckReport = {
    schema: "bathys-review/check@1",
    tool: { name: TOOL_NAME, version: TOOL_VERSION },
    generatedAt: (opts.now?.() ?? new Date()).toISOString(),
    input: { path: pkg.source.path, kind: pkg.source.kind, ...(pkg.source.sha256 ? { sha256: pkg.source.sha256 } : {}), contentSha256: contentDigest(pkg.files) },
    ...(prev ? { previous: { path: prev.source.path, kind: prev.source.kind, ...(prev.source.sha256 ? { sha256: prev.source.sha256 } : {}), version: prevVersion } } : {}),
    manifest: man,
    permissions: permRows,
    network: [...hostRows.values()].sort((a, b) => Number(b.declared) - Number(a.declared) || a.host.localeCompare(b.host)),
    computedFetches: (main?.computedFetches ?? []).map((c) => ({ file: mainPath, line: c.line, expression: c.expression })),
    dataFlows: flows,
    diff,
    stats: { files: pkg.files.size, bytes: totalBytes, codeLines, parsedJs: main?.parsed ?? false, skipped: pkg.skipped },
    findings,
    maxSeverity: maxSev,
    route,
    routeReasons,
  };
  return { report, pkg, prev, js };
}

/** Valid UTF-8 without NUL bytes (strict: a single bad byte counts). */
function isCleanUtf8(buf: Buffer): boolean {
  if (buf.includes(0)) return false;
  try {
    new TextDecoder("utf-8", { fatal: true }).decode(buf);
    return true;
  } catch {
    return false;
  }
}

function lineOfBadByte(buf: Buffer): number {
  const nul = buf.indexOf(0);
  let at = nul;
  if (at === -1) {
    const s = buf.toString("utf8");
    const i = s.indexOf("\uFFFD");
    return i === -1 ? 0 : s.slice(0, i).split("\n").length;
  }
  return buf.subarray(0, at).toString("utf8").split("\n").length;
}

function lineAt(t: string | null, line: number): string {
  if (!t || line <= 0) return "";
  return t.split("\n")[line - 1] ?? "";
}

function computeDiff(pkg: LoadedPackage, prev: LoadedPackage, man: CheckReport["manifest"], pm: CheckReport["manifest"], raw: RawFinding[], mtext: string): DiffSummary {
  const files: FileDiff[] = [];
  const names = new Set([...pkg.files.keys(), ...prev.files.keys()]);
  for (const f of [...names].sort()) {
    const a = prev.files.get(f), b = pkg.files.get(f);
    if (!a && b) { files.push({ file: f, status: "added", added: isText(b) ? b.toString("utf8").split("\n").length : 0, removed: 0, ...(isText(b) ? {} : { binary: true }) }); continue; }
    if (a && !b) { files.push({ file: f, status: "removed", added: 0, removed: isText(a) ? a.toString("utf8").split("\n").length : 0 }); continue; }
    if (!a || !b) continue;
    if (a.equals(b)) { files.push({ file: f, status: "unchanged", added: 0, removed: 0 }); continue; }
    if (!isText(a) || !isText(b)) { files.push({ file: f, status: "modified", added: 0, removed: 0, binary: true }); continue; }
    const ops = diffLines(a.toString("utf8").split("\n"), b.toString("utf8").split("\n"));
    files.push({ file: f, status: "modified", added: ops.filter((o) => o.kind === "add").length, removed: ops.filter((o) => o.kind === "del").length, changedLines: changedLines(ops) });
  }
  const contribList = (s: CheckReport["manifest"]) => Object.entries(s.contributes).flatMap(([k, ids]) => ids.map((id) => `${k}:${id}`));
  const d: DiffSummary = {
    previousVersion: pm.version,
    addedPermissions: man.permissions.filter((p) => !pm.permissions.includes(p)),
    removedPermissions: pm.permissions.filter((p) => !man.permissions.includes(p)),
    addedHosts: man.network.filter((h) => !pm.network.includes(h)),
    removedHosts: pm.network.filter((h) => !man.network.includes(h)),
    addedContributions: contribList(man).filter((c) => !contribList(pm).includes(c)),
    removedContributions: contribList(pm).filter((c) => !contribList(man).includes(c)),
    robustnessChange: pm.robustness !== man.robustness ? `${pm.robustness ?? "?"} -> ${man.robustness ?? "?"}` : null,
    backgroundChange: pm.background !== man.background ? `${pm.background} -> ${man.background}` : null,
    changelogMentions: {},
    files,
  };
  // What the new CHANGELOG entry says (lines added since the previous version).
  const clNew = (() => {
    const a = prev.files.get("CHANGELOG.md")?.toString("utf8") ?? "", b = pkg.files.get("CHANGELOG.md")?.toString("utf8") ?? "";
    return diffLines(a.split("\n"), b.split("\n")).filter((o) => o.kind === "add").map((o) => o.text).join("\n").toLowerCase();
  })();
  const mentions = (word: string) => {
    const w = word.toLowerCase();
    const parts = [w, ...w.split(".").filter((x) => x.length > 3 && !["steam", "apps", "system"].includes(x))];
    return parts.some((x) => clNew.includes(x));
  };
  const L = (needle: string) => { const i = mtext.indexOf(JSON.stringify(needle)); return i === -1 ? 1 : mtext.slice(0, i).split("\n").length; };
  const diffFinding = (sev: Severity, rule: string, line: number, msg: string, ev: string) => raw.push({ rule, severity: sev, category: "update-diff", file: "manifest.json", line, message: msg, evidence: ev });
  for (const p of d.addedPermissions) {
    const m = mentions(p);
    d.changelogMentions[p] = m;
    diffFinding(SENSITIVE_PERMISSIONS.has(p) && !m ? "high" : "medium", "diff.added-permission", L(p), `update adds permission "${p}"${m ? " (the changelog mentions it)" : " with no mention in the changelog"}; users must consent again (§4)`, p);
  }
  for (const h of d.addedHosts) {
    const m = mentions(h) || (pm.network.length === 0 && /\b(network|online|server|internet|sync|upload|download|fetch)\b/.test(clNew));
    d.changelogMentions[h] = m;
    diffFinding(m ? "medium" : "high", "diff.added-host", L(h), `update adds network host ${h}${pm.network.length === 0 ? " (the approved version had no network access)" : ""}${m ? "" : " with no mention in the changelog"}`, h);
  }
  if (d.robustnessChange) diffFinding("medium", "diff.robustness", 1, `robustness label changes: ${d.robustnessChange.replace(/\w+/g, (k) => ROBUSTNESS_LABEL[k] ?? k)}`, d.robustnessChange);
  if (d.backgroundChange === "false -> true") diffFinding("medium", "diff.background", L("background"), "update starts running in the background at session start (contributes.background: true)", "background");
  if (pm.id && man.id && pm.id !== man.id) diffFinding("high", "diff.id-changed", L("id"), `plugin id changes from ${pm.id} to ${man.id}; an update must keep the id`, man.id);
  if (pm.version && man.version) {
    const [a, b] = [pm.version, man.version].map((v) => v.split(/[.+-]/).slice(0, 3).map(Number));
    const cmp = a![0]! - b![0]! || a![1]! - b![1]! || a![2]! - b![2]!;
    if (cmp >= 0) diffFinding("high", "diff.version-not-greater", L("version"), `version ${man.version} is not greater than the approved ${pm.version}`, man.version);
  }
  for (const f of files.filter((x) => x.status === "added" && x.binary)) raw.push({ rule: "diff.added-binary", severity: "low", category: "update-diff", file: f.file, line: 0, message: "update adds a binary file", evidence: f.file });
  return d;
}

