// SPDX-License-Identifier: MIT
/**
 * hostd's instruction command checks (SPEC §3.2), ported from `bathys_proto::manifest::instructions`
 * and tested against `schemas/fixtures/instructions/cases.json`. The renderer uses them for the
 * banners above a `code` node (§6.2: "The administrator and 'Downloads or runs code' banners of §3.2
 * are drawn above the node when its text would trigger them"). The strings are only shown, never run.
 */

export const ADMIN_WORDS = [
  "sudo", "sudoedit", "pkexec", "doas", "run0", "su", "kdesu", "kdesudo", "gksu", "gksudo", "passwd", "pkcon", "rpm-ostree", "ujust",
  "steamos-readonly", "frzr",
];
/** `flatpak` subcommands that change the system-wide installation unless given `--user` (`remote-*`: every `remote-…`). */
export const FLATPAK_SYSTEM_SUBCOMMANDS = ["install", "uninstall", "update", "remote-*", "override", "repair", "mask", "pin"];
/** Programs that act on the system manager or system bus unless given `--user`. */
export const USER_FLAG_PROGRAMS = ["systemctl", "systemd-run", "busctl"];
/** Programs that act on the system bus with `--system`. */
export const SYSTEM_BUS_PROGRAMS = ["gdbus", "dbus-send", "qdbus"];
/** `machinectl` subcommands that open a shell (as root by default). */
export const MACHINECTL_SHELLS = ["shell", "login"];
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

/**
 * The command word of each simple command: its first word that is not a `NAME=value` assignment.
 * Redirections (`<`, `>`, `>>`) do not end a simple command, and the word after one is its target.
 */
function commandWords(tokens: Token[]): string[] {
  const out: string[] = [];
  let found = false;
  let afterRedirect = false;
  for (const t of tokens) {
    if ("op" in t) {
      if (t.op === "<" || t.op === ">" || t.op === ">>") afterRedirect = true;
      else {
        found = false;
        afterRedirect = false;
      }
    } else if (afterRedirect) afterRedirect = false;
    else if (!found && !isAssignment(t.word)) {
      out.push(t.word);
      found = true;
    }
  }
  return out;
}

/** The first word after `prog` (by basename) that is not an option, in one simple command. */
function subcommandAfter(simple: string[], prog: string): string | undefined {
  const at = simple.findIndex((w) => basename(w) === prog);
  return at < 0 ? undefined : simple.slice(at + 1).find((w) => !w.startsWith("-"));
}

/** An opening backtick in command position: the substitution's output would be run as the command. */
function backtickCommandWord(tokens: Token[]): boolean {
  let open = false;
  // Only assignments since the last operator: the next word would be the command word.
  let commandPosition = true;
  for (const t of tokens) {
    if ("op" in t) {
      if (t.op === "`") {
        if (!open && commandPosition) return true;
        open = !open;
        // A closing backtick ends a substitution inside a word list: what follows is an argument.
        commandPosition = open;
      } else commandPosition = true;
    } else commandPosition &&= isAssignment(t.word);
  }
  return false;
}

/**
 * Why `cmd` needs `admin: true`, or `undefined`. Throws {@link Unparseable}. Words are compared
 * after quote removal, by basename: a word is one of {@link ADMIN_WORDS}; a simple command runs
 * `flatpak` with `--system` or one of {@link FLATPAK_SYSTEM_SUBCOMMANDS} without `--user`, one of
 * {@link USER_FLAG_PROGRAMS} without `--user`, `machinectl shell` or `machinectl login`, or one of
 * {@link SYSTEM_BUS_PROGRAMS} with `--system`; or a command word contains `$` or a backtick
 * substitution stands in command position (the command is built by expansion).
 */
export function adminReason(cmd: string): string | undefined {
  const tokens = tokenize(cmd);
  for (const simple of simpleCommands(tokens)) {
    for (const w of simple) {
      const b = basename(w);
      if (ADMIN_WORDS.includes(b)) return `it runs \`${b}\``;
    }
    const has = (prog: string): boolean => simple.some((w) => basename(w) === prog);
    const user = simple.includes("--user");
    if (has("flatpak")) {
      if (simple.includes("--system")) return "it runs `flatpak --system`";
      const sub = subcommandAfter(simple, "flatpak") ?? "";
      const systemSub = FLATPAK_SYSTEM_SUBCOMMANDS.some((s) => (s.endsWith("*") ? sub.startsWith(s.slice(0, -1)) : s === sub));
      if (systemSub && !user) return `it runs \`flatpak ${sub}\` without \`--user\``;
    }
    for (const prog of USER_FLAG_PROGRAMS) if (has(prog) && !user) return `it runs \`${prog}\` without \`--user\``;
    if (has("machinectl")) {
      const sub = subcommandAfter(simple, "machinectl");
      if (sub !== undefined && MACHINECTL_SHELLS.includes(sub)) return `it runs \`machinectl ${sub}\``;
    }
    for (const prog of SYSTEM_BUS_PROGRAMS) if (has(prog) && simple.includes("--system")) return `it runs \`${prog} --system\``;
  }
  const expanded = commandWords(tokens).find((w) => w.includes("$"));
  if (expanded !== undefined) return `its command word \`${expanded}\` is built by expansion`;
  if (backtickCommandWord(tokens)) return "a backtick substitution builds its command word";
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
