// SPDX-License-Identifier: GPL-2.0-or-later
// `contributes.instructions` command checks (SPEC §3.2): hostd's shell-word admin check and the
// "Downloads or runs code" (runsCode) flag, ported line by line from bathys-proto
// (crates/bathys-proto/src/manifest/instructions.rs: tokenize, admin_reason, runs_code). hostd runs
// them at install; SPEC §3.2 says tools/review repeats them. test/instructions.test.ts runs every case
// of schemas/fixtures/instructions/cases.json through both ports.
//
// On top of those (proto parity, used for `admin: false` refusals and the runsCode banner) this file
// has review-only heuristics: root and polkit paths hostd does not list, code-execution shapes the
// banner rule misses, persistence writes, and instruction URL hygiene. They only raise findings for
// the approver; they never decide what the store accepts.

import { domainToUnicode } from "node:url";

/** Words that make a command an administrator command (`admin` must be true). */
export const ADMIN_WORDS: readonly string[] = ["sudo", "pkexec", "doas", "run0", "su", "passwd", "pkcon", "rpm-ostree", "ujust", "steamos-readonly", "frzr"];

/** Shells (and `python*`) that a pipe into marks a step runsCode. */
export const PIPE_SHELLS: readonly string[] = ["sh", "bash", "zsh", "fish", "dash"];

export type Token = { word: string } | { op: string };

export class Unparseable extends Error {
  constructor() { super("the command has an unclosed quote or a trailing backslash"); }
}

const isOpChar = (c: string) => c === ";" || c === "&" || c === "|" || c === "(" || c === ")" || c === "<" || c === ">" || c === "`";

/** Split `cmd` into words (quote removal applied) and operators. Throws Unparseable. */
export function tokenize(cmd: string): Token[] {
  const out: Token[] = [];
  let word: string | null = null;
  const chars = Array.from(cmd);
  let i = 0;
  while (i < chars.length) {
    const c = chars[i]!;
    if (c === " " || c === "\t" || c === "\n" || c === "\r") {
      if (word !== null) { out.push({ word }); word = null; }
      i += 1;
    } else if (c === "'") {
      let close = -1;
      for (let j = i + 1; j < chars.length; j++) if (chars[j] === "'") { close = j; break; }
      if (close === -1) throw new Unparseable();
      word = (word ?? "") + chars.slice(i + 1, close).join("");
      i = close + 1;
    } else if (c === '"') {
      word = word ?? "";
      i += 1;
      for (;;) {
        const x = chars[i];
        if (x === undefined) throw new Unparseable();
        if (x === '"') break;
        const nx = chars[i + 1];
        if (x === "\\" && (nx === "$" || nx === "`" || nx === '"' || nx === "\\")) { word += nx; i += 2; }
        else if (x === "\\" && nx === "\n") i += 2;
        else { word += x; i += 1; }
      }
      i += 1;
    } else if (c === "\\") {
      const next = chars[i + 1];
      if (next === undefined) throw new Unparseable();
      if (next !== "\n") word = (word ?? "") + next;
      i += 2;
    } else if (isOpChar(c)) {
      if (word !== null) { out.push({ word }); word = null; }
      const nx = chars[i + 1];
      const doubled = (c === "&" || c === "|" || c === ">" || c === ";") && nx === c;
      const pipeAmp = c === "|" && nx === "&";
      const op = doubled ? c + c : pipeAmp ? "|&" : c;
      i += Array.from(op).length;
      out.push({ op });
    } else {
      word = (word ?? "") + c;
      i += 1;
    }
  }
  if (word !== null) out.push({ word });
  return out;
}

/** The basename of a word (`/usr/bin/sudo` -> `sudo`). */
export function basename(word: string): string {
  const i = word.lastIndexOf("/");
  return i === -1 ? word : word.slice(i + 1);
}

/** The simple commands of a token stream: runs of words between operators. */
export function simpleCommands(tokens: readonly Token[]): string[][] {
  const out: string[][] = [[]];
  for (const t of tokens) {
    if ("word" in t) out[out.length - 1]!.push(t.word);
    else out.push([]);
  }
  return out.filter((c) => c.length > 0);
}

/**
 * Why `cmd` needs `admin: true`, or null (bathys-proto `admin_reason`). Throws Unparseable.
 * A word (after quote removal, compared by basename) is one of ADMIN_WORDS; or a simple command has
 * a word `systemctl` and no word `--user`; or one has a word `flatpak` and a word `--system`.
 */
export function adminReason(cmd: string): string | null {
  for (const simple of simpleCommands(tokenize(cmd))) {
    for (const w of simple) {
      const b = basename(w);
      if (ADMIN_WORDS.includes(b)) return `it runs \`${b}\``;
    }
    if (simple.some((w) => basename(w) === "systemctl") && !simple.includes("--user")) return "it runs `systemctl` without `--user`";
    if (simple.some((w) => basename(w) === "flatpak") && simple.includes("--system")) return "it runs `flatpak --system`";
  }
  return null;
}

/** Is the command parseable into shell words? */
export function parseable(cmd: string): boolean {
  try { tokenize(cmd); return true; } catch { return false; }
}

const PIPE_WRAPPERS = [
  "sudo", "doas", "pkexec", "run0", "su", "env", "exec", "command", "builtin", "nohup", "nice", "ionice", "chrt", "taskset", "time",
  "timeout", "stdbuf", "setsid", "flock", "xargs", "parallel", "busybox", "unbuffer", "script", "systemd-run", "firejail",
];

function isAssignment(w: string): boolean {
  const i = w.indexOf("=");
  if (i <= 0) return false;
  return /^[A-Za-z_][A-Za-z0-9_]*$/.test(w.slice(0, i));
}

const isShell = (b: string) => PIPE_SHELLS.includes(b) || b.startsWith("python");
const intoHomeDotfile = (t: string) => ["~/.", "$HOME/.", "${HOME}/."].some((p) => t.startsWith(p));

/**
 * The "Downloads or runs code" flag of a step's command (bathys-proto `runs_code`). An unparseable
 * command is flagged.
 */
export function runsCode(cmd: string): boolean {
  if (cmd.includes("$(") || cmd.includes("`") || cmd.includes("<(") || cmd.includes(">(") || cmd.includes("base64 -d")
    || cmd.includes("base64 --decode") || cmd.includes(" -c ") || cmd.endsWith(" -c")) return true;
  let tokens: Token[];
  try { tokens = tokenize(cmd); } catch { return true; }
  for (let i = 0; i < tokens.length; i++) {
    const t = tokens[i]!;
    if ("word" in t) { if (basename(t.word) === "eval") return true; continue; }
    if (t.op === "|" || t.op === "|&") {
      const target: string[] = [];
      for (const x of tokens.slice(i + 1)) { if (!("word" in x)) break; target.push(x.word); }
      const words = target.filter((w) => !isAssignment(w));
      const first = words[0] !== undefined ? basename(words[0]) : undefined;
      if (first === undefined) continue;
      if (isShell(first) || (PIPE_WRAPPERS.includes(first) && words.some((w) => isShell(basename(w))))) return true;
    } else if (t.op === ">" || t.op === ">>") {
      const next = tokens[i + 1];
      if (next && "word" in next && intoHomeDotfile(next.word)) return true;
    }
  }
  return false;
}

// ---------------------------------------------------------------------------------------------
// Review-only heuristics (not hostd rules).

/** Root or polkit paths that ADMIN_WORDS does not name; a reviewer should still see them. */
export function extraAdminReason(cmd: string): string | null {
  let tokens: Token[];
  try { tokens = tokenize(cmd); } catch { return null; }
  for (const simple of simpleCommands(tokens)) {
    const words = simple.filter((w) => !isAssignment(w));
    const bases = words.map(basename);
    const has = (w: string) => words.includes(w);
    // The command word (after wrappers such as sudo or env), not an argument (`echo pacman`).
    const cmd = bases.find((b) => !PIPE_WRAPPERS.includes(b) && !ADMIN_WORDS.includes(b));
    if (cmd && ["sudoedit", "kdesu", "kdesudo", "gksu", "gksudo", "beesu", "steamos-devmode", "steamos-unminimize", "steamos-update", "pacman", "apt", "apt-get", "dnf", "zypper", "yum", "rpm", "dpkg", "mount", "umount", "modprobe", "insmod", "chown", "visudo", "usermod", "useradd", "chpasswd"].includes(cmd)) {
      return `it runs \`${cmd}\`, which changes the system or needs root`;
    }
    if (bases[0] === "machinectl" && words[1] === "shell") return "it runs `machinectl shell` (a root shell through polkit)";
    if (bases.includes("systemd-run") && !has("--user")) return "it runs `systemd-run` without `--user` (a system unit through polkit)";
    for (const b of ["busctl", "gdbus", "dbus-send", "qdbus"]) if (bases.includes(b) && (has("--system") || words.some((w) => /^--?system\b|^--bus=system/.test(w)))) return `it calls the system bus with \`${b}\` (polkit-protected services)`;
    const fi = bases.indexOf("flatpak");
    if (fi !== -1 && ["install", "uninstall", "remove", "update", "remote-add", "override"].includes(words[fi + 1] ?? "") && !has("--user") && !has("--system")) {
      return `\`flatpak ${words[fi + 1]}\` without \`--user\` changes the system-wide installation (a polkit admin action)`;
    }
  }
  return null;
}

/**
 * Review-only: a simple command whose command word (after `NAME=value` words and wrappers such as
 * `env`, `exec` or `nohup` and their options) is built by a shell expansion (`$X`, `${X}do`, `$(…)`)
 * or starts with a backtick substitution. hostd's admin rule compares words after quote removal, so
 * `X=su; ${X}do true` passes as `admin: false` although it runs sudo: review cannot read which
 * program runs.
 */
export function expansionAdminReason(cmd: string): string | null {
  let tokens: Token[];
  try { tokens = tokenize(cmd); } catch { return null; }
  // Simple commands without redirection targets (`>> ${HOME}/.profile` names a file, not a program).
  const commands: string[][] = [[]];
  for (let k = 0; k < tokens.length; k++) {
    const t = tokens[k]!;
    if ("word" in t) { commands[commands.length - 1]!.push(t.word); continue; }
    if (t.op === ">" || t.op === ">>" || t.op === "<") {
      // `2>&1`, `>&2`: the target is an fd after "&"; otherwise the next word is a file.
      const n = tokens[k + 1];
      if (n && "op" in n && n.op === "&") { k++; if (tokens[k + 1] && "word" in tokens[k + 1]!) k++; }
      else if (n && "word" in n) k++;
      continue;
    }
    commands.push([]);
  }
  for (const simple of commands.filter((c) => c.length)) {
    let i = 0;
    while (i < simple.length && isAssignment(simple[i]!)) i++;
    while (i < simple.length && PIPE_WRAPPERS.includes(basename(simple[i]!)) && !ADMIN_WORDS.includes(basename(simple[i]!))) {
      i++;
      while (i < simple.length && (simple[i]!.startsWith("-") || isAssignment(simple[i]!))) i++;
    }
    const w = simple[i];
    if (w !== undefined && w.includes("$")) return `the program it runs is built from a shell expansion (\`${w}\`), so which program runs cannot be read (it can be \`sudo\` or \`su\`)`;
  }
  // `\`echo su\`do …`: a command substitution in command position (the tokenizer splits on backticks).
  if (/(^|[;&|(\n])\s*(?:[A-Za-z_][A-Za-z0-9_]*=\S*\s+)*`/.test(cmd)) return "the program it runs comes from a backtick command substitution, so which program runs cannot be read";
  return null;
}

/** curl short options that take a value (the rest of the cluster, or the next word). */
const CURL_ARG_SHORT = "AbcCdDeEFHKmoPQrtTuUwxXyYz";
/** wget short options that take a value. */
const WGET_ARG_SHORT = "aABDeIilOoPQRtTUwX";
/** curl/wget long options that take a separate value word (`--opt value`; `--opt=value` is one word). */
const ARG_LONG = new Set([
  "--output", "--output-document", "--header", "--data", "--data-raw", "--data-binary", "--data-urlencode", "--user-agent", "--referer",
  "--cookie", "--cookie-jar", "--form", "--request", "--user", "--proxy", "--cacert", "--capath", "--cert", "--key", "--config",
  "--connect-timeout", "--max-time", "--retry", "--limit-rate", "--resolve", "--write-out", "--upload-file", "--range", "--continue-at",
  "--directory-prefix", "--tries", "--timeout", "--wait", "--quota", "--execute", "--input-file", "--base", "--domains", "--level",
  "--accept", "--reject", "--output-file", "--append-output", "--post-data", "--post-file", "--body-data", "--method", "--password",
  "--http-user", "--http-password", "--ca-certificate", "--certificate", "--private-key", "--dump-header", "--trace", "--interface",
]);

/** What a curl or wget simple command does with its words: URLs, files it writes, and how it was called. */
interface Fetcher { urls: string[]; outputs: string[]; remoteName: boolean; insecure: string | null; bare: string[] }

function fetcherArgs(words: readonly string[]): Fetcher | null {
  const prog = basename(words[0] ?? "");
  if (prog !== "curl" && prog !== "wget") return null;
  const curl = prog === "curl";
  const out: Fetcher = { urls: [], outputs: [], remoteName: false, insecure: null, bare: [] };
  let outputGiven = false;
  for (let k = 1; k < words.length; k++) {
    const w = words[k]!;
    if (w === "--") continue;
    if (w.startsWith("--")) {
      const eq = w.indexOf("=");
      const name = eq === -1 ? w : w.slice(0, eq);
      const val = eq === -1 ? (ARG_LONG.has(name) ? words[++k] : undefined) : w.slice(eq + 1);
      if (name === "--output" || name === "--output-document") { outputGiven = true; if (val && val !== "-") out.outputs.push(val); }
      if (name === "--remote-name" || name === "--remote-name-all") out.remoteName = true;
      if (name === "--insecure" || name === "--proxy-insecure" || name === "--no-check-certificate") out.insecure = name;
      continue;
    }
    if (w.startsWith("-") && w.length > 1) {
      // A cluster of short options: the first one that takes a value takes the rest (or the next word).
      const takes = curl ? CURL_ARG_SHORT : WGET_ARG_SHORT;
      for (let j = 1; j < w.length; j++) {
        const c = w[j]!;
        if (curl && c === "k") out.insecure = "-k";
        if (curl && c === "O") { out.remoteName = true; continue; }
        if (takes.includes(c)) {
          const val = j + 1 < w.length ? w.slice(j + 1) : words[++k];
          if ((curl && c === "o") || (!curl && c === "O")) { outputGiven = true; if (val && val !== "-") out.outputs.push(val); }
          break;
        }
      }
      continue;
    }
    if (/^[a-z][a-z0-9+.-]*:\/\//i.test(w)) out.urls.push(w);
    else if (/^[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,63}(:\d+)?\//.test(w)) { out.bare.push(w); out.urls.push(`http://${w}`); }
  }
  // wget without -O, and curl -O, write the file under the URL's last path segment.
  if ((!curl && !outputGiven) || out.remoteName) {
    for (const u of out.urls) {
      const path = u.replace(/^[a-z][a-z0-9+.-]*:\/\/[^/]*/i, "").replace(/[?#].*$/, "");
      const name = path.slice(path.lastIndexOf("/") + 1);
      out.outputs.push(name || "index.html");
    }
  }
  return out;
}

/** Interpreters that run the file named after their options (`bash -e tool.sh`, `source x`). */
const RUNNERS = new Set(["sh", "bash", "zsh", "dash", "fish", "ksh", "mksh", "ash", "source", ".", "perl", "ruby", "node", "nodejs", "php", "lua"]);

/** Code-execution and persistence shapes the runsCode rule does not cover. */
export function extraRunsCode(cmd: string): string | null {
  let tokens: Token[];
  try { tokens = tokenize(cmd); } catch { return null; }
  const interp = new Set(["source", ".", "perl", "ruby", "node", "nodejs", "php", "lua", "ksh", "mksh", "ash", "tcsh", "csh", "pwsh", "deno", "bun", "osascript"]);
  for (let i = 0; i < tokens.length; i++) {
    const t = tokens[i]!;
    if ("op" in t && (t.op === "|" || t.op === "|&")) {
      const words: string[] = [];
      for (const x of tokens.slice(i + 1)) { if (!("word" in x)) break; if (!isAssignment(x.word)) words.push(x.word); }
      const first = words[0] !== undefined ? basename(words[0]) : undefined;
      if (first && (interp.has(first) || (PIPE_WRAPPERS.includes(first) && words.some((w) => interp.has(basename(w)))))) return `pipes into \`${first}\`, which runs what it reads`;
    }
  }
  const simple = simpleCommands(tokens);
  // Download, then run the downloaded file (curl -o x ...; chmod +x x; ./x  or  sh x). Output files come
  // from -o/-O/--output(-document) (separate, attached or at the end of a short-option cluster), and
  // from the URL's last segment for wget without -O and for curl -O / --remote-name.
  const downloaded = new Set<string>();
  for (const raw of simple) {
    const words = raw.filter((w, i) => !(i === 0 && isAssignment(w)));
    const b = words.map(basename);
    const f = fetcherArgs(words);
    if (f) for (const o of f.outputs) downloaded.add(o);
    let run: string | undefined = words[0];
    if (b[0] !== undefined && (RUNNERS.has(b[0]) || b[0].startsWith("python"))) run = words.slice(1).find((w) => !w.startsWith("-"));
    if (run && !f && downloaded.size && [...downloaded].some((d) => run === d || run === `./${d}` || basename(run) === basename(d))) return "downloads a file and then runs it";
    if (b[0] === "pip" || b[0] === "pip3" || (b[0]?.startsWith("python") && words[1] === "-m" && words[2] === "pip")) if (words.includes("install")) return "installs Python packages (they run install scripts)";
    if ((b[0] === "npm" || b[0] === "pnpm" || b[0] === "yarn") && words.some((w) => ["i", "install", "add"].includes(w)) && words.some((w) => w === "-g" || w === "--global")) return "installs a global npm package (it runs install scripts)";
    if (b[0] === "flatpak" && words.some((w) => w.startsWith("--from")) && words.some((w) => /^https?:/.test(w))) return "installs a Flatpak from a URL (unreviewed remote)";
    // Persistence: cp/mv/tee/install/ln into autostart, user units, environment.d or shell profiles.
    if (["cp", "mv", "tee", "install", "ln", "rsync"].includes(b[0] ?? "")) {
      const target = words.slice(1).find((w) => persistencePath(w));
      if (target) return `writes into ${target}, which runs at login`;
    }
  }
  for (let i = 0; i < tokens.length - 1; i++) {
    const t = tokens[i]!;
    const n = tokens[i + 1]!;
    if ("op" in t && (t.op === ">" || t.op === ">>") && "word" in n && persistencePath(n.word)) return `redirects into ${n.word}, which runs at login`;
  }
  return null;
}

function persistencePath(w: string): boolean {
  return /(^|\/)\.config\/(autostart|systemd|environment\.d)(\/|$)|(^|\/)\.(profile|bashrc|bash_profile|zshrc|zprofile|xprofile|xinitrc)$|(^|\/)\.local\/share\/systemd\//.test(w)
    || /^\/etc\/(profile\.d|systemd|xdg\/autostart|environment|cron)/.test(w);
}

/** URLs written inside a command (`curl https://…`, `git clone https://…`), and curl/wget arguments without a scheme (as http://). */
export function urlsInCommand(cmd: string): string[] {
  const out = [...cmd.matchAll(/\b(?:https?|ftp):\/\/[^\s"'`<>|;&)]+/gi)].map((m) => m[0]);
  let tokens: Token[];
  try { tokens = tokenize(cmd); } catch { return out; }
  for (const words of simpleCommands(tokens)) {
    const f = fetcherArgs(words.filter((w, i) => !(i === 0 && isAssignment(w))));
    if (f) for (const b of f.bare) out.push(`http://${b}`);
  }
  return out;
}

/**
 * Review-only problems of a command's downloads besides its URLs: TLS verification turned off
 * (`curl -k`/`--insecure`, `wget --no-check-certificate`) and curl/wget arguments without a scheme,
 * which both tools fetch over plain http.
 */
export function commandDownloadProblems(cmd: string): { severity: "high" | "medium"; why: string }[] {
  let tokens: Token[];
  try { tokens = tokenize(cmd); } catch { return []; }
  const out: { severity: "high" | "medium"; why: string }[] = [];
  for (const words of simpleCommands(tokens)) {
    const f = fetcherArgs(words.filter((w, i) => !(i === 0 && isAssignment(w))));
    if (!f) continue;
    if (f.insecure) out.push({ severity: "high", why: `turns TLS certificate checks off (\`${f.insecure}\`), so anyone on the network path can swap the download` });
    for (const b of f.bare) out.push({ severity: "high", why: `downloads ${b} without a scheme; ${basename(words[0]!)} then uses plain http, so the download can be swapped in transit` });
  }
  return out;
}

const SHORTENERS = /^(bit\.ly|tinyurl\.com|t\.co|is\.gd|git\.io|goo\.gl|rb\.gy|ow\.ly|buff\.ly|cutt\.ly|shorturl\.at|tiny\.cc|v\.gd)$/;

/** Characters that look like ASCII letters (Unicode confusables, the common cases), after NFKC and mark removal. */
const LOOKALIKE: Record<string, string> = {
  "ı": "i", "ɩ": "i", "ɪ": "i", "ǀ": "l", "ⅼ": "l", "ℓ": "l", "ɑ": "a", "ɡ": "g", "ʏ": "y", "ꞁ": "l", "ß": "ss",
  "а": "a", "е": "e", "о": "o", "р": "p", "с": "c", "у": "y", "х": "x", "і": "i", "ј": "j", "ѕ": "s", "ԁ": "d", "ԛ": "q", "ԝ": "w",
  "һ": "h", "ӏ": "l", "ү": "y", "ɴ": "n", "ʀ": "r", "к": "k", "м": "m", "н": "h", "т": "t", "в": "b", "г": "r", "п": "n", "ь": "b",
  "α": "a", "ο": "o", "ρ": "p", "ν": "v", "τ": "t", "υ": "u", "ι": "i", "κ": "k", "χ": "x", "ε": "e", "η": "n", "μ": "u", "ω": "w",
  "ɛ": "e", "ɔ": "c", "ʋ": "u", "ẹ": "e", "ọ": "o",
};

/**
 * The ASCII name an internationalized host imitates: null when some character has no ASCII
 * look-alike, or when only accents differ (`bücher`), which is an ordinary IDN rather than a
 * look-alike of an ASCII name.
 */
export function asciiLookalike(unicodeHost: string): string | null {
  let out = "", swapped = false;
  for (const c of unicodeHost.normalize("NFKC").toLowerCase()) {
    if (/[a-z0-9.-]/.test(c)) { out += c; continue; }
    if (LOOKALIKE[c]) { out += LOOKALIKE[c]; swapped = true; continue; }
    const bare = c.normalize("NFD").replace(/\p{M}/gu, "");
    if (/^[a-z]$/.test(bare)) { out += bare; continue; }
    return null;
  }
  return swapped ? out : null;
}

/** What is wrong with a URL a step offers or a command fetches (review heuristic), most severe first. */
export function urlProblem(url: string): { severity: "high" | "medium"; why: string } | null {
  const m = /^([a-z][a-z0-9+.-]*):\/\/(?:([^/@?#]*)@)?(\[[^\]]*\]|[^/?#:]*)(?::(\d*))?/i.exec(url);
  if (!m) return { severity: "high", why: "is not a URL review can read" };
  const scheme = m[1]!.toLowerCase();
  const host = m[3]!.toLowerCase();
  if (scheme !== "https") return { severity: "high", why: `uses ${scheme}:, so what is downloaded can be swapped in transit` };
  if (m[2] !== undefined) return { severity: "high", why: "carries a user name or password" };
  if (/^\d+(\.\d+){3}$/.test(host) || host.startsWith("[")) return { severity: "high", why: "points at an IP address instead of a name" };
  if (SHORTENERS.test(host)) return { severity: "high", why: `goes through the URL shortener ${host}, which hides (and can change) the real target` };
  if (host.split(".").some((l) => l.startsWith("xn--"))) {
    const uni = domainToUnicode(host);
    const ascii = uni && uni !== host ? asciiLookalike(uni) : null;
    if (ascii && ascii !== host) return { severity: "high", why: `has the punycode host ${host}, shown as "${uni}", which imitates ${ascii}` };
    return { severity: "medium", why: `has an internationalized host (${host}, "${uni || "?"}"); check it is the site it seems to be` };
  }
  if (m[4] !== undefined && m[4] !== "443") return { severity: "medium", why: `uses port ${m[4] || "(empty)"} instead of 443; downloads from an unusual port of a host are easy to overlook` };
  return null;
}

/** Does a download URL name something mutable (a branch, "latest", no version)? */
export function unpinnedUrl(url: string): string | null {
  let path = "";
  try { path = new URL(url).pathname; } catch { return null; }
  if (/\/(main|master|trunk|develop|dev|HEAD|nightly|edge)(\/|$)/.test(path)) return "names a branch, so its content changes after review";
  if (/\/latest(\/|$)|releases\/latest|\/download\/latest/.test(path)) return "names the latest release, so its content changes after review";
  if (!/\d+\.\d+|[0-9a-f]{12,}|\/v\d+|\d{6,}/i.test(path)) return "names no version or commit, so its content can change after review";
  return null;
}
