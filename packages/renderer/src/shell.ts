// SPDX-License-Identifier: MIT
/**
 * hostd's instruction command checks (SPEC §3.2), ported from `bathys_proto::manifest::instructions`
 * and tested against `schemas/fixtures/instructions/cases.json`. The renderer uses them for the
 * banners above a `code` node (§6.2: "The administrator and 'Downloads or runs code' banners of §3.2
 * are drawn above the node when its text would trigger them"). The strings are only shown, never run.
 */

export const ADMIN_WORDS = ["sudo", "pkexec", "doas", "run0", "su", "passwd", "pkcon", "rpm-ostree", "ujust", "steamos-readonly", "frzr"];
export const PIPE_SHELLS = ["sh", "bash", "zsh", "fish", "dash"];
const PIPE_WRAPPERS = [
  "sudo", "doas", "pkexec", "run0", "su", "env", "exec", "command", "builtin", "nohup", "nice", "ionice", "chrt", "taskset", "time",
  "timeout", "stdbuf", "setsid", "flock", "xargs", "parallel", "busybox", "unbuffer", "script", "systemd-run", "firejail",
];

export type Token = { word: string } | { op: string };

/** Thrown for an unclosed quote or a trailing backslash. */
export class Unparseable extends Error {
  constructor() {
    super("the command has an unclosed quote or a trailing backslash");
  }
}

const isOp = (c: string): boolean => ";&|()<>`".includes(c);

/** Split `cmd` into words (quote removal applied) and operators. */
export function tokenize(cmd: string): Token[] {
  const out: Token[] = [];
  let word: string | null = null;
  const chars = [...cmd];
  let i = 0;
  const push = (): void => {
    if (word !== null) out.push({ word });
    word = null;
  };
  while (i < chars.length) {
    const c = chars[i]!;
    if (c === " " || c === "\t" || c === "\n" || c === "\r") {
      push();
      i++;
    } else if (c === "'") {
      const close = chars.indexOf("'", i + 1);
      if (close < 0) throw new Unparseable();
      word = (word ?? "") + chars.slice(i + 1, close).join("");
      i = close + 1;
    } else if (c === '"') {
      let w: string = word ?? "";
      i++;
      for (;;) {
        const x = chars[i];
        if (x === undefined) throw new Unparseable();
        if (x === '"') break;
        const nx = chars[i + 1];
        if (x === "\\" && nx !== undefined && "$`\"\\".includes(nx)) {
          w += nx;
          i += 2;
        } else if (x === "\\" && nx === "\n") {
          i += 2;
        } else {
          w += x;
          i++;
        }
      }
      word = w;
      i++;
    } else if (c === "\\") {
      const next = chars[i + 1];
      if (next === undefined) throw new Unparseable();
      if (next !== "\n") word = (word ?? "") + next;
      i += 2;
    } else if (isOp(c)) {
      push();
      const n = chars[i + 1];
      const doubled = "&|>;".includes(c) && n === c;
      const op = doubled ? c + c : c === "|" && n === "&" ? "|&" : c;
      i += op.length;
      out.push({ op });
    } else {
      word = (word ?? "") + c;
      i++;
    }
  }
  push();
  return out;
}

/** `/usr/bin/sudo` → `sudo`. */
export function basename(w: string): string {
  const i = w.lastIndexOf("/");
  return i < 0 ? w : w.slice(i + 1);
}

function simpleCommands(tokens: Token[]): string[][] {
  const out: string[][] = [[]];
  for (const t of tokens) {
    if ("word" in t) out[out.length - 1]!.push(t.word);
    else out.push([]);
  }
  return out.filter((c) => c.length > 0);
}

/** Why `cmd` needs `admin: true`, or `undefined`. Throws {@link Unparseable}. */
export function adminReason(cmd: string): string | undefined {
  for (const simple of simpleCommands(tokenize(cmd))) {
    for (const w of simple) {
      const b = basename(w);
      if (ADMIN_WORDS.includes(b)) return `it runs \`${b}\``;
    }
    if (simple.some((w) => basename(w) === "systemctl") && !simple.includes("--user")) return "it runs `systemctl` without `--user`";
    if (simple.some((w) => basename(w) === "flatpak") && simple.includes("--system")) return "it runs `flatpak --system`";
  }
  return undefined;
}

const isAssignment = (w: string): boolean => /^[A-Za-z_][A-Za-z0-9_]*=/.test(w);
const isShell = (b: string): boolean => PIPE_SHELLS.includes(b) || b.startsWith("python");
const intoHomeDotfile = (t: string): boolean => ["~/.", "$HOME/.", "${HOME}/."].some((p) => t.startsWith(p));

/** The "Downloads or runs code" flag (`runsCode`). An unparseable command is flagged. */
export function runsCode(cmd: string): boolean {
  if (
    cmd.includes("$(") ||
    cmd.includes("`") ||
    cmd.includes("<(") ||
    cmd.includes(">(") ||
    cmd.includes("base64 -d") ||
    cmd.includes("base64 --decode") ||
    cmd.includes(" -c ") ||
    cmd.endsWith(" -c")
  ) {
    return true;
  }
  let tokens: Token[];
  try {
    tokens = tokenize(cmd);
  } catch {
    return true;
  }
  for (let i = 0; i < tokens.length; i++) {
    const t = tokens[i]!;
    if ("word" in t) {
      if (basename(t.word) === "eval") return true;
      continue;
    }
    if (t.op === "|" || t.op === "|&") {
      const target: string[] = [];
      for (const x of tokens.slice(i + 1)) {
        if (!("word" in x)) break;
        if (!isAssignment(x.word)) target.push(x.word);
      }
      const first = target[0];
      if (first === undefined) continue;
      const b = basename(first);
      if (isShell(b) || (PIPE_WRAPPERS.includes(b) && target.some((w) => isShell(basename(w))))) return true;
    } else if (t.op === ">" || t.op === ">>") {
      const next = tokens[i + 1];
      if (next && "word" in next && intoHomeDotfile(next.word)) return true;
    }
  }
  return false;
}

/**
 * Banners for a `code` node's text: each line and the whole text are checked (a newline is a word
 * separator for the tokenizer, so a multi-line snippet could otherwise hide `systemctl` without
 * `--user` behind another line's `--user`). Unparseable text gets both banners (fail closed).
 */
export function codeBanners(text: string): { admin: boolean; runsCode: boolean } {
  const pieces = [text, ...text.split("\n")];
  let admin = false;
  let rc = false;
  for (const p of pieces) {
    if (p.trim() === "") continue;
    try {
      if (adminReason(p) !== undefined) admin = true;
    } catch {
      admin = true;
    }
    if (runsCode(p)) rc = true;
  }
  return { admin, runsCode: rc };
}
