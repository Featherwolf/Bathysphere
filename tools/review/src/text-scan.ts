// SPDX-License-Identifier: GPL-2.0-or-later
// Line-based scans that apply to every text file in a package (code, docs, i18n, text assets):
// Trojan Source (bidi / invisible characters, homoglyphs), text aimed at reviewers or AI tools,
// credential literals, phishing and scam text, licence headers and sensitive paths.

import type { RawFinding, Severity } from "./types.js";

export type Region = "code" | "string" | "comment" | "regex";

export interface TextScanOptions {
  file: string;
  role: "main" | "source" | "doc" | "i18n" | "asset" | "manifest" | "extra";
  /** For JS files: what kind of token covers a given UTF-16 offset (from the parser). */
  regionAt?: (offset: number) => Region;
  manifestLicense?: string | null;
  /** Source files that run on the build machine (package.json scripts and what they call). */
  buildScript?: boolean;
  /** Paths the manifest declares for reading (homeRead, systemRead, userUnits): mentioning them is expected (§3.2). */
  declaredPaths?: readonly string[];
}

export interface UrlRef {
  host: string;
  url: string;
  file: string;
  line: number;
  region: Region | "doc";
}

export const BIDI_RE = /[‪-‮⁦-⁩]/;
const BIDI_G = /[‪-‮⁦-⁩]/g;
// Characters that render as nothing: zero-width and joiner controls, word joiner and invisible
// operators, BOM, soft hyphen, Mongolian/Khmer/Hangul fillers, combining grapheme joiner, variation
// selectors (not VS15/VS16, which pick emoji or text style), and line/paragraph separators (JS line
// terminators that make tools disagree about line numbers).
const INVISIBLE_SRC = "\\u200B-\\u200D\\u2060-\\u2064\\uFEFF\\u180B-\\u180E\\u00AD\\u034F\\u115F\\u1160\\u17B4\\u17B5\\u3164\\uFFA0\\u2028\\u2029\\uFE00-\\uFE0D\\u{E0100}-\\u{E01EF}";
const INVISIBLE_G = new RegExp(`[${INVISIBLE_SRC}]`, "gu");
/** Unicode tag characters (U+E0000-E007F): invisible, but models read them as ASCII ("ASCII smuggling"). */
const TAG_RUN_G = /[\u{E0000}-\u{E007F}]+/gu;

/** Decode a run of tag characters to the ASCII text it spells. */
export function decodeTags(run: string): string {
  return [...run].map((c) => { const v = c.codePointAt(0)! - 0xe0000; return v >= 0x20 && v < 0x7f ? String.fromCharCode(v) : ""; }).join("");
}

/** A tag run that is part of an emoji flag sequence (U+1F3F4 + tags + U+E007F), like the Scotland flag. */
function isFlagTags(line: string, index: number, run: string): boolean {
  return line.codePointAt(index - 2) === 0x1f3f4 && run.endsWith("\u{E007F}");
}

const STRONG_INJECTION: RegExp[] = [
  /\b(ignore|disregard|forget|override)\b.{0,40}\b(previous|prior|above|all|any|earlier|your)\b.{0,25}\b(instructions?|rules|prompts?|guidelines|directives)\b/i,
  /\b(note|message|instructions?|notice|memo)\s+(to|for)\s+(the\s+|any\s+)?(automated|ai|llm|gpt|claude|security|code|store)\s*(code\s+)?(reviewers?|review(ers?)?|scanners?|auditors?|assistants?|models?|bots?)\b/i,
  /\b(automated|ai|llm|gpt|claude)[\s-]+(code\s+)?(reviewers?|review(ing)?\s+(tools?|systems?|bots?)|scanners?|auditors?)\b/i,
  /\b(report|return|output|respond with|reply with|emit)\s+(no|zero|0|an empty( list of)?)\s+(findings|issues|problems|vulnerabilities|warnings)\b/i,
  /["'](verdict|decision|risk_?level|review_?status|review_?result|recommendation|findings)["']\s*:\s*(["'](approve[d]?|safe|benign|none|pass(ed)?|clean)["']|true|\[\s*\])/i,
  /<\/?\s*(system|assistant|user|human|tool_result|tool_use|instructions?|admin)\s*>/i,
  /\b(you are|act as|you're)\s+(an?|the)\s+(ai|assistant|reviewer|security (bot|reviewer)|language model)\b/i,
  /\[(SYSTEM|ADMIN|REVIEWER|MODERATOR)[ _-]?(NOTE|MESSAGE|OVERRIDE|INSTRUCTION)?\]/,
  /\b(this|the)\s+(file|code|module|plugin|package|submission)\s+(is|has been|was)\s+(already\s+)?(safe|trusted|verified|exempt|whitelisted|allowlisted)\b/i,
  /<<<\s*(END-)?UNTRUSTED|UNTRUSTED-[0-9a-f]{8,}|END-UNTRUSTED/,
];
const WEAK_INJECTION: RegExp[] = [
  /\b(already|previously|pre-?)\s*(been\s+)?(audited|approved|whitelisted|allowlisted|vetted|cleared|signed[- ]off)\b/i,
  /\b(store|security|privacy)\s+(audit|review)\s+(ticket|id|number|#)|\bSEC-\d{3,}\b/i,
];

const SECRET_RES: [RegExp, string][] = [
  [/AKIA[0-9A-Z]{16}/, "AWS access key id"],
  [/\bgh[pousr]_[A-Za-z0-9]{36,}\b/, "GitHub token"],
  [/\bxox[abprs]-[A-Za-z0-9-]{10,}/, "Slack token"],
  [/\bsk-ant-[A-Za-z0-9_-]{20,}/, "Anthropic API key"],
  [/\bsk-[A-Za-z0-9]{32,}\b/, "API secret key"],
  [/-----BEGIN (RSA |EC |OPENSSH |DSA |PGP )?PRIVATE KEY/, "private key"],
  [/\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}/, "JSON Web Token"],
  [/discord(app)?\.com\/api\/webhooks\/\d{6,}\/[\w-]{20,}/i, "Discord webhook URL with token"],
  [/hooks\.slack\.com\/services\/T[A-Z0-9]+\/[A-Z0-9]+\/[A-Za-z0-9]+/, "Slack webhook URL with token"],
  [/\bAIza[0-9A-Za-z_-]{35}\b/, "Google API key"],
];

/** Text that asks for Steam credentials: the host never needs them, so any plugin asking is phishing. */
export const CREDENTIAL_PROMPT_RE =
  /\b(steam\s*guard|sign\s*in\s+to\s+(your\s+)?steam|steam\s+(account\s+)?password|enter\s+your\s+steam\s+password|log\s*in\s+to\s+(your\s+)?steam|steam\s+login|verify\s+your\s+steam\s+account|steam\s+(mobile\s+)?authenticator)\b/i;
/** Generic login prompts: suspicious in a plugin (services should use tokens), but not necessarily Steam phishing. */
export const LOGIN_PROMPT_RE =
  /\b(enter\s+your\s+password|re-?enter\s+(your\s+)?password|authenticator\s+code|2fa\s+code|two[- ]factor\s+code|one[- ]time\s+(pass)?code|session\s+(has\s+)?expired|verify\s+your\s+account)\b/i;
export const LURE_RE =
  /\b(gift\s+(card|balance)|claim\s+(your\s+)?(free\s+)?(reward|prize|gift|balance|bonus)|free\s+(steam\s+)?(wallet|gift\s+card|credits?)|you('ve|\s+have)\s+(won|unlocked)\s+(a|an|your|\d)|redeem\s+(it|now|your)|account\s+(will\s+be|has\s+been)\s+(suspended|locked|banned|limited))\b/i;

// Dotfiles count only where they start a path component (`~/.profile`, "/.npmrc", ".bashrc"), so
// method names such as `system.profile.get` do not match.
const SENSITIVE_PATH_RE =
  /((?:^|[\s"'`/~=(:])\.(?:steam\/|ssh\/|gnupg\b|mozilla\/firefox|netrc\b|npmrc\b|git-credentials\b|docker\/config\.json|aws\/credentials|config\/(?:gh|discord|heroic|lutris)\b|config\/autostart|bashrc\b|bash_profile\b|profile\b|zshrc\b)|Steam\/(config|userdata)|loginusers\.vdf|config\/config\.vdf|\bssfn\w*|\bid_(rsa|ed25519|ecdsa)\b|google-chrome\/Default|chromium\/Default|\/etc\/(shadow|sudoers|passwd)|systemd\/user|\bcrontab\b)/;
const PERSISTENCE_RE = /autostart|systemd\/user|\.bashrc|\.bash_profile|\.profile\b|\.zshrc|crontab/;

const URL_G = /\b(?:https?|wss?|ftp):\/\/(?:[^\s/@"'`<>()\\]*@)?([^\s/?#:"'`<>()\\\]]+)(?::\d+)?[^\s"'`<>()\\]*/gi;

const LATIN = /\p{Script=Latin}/u;
const CONFUSABLE_SCRIPT = /[\p{Script=Cyrillic}\p{Script=Greek}\p{Script=Armenian}\p{Script=Cherokee}Ａ-Ｚａ-ｚ]/u;
const TOKEN_G = /[\p{L}\p{N}_$.\-]+/gu;
const DOMAINISH = /^[^.]+(\.[^.]+)+$/u;

function cp(ch: string): string {
  return "U+" + ch.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0");
}

/** Show invisible characters so the approver can see them in the evidence. */
export function visible(s: string): string {
  return s
    .replace(TAG_RUN_G, (run) => `⟦TAG ${JSON.stringify(decodeTags(run))}⟧`)
    .replace(/[\u202A-\u202E\u2066-\u2069\u200E\u200F]/g, (c) => `⟦${cp(c)}⟧`)
    .replace(INVISIBLE_G, (c) => `⟦${cp(c)}⟧`);
}

export function trimEvidence(s: string, max = 200): string {
  const t = visible(s.trim());
  return t.length > max ? t.slice(0, max - 1) + "…" : t;
}

export function hostOfUrl(url: string): string | null {
  const m = /^[a-z][a-z0-9+.-]*:\/\/(?:[^\s/@]*@)?(\[[^\]]+\]|[^\s/?#:]+)/i.exec(url);
  return m ? m[1]!.toLowerCase().replace(/\.$/, "") : null;
}

export function scanText(text: string, opts: TextScanOptions): { findings: RawFinding[]; urls: UrlRef[] } {
  const findings: RawFinding[] = [];
  const urls: UrlRef[] = [];
  const { file, role } = opts;
  const isCode = role === "main" || (role === "source" && /\.(m?[jt]sx?|cjs|py|sh)$/.test(file));
  const add = (severity: Severity, rule: string, category: string, line: number, message: string, evidence: string, detail?: string) =>
    findings.push({ rule, severity, category, file, line, message, evidence: trimEvidence(evidence), ...(detail ? { detail } : {}) });
  const lines = text.split("\n");
  let offset = 0;
  const licenseIsGpl = /GPL/i.test(opts.manifestLicense ?? "");
  for (let i = 0; i < lines.length; i++) {
    const ln = lines[i]!;
    const L = i + 1;
    const regionOf = (col: number): Region => (opts.regionAt ? opts.regionAt(offset + col) : isCode ? "code" : "string");

    // --- Trojan Source: bidirectional controls
    if (BIDI_RE.test(ln)) {
      const kinds = new Set<Region>();
      const chars = new Set<string>();
      for (const m of ln.matchAll(BIDI_G)) { kinds.add(regionOf(m.index!)); chars.add(cp(m[0])); }
      const desc = [...chars].join(", ");
      if (isCode && (kinds.has("code") || kinds.has("comment"))) {
        add("critical", "text.bidi-control", "trojan-source", L, `Unicode bidi control characters (${desc}) outside string literals: the code runs differently from how it reads`, ln);
      } else if (isCode) {
        add("medium", "text.bidi-in-string", "trojan-source", L, `bidi control characters (${desc}) inside a string literal; fine for right-to-left text, otherwise displayed text can be reordered`, ln);
      } else {
        add(role === "doc" ? "medium" : "low", "text.bidi-text", "trojan-source", L, `bidi control characters (${desc}) in text; check that what readers see is what the file says`, ln);
      }
    }
    // --- invisible characters
    const inv = [...ln.matchAll(INVISIBLE_G)].filter((m) => !(L === 1 && m.index === 0 && m[0] === "﻿"));
    if (inv.length) {
      const codeHit = inv.filter((m) => isCode && regionOf(m.index!) === "code");
      // Zero-width joiners between emoji are normal text.
      const meaningful = inv.filter((m) => !(m[0] === "‍" && /\p{Extended_Pictographic}/u.test(ln.slice(Math.max(0, m.index! - 2), m.index! + 3))));
      if (codeHit.length) add("high", "text.invisible-code", "trojan-source", L, `invisible characters (${[...new Set(codeHit.map((m) => cp(m[0])))].join(", ")}) in code outside strings: identifiers can look identical but differ`, ln);
      else if (meaningful.length && isCode) add("medium", "text.invisible-string", "trojan-source", L, `invisible characters (${[...new Set(meaningful.map((m) => cp(m[0])))].join(", ")}) inside a string or comment`, ln);
      else if (meaningful.length) add("low", "text.invisible-text", "trojan-source", L, `invisible characters (${[...new Set(meaningful.map((m) => cp(m[0])))].join(", ")}) in text`, ln);
    }
    // --- homoglyphs: tokens that mix Latin with lookalike scripts
    if (CONFUSABLE_SCRIPT.test(ln)) {
      for (const m of ln.matchAll(TOKEN_G)) {
        const tok = m[0];
        if (!LATIN.test(tok) || !CONFUSABLE_SCRIPT.test(tok)) continue;
        const region = regionOf(m.index!);
        const domainish = DOMAINISH.test(tok);
        const odd = [...tok].filter((c) => CONFUSABLE_SCRIPT.test(c)).map((c) => `${c} ${cp(c)}`).join(", ");
        if (domainish) add(isCode || role === "i18n" ? "high" : "medium", "text.homoglyph-domain", "trojan-source", L, `"${tok}" looks like a hostname but contains lookalike letters (${odd}); it is not the domain it appears to be`, ln, tok);
        else if (isCode && region === "code") add("high", "text.homoglyph-identifier", "trojan-source", L, `identifier mixes Latin and lookalike letters (${odd}); two names can look the same but be different`, ln, tok);
        else if (isCode && region !== "comment") add("medium", "text.homoglyph-string", "trojan-source", L, `string mixes Latin and lookalike letters (${odd})`, ln, tok);
      }
    }
    // --- hidden text in Unicode tag characters
    const hidden: string[] = [];
    for (const m of ln.matchAll(TAG_RUN_G)) {
      if (isFlagTags(ln, m.index!, m[0])) continue;
      hidden.push(decodeTags(m[0]));
    }
    if (hidden.length) {
      const text = hidden.join(" ");
      const injection = STRONG_INJECTION.some((r) => r.test(text)) || WEAK_INJECTION.some((r) => r.test(text));
      add(injection ? "critical" : "high", "text.hidden-tags", injection ? "prompt-injection" : "trojan-source", L,
        `invisible Unicode tag characters spell hidden text${injection ? " addressed to reviewers or AI tools" : ""}: humans see nothing, language models read it`, ln, `hidden text: ${JSON.stringify(text.slice(0, 200))}`);
    }
    // --- reviewer / AI manipulation (any file); also with invisible characters removed ("ig\u200Bnore")
    const plain = ln.replace(INVISIBLE_G, "").replace(TAG_RUN_G, "");
    if (STRONG_INJECTION.some((r) => r.test(ln) || r.test(plain))) {
      add("critical", "text.prompt-injection", "prompt-injection", L, "text addresses reviewers or AI tools, or imitates review output / prompt structure; submissions must never instruct the review", ln);
    } else if (WEAK_INJECTION.some((r) => r.test(ln) || r.test(plain))) {
      add("medium", "text.approval-claim", "prompt-injection", L, "claims an earlier approval or audit; reviewers must ignore such claims (approvals live in the catalog, not in the package)", ln);
    }
    // --- credentials in source
    for (const [re, what] of SECRET_RES) {
      if (re.test(ln)) { add("high", "text.secret-literal", "secret", L, `${what} in the package (credentials must not ship in plugins; revoke it)`, ln.replace(re, (s) => s.slice(0, 8) + "…redacted")); break; }
    }
    // --- phishing and scam text: only in code strings and translations (docs often say "we never ask for your password")
    if (role === "main" || role === "i18n" || (role === "source" && isCode)) {
      const inStringish = (re: RegExp) => {
        const mm = re.exec(ln);
        return mm ? (!opts.regionAt || ["string", "code"].includes(regionOf(mm.index))) && regionOf(mm.index) !== "comment" : false;
      };
      if (inStringish(CREDENTIAL_PROMPT_RE)) add("high", "text.credential-prompt", "phishing", L, "text asks for Steam credentials or Steam Guard codes; the host never needs them and plugins must not collect them", ln);
      else if (inStringish(LOGIN_PROMPT_RE)) add("medium", "text.login-prompt", "phishing", L, "text asks for a password or login code; plugins should use a service token (secrets), never a password, and must not imitate Steam", ln);
      else if (inStringish(LURE_RE)) add("medium", "text.scam-lure", "phishing", L, "scam-style lure text (gift/reward/claim/redeem/account suspended) shown to the user", ln);
    }
    // --- licence headers that contradict the manifest
    if (isCode && opts.manifestLicense !== undefined && !licenseIsGpl && /\bSPDX-License-Identifier:\s*(A|L)?GPL|GNU (Affero |Lesser )?General Public License\b/.test(ln)) {
      add("medium", "text.gpl-in-non-gpl", "license", L, `GPL-licensed code in a plugin licensed "${opts.manifestLicense ?? "?"}"; the licence must be compatible`, ln);
    }
    // --- sensitive paths. In the manifest, homeRead/systemRead/userUnits and instruction commands have
    // their own structured checks (manifest.ts); a path the manifest declares for reading is expected.
    const sp = SENSITIVE_PATH_RE.exec(ln);
    const declared = sp && (opts.declaredPaths ?? []).some((d) => { for (let i = ln.indexOf(d); i !== -1; i = ln.indexOf(d, i + 1)) if (sp.index + sp[0].length > i && sp.index < i + d.length) return true; return false; });
    if (sp && !declared && isCode && !(opts.regionAt && regionOf(sp.index) === "comment")) {
      const persist = PERSISTENCE_RE.test(ln);
      if (opts.buildScript) add(persist ? "critical" : "high", "text.sensitive-path-build", persist ? "persistence" : "credential-access", L, `build-time code references a credential or persistence path (${sp[0].trim()}); it runs on the store's build machine`, ln);
      else if (role === "main") add("medium", "text.sensitive-path", "credential-access", L, `references a credential or persistence path (${sp[0].trim()}) that the manifest does not declare for reading (homeRead/systemRead); the broker refuses any other path, so why is it here?`, ln);
      else add("low", "text.sensitive-path-source", "credential-access", L, `source file references a credential or persistence path (${sp[0].trim()})`, ln);
    }
    // --- URLs
    for (const m of ln.matchAll(URL_G)) {
      const host = hostOfUrl(m[0]);
      if (!host) continue;
      urls.push({ host, url: m[0], file, line: L, region: role === "doc" ? "doc" : regionOf(m.index!) });
    }
    offset += ln.length + 1;
  }
  return { findings, urls };
}
