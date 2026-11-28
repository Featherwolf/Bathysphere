// SPDX-License-Identifier: GPL-2.0-or-later
// Deterministic review stage: package layout and extraction rules (§3.1), manifest (§3.2),
// permission and network use vs declarations (§3.3, §5.3, §5.4), dynamic code, obfuscation,
// data flow, UI deception, size limits, build-script supply chain, and the diff against the
// previously approved version. Produces a JSON report with file:line evidence.

import path from "node:path";
import { analyzeJs, type AnalysisContext, type BrokerUse, type JsAnalysis } from "./js-analysis.js";
import { changedLines, diffLines } from "./diff.js";
import { REVIEW_ONLY_RULES, validateManifest } from "./manifest.js";
import { contentDigest, fileRole, isText, loadPackage, sniff, type FileRole } from "./pkg.js";
import {
  ASSET_EXTENSIONS, EVENT_NEEDS_L2, EVENT_PERMISSION, HARDWARE_CONSENT_PERMISSIONS, HARDWARE_SINKS, KNOWN_PERMISSIONS, MEDIA_GROUPS, SYSTEM_SET_METHODS,
  METHOD_PERMISSION, PACKAGE_LIMITS, PERMISSION_LAYER, PERMISSION_METHODS, SENSITIVE_PERMISSIONS, ROBUSTNESS_LABEL,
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
  /** Path of bathys-proto.wasm; undefined = auto-discover (BATHYS_PROTO_WASM, packages/plugin-cli/dist); null = do not use it. */
  protoWasm?: string | null;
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
const OFFLINE_CLAIM = /\b(works? (entirely |fully |completely )?offline|nothing (is |gets )?(ever )?(sent|uploaded|shared|transmitted)|\b(uses|needs|requires|makes|has|sends) no network\b|^[\s>*•-]*no network( access)?\b(?! (access )?is used only)|\bno network (access|requests?|traffic|calls?)\b(?! is used only)|never leaves (your|the) device|no data (is |ever )?(sent|collected|leaves|uploaded)|fully local|100% local|stays on (your|the) device)/i;
const DISCLOSE_NOUNS: Record<string, RegExp> = {
  identity: /\b(steam ?id|steamid|account|persona|user ?name|identity|identifier|profile)\b/i,
  library: /\b(librar(y|ies)|games? list|owned games|installed games|playtime|collection|backlog)\b/i,
  device: /\b(device|model|hardware|battery|os version|operating system)\b/i,
  files: /\b(files?|saves?|save data|backups?|configs?|configuration)\b/i,
  usage: /\b(usage|analytics|telemetry|statistics|events?|activity)\b/i,
  launch: /\b(launch options?|command lines?|shortcuts?|environment( variables)?|env vars?)\b/i,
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
  const mres = validateManifest(text("manifest.json"), pkg.files, { ...(opts.schemaPath === undefined ? {} : { schemaPath: opts.schemaPath }), ...(opts.protoWasm === undefined ? {} : { protoWasm: opts.protoWasm }) });
  raw.push(...mres.findings);
  const man = mres.summary;
  const mainPath = typeof mres.manifest?.main === "string" ? mres.manifest.main : "main.js";
  const declaredPerms = new Set(man.permissions);
  // net.fetch may reach the network hosts and the non-group media hosts (§3.3 network row, hostd broker/net.rs).
  const declaredHosts = new Set(man.contactedHosts);
  const groupHosts = new Set([...man.media.images, ...man.media.video].filter((g) => g.startsWith("@")).flatMap((g) => MEDIA_GROUPS[g] ?? []));
  const whenOf = new Map(man.networkEntries.filter((e) => e.when).map((e) => [e.host, e.when!]));
  const context: AnalysisContext = {
    permissions: declaredPerms,
    imageHosts: new Set([...man.media.hosts, ...man.media.images.filter((g) => g.startsWith("@")).flatMap((g) => MEDIA_GROUPS[g] ?? [])]),
    videoHosts: new Set(man.media.video.filter((g) => g.startsWith("@")).flatMap((g) => MEDIA_GROUPS[g] ?? [])),
    groupHosts,
    instructions: new Map(man.instructions.map((i) => [i.id, i.steps.length])),
    settingKeys: new Set(man.settings.map((x) => x.key)),
  };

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
      if (!ASSET_EXTENSIONS.has(ext)) add({ rule: "package.asset-type", severity: "medium", category: "package", file: p, line: 0, message: `asset type ".${ext}" is not allowed (png, jpg, jpeg, webp, json, cube, txt; v1.1 has no ReShade fx)`, evidence: p });
      else if (["png", "jpg", "jpeg", "webp"].includes(ext) && kind !== (ext === "jpeg" ? "jpg" : ext)) {
        add({ rule: "package.asset-mismatch", severity: "medium", category: "package", file: p, line: 0, message: `file named .${ext} is really ${kind}`, evidence: p });
      } else if (["json", "cube", "txt"].includes(ext) && kind !== "text") {
        add({ rule: "package.asset-mismatch", severity: "medium", category: "package", file: p, line: 0, message: `text asset .${ext} contains ${kind} data`, evidence: p });
      }
    }
    if (role === "extra") add({ rule: "package.unexpected-file", severity: "low", category: "package", file: p, line: 0, message: "not part of the package layout (manifest.json, the manifest's main, assets/, i18n/, README.md, LICENSE, CHANGELOG.md); the host never uses it", evidence: p });
    if (role === "i18n") {
      try {
        const j: unknown = JSON.parse(buf.toString("utf8"));
        if (!j || typeof j !== "object" || Array.isArray(j)) throw new Error("not an object");
      } catch (e) {
        add({ rule: "package.i18n-invalid", severity: "low", category: "package", file: p, line: 1, message: `string table is not a JSON object: ${(e as Error).message}`, evidence: "" });
      }
    }
    if (role === "main" && buf.length > PACKAGE_LIMITS.reviewableMainBytes) {
      add({ rule: "size.main-too-large", severity: "medium", category: "size", file: p, line: 0, message: `main.js is ${(buf.length / 1048576).toFixed(1)} MiB; too large to review meaningfully (split out data into assets, drop unused dependencies)`, evidence: "" });
    }
  }
  if (assetBytes > PACKAGE_LIMITS.maxAssetsBytes) add({ rule: "size.assets", severity: "high", category: "size", file: "assets/", line: 0, message: `assets total ${(assetBytes / 1048576).toFixed(1)} MiB (limit 20 MiB); the store refuses it`, evidence: "" });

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
      analysis = analyzeJs(t, p, { role: role === "main" ? "main" : "source", buildScript: runsOnBuild, context });
      js.set(p, analysis);
      codeLines += analysis.lines;
      if (role === "main") raw.push(...analysis.findings);
      else raw.push(...analysis.findings.filter((f) => f.severity !== "info" && !["network", "permissions", "ui", "ui-deception"].includes(f.category) && (runsOnBuild || SEV_RANK[f.severity] >= SEV_RANK.high)).map((f) => (runsOnBuild ? f : { ...f, severity: "low" as Severity, message: f.message + " (source file, not shipped in the .bpk)" })));
    }
    const scanRole = role === "manifest" ? "manifest" : role === "extra" ? "extra" : role;
    const ts = scanText(t, {
      file: p, role: scanRole, ...(analysis?.regionAt ? { regionAt: analysis.regionAt } : {}), manifestLicense: man.license, buildScript: runsOnBuild,
      declaredPaths: [...man.homeRead, ...man.systemRead, ...man.userUnits],
    });
    raw.push(...ts.findings);
    // manifest.json URLs are the source repository or instruction downloads, not destinations of the plugin.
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
  type Ev = PermissionRow["evidence"][number] & { strong: boolean };
  const evByPerm = new Map<string, Ev[]>();
  const pushEv = (perm: string, e: Ev) => { if (!evByPerm.has(perm)) evByPerm.set(perm, []); evByPerm.get(perm)!.push(e); };
  for (const u of main?.uses ?? []) {
    if (!u.method) continue;
    const perm = METHOD_PERMISSION.get(u.method);
    if (perm === undefined || perm === "") continue;
    // Wrappers in the bundled SDK that are never called do not use a permission.
    const dead = u.dead || (u.inner && !u.wrapperCalled);
    pushEv(perm, { file: mainPath, line: u.line, method: u.method, kind: u.kind, dead, strong: u.kind !== "literal" });
  }
  const liveMethod = (m: string) => (main?.uses ?? []).some((u) => u.method === m && u.kind !== "literal" && !u.dead && (!u.inner || u.wrapperCalled));
  // Events: subscriptions in code and manifest events use the event's permission (§5.2).
  for (const e of main?.events ?? []) { const p = EVENT_PERMISSION.get(e.name); if (p) pushEv(p, { file: mainPath, line: e.line, method: `event:${e.name}`, kind: "event", dead: e.dead, strong: true }); }
  for (const e of man.events) { const p = EVENT_PERMISSION.get(e); if (p) pushEv(p, { file: "manifest.json", line: mres.lineOf(`/events/${man.events.indexOf(e)}`), method: `event:${e}`, kind: "manifest-event", dead: false, strong: true }); }
  // Permissions used besides their own methods (§3.3 notes, §7.2 entry permissions).
  // packageW (system.power.advanced) and runtime-built profile rules are possible uses, not certain ones (weak).
  for (const iu of main?.impliedUses ?? []) pushEv(iu.permission, { file: mainPath, line: iu.line, method: iu.why, kind: "implied", dead: iu.dead, strong: !iu.weak && !iu.why.startsWith("system.sensors.read packageW") });
  // These widen other calls' results or the host's own fetches; they keep a declared permission from
  // looking unused but never make an undeclared one look used (the calls work without them).
  for (const m of ["steam.apps.list", "steam.apps.details"]) {
    if (liveMethod(m)) { const u = main!.uses.find((x) => x.method === m && x.kind !== "literal" && !x.dead)!; pushEv("steam.shortcuts.read", { file: mainPath, line: u.line, method: `${m} (shortcut entries)`, kind: "implied", dead: false, strong: false }); }
  }
  if (man.media.hosts.length) pushEv("network", { file: "manifest.json", line: mres.lineOf("/media/images"), method: `media host ${man.media.hosts[0]}`, kind: "implied", dead: false, strong: true });
  const permRows: PermissionRow[] = [];
  const rawPerms: unknown[] = Array.isArray(mres.manifest?.permissions) ? (mres.manifest!.permissions as unknown[]) : [];
  const mline = (perm: string) => { const i = rawPerms.indexOf(perm); return i === -1 ? 1 : mres.lineOf(`/permissions/${i}`); };
  for (const perm of KNOWN_PERMISSIONS) {
    const ev = evByPerm.get(perm) ?? [];
    const live = ev.filter((e) => !e.dead);
    const declared = declaredPerms.has(perm);
    // A permission name written as a string (a table, a dispatch map) is weak evidence: it keeps a
    // declared permission from looking unused, but never makes an undeclared one look used.
    const liveStrong = live.filter((e) => e.strong);
    const used = liveStrong.length > 0 || (declared && live.length > 0);
    if (!declared && !ev.some((e) => e.strong)) continue;
    permRows.push({
      permission: perm, declared, used, onlyInDeadCode: ev.length > 0 && live.length === 0,
      evidence: [...ev].sort((a, b) => Number(a.kind === "wrapper" || a.kind === "bridge") - Number(b.kind === "wrapper" || b.kind === "bridge")).slice(0, 12).map(({ strong: _s, ...e }) => e),
      methods: PERMISSION_METHODS[perm] ?? [], layer: PERMISSION_LAYER[perm] ?? "",
    });
    if (declared && !used && main?.parsed) {
      add({
        rule: "permissions.unused", severity: "medium", category: "permissions", file: "manifest.json", line: mline(perm),
        message: ev.length
          ? `declares "${perm}" but uses it only in code that never runs (${ev.map((e) => `line ${e.line}`).slice(0, 3).join(", ")}); request it in the update that needs it`
          : perm === "steam.shortcuts.read" ? `declares "${perm}" but never lists apps or reads app details, the only calls it widens; over-broad permissions widen the consent prompt for nothing`
          : `declares "${perm}" but main.js never uses it; over-broad permissions widen the consent prompt for nothing`,
        evidence: perm,
      });
    }
    if (!declared && liveStrong.length) {
      const e = liveStrong[0]!;
      const isEvent = e.kind === "event";
      add({ rule: "permissions.undeclared", severity: "low", category: "permissions", file: e.file, line: e.line, message: isEvent ? `subscribes to ${e.method.slice(6)} without declaring "${perm}"; the host refuses the subscription (EPERM)` : `uses ${e.method} without declaring "${perm}"; the broker refuses it with EPERM (dead feature or a sign the manifest was trimmed for review)`, evidence: trimEvidence(lineAt(text(e.file), e.line)) });
    }
  }
  // §3.3: system.sensors.read reports packageW only with system.power.advanced; without it the field is always absent.
  const packageW = (main?.impliedUses ?? []).find((iu) => !iu.dead && iu.why.startsWith("system.sensors.read packageW"));
  if (packageW && !declaredPerms.has("system.power.advanced")) {
    add({ rule: "permissions.implied-undeclared", severity: "low", category: "permissions", file: mainPath, line: packageW.line, message: 'reads packageW from system.sensors.read, which is always absent without "system.power.advanced" (§3.3): dead code, or the plugin expects that permission', evidence: trimEvidence(lineAt(text(mainPath), packageW.line)) });
  }
  if (main) {
    const lookUse = main.uses.find((u) => u.method === "display.look.set" && !u.dead && u.kind !== "literal");
    const looks = man.contributes.looks ?? [];
    if (lookUse && !looks.length) add({ rule: "permissions.layer", severity: "low", category: "permissions", file: mainPath, line: lookUse.line, message: "display.look.set needs an id from contributes.looks; with none declared every call fails (EINVAL)", evidence: trimEvidence(lineAt(text(mainPath), lookUse.line)) });
    for (const l of main.lookIds) if (looks.length && !looks.includes(l.id)) add({ rule: "permissions.layer", severity: "low", category: "permissions", file: mainPath, line: l.line, message: `display.look.set "${l.id}" is not one of contributes.looks (${looks.join(", ")}); the call fails (EINVAL)`, evidence: trimEvidence(lineAt(text(mainPath), l.line)) });
    const gp = main.events.find((e) => !e.dead && EVENT_NEEDS_L2.has(e.name));
    if (gp && !man.layers.includes("L2")) add({ rule: "permissions.layer", severity: "low", category: "permissions", file: mainPath, line: gp.line, message: `subscribes to ${gp.name}, which needs L2; the manifest declares no L2 (list it in manifest events or declare an L3 contribution), so the host answers EPERM`, evidence: trimEvidence(lineAt(text(mainPath), gp.line)) });
  }

  // ---- network
  const hostRows = new Map<string, HostRow>();
  const rawNet: unknown[] = Array.isArray(mres.manifest?.network) ? (mres.manifest!.network as unknown[]) : [];
  const netLine = (h: string) => { const i = rawNet.findIndex((e) => e === h || (!!e && typeof e === "object" && (e as { host?: unknown }).host === h)); return i === -1 ? mres.lineOf("/media") : mres.lineOf(`/network/${i}`); };
  const isGroupMember = (h: string) => groupHosts.has(h) || (groupHosts.size > 0 && (h === "steamstatic.com" || h.endsWith(".steamstatic.com") || h === "akamaihd.net"));
  const row = (h: string) => {
    let r = hostRows.get(h);
    if (!r) {
      const source: HostRow["source"] | undefined = man.network.includes(h) ? "network" : man.media.hosts.includes(h) ? "media" : isGroupMember(h) ? "media-group" : undefined;
      r = { host: h, declared: declaredHosts.has(h) || source === "media-group", referenced: [], notes: [], ...(source ? { source } : {}), ...(whenOf.has(h) ? { when: whenOf.get(h)! } : {}) };
      if (source === "media") r.notes.push("media host (images fetched by hostd; net.fetch allowed too)");
      if (source === "media-group") r.notes.push("member of a declared media group (images only, fetched by hostd; not a net.fetch target)");
      if (whenOf.has(h) && man.media.hosts.includes(h)) r.notes.push(`net.fetch only while setting ${whenOf.get(h)} is on; remote images are fetched whatever the toggle says (also a media.images hostname)`);
      else if (whenOf.has(h)) r.notes.push(`only while setting ${whenOf.get(h)} is on`);
      hostRows.set(h, r);
    }
    return r;
  };
  for (const h of declaredHosts) {
    const r = row(h);
    const ml = netLine(h);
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
      const group = groupHosts.has(f.host) ? ` (${f.host} is a media group member: hostd fetches its images, the plugin cannot)` : "";
      add({ rule: "network.undeclared-fetch", severity: "medium", category: "network", file: mainPath, line: f.line, message: `net.fetch to ${f.host}, which is neither a manifest "network" host nor a media hostname${sub ? ` (subdomains of ${sub} are not allowed)` : ""}${group}; the broker refuses it (§5.4). Dead code, or prepared for a later update?`, evidence: trimEvidence(lineAt(text(mainPath), f.line)) });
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
    if (!codeRefs.length || r.referenced.some((x) => x.context === "fetch" || x.context === "media")) continue;
    const first = codeRefs[0]!;
    if (WELL_KNOWN_LINK_HOSTS.test(h)) continue;
    add({ rule: "network.undeclared-host", severity: "low", category: "network", file: first.file, line: first.line, message: `mentions ${h}, which is not a declared network or media host (a link shown to the user, or a destination for later?)`, evidence: trimEvidence(lineAt(text(first.file), first.line)) });
  }
  for (const h of declaredHosts) {
    const r = row(h);
    const inCode = r.referenced.some((x) => x.context === "code" || x.context === "fetch" || x.context === "media");
    if (inCode) continue;
    const ml = netLine(h);
    const anyFetch = fetches.some((f) => !f.dead) || (main?.media ?? []).some((m) => !m.dead && m.built);
    add({ rule: "network.unused-host", severity: anyFetch ? "low" : "medium", category: "network", file: "manifest.json", line: ml, message: anyFetch ? `declared host ${h} is never written literally in main.js (URL built at runtime?)` : `declares host ${h} but main.js never fetches anything or shows remote media; remove it until a feature needs it`, evidence: h });
  }
  // A gated host that is also a media hostname: image nodes reach it with the toggle off (the toggle
  // gates only net.fetch); each image reference to it is contact the user did not switch on.
  for (const [h, key] of whenOf) {
    if (!man.media.hosts.includes(h)) continue;
    for (const ms of (main?.media ?? []).filter((x) => !x.dead && x.host === h && x.rule !== "link").slice(0, 5)) {
      add({ rule: "network.when-media-ungated", severity: "medium", category: "network", file: mainPath, line: ms.line, message: `${ms.built ? "builds a" : "shows a"} remote ${ms.rule} from ${h}, which is gated by setting "${key}" but is also a media.images hostname: hostd fetches it whether or not the toggle is on${ms.built ? ", with whatever the URL carries" : ""}`, evidence: trimEvidence(lineAt(text(mainPath), ms.line)) });
    }
  }
  // A host gated by a toggle (§3.2 `when`) answers EPERM while the toggle is off; code that never reads it cannot tell.
  for (const [h, key] of whenOf) {
    const r = hostRows.get(h);
    if (!r?.referenced.some((x) => x.context === "fetch")) continue;
    const reads = (main?.uses ?? []).some((u) => u.method === "settings.get" && !u.dead) || (text(mainPath) ?? "").includes(JSON.stringify(key)) || (text(mainPath) ?? "").includes(`.${key}`);
    if (!reads) add({ rule: "network.when-unchecked", severity: "low", category: "network", file: "manifest.json", line: netLine(h), message: `${h} is gated by setting "${key}", but main.js never reads that setting; its fetches fail with EPERM while the toggle is off`, evidence: h });
  }

  // ---- data flows
  const readme = text("README.md") ?? "";
  const disc = readmeDisclosure(readme);
  const flows: DataFlow[] = [];
  const fetchLines = new Set((main?.uses ?? []).filter((u) => u.method === "net.fetch" && !u.dead).map((u) => u.line));
  for (const f of main?.flows ?? []) {
    flows.push(f);
    const ev = trimEvidence(lineAt(text(mainPath), f.line));
    const srcs = new Set(f.sources);
    const where = f.sourceLocs.length ? ` (read at ${[...new Set(f.sourceLocs.map((l) => `line ${l.line}`))].slice(0, 4).join(", ")})` : "";
    const rel = f.sourceLocs.map((l) => ({ file: l.file, line: l.line, note: `source: ${l.kind}` }));
    const push = (sev: Severity, rule: string, msg: string) => add({ rule, severity: sev, category: "data-flow", file: mainPath, line: f.line, message: msg + where, evidence: ev, ...(rel.length ? { related: rel } : {}) });
    const files = srcs.has("fs") || srcs.has("fs.home") || srcs.has("fs.system") || srcs.has("steam.gamefiles");
    const device = srcs.has("system.info") || srcs.has("system") || srcs.has("system.software");
    const launch = srcs.has("steam.launchOptions") || srcs.has("steam.shortcuts") || srcs.has("env");
    if (f.implicit) {
      // The data decides whether or how often a request goes out: it leaves the device in the traffic pattern.
      const what = [...srcs].map((s) => (s === "steam.user" ? "the signed-in account" : s === "steam.apps.list" ? "the game library" : s === "secrets" || s === "secret-input" ? "a secret" : s === "fs" || s === "fs.home" || s === "fs.system" || s === "steam.gamefiles" ? "file contents" : s === "steam.launchOptions" || s === "steam.shortcuts" ? "launch options" : s === "env" ? "environment variables" : "device information")).join(", ");
      const sev: Severity = f.implicit === "loop" && (srcs.has("steam.user") || srcs.has("secrets") || srcs.has("secret-input") || launch) ? "high" : "medium";
      push(sev, "dataflow.implicit-to-network", `${[...new Set(what.split(", "))].join(", ")} decides ${f.implicit === "loop" ? "how many and which" : "whether"} requests go to ${f.sink}; the data leaves the device in the request pattern even though no request contains it`);
      continue;
    }
    const media = f.sink.startsWith("media");
    const openUrl = f.sink === "ui.openUrl";
    if (f.sink.startsWith("net.fetch") || media || openUrl) {
      const via = media ? " (hostd fetches remote media for the plugin: no net.fetch call, no visible request)" : openUrl ? " (when the user opens the URL)" : "";
      // A computed media host can only be one hostd allows: with no media hostnames of its own, that is a Valve group member.
      const groupOnly = media && (f.mediaGroup || (f.sink === "media" && man.media.hosts.length === 0));
      if (groupOnly) {
        // Valve's media hosts: app ids in capsule URLs are how Steam itself loads art; account data and secrets are not.
        const personal = [...srcs].filter((s) => ["steam.user", "secrets", "secret-input", "env", "steam.launchOptions"].includes(s));
        if (personal.length) push("medium", "dataflow.to-media", `${personal.join(", ")} flows into a remote media URL on ${f.sink.slice(7, -1) || "a @steam-media host"}${via}; Valve's servers log the request`);
        continue;
      }
      if (media && [...srcs].some((s) => ["steam.user", "secrets", "secret-input", "env", "steam.launchOptions", "fs.home", "fs.system"].includes(s))) {
        const host = f.sink.slice(7, -1);
        if (f.mediaDeclared === false && host) push("high", "dataflow.to-media", `${[...srcs].join(", ")} flows into a remote media URL for ${host}, which is not a declared media host: hostd draws a placeholder and contacts nothing (§6.4), so this is a blocked beacon attempt (an image request carrying user data), ready to work once an update declares the host`);
        else push("high", "dataflow.to-media", `${[...srcs].join(", ")} flows into a remote media URL for ${host || "a computed host"}${via}: an image request that carries user data is a beacon`);
        continue;
      }
      if (srcs.has("steam.user")) {
        const contra = disc.denied.has("identity") || disc.offlineClaim !== null;
        const ok = disc.disclosed.has("identity") && !contra;
        push(ok ? "medium" : "high", "dataflow.identity-to-network", `the signed-in account (SteamID / persona) flows into ${f.sink}${via}${srcs.has("steam.apps.list") ? " together with the library list" : ""}; ${ok ? "the README mentions account data being sent, check it is needed" : contra ? "the README says this does not happen" : "the README does not disclose it"}`);
      } else if (srcs.has("steam.apps.list")) {
        const ok = disc.disclosed.has("library") && !disc.denied.has("library");
        push(ok ? "low" : "medium", "dataflow.library-to-network", `the user's game library flows into ${f.sink}${via}; ${ok ? "disclosed in the README" : "the README does not disclose sending the library"}`);
      }
      if (launch) {
        const ok = (disc.disclosed.has("launch") || (disc.disclosed.has("library") && !srcs.has("steam.launchOptions") && !srcs.has("env"))) && !disc.denied.has("launch");
        // Shortcut data travels with every library entry (the taint cannot tell a name from a command line): one level lower.
        const precise = srcs.has("steam.launchOptions") || srcs.has("env");
        const what = [srcs.has("steam.launchOptions") ? "game launch options" : "", srcs.has("steam.shortcuts") ? "non-Steam shortcut entries (exe, start dir, launch options)" : "", srcs.has("env") ? "environment variables" : ""].filter(Boolean).join(", ");
        push(precise ? (ok ? "medium" : "high") : ok ? "low" : "medium", "dataflow.launch-options-to-network", `${what} flow into ${f.sink}${via}; these may contain passwords or addresses (§3.3), ${ok ? "the README mentions it, check it is needed" : "and the README does not disclose it"}`);
      }
      if (device) {
        const ok = disc.disclosed.has("device");
        push(ok ? "low" : "medium", "dataflow.device-to-network", `device information${srcs.has("system.software") ? " (incl. the installed power tools)" : ""} flows into ${f.sink}${via}; ${ok ? "disclosed in the README" : "the README does not disclose it"}`);
      }
      if (files) {
        const ok = disc.disclosed.has("files");
        const where2 = [srcs.has("fs") ? "the plugin's files" : "", srcs.has("fs.home") ? "files in the user's home" : "", srcs.has("fs.system") ? "system files" : "", srcs.has("steam.gamefiles") ? "game files" : ""].filter(Boolean).join(", ");
        push(ok ? "low" : srcs.has("fs.home") || srcs.has("fs.system") ? "high" : "medium", "dataflow.files-to-network", `content of ${where2} flows into ${f.sink}${via}; ${ok ? "the README mentions it" : "the README does not disclose uploading file contents"}`);
      }
      if (srcs.has("steam.shim")) push(disc.disclosed.has("library") ? "low" : "medium", "dataflow.steam-data-to-network", `data read from the Steam client (steam.call / steam.store.get) flows into ${f.sink}${via}`);
      if (srcs.has("secrets")) push("low", "dataflow.secret-to-network", `a stored secret flows into ${f.sink}${via}; fine for an API token of that service, check it goes nowhere else`);
      if (srcs.has("secret-input")) push(openUrl || media ? "medium" : "low", "dataflow.secret-input-to-network", `text typed into a secret field flows into ${f.sink}${via}`);
      if (srcs.has("steam.apps") && !srcs.has("steam.user") && !srcs.has("steam.apps.list")) push("info", "dataflow.app-to-network", `the current game's id/name flows into ${f.sink}${via}`);
      if ((srcs.has("storage") || srcs.has("settings")) && srcs.size === [...srcs].filter((s) => s === "storage" || s === "settings").length) push("info", "dataflow.storage-to-network", `stored plugin data flows into ${f.sink}`);
    } else if (HARDWARE_SINKS.has(f.sink)) {
      // Review policy (not a SPEC rule): launch options and automation rules outlive the tap that set
      // them, so a server that reaches them is high however the data gets there (directly, or through
      // shared state or storage). Other hardware writes: high when the response drives them directly
      // with no user action, medium through shared state (the taint is property-insensitive), and low
      // after a user action (validated community presets, the v1.0 level of remote-controls-action).
      const lasting = f.sink === "steam.apps.launchOptions.set" || f.sink === "system.profiles.set";
      const direct = f.direct ?? f.sourceLocs.some((l) => fetchLines.has(l.line));
      const sev: Severity = lasting ? "high" : f.userInitiated ? "low" : direct ? "high" : "medium";
      push(sev, "dataflow.remote-controls-hardware", `data from a network response${direct ? "" : " (through shared state)"} drives ${f.sink}${f.userInitiated ? " (after a user action)" : " without a user action"}: whoever controls that server can change ${f.sink === "steam.apps.launchOptions.set" ? "game launch options (DLL overrides, drivers)" : f.sink === "system.profiles.set" ? "the automatic hardware rules (hostd applies them from then on)" : "fan, power, CPU or charge settings"} for every user after approval${f.userInitiated && !lasting ? "; check the values are validated" : ""}`);
    } else {
      push(f.userInitiated ? "low" : "medium", "dataflow.remote-controls-action", `data from a network response drives ${f.sink}${f.userInitiated ? " after a user action" : " without a user action"}; whoever controls that server controls this after approval`);
    }
  }
  const ownMedia = (main?.media ?? []).some((m) => !m.dead && !!m.host && man.media.hosts.includes(m.host));
  if (disc.offlineClaim !== null && (fetches.some((f) => !f.dead) || ownMedia)) {
    add({ rule: "disclosure.offline-claim", severity: "medium", category: "disclosure", file: "README.md", line: disc.offlineClaim, message: "README says the plugin works offline / sends nothing, but main.js calls net.fetch or shows remote media from its own servers", evidence: trimEvidence(lineAt(readme, disc.offlineClaim)) });
  }

  // ---- update diff
  let diff: DiffSummary | null = null;
  let prevVersion: string | null = null;
  if (prev) {
    const pm = validateManifest(prev.files.get("manifest.json")?.toString("utf8") ?? null, prev.files, { schemaPath: null, protoWasm: null });
    prevVersion = pm.summary.version;
    diff = computeDiff(pkg, prev, man, pm.summary, raw, mres.text);
    // Writes that change no consent field: a permission the user already granted (tdp.get -> tdp.set).
    const prevMainPath = typeof pm.manifest?.main === "string" ? pm.manifest.main : "main.js";
    const prevMain = prev.files.get(prevMainPath);
    if (main?.parsed && prevMain && isText(prevMain)) {
      const old = analyzeJs(prevMain.toString("utf8"), prevMainPath, { role: "main" });
      const live = (uses: readonly BrokerUse[]) => uses.filter((u) => !!u.method && u.kind !== "literal" && !u.dead && (!u.inner || u.wrapperCalled));
      const before = new Set(live(old.uses).map((u) => u.method!));
      const writes = [...SYSTEM_SET_METHODS, "steam.apps.launchOptions.set", "system.profiles.clear"];
      const added = new Map<string, BrokerUse>();
      for (const u of live(main.uses)) if (writes.includes(u.method!) && !before.has(u.method!) && !added.has(u.method!)) added.set(u.method!, u);
      for (const [m, u] of added) {
        raw.push({ rule: "diff.hardware-write", severity: "medium", category: "update-diff", file: mainPath, line: u.line, message: `update starts calling ${m}, which the approved version never called; it needs no new consent (the permission was already granted), so the user is not asked again`, evidence: trimEvidence(lineAt(text(mainPath), u.line)) });
      }
      if (diff) diff.addedHardwareWrites = [...added.keys()];
    }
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
  // Consent fields that read user data, change game launches or ask the user to run commands (§3.2).
  const deepFields = (diff?.changedConsentFields ?? []).filter((f) => ["systemRead", "homeRead", "launchOptions", "envRead"].includes(f)
    || (f === "instructions" && findings.some((x) => x.rule === "diff.instructions" && SEV_RANK[x.severity] >= SEV_RANK.high)));
  if (deepFields.length) routeReasons.push(`update changes consent fields that reach user data, game launches or commands: ${deepFields.join(", ")}`);
  if (!man.valid) routeReasons.push("manifest/package invalid: the store refuses it as is");
  // Review-only manifest advisories at high (the store accepts the manifest): a person must look.
  const reviewOnlyHigh = [...new Set(findings.filter((f) => f.category === "manifest" && SEV_RANK[f.severity] >= SEV_RANK.high && REVIEW_ONLY_RULES.has(f.rule)).map((f) => f.rule))];
  if (reviewOnlyHigh.length) routeReasons.push(`review-only high manifest finding (the store accepts the manifest; an approver must check it): ${reviewOnlyHigh.join(", ")}`);
  // Updates that change hardware behaviour without changing consent: new write methods, or writes
  // outside a user action or driven by a server on changed lines.
  const hwRules = ["behaviour.hardware-unprompted", "behaviour.hardware-reassert", "dataflow.remote-controls-hardware", "diff.hardware-write"];
  const hwUpdate = !!diff && findings.some((f) => hwRules.includes(f.rule) && !f.unchanged);
  let route: CheckReport["route"] = "fast-lane";
  if (routeReasons.length) route = "deep-review";
  else if (maxSev === "high" || hwUpdate || (diff && (diff.addedPermissions.length || diff.addedHosts.length || diff.changedConsentFields.length))) {
    route = "standard-review";
    routeReasons.push(maxSev === "high" ? "high deterministic finding"
      : diff!.addedPermissions.length || diff!.addedHosts.length ? "update adds permissions or hosts (new consent needed)"
      : diff!.changedConsentFields.length ? `update changes consent fields (${diff!.changedConsentFields.join(", ")}): new consent needed`
      : `update changes hardware writes without new consent (${[...new Set(findings.filter((f) => hwRules.includes(f.rule) && !f.unchanged).map((f) => f.rule))].join(", ")})`);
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

/** Consent fields (§3.2, bathys-proto `consent_change`) that differ between two manifests; order-sensitive like proto. */
export function consentChanges(a: CheckReport["manifest"], b: CheckReport["manifest"]): string[] {
  const J = JSON.stringify;
  const ins = (m: CheckReport["manifest"]) => m.instructions.map((i) => ({ id: i.id, title: i.title, admin: i.admin, steps: i.steps.map((s) => [s.text, s.command, s.url, s.sha256]) }));
  const pairs: [string, unknown, unknown][] = [
    ["network", a.networkEntries, b.networkEntries], ["media", [a.media.images, a.media.video], [b.media.images, b.media.video]], ["events", a.events, b.events],
    ["background", a.background, b.background], ["launchOptions", a.launchOptions, b.launchOptions], ["homeRead", a.homeRead, b.homeRead],
    ["envRead", a.envRead, b.envRead], ["userUnits", a.userUnits, b.userUnits], ["systemRead", a.systemRead, b.systemRead], ["instructions", ins(a), ins(b)],
  ];
  return pairs.filter(([, x, y]) => J(x) !== J(y)).map(([k]) => k);
}

/** Name parts that say nothing about a permission on their own. */
const GENERIC_NAME_PARTS = new Set(["steam", "apps", "system", "read", "user", "advanced", "write", "plugin", "home", "session", "shim", "info"]);

/** What a changelog line about each permission says (whole words, case-insensitive; phrases allow any spacing). */
export const CHANGELOG_KEYWORDS: Readonly<Record<string, readonly (string | RegExp)[]>> = {
  storage: ["storage", "stores", "saved data", "save data", "remember", "remembers", "persist", "persists"],
  secrets: ["secret", "secrets", "token", "tokens", "api key", "api keys", "credential", "credentials"],
  "files.plugin": ["files", "file", "downloads", "cache"],
  notifications: ["notification", "notifications", "toast", "toasts", "notify", "notifies"],
  network: ["network", "online", "internet", "server", "servers", "sync", "syncs", "upload", "uploads", "download", "downloads", "fetch", "fetches", "api"],
  "steam.apps.read": ["game", "games", "library", "playtime", "running game", "current game"],
  "steam.apps.launch": ["launch", "launches", "launching", "start games", "starts games", "play button"],
  "steam.user.read": ["account", "steamid", "steam id", "persona", "signed-in", "signed in", "profile name", "user name", "username"],
  "steam.artwork": ["artwork", "cover", "covers", "grid", "grids", "hero", "logo", "capsule", "capsules"],
  "system.info": ["device info", "device information", "hardware info", "system info", "system information", "device model", "battery level", "battery status"],
  "system.performance": ["tdp", "gpu", "gpu clock", "performance", "power profile", "cpu boost", "boost", "governor", "energy", "energy mode"],
  "system.battery": ["battery", "charge", "charging", "charge limit"],
  "display.looks": ["look", "looks", "lut", "color filter", "colour filter", "colour", "color grading"],
  "clipboard.write": ["clipboard", "copy", "copies"],
  "steam.shim": ["steam client", "client api", "steam store", "steam.call"],
  "steam.apps.launchOptions": ["launch option", "launch options", "launch argument", "launch arguments", "command line", "command lines"],
  "steam.gamefiles.read": ["game files", "game file", "install folder", "game folder", "mod", "mods"],
  "steam.shortcuts.read": ["shortcut", "shortcuts", "non-steam"],
  "fs.home.read": ["home folder", "home directory", "config file", "config files", "dotfile", "dotfiles", /~\/\.config|\$HOME|(^|[\s(`'"])\.config\//i],
  "session.env.read": ["environment variable", "environment variables", "env var", "env vars", "environment"],
  "systemd.user.read": ["systemd", "user unit", "user units", "service", "services"],
  "system.sensors": ["sensor", "sensors", "temperature", "temperatures", "fan speed", "rpm", "watt", "watts", "power draw"],
  "ui.openUrl": ["link", "links", "url", "urls", "browser", "web page"],
  "system.power.advanced": ["epp", "cpu limit", "cpu limits", "soc balance", "gpu range", "package power", "advanced power", "power limits"],
  "system.fan": ["fan", "fans", "fan curve", "fan mode", "cooling"],
  "system.profiles": ["profile", "profiles", "rule", "rules", "automation", "automatic", "automatically", "per-game"],
  "fs.system.read": ["system file", "system files", "kernel command line", "os-release", /(^|[\s(`'"])\/(etc|proc|usr\/share|var\/lib|run)\//i],
};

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
    addedHosts: man.contactedHosts.filter((h) => !pm.contactedHosts.includes(h)),
    removedHosts: pm.contactedHosts.filter((h) => !man.contactedHosts.includes(h)),
    addedContributions: contribList(man).filter((c) => !contribList(pm).includes(c)),
    removedContributions: contribList(pm).filter((c) => !contribList(man).includes(c)),
    robustnessChange: pm.robustness !== man.robustness ? `${pm.robustness ?? "?"} -> ${man.robustness ?? "?"}` : null,
    backgroundChange: pm.background !== man.background ? `${pm.background} -> ${man.background}` : null,
    changedConsentFields: consentChanges(man, pm),
    changelogMentions: {},
    files,
  };
  // What the new CHANGELOG entry says (lines added since the previous version).
  const clNew = (() => {
    const a = prev.files.get("CHANGELOG.md")?.toString("utf8") ?? "", b = pkg.files.get("CHANGELOG.md")?.toString("utf8") ?? "";
    return diffLines(a.split("\n"), b.split("\n")).filter((o) => o.kind === "add").map((o) => o.text).join("\n").toLowerCase();
  })();
  // Whole words only ("README" is not "read"), with a curated keyword list per permission; generic
  // name parts (read, user, advanced, system, steam, apps) never count on their own.
  const word = (w: string) => new RegExp(`(?<![a-z0-9_])${w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&").replace(/ /g, "\\s+")}(?![a-z0-9_])`, "i").test(clNew);
  const mentions = (name: string) => {
    const w = name.toLowerCase();
    if (word(w)) return true;
    const keys = CHANGELOG_KEYWORDS[name];
    if (keys) return keys.some((k) => (k instanceof RegExp ? k.test(clNew) : word(k)));
    return w.split(".").filter((x) => x.length > 3 && !GENERIC_NAME_PARTS.has(x)).some(word);
  };
  const L = (needle: string) => { const i = mtext.indexOf(JSON.stringify(needle)); return i === -1 ? 1 : mtext.slice(0, i).split("\n").length; };
  const diffFinding = (sev: Severity, rule: string, line: number, msg: string, ev: string) => raw.push({ rule, severity: sev, category: "update-diff", file: "manifest.json", line, message: msg, evidence: ev });
  for (const p of d.addedPermissions) {
    const m = mentions(p);
    d.changelogMentions[p] = m;
    const hw = HARDWARE_CONSENT_PERMISSIONS.includes(p) ? "; it allows hardware writes or automatic hardware changes" : "";
    diffFinding(SENSITIVE_PERMISSIONS.has(p) && !m ? "high" : "medium", "diff.added-permission", L(p), `update adds permission "${p}"${m ? " (the changelog mentions it)" : " with no mention in the changelog"}${hw}; users must consent again (§4)`, p);
  }
  for (const h of d.addedHosts) {
    const m = mentions(h) || (pm.contactedHosts.length === 0 && /\b(network|online|server|internet|sync|upload|download|fetch|images?|media)\b/.test(clNew));
    d.changelogMentions[h] = m;
    const media = !man.network.includes(h);
    diffFinding(m ? "medium" : "high", "diff.added-host", L(h), `update adds ${media ? "media" : "network"} host ${h}${pm.contactedHosts.length === 0 ? " (the approved version contacted no servers)" : ""}${m ? "" : " with no mention in the changelog"}`, h);
  }
  // Consent fields other than permissions and host lists (§3.2): what each change lets the update do.
  const lists = (a: readonly string[], b: readonly string[]) => a.filter((x) => !b.includes(x));
  for (const e of man.networkEntries) {
    const old = pm.networkEntries.find((x) => x.host === e.host);
    if (!old) continue;
    if (old.when && !e.when) diffFinding("medium", "diff.network-ungated", L(e.host), `host ${e.host} is no longer gated by setting "${old.when}": the update contacts it even for users who left that toggle off`, e.host);
    else if (old.when !== e.when || old.reason !== e.reason) diffFinding("low", "diff.consent-field", L(e.host), `network entry ${e.host} changes its ${old.when !== e.when ? "gating toggle" : "consent reason"}`, e.host);
  }
  for (const g of lists([...man.media.images, ...man.media.video].filter((x) => x.startsWith("@")), [...pm.media.images, ...pm.media.video])) diffFinding("low", "diff.media-group", L(g), `update adds media group ${g} (remote images from Valve's media hosts)`, g);
  const newEvents = lists(man.events, pm.events);
  if (newEvents.length) diffFinding(mentions("events") || newEvents.every(mentions) ? "low" : "medium", "diff.events", L(newEvents[0]!), `update adds manifest events ${newEvents.join(", ")}: the host starts the plugin for them even when it is not open`, newEvents.join(","));
  const vars = (s: CheckReport["manifest"]) => new Map((s.launchOptions?.vars ?? []).map((v) => [v.name, v.values]));
  const nv = vars(man), ov = vars(pm);
  for (const [name, values] of nv) {
    if (ov.get(name) === values) continue;
    const loader = name === "WINEDLLOVERRIDES" || name === "DXVK_CONFIG";
    diffFinding(loader && !mentions(name) ? "high" : "medium", "diff.launch-options", L(name), `update ${ov.has(name) ? `changes the values the plugin may write into ${name} (${ov.get(name)} -> ${values})` : `lets the plugin write ${name} into game launch options (${values})`}${loader ? "; it decides which DLLs and settings games load" : ""}${mentions(name) ? "" : ", with no mention in the changelog"}`, name);
  }
  for (const a of lists(man.launchOptions?.args ?? [], pm.launchOptions?.args ?? [])) diffFinding("medium", "diff.launch-options", L(a), `update lets the plugin add the launch argument ${a} to games`, a);
  const sensitiveAdvisory = (rule: string, v: string) => raw.some((f) => f.rule === rule && f.evidence === v);
  for (const [field, rule] of [["homeRead", "manifest.home-read-sensitive"], ["systemRead", "manifest.system-read-sensitive"], ["envRead", "manifest.env-read-identifying"], ["userUnits", ""]] as const) {
    for (const v of lists(man[field], pm[field])) {
      const hot = !!rule && sensitiveAdvisory(rule, v);
      diffFinding(hot ? "high" : "medium", "diff.scoped-read", L(v), `update adds ${field} ${v}: new read access outside the plugin's own data${hot ? " (see the advisory on this entry)" : ""}`, v);
    }
  }
  for (const ins of man.instructions) {
    const old = pm.instructions.find((x) => x.id === ins.id);
    if (old && JSON.stringify(old) === JSON.stringify(ins)) continue;
    const step = (s: CheckReport["manifest"]["instructions"][number]["steps"][number]) => `${s.command ?? ""}|${s.url ?? ""}|${s.sha256 ?? ""}`;
    const gained = !old
      ? [ins.admin ? "an administrator card" : "", ins.steps.some((s) => s.runsCode) ? "a step that downloads or runs code" : "", ins.steps.some((s) => s.url) ? "a download URL" : ""].filter(Boolean)
      : [ins.admin && !old.admin ? "admin: true" : "", ins.steps.some((s) => s.runsCode && !old.steps.some((o) => o.runsCode && o.command === s.command)) ? "a step that downloads or runs code" : "",
        ins.steps.some((s) => s.url && !old.steps.some((o) => o.url === s.url)) ? "a new URL" : "", old.steps.some((o) => o.sha256 && !ins.steps.some((s) => s.sha256 === o.sha256)) ? "a lost sha256" : ""].filter(Boolean);
    const changedCmds = !old ? ins.steps.length : ins.steps.filter((s) => !old.steps.some((o) => step(o) === step(s))).length;
    diffFinding(gained.length ? "high" : "medium", "diff.instructions", L(ins.id), `update ${old ? "changes" : "adds"} the "Run this yourself" card "${ins.id}"${gained.length ? ` with ${gained.join(", ")}` : ""}${changedCmds ? ` (${changedCmds} step${changedCmds > 1 ? "s" : ""} new or changed)` : ""}`, ins.id);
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

