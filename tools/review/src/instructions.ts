// SPDX-License-Identifier: GPL-2.0-or-later
// `contributes.instructions` command checks (SPEC §3.2): hostd's shell-word admin check and the
// "Downloads or runs code" (runsCode) flag, ported function by function from bathys-proto
// (crates/bathys-proto/src/manifest/instructions.rs: tokenize, admin_reason, runs_code; the same
// port as packages/renderer/src/shell.ts). hostd runs them at install; SPEC §3.2 says tools/review
// repeats them. test/instructions.test.ts runs every case of
// schemas/fixtures/instructions/cases.json through the port and checks its tables against
// instructions.rs. When bathys-proto compiled to wasm is available (src/proto-wasm.ts), its
// verdicts for the manifest's own steps win (src/manifest.ts); the port also serves the review's
// checks of commands inside UI trees, which have no wasm entry point.
//
// On top of those (proto parity, used for `admin: false` refusals and the runsCode banner) this file
// has review-only heuristics: root and polkit paths hostd does not list, code-execution shapes the
// banner rule misses, persistence writes, and instruction URL hygiene. They only raise findings for
// the approver; they never decide what the store accepts.

import { domainToUnicode } from "node:url";

/** Words that make a command an administrator command (`admin` must be true). */
export const ADMIN_WORDS: readonly string[] = [
  "sudo", "sudoedit", "pkexec", "doas", "run0", "su", "kdesu", "kdesudo", "gksu", "gksudo", "passwd", "pkcon", "rpm-ostree", "ujust",
  "steamos-readonly", "frzr",
];
/**
 * `flatpak` subcommands that change an installation: without `--user` they act on the system-wide
 * one. `upgrade` and `remove` are aliases of `update` and `uninstall`; `remote-ls`, `remote-info`
 * and `remote-list` only read.
 */
export const FLATPAK_SYSTEM_SUBCOMMANDS: readonly string[] = [
  "install", "update", "upgrade", "uninstall", "remove", "mask", "pin", "repair", "override", "make-current", "remote-add", "remote-modify",
  "remote-delete",
];
/** Programs that act on the system manager or system bus unless given `--user` (before any `--`). */
export const USER_FLAG_PROGRAMS: readonly string[] = ["systemctl", "systemd-run", "busctl"];
/** Programs that act on the system bus with one of {@link SYSTEM_BUS_OPTIONS}. */
export const SYSTEM_BUS_PROGRAMS: readonly string[] = ["gdbus", "dbus-send", "qdbus", "qdbus6", "qdbus-qt5", "qdbus-qt6"];
/**
 * Options of {@link SYSTEM_BUS_PROGRAMS} that pick the system bus or a bus by its address: the word
 * itself, the word followed by `=…`, or (`-y`, `-a`) a cluster of short options that holds the letter.
 */
export const SYSTEM_BUS_OPTIONS: readonly string[] = ["--system", "-y", "--address", "-a", "--bus", "--peer"];
/** `machinectl` subcommands that open a shell (as root by default). */
export const MACHINECTL_SHELLS: readonly string[] = ["shell", "login"];
/** Shells (and `python*`) that a pipe into marks a step `runsCode`. */
export const PIPE_SHELLS: readonly string[] = ["sh", "bash", "zsh", "fish", "dash"];
/** Words that open a compound command or negate one: the word after them is a command word. */
export const RESERVED_COMMAND_PREFIXES: readonly string[] = ["{", "!", "if", "then", "elif", "else", "do", "while", "until"];

/** A program that runs the command named by its operands (`env FOO=1 cmd`, `nice -n 10 cmd`). */
export interface Wrapper {
  name: string;
  /** Options that take the next word as their argument. */
  argOptions: readonly string[];
  /** Operands between its options and the command (`timeout 5 cmd`). */
  operands: number;
}

const wrapper = (name: string, argOptions: readonly string[], operands: number): Wrapper => ({ name, argOptions, operands });

/** proto's `WRAPPERS`, in its order. */
export const WRAPPERS: readonly Wrapper[] = [
  wrapper("env", ["-u", "--unset", "-C", "--chdir", "-P", "-S", "--split-string"], 0),
  wrapper("exec", ["-a"], 0),
  wrapper("command", [], 0),
  wrapper("builtin", [], 0),
  wrapper("nohup", [], 0),
  wrapper("nice", ["-n", "--adjustment"], 0),
  wrapper("ionice", ["-c", "--class", "-n", "--classdata", "-p", "--pid", "-P", "--pgid", "-u", "--uid"], 0),
  wrapper("chrt", ["-T", "--sched-runtime", "-P", "--sched-period", "-D", "--sched-deadline"], 1),
  wrapper("taskset", [], 1),
  wrapper("time", ["-f", "--format", "-o", "--output"], 0),
  wrapper("timeout", ["-s", "--signal", "-k", "--kill-after"], 1),
  wrapper("stdbuf", ["-i", "--input", "-o", "--output", "-e", "--error"], 0),
  wrapper("setsid", [], 0),
  wrapper("flock", ["-w", "--wait", "--timeout", "-E", "--conflict-exit-code"], 1),
  wrapper("xargs", ["-a", "--arg-file", "-d", "--delimiter", "-E", "-I", "-L", "-n", "--max-args", "-P", "--max-procs", "-s", "--max-chars", "--process-slot-var"], 0),
  wrapper(
    "parallel",
    [
      "-a", "--arg-file", "-d", "--delimiter", "-E", "-I", "-j", "--jobs", "-L", "-n", "--max-args", "-N", "-P", "-S", "--sshlogin", "--joblog",
      "--results", "--tmpdir", "--timeout", "--delay", "--retries", "-C", "--colsep", "--tagstring", "--workdir", "--wd",
    ],
    0,
  ),
  wrapper("busybox", [], 0),
  wrapper("unbuffer", [], 0),
  wrapper(
    "systemd-run",
    [
      "-p", "--property", "-u", "--unit", "-M", "--machine", "-H", "--host", "-E", "--setenv", "--uid", "--gid", "--nice", "--slice",
      "--description", "--working-directory", "--service-type", "--on-active", "--on-boot", "--on-startup", "--on-unit-active",
      "--on-unit-inactive", "--on-calendar", "--timer-property", "--path-property", "--socket-property",
    ],
    0,
  ),
  wrapper("firejail", [], 0),
  wrapper("gamemoderun", [], 0),
  wrapper("mangohud", [], 0),
  wrapper("prime-run", [], 0),
  wrapper("strace", ["-e", "-o", "-p", "-s", "-u", "-a", "-P", "-E", "-I", "-b", "-X"], 0),
  wrapper("systemd-inhibit", ["--what", "--who", "--why", "--mode"], 0),
  wrapper("flatpak-spawn", [], 0),
];

/** Programs whose operands are a command line of their own (checked like the command itself). */
export const COMMAND_STRING_PROGRAMS: readonly string[] = ["eval", "watch", "alias", "script", "find"];
/** Substitutions nested deeper than this make the command an administrator command (fail closed). */
export const MAX_COMMAND_NESTING = 8;

/**
 * Programs that run another program named in their arguments: a pipe into one of them that has a
 * shell anywhere in its words pipes into that shell ({@link WRAPPERS} and `sudo`, `doas`, `pkexec`,
 * `run0`, `su` and `script`).
 */
export const PIPE_WRAPPERS: readonly string[] = [
  "sudo", "doas", "pkexec", "run0", "su", "env", "exec", "command", "builtin", "nohup", "nice", "ionice", "chrt", "taskset", "time",
  "timeout", "stdbuf", "setsid", "flock", "xargs", "parallel", "busybox", "unbuffer", "script", "systemd-run", "firejail", "gamemoderun",
  "mangohud", "prime-run", "strace", "systemd-inhibit", "flatpak-spawn",
];

/** One token: a word after quote removal (substitutions kept as written) or an unquoted operator. */
export type Token = { word: string } | { op: string };

/** Thrown for an unclosed quote or substitution, or a trailing backslash. */
export class Unparseable extends Error {
  constructor() {
    super("the command has an unclosed quote or substitution, or a trailing backslash");
  }
}

/** A word as the lexer sees it: its text, the commands of its substitutions, and whether any of it was quoted. */
interface Word {
  text: string;
  subs: string[];
  quoted: boolean;
}
type Lexeme = { word: Word } | { op: string };

const newWord = (): Word => ({ text: "", subs: [], quoted: false });

/** The index after the `)` that closes a `$(`, `<(` or `>(` whose contents start at `i`. */
function parenEnd(chars: readonly string[], i: number): number {
  let depth = 1;
  while (i < chars.length) {
    const c = chars[i]!;
    if (c === "\\") {
      if (i + 1 >= chars.length) throw new Unparseable();
      i += 2;
    } else if (c === "'") {
      const close = chars.indexOf("'", i + 1);
      if (close < 0) throw new Unparseable();
      i = close + 1;
    } else if (c === '"') {
      i += 1;
      for (;;) {
        const x = chars[i];
        if (x === undefined) throw new Unparseable();
        if (x === '"') break;
        i += x === "\\" ? 2 : 1;
      }
      i += 1;
    } else if (c === "`") i = backtickEnd(chars, i)[0];
    else if (c === "(") {
      depth += 1;
      i += 1;
    } else if (c === ")") {
      depth -= 1;
      i += 1;
      if (depth === 0) return i;
    } else i += 1;
  }
  throw new Unparseable();
}

/** For the backtick at `i`: the index after its closing backtick and the substitution's command. */
function backtickEnd(chars: readonly string[], i: number): [number, string] {
  let inner = "";
  let k = i + 1;
  for (;;) {
    const c = chars[k];
    if (c === undefined) throw new Unparseable();
    if (c === "`") return [k + 1, inner];
    if (c === "\\") {
      const next = chars[k + 1];
      if (next === undefined) throw new Unparseable();
      if (next !== "$" && next !== "`" && next !== "\\") inner += "\\";
      inner += next;
      k += 2;
    } else {
      inner += c;
      k += 1;
    }
  }
}

/** A substitution starting at `i`, appended to `w` as written; its command is recorded (not `$((…))`). */
function substitution(chars: readonly string[], i: number, w: Word): number {
  if (chars[i] === "`") {
    const [end, inner] = backtickEnd(chars, i);
    w.text += chars.slice(i, end).join("");
    w.subs.push(inner);
    return end;
  }
  const end = parenEnd(chars, i + 2);
  w.text += chars.slice(i, end).join("");
  if (!(chars[i] === "$" && chars[i + 2] === "(")) w.subs.push(chars.slice(i + 2, end - 1).join(""));
  return end;
}

const REDIRECT_IN = ["<<<", "<<-", "<<", "<>", "<&", "<"];
const REDIRECT_OUT = [">>", ">|", ">&", ">"];
const CONTROL_FORMS: Readonly<Record<string, readonly string[]>> = {
  ";": [";;", ";"],
  "&": ["&&", "&>>", "&>", "&"],
  "|": ["||", "|&", "|"],
  "(": ["("],
  ")": [")"],
  "\n": ["\n"],
};

function lex(cmd: string): Lexeme[] {
  const chars = Array.from(cmd);
  const out: Lexeme[] = [];
  let word: Word | null = null;
  const flush = () => {
    if (word) out.push({ word });
    word = null;
  };
  const cur = (): Word => (word ??= newWord());
  const rest = (i: number) => chars.slice(i, Math.min(chars.length, i + 3)).join("");
  let i = 0;
  while (i < chars.length) {
    const c = chars[i]!;
    const next = chars[i + 1];
    if (c === " " || c === "\t" || c === "\r") {
      flush();
      i += 1;
    } else if (c === "'") {
      const w = cur();
      w.quoted = true;
      const close = chars.indexOf("'", i + 1);
      if (close < 0) throw new Unparseable();
      w.text += chars.slice(i + 1, close).join("");
      i = close + 1;
    } else if (c === '"') {
      const w = cur();
      w.quoted = true;
      i += 1;
      for (;;) {
        const x = chars[i];
        if (x === undefined) throw new Unparseable();
        const nx = chars[i + 1];
        if (x === '"') break;
        if (x === "\\" && (nx === "$" || nx === "`" || nx === '"' || nx === "\\")) {
          w.text += nx;
          i += 2;
        } else if (x === "\\" && nx === "\n") i += 2;
        else if (x === "$" && nx === "(") i = substitution(chars, i, w);
        else if (x === "`") i = substitution(chars, i, w);
        else {
          w.text += x;
          i += 1;
        }
      }
      i += 1;
    } else if (c === "\\") {
      if (next === undefined) throw new Unparseable();
      const w = cur();
      w.quoted = true;
      if (next !== "\n") w.text += next;
      i += 2;
    } else if ((c === "$" || c === "<" || c === ">") && next === "(") i = substitution(chars, i, cur());
    else if (c === "`") i = substitution(chars, i, cur());
    else if (c === "<" || c === ">") {
      // A file-descriptor number written right before the redirection belongs to it.
      const w = word as Word | null;
      word = null;
      let op = "";
      if (w && !w.quoted && w.subs.length === 0 && /^[0-9]+$/.test(w.text)) op = w.text;
      else if (w) out.push({ word: w });
      const r = rest(i);
      const form = (c === "<" ? REDIRECT_IN : REDIRECT_OUT).find((f) => r.startsWith(f))!;
      op += form;
      i += form.length;
      out.push({ op });
    } else if (";&|()\n".includes(c)) {
      flush();
      const r = rest(i);
      const form = CONTROL_FORMS[c]!.find((f) => r.startsWith(f))!;
      i += form.length;
      out.push({ op: form });
    } else {
      cur().text += c;
      i += 1;
    }
  }
  flush();
  return out;
}

/** Split `cmd` into words (quote removal applied, substitutions kept as written) and operators. Throws {@link Unparseable}. */
export function tokenize(cmd: string): Token[] {
  return lex(cmd).map((l) => ("word" in l ? { word: l.word.text } : { op: l.op }));
}

/** Is `op` a redirection operator (`>`, `2>>`, `<&`, `&>` …)? */
export const isRedirect = (op: string): boolean => op.includes("<") || op.includes(">");
/** Is `op` a redirection that writes (`>`, `>>`, `>|`, `>&`, `&>`, `&>>`, `<>`, with or without a file-descriptor number)? */
export const isOutputRedirect = (op: string): boolean => op.includes(">");

/** The basename of a word (`/usr/bin/sudo` → `sudo`). */
export function basename(w: string): string {
  return w.slice(w.lastIndexOf("/") + 1);
}

/** One simple command: its words without redirections, and every word (redirection targets too). */
interface Simple {
  words: string[];
  all: string[];
}

/** The simple commands: runs of words between control operators; the word after a redirection is its target. */
function simpleCommands(lexemes: readonly Lexeme[]): Simple[] {
  const out: Simple[] = [{ words: [], all: [] }];
  let target = false;
  for (const l of lexemes) {
    if ("op" in l) {
      if (isRedirect(l.op)) target = true;
      else {
        target = false;
        out.push({ words: [], all: [] });
      }
    } else {
      const s = out[out.length - 1]!;
      s.all.push(l.word.text);
      if (!target) s.words.push(l.word.text);
      target = false;
    }
  }
  return out.filter((s) => s.all.length > 0);
}

/** The parts of a word between blanks, quotes, `=` and the shell's operator characters. */
const wordParts = (w: string): string[] => w.split(/[ \t\n\r;&|()<>`'"=]/).filter((p) => p !== "");

/** The words before the first `--`. */
function beforeDashdash(words: readonly string[]): readonly string[] {
  const at = words.indexOf("--");
  return at < 0 ? words : words.slice(0, at);
}

/** `flatpak`'s subcommand: the first word after it that is not an option or `--installation`'s value. */
function flatpakSubcommand(words: readonly string[]): string | undefined {
  const at = words.findIndex((w) => basename(w) === "flatpak");
  if (at < 0) return undefined;
  for (let k = at + 1; k < words.length; k++) {
    const w = words[k]!;
    if (w === "--installation") k += 1;
    else if (!w.startsWith("-")) return w;
  }
  return undefined;
}

/** Does `w` pick the system bus or a bus address for one of {@link SYSTEM_BUS_PROGRAMS}? */
function systemBusOption(w: string): boolean {
  if (SYSTEM_BUS_OPTIONS.some((o) => w === o || (o.startsWith("--") && w.startsWith(`${o}=`)))) return true;
  // A cluster of short options (`-ya`).
  const c = w.startsWith("-") ? w.slice(1) : undefined;
  return c !== undefined && c !== "" && /^[A-Za-z]+$/.test(c) && (c.includes("y") || c.includes("a"));
}

/** Is the command word `w` built by expansion (`$`, backtick, `{`, `*`, `?`, `[` but not `[`/`[[`, or the replacement string)? */
function builtByExpansion(w: string, replacement: string | undefined): boolean {
  return (
    /[$`{*?]/.test(w) || (w.includes("[") && w !== "[" && w !== "[[") || (replacement !== undefined && replacement !== "" && w.includes(replacement))
  );
}

/** Why a command string needs `admin: true`; one that cannot be parsed counts (fail closed). */
function nestedReason(s: string, depth: number): string | undefined {
  try {
    return adminIn(s, depth + 1);
  } catch (e) {
    if (e instanceof Unparseable) return "a command string in it cannot be parsed";
    throw e;
  }
}

/**
 * The `-c` string of a shell's arguments: `{ value: s }` for `-c s` (or `-lc s`, fish's `--command
 * s`), `{ value: undefined }` when `-c` has no string here, `undefined` without `-c`.
 */
function shellCommandString(args: readonly string[]): { value: string | undefined } | undefined {
  let c = false;
  let i = 0;
  while (i < args.length) {
    const a = args[i]!;
    if (a === "--") {
      i += 1;
      break;
    }
    if (a === "--command") return { value: args[i + 1] };
    if (a.startsWith("--command=")) return { value: a.slice("--command=".length) };
    if (a === "-o" || a === "+o" || a === "-O" || a === "+O" || a === "--rcfile" || a === "--init-file") {
      i += 2;
      continue;
    }
    if ((a.startsWith("-") || a.startsWith("+")) && a.length > 1) {
      if (a.startsWith("-") && !a.startsWith("--") && a.includes("c")) c = true;
      i += 1;
      continue;
    }
    break;
  }
  return c ? { value: args[i] } : undefined;
}

const stripPrefix = (s: string, p: string): string | undefined => (s.startsWith(p) ? s.slice(p.length) : undefined);

/** Why the commands that `words` (one simple command without its redirections) runs need `admin: true`. */
function commandReason(words: readonly string[], depth: number): string | undefined {
  let i = words.findIndex((w) => !isAssignment(w));
  if (i < 0) return undefined;
  let replacement: string | undefined;
  for (;;) {
    const w = words[i];
    if (w === undefined) return undefined;
    if (RESERVED_COMMAND_PREFIXES.includes(w)) {
      i += 1;
      continue;
    }
    if (builtByExpansion(w, replacement)) return `its command word \`${w}\` is built by expansion`;
    const prog = basename(w);
    const rest = words.slice(i + 1);
    // A shell's `-c` string (not `python -c`, whose string is Python).
    if (PIPE_SHELLS.includes(prog)) {
      const s = shellCommandString(rest);
      if (s === undefined) return undefined;
      return s.value === undefined ? `the command string of \`${prog} -c\` is not in the command` : nestedReason(s.value, depth);
    }
    if (prog === "eval") return nestedReason(rest.join(" "), depth);
    if (prog === "alias") {
      for (const a of rest) {
        const eq = a.indexOf("=");
        if (eq < 0) continue;
        const r = nestedReason(a.slice(eq + 1), depth);
        if (r !== undefined) return r;
      }
      return undefined;
    }
    if (prog === "watch") {
      let j = 0;
      while (j < rest.length && rest[j]!.startsWith("-") && rest[j]!.length > 1) {
        const a = rest[j]!;
        j += a === "-n" || a === "--interval" || a === "-q" || a === "--equexit" ? 2 : 1;
      }
      return nestedReason(rest.slice(Math.min(j, rest.length)).join(" "), depth);
    }
    if (prog === "script") {
      for (let j = 0; j < rest.length; j++) {
        const a = rest[j]!;
        let r: string | undefined;
        if (a === "-c" || a === "--command") {
          const s = rest[j + 1];
          r = s === undefined ? undefined : nestedReason(s, depth);
        } else {
          const s = stripPrefix(a, "--command=");
          r = s === undefined ? undefined : nestedReason(s, depth);
        }
        if (r !== undefined) return r;
      }
      return undefined;
    }
    if (prog === "find") {
      let j = 0;
      while (j < rest.length) {
        const a = rest[j]!;
        if (a === "-exec" || a === "-execdir" || a === "-ok" || a === "-okdir") {
          const k = rest.slice(j + 1).findIndex((x) => x === ";" || x === "+");
          const end = k < 0 ? rest.length : j + 1 + k;
          const r = commandReason(rest.slice(j + 1, end), depth);
          if (r !== undefined) return r;
          j = end;
        }
        j += 1;
      }
      return undefined;
    }
    if (prog === "command" && (rest[0] === "-v" || rest[0] === "-V")) return undefined;
    const wr = WRAPPERS.find((x) => x.name === prog);
    if (!wr) return undefined;
    i += 1;
    // Options, their arguments and (`env`) assignments.
    while (i < words.length) {
      const a = words[i]!;
      if (a === "--") {
        i += 1;
        break;
      }
      if (prog === "env" && (isAssignment(a) || a === "-")) {
        i += 1;
        continue;
      }
      if (!(a.startsWith("-") && a.length > 1)) break;
      const value = words[i + 1];
      if (prog === "env") {
        let split: string | undefined;
        if (a === "-S" || a === "--split-string") split = value;
        else {
          split = stripPrefix(a, "--split-string=");
          if (split === undefined) {
            const s = stripPrefix(a, "-S");
            if (s !== undefined && s !== "") split = s;
          }
        }
        if (split !== undefined) return nestedReason(split, depth);
      }
      if (prog === "xargs" || prog === "parallel") {
        if (a === "-I") replacement = value;
        else if (a === "-i" || a === "--replace") replacement = "{}";
        else {
          const r = stripPrefix(a, "--replace=") ?? stripPrefix(a, "-I") ?? stripPrefix(a, "-i");
          if (r !== undefined) replacement = r;
        }
      }
      i += wr.argOptions.includes(a) ? 2 : 1;
    }
    i += wr.operands;
    if (prog === "flock" && (words[i] === "-c" || words[i] === "--command")) {
      const s = words[i + 1];
      return s === undefined ? undefined : nestedReason(s, depth);
    }
    if (prog === "parallel" && (words[i] === undefined || words[i]!.startsWith(":::"))) {
      return "`parallel` without a command runs its input lines as commands";
    }
  }
}

/** Why `cmd` needs `admin: true` at nesting `depth`, or `undefined`. Throws {@link Unparseable}. */
function adminIn(cmd: string, depth: number): string | undefined {
  const lexemes = lex(cmd);
  if (depth > MAX_COMMAND_NESTING) return "its commands nest too deeply";
  for (const l of lexemes) {
    if (!("word" in l)) continue;
    for (const sub of l.word.subs) {
      const r = adminIn(sub, depth + 1);
      if (r !== undefined) return r;
    }
  }
  for (const simple of simpleCommands(lexemes)) {
    for (const w of simple.all) {
      const b = [w, ...wordParts(w)].map(basename).find((x) => ADMIN_WORDS.includes(x));
      if (b !== undefined) return `it runs \`${b}\``;
    }
    const words = simple.words;
    const has = (prog: string) => words.some((w) => basename(w) === prog);
    const opts = beforeDashdash(words);
    const user = opts.includes("--user");
    if (has("flatpak")) {
      if (opts.includes("--system")) return "it runs `flatpak --system`";
      const sub = flatpakSubcommand(words);
      if (sub !== undefined && FLATPAK_SYSTEM_SUBCOMMANDS.includes(sub) && !user) return `it runs \`flatpak ${sub}\` without \`--user\``;
    }
    for (const prog of USER_FLAG_PROGRAMS) if (has(prog) && !user) return `it runs \`${prog}\` without \`--user\``;
    const mc = words.findIndex((w) => basename(w) === "machinectl");
    if (mc >= 0) {
      const sub = words.slice(mc + 1).find((w) => MACHINECTL_SHELLS.includes(w));
      if (sub !== undefined) return `it runs \`machinectl ${sub}\``;
    }
    for (const prog of SYSTEM_BUS_PROGRAMS) {
      const at = words.findIndex((w) => basename(w) === prog);
      if (at < 0) continue;
      const o = words.slice(at + 1).find(systemBusOption);
      if (o !== undefined) return `it runs \`${prog} ${o}\``;
    }
    const r = commandReason(words, depth);
    if (r !== undefined) return r;
  }
  return undefined;
}

/**
 * Why `cmd` needs `admin: true`, or `undefined`. Throws {@link Unparseable}. Words are compared
 * after quote removal, by basename; the commands of substitutions and command strings are checked
 * the same way. `admin` must be true when a word, or a part of a word between blanks, quotes, `=`
 * and the operator characters, is one of {@link ADMIN_WORDS}; a simple command runs `flatpak` with
 * `--system` or one of {@link FLATPAK_SYSTEM_SUBCOMMANDS} without `--user`, one of
 * {@link USER_FLAG_PROGRAMS} without `--user`, `machinectl` with `shell` or `login`, or one of
 * {@link SYSTEM_BUS_PROGRAMS} with one of {@link SYSTEM_BUS_OPTIONS}; a command word (also the one a
 * {@link WRAPPERS} program runs, and those of command strings) is built by expansion; `parallel`
 * runs its input, a shell's `-c` has no string; or commands nest deeper than
 * {@link MAX_COMMAND_NESTING} or a command string cannot be parsed.
 */
export function adminReason(cmd: string): string | null {
  return adminIn(cmd, 0) ?? null;
}

function isAssignment(w: string): boolean {
  return /^[A-Za-z_][A-Za-z0-9_]*=/.test(w);
}
const isShell = (b: string): boolean => PIPE_SHELLS.includes(b) || b.startsWith("python");
const intoHomeDotfile = (t: string): boolean => ["~/.", "$HOME/.", "${HOME}/."].some((p) => t.startsWith(p));

/**
 * The "Downloads or runs code" flag (`runsCode`). Flagged when the command pipes (`|`, `|&`) into
 * a shell or `python*` (directly, after `NAME=value` words, or through a {@link PIPE_WRAPPERS}
 * program with a shell among its words), has a word `eval`, contains `$(`, a backtick, `<(`, `>(`,
 * `base64 -d`, `base64 --decode` or ` -c ` (also at the end), redirects output into `~/.…`,
 * `$HOME/.…` or `${HOME}/.…`, or cannot be parsed.
 */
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
    } else if (isOutputRedirect(t.op)) {
      const next = tokens[i + 1];
      if (next && "word" in next && intoHomeDotfile(next.word)) return true;
    }
  }
  return false;
}

/** Is the command parseable into shell words? */
export function parseable(cmd: string): boolean {
  try {
    tokenize(cmd);
    return true;
  } catch {
    return false;
  }
}

/** Review-only: the runs of words between operators of a token stream (redirections split too). */
export function simpleCommandWords(tokens: readonly Token[]): string[][] {
  const out: string[][] = [[]];
  for (const t of tokens) {
    if ("word" in t) out[out.length - 1]!.push(t.word);
    else out.push([]);
  }
  return out.filter((c) => c.length > 0);
}

// ---------------------------------------------------------------------------------------------
// Review-only heuristics (not hostd rules).

/** Root or polkit paths that ADMIN_WORDS does not name; a reviewer should still see them. */
export function extraAdminReason(cmd: string): string | null {
  let tokens: Token[];
  try { tokens = tokenize(cmd); } catch { return null; }
  for (const simple of simpleCommandWords(tokens)) {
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
  const simple = simpleCommandWords(tokens);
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
  for (const words of simpleCommandWords(tokens)) {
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
  for (const words of simpleCommandWords(tokens)) {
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
