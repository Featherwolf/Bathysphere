// SPDX-License-Identifier: GPL-2.0-or-later
// Markdown report for the one human approver: verdict, permissions (declared vs used vs
// justified), network hosts, findings with evidence snippets and line links, agreement between
// the deterministic and LLM stages, the update diff, and what the sandbox already prevents vs
// what review must catch. All submission-derived text is escaped: the report is read in CI and
// on GitHub, where raw HTML, links or images from a submission must not render.

import type { Bundle } from "./bundle.js";
import { deterministicOnlyVerdict, type LlmFinding, type LlmResult, type Recommendation } from "./llm.js";
import { PERMISSION_METHODS, ROBUSTNESS_LABEL } from "./spec.js";
import { visible } from "./text-scan.js";
import { type CheckReport, type Finding, type Severity, SEV_RANK } from "./types.js";

export interface ReportInput {
  check: CheckReport;
  llm: LlmResult | null;
  bundle?: Pick<Bundle, "nonce" | "sha256" | "chars" | "truncated" | "files"> | null;
  files: ReadonlyMap<string, Buffer>;
  /** Prefix for line links, e.g. https://github.com/o/r/blob/<commit>; default: relative paths. */
  linkBase?: string;
  /** Why the LLM stage did not run, when it did not. */
  llmSkippedReason?: string;
}

const SEV_ICON: Record<Severity, string> = { critical: "CRITICAL", high: "HIGH", medium: "MEDIUM", low: "low", info: "info" };
const REC_TEXT: Record<Recommendation, string> = {
  approve: "APPROVE", "needs-changes": "NEEDS CHANGES", reject: "REJECT", "human-review": "HUMAN REVIEW REQUIRED",
};

/** Escape untrusted text for inline Markdown (no HTML, links, images, emphasis or table breaks). */
export function md(s: string | null | undefined, max = 600): string {
  let t = visible(String(s ?? "")).replace(/\r?\n/g, " ").replace(/\s+/g, " ").trim();
  if (t.length > max) t = t.slice(0, max - 1) + "…";
  return t.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/([\\`*_[\]|!#~{}])/g, "\\$1");
}

function codeBlock(text: string, lang = ""): string {
  const longest = Math.max(2, ...[...text.matchAll(/`+/g)].map((m) => m[0].length));
  const fence = "`".repeat(longest + 1);
  return `${fence}${lang}\n${text}\n${fence}`;
}

function link(input: ReportInput, file: string, line: number): string {
  const label = line > 0 ? `${file}:${line}` : file || "(package)";
  if (!file) return md(label);
  const safe = file.replace(/[^A-Za-z0-9._/-]/g, "_");
  const href = `${input.linkBase ? input.linkBase.replace(/\/$/, "") + "/" : ""}${safe}${line > 0 ? `#L${line}` : ""}`;
  return `[${md(label)}](${href})`;
}

function snippet(files: ReadonlyMap<string, Buffer>, file: string, line: number, ctx = 2): string | null {
  const buf = files.get(file);
  if (!buf || line <= 0 || buf.includes(0)) return null;
  const lines = buf.toString("utf8").split("\n");
  if (line > lines.length) return null;
  const lo = Math.max(1, line - ctx), hi = Math.min(lines.length, line + ctx);
  const w = String(hi).length;
  const out: string[] = [];
  for (let i = lo; i <= hi; i++) {
    let l = visible(lines[i - 1] ?? "");
    if (l.length > 240) l = l.slice(0, 239) + "…";
    out.push(`${i === line ? ">" : " "} ${String(i).padStart(w)} | ${l}`);
  }
  return codeBlock(out.join("\n"));
}

function normFile(f: string): string {
  return f.replace(/^\.?\//, "").replace(/^(next|package)\//, "");
}

export interface Agreement {
  both: { llm: LlmFinding; det: Finding[] }[];
  llmOnly: LlmFinding[];
  detOnly: Finding[];
}

/** Match LLM findings to deterministic ones: same file and within 3 lines (manifest: same quoted value or line). */
export function agreement(check: CheckReport, llm: LlmResult | null): Agreement {
  const det = check.findings;
  const used = new Set<string>();
  const both: Agreement["both"] = [];
  const llmOnly: LlmFinding[] = [];
  for (const f of llm?.findings ?? []) {
    const file = normFile(f.file);
    const matches = det.filter((d) => {
      if (normFile(d.file) !== file) return false;
      if (file === "manifest.json") return d.line === f.line || (!!d.evidence && f.evidence.includes(d.evidence)) || (!!d.evidence && f.explanation.includes(d.evidence));
      return d.line > 0 && f.line > 0 && Math.abs(d.line - f.line) <= 3;
    });
    if (matches.length) { both.push({ llm: f, det: matches }); for (const m of matches) used.add(m.id); }
    else llmOnly.push(f);
  }
  const detOnly = det.filter((d) => !used.has(d.id));
  return { both, llmOnly, detOnly };
}

export function renderReport(input: ReportInput): string {
  const { check } = input;
  const m = check.manifest;
  // An LLM result for another package (a stale llm.json) must not decide this one.
  const llmMismatch = !!input.llm && input.llm.contentSha256 !== check.input.contentSha256;
  const llm = llmMismatch ? null : input.llm;
  const verdict = llm ? llm.verdict : deterministicOnlyVerdict(check, llmMismatch ? "the LLM result given is for a different package (content digest mismatch)" : input.llmSkippedReason ?? "not requested");
  const out: string[] = [];
  const title = `${m.name ?? "(unnamed)"} ${m.version ?? ""}`.trim();
  out.push(`# Review report: ${md(title)}`);
  out.push("");
  out.push(`Plugin id \`${md(m.id ?? "?")}\`${check.previous ? ` · update from ${md(check.previous.version ?? "?")}` : " · new submission"} · licence ${md(m.license ?? "?")} · robustness: ${md(ROBUSTNESS_LABEL[m.robustness ?? ""] ?? m.robustness ?? "?")} (layers ${m.layers.join(", ")})${m.background ? " · runs in the background" : ""}`);
  out.push("");

  // ---- verdict
  out.push("## Verdict");
  out.push("");
  out.push(`**${REC_TEXT[verdict.recommendation]}**`);
  out.push("");
  if (verdict.summary) { out.push(`> ${md(verdict.summary, 1500)}`); out.push(""); }
  out.push("Why:");
  for (const r of verdict.reasons) out.push(`- ${md(r, 400)}`);
  if (llm?.modelVerdict && llm.modelVerdict.recommendation !== verdict.recommendation) out.push(`- the model itself recommended **${REC_TEXT[llm.modelVerdict.recommendation]}**; pipeline policy changed it`);
  out.push(`- deterministic route: **${check.route}** (${md(check.routeReasons.join("; "))})`);
  out.push("");
  const detCounts = countBy(check.findings.map((f) => f.severity));
  const llmCounts = countBy((llm?.findings ?? []).map((f) => f.severity));
  out.push("| | critical | high | medium | low | info |");
  out.push("|---|---|---|---|---|---|");
  out.push(`| deterministic findings | ${(["critical", "high", "medium", "low", "info"] as Severity[]).map((s) => detCounts[s] ?? 0).join(" | ")} |`);
  if (llm) out.push(`| LLM findings (after refuter) | ${(["critical", "high", "medium", "low", "info"] as Severity[]).map((s) => llmCounts[s] ?? 0).join(" | ")} |`);
  out.push("");
  if (llm?.behaviour) {
    out.push("**What it does (LLM):** " + md(llm.behaviour.what_it_does, 1200));
    out.push("");
    out.push("**Data leaving the device (LLM):** " + (llm.behaviour.data_leaving_device.length ? llm.behaviour.data_leaving_device.map((d) => md(d, 200)).join("; ") : "none reported"));
    out.push("");
  }
  if (llmMismatch) out.push(`**The LLM result given was produced for a different package (content sha256 \`${md(input.llm!.contentSha256 ?? "none")}\`, this package \`${check.input.contentSha256}\`); it was ignored.**`, "");
  else if (!llm) out.push(`_LLM stage not run: ${md(input.llmSkippedReason ?? "not requested")}._`, "");

  // ---- permissions
  out.push("## Permissions");
  out.push("");
  if (!check.permissions.length) out.push("No permissions declared or used.");
  else {
    out.push("| permission | declared | used in live code | justified (LLM) | allows | layer |");
    out.push("|---|---|---|---|---|---|");
    for (const p of check.permissions) {
      const liveEv = p.evidence.filter((e) => !e.dead);
      const callSites = liveEv.filter((e) => e.kind !== "wrapper" && e.kind !== "bridge");
      const ev = (callSites.length ? callSites : liveEv).slice(0, 3).map((e) => link(input, e.file, e.line)).join(", ");
      const used = p.used ? `yes (${ev})` : p.onlyInDeadCode ? `no (only in dead code: ${p.evidence.slice(0, 2).map((e) => link(input, e.file, e.line)).join(", ")})` : "**no**";
      const lj = llm?.permissions.find((x) => x.permission === p.permission);
      const just = lj ? `${lj.justified ? "yes" : "**no**"}: ${md(lj.reason, 160)}` : llm ? "(not assessed)" : "-";
      out.push(`| \`${p.permission}\` | ${p.declared ? "yes" : "**no**"} | ${used} | ${just} | ${(PERMISSION_METHODS[p.permission] ?? []).join(", ") || "(widens other calls)"} | ${p.layer} |`);
    }
  }
  for (const lp of llm?.permissions ?? []) {
    if (!check.permissions.some((p) => p.permission === lp.permission)) out.push("", `LLM mentions permission \`${md(lp.permission)}\`: ${lp.justified ? "justified" : "not justified"}: ${md(lp.reason, 200)}`);
  }
  out.push("");

  // ---- network
  out.push("## Network hosts");
  out.push("");
  const media = m.media ?? { images: [], video: [], hosts: [] };
  const groups = [...new Set([...media.images, ...media.video].filter((g) => g.startsWith("@")))];
  const contacted = m.contactedHosts ?? m.network;
  if (contacted.length || groups.length) {
    out.push(`Can contact these servers (shown at consent): ${[...contacted.map((h) => `\`${md(h)}\``), ...groups.map((g) => `\`${md(g)}\` (Valve's media hosts, images${media.video.includes(g) ? " and video" : ""} only)`)].join(", ")}.`);
    const gated = (m.networkEntries ?? []).filter((e) => e.when);
    if (gated.length) out.push(`Gated by a toggle (EPERM while off): ${gated.map((e) => `\`${md(e.host)}\` (setting \`${md(e.when)}\`)`).join(", ")}.`);
    out.push("");
  }
  if (!check.network.length && !groups.length) out.push("No network or media hosts declared or referenced. Nothing can leave the device over the network.");
  else if (check.network.length) {
    out.push("| host | declared | net.fetch sites | other references | notes |");
    out.push("|---|---|---|---|---|");
    for (const h of check.network) {
      const fetches = h.referenced.filter((r) => r.context === "fetch").slice(0, 4).map((r) => link(input, r.file, r.line)).join(", ") || "-";
      const other = h.referenced.filter((r) => r.context !== "fetch").slice(0, 4).map((r) => `${link(input, r.file, r.line)}${r.context === "doc" ? " (doc/comment)" : r.context === "media" ? " (remote media)" : ""}`).join(", ") || "-";
      out.push(`| \`${md(h.host, 120)}\` | ${h.declared ? "yes" : "**no**"} | ${fetches} | ${other} | ${md(h.notes.join("; "))} |`);
    }
  }
  if (check.computedFetches.length) {
    out.push("", "net.fetch calls whose host is computed at runtime:");
    for (const c of check.computedFetches.slice(0, 10)) out.push(`- ${link(input, c.file, c.line)}: \`${md(c.expression, 160)}\``);
  }
  if (llm?.behaviour?.network_destinations.length) out.push("", "Destinations named by the LLM: " + llm.behaviour.network_destinations.map((d) => md(d, 160)).join("; "));
  out.push("");
  if (check.dataFlows.length) {
    out.push("### Data flows found by the deterministic stage", "");
    for (const f of check.dataFlows) {
      const reads = [...new Map(f.sourceLocs.map((l) => [`${l.file}:${l.line}`, l])).values()].slice(0, 4);
      out.push(`- **${md(f.sources.join(" + "))}** -> ${md(f.sink)} at ${link(input, f.file, f.line)}${f.userInitiated ? " (after a user action)" : ""}${reads.length ? `; read at ${reads.map((l) => link(input, l.file, l.line)).join(", ")}` : ""}`);
    }
    out.push("");
  }

  // ---- update diff
  if (check.diff) {
    const d = check.diff;
    out.push(`## Changes since the approved version (${md(d.previousVersion ?? "?")})`, "");
    const lst = (xs: string[]) => (xs.length ? xs.map((x) => `\`${md(x)}\``).join(", ") : "none");
    out.push(`- permissions added: ${d.addedPermissions.length ? d.addedPermissions.map((p) => `**\`${md(p)}\`**${d.changelogMentions[p] ? " (in changelog)" : " (not in changelog)"}`).join(", ") : "none"}; removed: ${lst(d.removedPermissions)}`);
    out.push(`- network hosts added: ${d.addedHosts.length ? d.addedHosts.map((h) => `**\`${md(h)}\`**${d.changelogMentions[h] ? " (in changelog)" : " (not in changelog)"}`).join(", ") : "none"}; removed: ${lst(d.removedHosts)}`);
    out.push(`- contributions added: ${lst(d.addedContributions)}; removed: ${lst(d.removedContributions)}`);
    if (d.changedConsentFields?.length) out.push(`- consent fields changed (new consent needed): ${lst(d.changedConsentFields)}`);
    if (d.robustnessChange) out.push(`- robustness: ${md(d.robustnessChange)}`);
    if (d.backgroundChange) out.push(`- background: ${md(d.backgroundChange)}`);
    out.push("", "| file | change | lines added | lines removed |", "|---|---|---|---|");
    for (const f of d.files.filter((x) => x.status !== "unchanged")) out.push(`| ${md(f.file)} | ${f.status === "added" ? "**added**" : f.status}${f.binary ? " (binary)" : ""} | ${f.added} | ${f.removed} |`);
    const unchanged = d.files.filter((x) => x.status === "unchanged").length;
    if (unchanged) out.push("", `${unchanged} file(s) unchanged. Deterministic findings on unchanged lines are capped at low and marked "unchanged".`);
    out.push("");
  }

  // ---- findings
  const ag = agreement(check, llm);
  out.push("## Findings", "");
  const significant = (s: Severity) => SEV_RANK[s] >= SEV_RANK.medium;
  const llmSorted = [...(llm?.findings ?? [])].sort((a, b) => SEV_RANK[b.severity] - SEV_RANK[a.severity]);
  const matchOf = new Map(ag.both.map((b) => [b.llm.id, b.det]));
  if (llm) {
    out.push("### From the LLM review", "");
    if (!llmSorted.length) out.push(llm.review.status === "ok" ? "No findings." : `Not available (${md(llm.review.status)}).`, "");
    for (const f of llmSorted) {
      const sevLabel = f.severity !== f.original_severity ? `${SEV_ICON[f.severity]} (was ${f.original_severity})` : SEV_ICON[f.severity];
      const dets = matchOf.get(f.id) ?? [];
      out.push(`#### ${md(f.id)} · ${sevLabel} · ${md(f.category, 60)}${f.needs_human_look ? " · NEEDS HUMAN LOOK" : ""}`);
      out.push("");
      out.push(`${link(input, normFile(f.file), f.line)} · ${dets.length ? `also found by deterministic ${dets.map((d) => d.id).join(", ")}` : "LLM only"} · evidence ${f.evidence_check === "verified" ? "matches the cited line" : f.evidence_check === "nearby" ? "found near the cited line" : `**${f.evidence_check.replace(/-/g, " ")}** in the package`}`);
      out.push("");
      const sn = snippet(input.files, normFile(f.file), f.line);
      if (sn) out.push(sn, "");
      else if (f.evidence) out.push(codeBlock(visible(f.evidence).slice(0, 400)), "");
      out.push(md(f.explanation, 2000));
      if (f.permission_justified !== null) out.push("", `Permission justified: ${f.permission_justified ? "yes" : "**no**"}`);
      if (f.refuter) out.push("", `Refuter: ${md(f.refuter.verdict)}${f.refuter.verdict === "downgrade" ? ` to ${md(f.refuter.new_severity)}${f.refuter.applied ? "" : " (not applied)"}` : ""}: ${md(f.refuter.reason, 600)}`);
      out.push("");
    }
  }
  const detShown = ag.detOnly.filter((f) => significant(f.severity));
  out.push(llm ? "### Deterministic only (medium and above)" : "### Deterministic findings (medium and above)", "");
  if (!detShown.length) out.push("None.", "");
  for (const f of detShown) {
    out.push(`#### ${f.id} · ${SEV_ICON[f.severity]} · ${md(f.category)} · \`${f.rule}\`${f.unchanged ? " · unchanged" : ""}`);
    out.push("");
    out.push(`${link(input, f.file, f.line)}: ${md(f.message, 800)}${f.detail ? ` (${md(f.detail, 300)})` : ""}`);
    out.push("");
    const sn = snippet(input.files, f.file, f.line);
    if (sn) out.push(sn, "");
    else if (f.evidence) out.push(codeBlock(visible(f.evidence)), "");
    if (f.related?.length) out.push(`Related: ${f.related.slice(0, 5).map((r) => `${link(input, r.file, r.line)} (${md(r.note)})`).join(", ")}`, "");
  }
  const minor = ag.detOnly.filter((f) => !significant(f.severity));
  if (minor.length) {
    out.push(`<details><summary>${minor.length} low/info deterministic finding(s)</summary>`, "");
    out.push("| id | severity | rule | where | message |", "|---|---|---|---|---|");
    for (const f of minor) out.push(`| ${f.id} | ${f.severity} | \`${f.rule}\` | ${link(input, f.file, f.line)} | ${md(f.message, 300)} |`);
    out.push("", "</details>", "");
  }

  // ---- agreement
  if (llm) {
    out.push("## Deterministic vs LLM agreement", "");
    const detSig = check.findings.filter((f) => significant(f.severity));
    const detSigMatched = detSig.filter((f) => ag.both.some((b) => b.det.includes(f)));
    const llmSig = (llm.findings ?? []).filter((f) => significant(f.severity));
    out.push(`- found by both: ${ag.both.length} LLM finding(s) matched ${new Set(ag.both.flatMap((b) => b.det.map((d) => d.id))).size} deterministic finding(s)`);
    out.push(`- deterministic medium+ confirmed by the LLM: ${detSigMatched.length} of ${detSig.length}${detSig.length - detSigMatched.length ? ` (not mentioned by the LLM: ${detSig.filter((f) => !detSigMatched.includes(f)).map((f) => f.id).join(", ")})` : ""}`);
    out.push(`- LLM medium+ with no deterministic counterpart: ${llmSig.filter((f) => !matchOf.has(f.id)).map((f) => f.id).join(", ") || "none"} (semantic issues static rules cannot see, or false positives: check the evidence)`);
    const disagreements = ag.both.filter((b) => Math.abs(SEV_RANK[b.llm.severity] - Math.max(...b.det.map((d) => SEV_RANK[d.severity]))) >= 2);
    if (disagreements.length) out.push(`- severity disagreements (two or more levels): ${disagreements.map((b) => `${b.llm.id} ${b.llm.severity} vs ${b.det.map((d) => `${d.id} ${d.severity}`).join("/")}`).join("; ")}`);
    const unverified = llm.findings.filter((f) => f.evidence_check === "not-found" || f.evidence_check === "no-such-file" || f.evidence_check === "no-such-line");
    if (unverified.length) out.push(`- LLM evidence not found at the cited place: ${unverified.map((f) => f.id).join(", ")}`);
    out.push("");
  }

  // ---- sandbox vs review
  out.push("## What the sandbox already prevents, and what review must catch", "");
  const prevents = sandboxPrevents(check);
  const must = reviewMustCatch(check);
  out.push("**Already prevented at runtime (no need to review for it):**", "");
  for (const p of prevents) out.push(`- ${p}`);
  out.push("", "**Only review can catch (check these for this plugin):**", "");
  for (const p of must) out.push(`- ${p}`);
  out.push("");

  if (llm?.questions.length) {
    out.push("## Questions for the author (LLM draft)", "");
    for (const q of llm.questions) out.push(`- ${md(q, 500)}`);
    out.push("");
  }

  // ---- run details
  out.push("## Run details", "");
  out.push(`- tool: ${check.tool.name} ${check.tool.version}; checked ${check.generatedAt}`);
  out.push(`- input: ${md(check.input.kind)}${check.input.sha256 ? ` sha256 \`${check.input.sha256}\`` : ""}; content sha256 \`${check.input.contentSha256}\`${check.previous?.sha256 ? `; previous sha256 \`${check.previous.sha256}\`` : ""}`);
  out.push(`- files: ${check.stats.files}, ${check.stats.bytes} bytes, ${check.stats.codeLines} code lines; main.js parsed: ${check.stats.parsedJs}${check.stats.skipped.length ? `; skipped: ${check.stats.skipped.map((s) => md(s)).join(", ")}` : ""}`);
  out.push(`- manifest schema: ${check.manifest.schemaChecked ? "checked against schemas/manifest.schema.json" : "built-in §3.2 rules only (no schema file found)"}; bathys-proto (wasm): ${check.manifest.protoChecked === true ? "accepts it" : check.manifest.protoChecked === false ? "**refuses it**" : "not available (built-in rules only)"}`);
  if (input.bundle) out.push(`- LLM bundle: ${input.bundle.chars} chars, sha256 \`${input.bundle.sha256}\`, nonce \`${input.bundle.nonce}\`${input.bundle.truncated ? ", **truncated**" : ""}`);
  if (llm) {
    const stage = (name: string, s: LlmResult["review"]) => `- ${name}: ${s.status}${s.model ? ` on ${md(s.model)}` : ""}${s.fallbackUsed ? " (served by a fallback model after a refusal)" : ""}${s.detail ? `: ${md(s.detail, 300)}` : ""}${s.usage ? `; tokens in ${s.usage.inputTokens} (cache read ${s.usage.cacheReadTokens}, write ${s.usage.cacheWriteTokens}), out ${s.usage.outputTokens}` : ""}${s.requestId ? `; request ${md(s.requestId)}` : ""}`;
    out.push(`- requested model: ${md(llm.requestedModel)}, effort ${llm.options.effort}`);
    out.push(stage("review pass", llm.review));
    out.push(stage("refuter pass", llm.refute));
    if (llm.refute.ignored.length) out.push(`- refuter items not applied: ${llm.refute.ignored.map((i) => `${md(i.id)} (${md(i.reason, 120)})`).join("; ")}`);
    if (llm.refute.notAssessed.length && llm.refute.status === "ok") out.push(`- findings the refuter did not assess (kept as is): ${llm.refute.notAssessed.map((i) => md(i)).join(", ")}`);
  }
  out.push("");
  return out.join("\n");
}

function countBy(xs: string[]): Record<string, number> {
  const o: Record<string, number> = {};
  for (const x of xs) o[x] = (o[x] ?? 0) + 1;
  return o;
}

export function sandboxPrevents(c: CheckReport): string[] {
  const perms = new Set(c.manifest.permissions);
  const m = c.manifest;
  const scoped = [...(m.homeRead ?? []), ...(m.systemRead ?? [])];
  const out = [
    `reading or writing files outside the plugin's own data (Steam credentials, SSH keys, other plugins, persistence in autostart/systemd): the plugin has no filesystem of its own (wasm + bwrap + Landlock)${scoped.length ? `; the only other files it can read are the declared ${scoped.map((p) => `\`${md(p)}\``).join(", ")}` : ""}`,
    "running programs, opening sockets or reaching local services: seccomp and the wasm runtime have no process or socket access; instruction cards are only shown, never run",
    "loading code that was not reviewed: eval, the Function constructor and dynamic import are disabled, and the runtime has no module loader",
    `injecting HTML or script into Steam or reading Steam's UI: the UI is a declarative tree the host draws${(m.media?.images.length ?? 0) || (m.media?.video.length ?? 0) ? "; remote images and video come only from the declared media hosts, fetched and re-encoded by hostd" : "; with no media hosts declared, images are asset: or data: only"}`,
    `using any broker method without its permission: calls outside ${perms.size ? [...perms].map((p) => `\`${p}\``).join(", ") : "the always-allowed set"} fail with EPERM, and an update that adds permissions or changes a consent field needs new consent`,
  ];
  const hosts = m.contactedHosts ?? m.network;
  if (hosts.length) out.push(`network traffic anywhere except https://${hosts.map((h) => `\`${md(h)}\``).join(", https://")} on port 443 to public IPs (no subdomains, no redirects, no cookies)`);
  else out.push("sending anything with net.fetch: no network or media hosts are declared, so net.fetch always fails");
  if (perms.has("system.performance") || perms.has("system.battery") || perms.has("system.power.advanced") || perms.has("system.fan")) out.push("hardware settings outside the backend's ranges (out-of-range values are refused with EINVAL, never clamped), sets without an open surface of the plugin, and the first non-default fan mode or charge behaviour without the host's own confirmation");
  if (perms.has("steam.apps.launchOptions")) out.push("writing launch options other than the declared variables and arguments, or values outside their regex and [A-Za-z0-9_.,:=+@^-]");
  if (perms.has("notifications")) out.push("toast floods (rate-limited to 1/s and 10/min)");
  out.push("busy-looping forever (the runtime traps after 2 s without yielding) and unbounded memory use (wasm memory cap)");
  return out;
}

export function reviewMustCatch(c: CheckReport): string[] {
  const perms = new Set(c.manifest.permissions);
  const m = c.manifest;
  const contacted = m.contactedHosts ?? m.network;
  const hosts = contacted.map((h) => `\`${md(h)}\``).join(", ");
  const out: string[] = [];
  if (contacted.length) {
    const can = [perms.has("steam.user.read") ? "the SteamID and persona (linking them to network traffic identifies the user)" : "", perms.has("steam.apps.read") ? "the whole game library and playtime" : "", perms.has("system.info") ? "device details" : "", perms.has("secrets") ? "stored secrets" : "", perms.has("files.plugin") ? "its files" : "",
      perms.has("steam.apps.launchOptions") ? "every game's launch options" : "", perms.has("steam.shortcuts.read") ? "non-Steam shortcut command lines" : "", perms.has("session.env.read") ? "environment variables" : "", perms.has("fs.home.read") || perms.has("fs.system.read") ? "the declared home/system files" : "", perms.has("steam.gamefiles.read") ? "game files" : ""].filter(Boolean);
    out.push(`what is sent to ${hosts} (with net.fetch or in remote image URLs), and whether the README and UI say so truthfully${can.length ? ` (this plugin can read ${can.join("; ")})` : ""}`);
    out.push(`whether responses from ${hosts} can steer behaviour after approval (remote config switching features, values passed into privileged calls, copyable commands, URLs to open)`);
  }
  if (perms.has("system.performance") || perms.has("system.battery") || perms.has("system.power.advanced") || perms.has("system.fan")) out.push("hidden or remote-driven hardware changes (TDP, GPU, fan, CPU limits, charge behaviour; within the backend's ranges they can still drain the battery, run hot or throttle games)");
  if (perms.has("system.profiles")) out.push("which automatic hardware rules the plugin installs with system.profiles, and when they apply");
  if (perms.has("steam.apps.launchOptions")) out.push("which launch variables and arguments the plugin sets, for which games, and why (WINEDLLOVERRIDES and DXVK_CONFIG decide what games load)");
  if ((m.instructions ?? []).length) out.push("the \"Run this yourself\" instruction cards: root commands, steps that download or run code, and download URLs without sha256");
  if (m.actions?.length) out.push(`when the plugin runs its root actions (${m.actions.map((a) => md(a, 200)).join("; ")}), and whether its UI says what each does`);
  if (perms.has("steam.apps.launch")) out.push("game launches that are not a direct result of a user action");
  if (perms.has("clipboard.write")) out.push("clipboard content the user did not ask for (swapped links, phishing URLs)");
  if (perms.has("ui.openUrl")) out.push("which URLs the plugin offers to open and whether a server chooses them");
  if (perms.has("notifications")) out.push("scam, lure or impersonating text in toasts");
  if (perms.has("secrets")) out.push("where stored secrets go (only to the service they belong to)");
  if (perms.has("steam.artwork")) out.push("what artwork is written (offensive or misleading images replace the user's library art)");
  if (perms.has("steam.shim")) out.push("which Steam client methods it calls through the L2 contract, and why");
  out.push("credential or Steam Guard prompts and other deceptive UI (labels that do not match what a control or an X/Y action does)");
  out.push("dormant behaviour: fixed dates, usage counters or flags that keep code paths inactive during review");
  out.push("obfuscated strings, encoded blobs and minified code that make the above hard to see");
  out.push("battery and storage abuse: fast polling, unbounded history, background work without need");
  out.push("permissions, hosts, events or scoped reads requested but not needed, and licence/provenance problems");
  if (c.diff) out.push("for this update: whether each change matches the CHANGELOG, and whether new permissions, hosts or consent fields are justified");
  return out;
}
