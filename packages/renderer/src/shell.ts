// SPDX-License-Identifier: MIT
/**
 * hostd's instruction command checks (SPEC §3.2), ported function by function from
 * `bathys_proto::manifest::instructions` (crates/bathys-proto/src/manifest/instructions.rs) and
 * tested against `schemas/fixtures/instructions/cases.json`. The renderer uses them for the banners
 * above a `code` node (§6.2: "The administrator and 'Downloads or runs code' banners of §3.2 are
 * drawn above the node when its text would trigger them"). The strings are only shown, never run.
 *
 * This is a port and not the proto module compiled to wasm (as `bathys-plugin validate` uses),
 * because the renderer draws synchronously and runs where wasm cannot: the web UI's CSP
 * (`script-src 'self'`, no `'wasm-unsafe-eval'`) and Steam's SharedJSContext (shim-l3). Any change
 * to proto's rules or to cases.json needs the same change here; test/fixtures.test.ts checks every
 * case and test/units.test.ts the tables against instructions.rs.
 *
 * Tokenizing (as proto): unquoted blanks separate words; unquoted `;`, `&`, `|`, `(`, `)` and a
 * newline are operators (`&&`, `||`, `|&` and `;;` included); redirections are operators too (`<`,
 * `>`, `>>`, `>|`, `<>`, `<<`, `<<-`, `<<<`, `<&`, `>&`, `&>`, `&>>`, with a file-descriptor number
 * written directly before them); `'…'` is literal, `"…"` removes the quotes and the backslash before
 * `` $ ` " \ ``, a backslash outside quotes escapes the next character; a command substitution
 * (`` `…` ``, `$(…)`) or process substitution (`<(…)`, `>(…)`) is part of the word it stands in, as
 * written, and its contents are a command of their own; an unclosed quote or substitution, or a
 * trailing backslash, makes the command unparseable (fail closed).
 */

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
export function adminReason(cmd: string): string | undefined {
  return adminIn(cmd, 0);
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

/**
 * Banners for a `code` node's text: each line and the whole text are checked (a snippet's lines are
 * usually separate commands, and checking them one by one keeps a line's verdict from depending on
 * another line). Unparseable text gets both banners (fail closed).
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
