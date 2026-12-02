// SPDX-License-Identifier: MIT
//! `contributes.instructions` command checks (§3.2): hostd's shell-word admin check and the
//! "Downloads or runs code" (`runsCode`) flag. hostd runs them at install for every package,
//! local ones included, and `tools/review` repeats them; `schemas/fixtures/instructions/` pairs
//! commands with the expected verdicts so every implementation can be tested against the same
//! cases.
//!
//! Commands are static strings the host shows byte for byte and never runs; these checks only
//! decide which banners the "Run this yourself" card draws and whether `admin: false` is allowed.
//!
//! Tokenizing follows the POSIX shell's rules closely enough for that purpose:
//! * unquoted blanks separate words; unquoted `;`, `&`, `|`, `(`, `)` and a newline are operators
//!   (they end a word and are tokens of their own, `&&`, `||`, `|&` and `;;` included);
//! * redirections are operators too: `<`, `>`, `>>`, `>|`, `<>`, `<<`, `<<-`, `<<<`, `<&`, `>&`,
//!   `&>` and `&>>`, with the file-descriptor number written directly before them (`2>`, `2>&`);
//! * `'…'` is literal, `"…"` removes the quotes and the backslash before `` $ ` " \ ``, a
//!   backslash outside quotes escapes the next character (quote removal);
//! * a command substitution (`` `…` ``, `$(…)`) or process substitution (`<(…)`, `>(…)`) is part
//!   of the word it stands in, as written, and its contents are a command of their own;
//! * an unclosed quote or substitution, or a trailing backslash, makes the command unparseable,
//!   and an unparseable command is refused (fail closed).

/// Words that make a command an administrator command (`admin` must be true).
pub const ADMIN_WORDS: &[&str] = &[
    "sudo",
    "sudoedit",
    "pkexec",
    "doas",
    "run0",
    "su",
    "kdesu",
    "kdesudo",
    "gksu",
    "gksudo",
    "passwd",
    "pkcon",
    "rpm-ostree",
    "ujust",
    "steamos-readonly",
    "frzr",
];

/// `flatpak` subcommands that change an installation: without `--user` they act on the
/// system-wide one (a polkit administrator action). `upgrade` and `remove` are flatpak's own
/// aliases of `update` and `uninstall`; `remote-ls`, `remote-info` and `remote-list` only read.
pub const FLATPAK_SYSTEM_SUBCOMMANDS: &[&str] = &[
    "install",
    "update",
    "upgrade",
    "uninstall",
    "remove",
    "mask",
    "pin",
    "repair",
    "override",
    "make-current",
    "remote-add",
    "remote-modify",
    "remote-delete",
];

/// Programs that act on the system manager or system bus unless given `--user` (before any `--`).
pub const USER_FLAG_PROGRAMS: &[&str] = &["systemctl", "systemd-run", "busctl"];

/// Programs that act on the system bus with one of [`SYSTEM_BUS_OPTIONS`].
pub const SYSTEM_BUS_PROGRAMS: &[&str] = &["gdbus", "dbus-send", "qdbus", "qdbus6", "qdbus-qt5", "qdbus-qt6"];

/// Options of [`SYSTEM_BUS_PROGRAMS`] that pick the system bus (`--system`, gdbus's `-y`) or a bus
/// by its address, which can be the system bus's (`--address`, gdbus's `-a`, `--bus`, `--peer`):
/// the word itself, the word followed by `=…`, or (`-y`, `-a`) a cluster of short options that
/// holds the letter (`-ya`).
pub const SYSTEM_BUS_OPTIONS: &[&str] = &["--system", "-y", "--address", "-a", "--bus", "--peer"];

/// `machinectl` subcommands that open a shell (as root by default).
pub const MACHINECTL_SHELLS: &[&str] = &["shell", "login"];

/// Shells (and `python*`) that a pipe into marks a step `runsCode`.
pub const PIPE_SHELLS: &[&str] = &["sh", "bash", "zsh", "fish", "dash"];

/// Words that open a compound command or negate one: the word after them is a command word
/// (`if $X; then …`, `{ $X; }`, `! $X`).
pub const RESERVED_COMMAND_PREFIXES: &[&str] = &["{", "!", "if", "then", "elif", "else", "do", "while", "until"];

/// A program that runs the command named by its operands (`env FOO=1 cmd`, `nice -n 10 cmd`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wrapper {
    /// Its name, compared with a word's basename.
    pub name: &'static str,
    /// Its options that take the next word as their argument (`nice -n 10`). Other words that
    /// start with `-` are options without one (`-i`, `--adjustment=10`).
    pub arg_options: &'static [&'static str],
    /// How many operands stand between its options and the command (`timeout 5 cmd`).
    pub operands: usize,
}

const fn wrapper(name: &'static str, arg_options: &'static [&'static str], operands: usize) -> Wrapper {
    Wrapper { name, arg_options, operands }
}

/// The wrappers (§3.2): the command word of a simple command that runs one of them is followed by
/// another command word, the first word after the wrapper's options, their arguments, its
/// operands and (for `env`) `NAME=value` words. The same programs (with `sudo`, `doas`,
/// `pkexec`, `run0`, `su` and `script`) are the pipe wrappers of [`runs_code`].
///
/// Wrapper-specific forms: `env -S`/`--split-string` and `flock … -c`/`--command` take a command
/// string; `command -v`/`-V` runs nothing; `xargs`/`parallel` `-I R`, `-iR` and `--replace=R` name
/// a replacement string; `parallel` without a command runs its input lines.
pub const WRAPPERS: &[Wrapper] = &[
    wrapper("env", &["-u", "--unset", "-C", "--chdir", "-P", "-S", "--split-string"], 0),
    wrapper("exec", &["-a"], 0),
    wrapper("command", &[], 0),
    wrapper("builtin", &[], 0),
    wrapper("nohup", &[], 0),
    wrapper("nice", &["-n", "--adjustment"], 0),
    wrapper("ionice", &["-c", "--class", "-n", "--classdata", "-p", "--pid", "-P", "--pgid", "-u", "--uid"], 0),
    wrapper("chrt", &["-T", "--sched-runtime", "-P", "--sched-period", "-D", "--sched-deadline"], 1),
    wrapper("taskset", &[], 1),
    wrapper("time", &["-f", "--format", "-o", "--output"], 0),
    wrapper("timeout", &["-s", "--signal", "-k", "--kill-after"], 1),
    wrapper("stdbuf", &["-i", "--input", "-o", "--output", "-e", "--error"], 0),
    wrapper("setsid", &[], 0),
    wrapper("flock", &["-w", "--wait", "--timeout", "-E", "--conflict-exit-code"], 1),
    wrapper(
        "xargs",
        &[
            "-a",
            "--arg-file",
            "-d",
            "--delimiter",
            "-E",
            "-I",
            "-L",
            "-n",
            "--max-args",
            "-P",
            "--max-procs",
            "-s",
            "--max-chars",
            "--process-slot-var",
        ],
        0,
    ),
    wrapper(
        "parallel",
        &[
            "-a",
            "--arg-file",
            "-d",
            "--delimiter",
            "-E",
            "-I",
            "-j",
            "--jobs",
            "-L",
            "-n",
            "--max-args",
            "-N",
            "-P",
            "-S",
            "--sshlogin",
            "--joblog",
            "--results",
            "--tmpdir",
            "--timeout",
            "--delay",
            "--retries",
            "-C",
            "--colsep",
            "--tagstring",
            "--workdir",
            "--wd",
        ],
        0,
    ),
    wrapper("busybox", &[], 0),
    wrapper("unbuffer", &[], 0),
    wrapper(
        "systemd-run",
        &[
            "-p",
            "--property",
            "-u",
            "--unit",
            "-M",
            "--machine",
            "-H",
            "--host",
            "-E",
            "--setenv",
            "--uid",
            "--gid",
            "--nice",
            "--slice",
            "--description",
            "--working-directory",
            "--service-type",
            "--on-active",
            "--on-boot",
            "--on-startup",
            "--on-unit-active",
            "--on-unit-inactive",
            "--on-calendar",
            "--timer-property",
            "--path-property",
            "--socket-property",
        ],
        0,
    ),
    wrapper("firejail", &[], 0),
    wrapper("gamemoderun", &[], 0),
    wrapper("mangohud", &[], 0),
    wrapper("prime-run", &[], 0),
    wrapper("strace", &["-e", "-o", "-p", "-s", "-u", "-a", "-P", "-E", "-I", "-b", "-X"], 0),
    wrapper("systemd-inhibit", &["--what", "--who", "--why", "--mode"], 0),
    wrapper("flatpak-spawn", &[], 0),
];

/// Programs whose operands are a command line of their own (checked like the command itself):
/// `eval` and `watch` (all their operands), `alias` (each `NAME=value`'s value), a shell's `-c`
/// string (and `fish --command`), `script -c`/`--command`, and `find`'s `-exec`, `-execdir`,
/// `-ok` and `-okdir` commands.
pub const COMMAND_STRING_PROGRAMS: &[&str] = &["eval", "watch", "alias", "script", "find"];

/// Substitutions nested deeper than this make the command an administrator command (fail closed).
pub const MAX_COMMAND_NESTING: usize = 8;

/// One token of a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    /// A word after quote removal (substitutions kept as written).
    Word(String),
    /// An unquoted operator (`;`, `&&`, `|`, `2>>`, `>|` …).
    Op(String),
}

/// The command could not be split into shell words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the command has an unclosed quote or substitution, or a trailing backslash")]
pub struct Unparseable;

/// A word as the lexer sees it: its text after quote removal, the commands of the substitutions
/// in it, and whether any of it was quoted or escaped.
#[derive(Debug, Default)]
struct Word {
    text: String,
    subs: Vec<String>,
    quoted: bool,
}

enum Lexeme {
    Word(Word),
    Op(String),
}

/// The index after the `)` that closes a `$(`, `<(` or `>(` whose contents start at `i`.
fn paren_end(chars: &[char], mut i: usize) -> Result<usize, Unparseable> {
    let mut depth = 1usize;
    while let Some(&c) = chars.get(i) {
        match c {
            '\\' => {
                chars.get(i + 1).ok_or(Unparseable)?;
                i += 2;
            }
            '\'' => i += 2 + chars[i + 1..].iter().position(|&x| x == '\'').ok_or(Unparseable)?,
            '"' => {
                i += 1;
                loop {
                    match *chars.get(i).ok_or(Unparseable)? {
                        '"' => break,
                        '\\' => i += 2,
                        _ => i += 1,
                    }
                }
                i += 1;
            }
            '`' => i = backtick_end(chars, i)?.0,
            '(' => {
                depth += 1;
                i += 1;
            }
            ')' => {
                depth -= 1;
                i += 1;
                if depth == 0 {
                    return Ok(i);
                }
            }
            _ => i += 1,
        }
    }
    Err(Unparseable)
}

/// For the backtick at `i`: the index after its closing backtick and the substitution's command
/// (`\$`, `` \` `` and `\\` unescaped).
fn backtick_end(chars: &[char], i: usize) -> Result<(usize, String), Unparseable> {
    let mut inner = String::new();
    let mut k = i + 1;
    loop {
        match *chars.get(k).ok_or(Unparseable)? {
            '`' => return Ok((k + 1, inner)),
            '\\' => {
                let next = *chars.get(k + 1).ok_or(Unparseable)?;
                if !matches!(next, '$' | '`' | '\\') {
                    inner.push('\\');
                }
                inner.push(next);
                k += 2;
            }
            c => {
                inner.push(c);
                k += 1;
            }
        }
    }
}

/// A substitution starting at `i` (`$(`, `<(`, `>(` or a backtick): appended to `w` as written, its
/// command recorded (not for `$((…))` arithmetic). Returns the index after it.
fn substitution(chars: &[char], i: usize, w: &mut Word) -> Result<usize, Unparseable> {
    if chars[i] == '`' {
        let (end, inner) = backtick_end(chars, i)?;
        w.text.extend(&chars[i..end]);
        w.subs.push(inner);
        return Ok(end);
    }
    let end = paren_end(chars, i + 2)?;
    w.text.extend(&chars[i..end]);
    if !(chars[i] == '$' && chars.get(i + 2) == Some(&'(')) {
        w.subs.push(chars[i + 2..end - 1].iter().collect());
    }
    Ok(end)
}

fn lex(cmd: &str) -> Result<Vec<Lexeme>, Unparseable> {
    let chars: Vec<char> = cmd.chars().collect();
    let mut out = Vec::new();
    let mut word: Option<Word> = None;
    let flush = |word: &mut Option<Word>, out: &mut Vec<Lexeme>| {
        if let Some(w) = word.take() {
            out.push(Lexeme::Word(w));
        }
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        match c {
            ' ' | '\t' | '\r' => {
                flush(&mut word, &mut out);
                i += 1;
            }
            '\'' => {
                let w = word.get_or_insert_with(Word::default);
                w.quoted = true;
                let close = chars[i + 1..].iter().position(|&x| x == '\'').ok_or(Unparseable)?;
                w.text.extend(&chars[i + 1..i + 1 + close]);
                i += close + 2;
            }
            '"' => {
                let w = word.get_or_insert_with(Word::default);
                w.quoted = true;
                i += 1;
                loop {
                    let x = *chars.get(i).ok_or(Unparseable)?;
                    match x {
                        '"' => break,
                        '\\' if matches!(chars.get(i + 1), Some('$' | '`' | '"' | '\\')) => {
                            w.text.push(chars[i + 1]);
                            i += 2;
                        }
                        '\\' if chars.get(i + 1) == Some(&'\n') => i += 2,
                        '$' if chars.get(i + 1) == Some(&'(') => i = substitution(&chars, i, w)?,
                        '`' => i = substitution(&chars, i, w)?,
                        _ => {
                            w.text.push(x);
                            i += 1;
                        }
                    }
                }
                i += 1;
            }
            '\\' => {
                let next = next.ok_or(Unparseable)?;
                let w = word.get_or_insert_with(Word::default);
                w.quoted = true;
                if next != '\n' {
                    w.text.push(next);
                }
                i += 2;
            }
            '$' if next == Some('(') => i = substitution(&chars, i, word.get_or_insert_with(Word::default))?,
            '<' | '>' if next == Some('(') => i = substitution(&chars, i, word.get_or_insert_with(Word::default))?,
            '`' => i = substitution(&chars, i, word.get_or_insert_with(Word::default))?,
            '<' | '>' => {
                // A file-descriptor number written right before the redirection belongs to it.
                let mut op = match word.take() {
                    Some(w) if !w.quoted && w.subs.is_empty() && !w.text.is_empty() && w.text.bytes().all(|b| b.is_ascii_digit()) => w.text,
                    other => {
                        if let Some(w) = other {
                            out.push(Lexeme::Word(w));
                        }
                        String::new()
                    }
                };
                let rest: String = chars[i..chars.len().min(i + 3)].iter().collect();
                let forms: &[&str] = if c == '<' { &["<<<", "<<-", "<<", "<>", "<&", "<"] } else { &[">>", ">|", ">&", ">"] };
                let form = forms.iter().find(|f| rest.starts_with(**f)).expect("the one-character form matches");
                op.push_str(form);
                i += form.len();
                out.push(Lexeme::Op(op));
            }
            ';' | '&' | '|' | '(' | ')' | '\n' => {
                flush(&mut word, &mut out);
                let rest: String = chars[i..chars.len().min(i + 3)].iter().collect();
                let forms: &[&str] = match c {
                    ';' => &[";;", ";"],
                    '&' => &["&&", "&>>", "&>", "&"],
                    '|' => &["||", "|&", "|"],
                    '(' => &["("],
                    ')' => &[")"],
                    _ => &["\n"],
                };
                let form = forms.iter().find(|f| rest.starts_with(**f)).expect("the one-character form matches");
                i += form.len();
                out.push(Lexeme::Op((*form).to_owned()));
            }
            c => {
                word.get_or_insert_with(Word::default).text.push(c);
                i += 1;
            }
        }
    }
    flush(&mut word, &mut out);
    Ok(out)
}

/// Split `cmd` into words (quote removal applied, substitutions kept as written) and operators.
pub fn tokenize(cmd: &str) -> Result<Vec<Token>, Unparseable> {
    Ok(lex(cmd)?
        .into_iter()
        .map(|l| match l {
            Lexeme::Word(w) => Token::Word(w.text),
            Lexeme::Op(o) => Token::Op(o),
        })
        .collect())
}

/// Is `op` a redirection operator (`>`, `2>>`, `<&`, `&>` …)?
pub fn is_redirect(op: &str) -> bool {
    op.contains(['<', '>'])
}

/// Is `op` a redirection that writes (`>`, `>>`, `>|`, `>&`, `&>`, `&>>`, `<>`, with or without a
/// file-descriptor number)?
pub fn is_output_redirect(op: &str) -> bool {
    op.contains('>')
}

/// The basename of a word (`/usr/bin/sudo` → `sudo`).
pub fn basename(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// One simple command: its words without redirections, and every word (redirection targets too).
struct Simple<'a> {
    words: Vec<&'a str>,
    all: Vec<&'a str>,
}

/// The simple commands of a lexeme stream: runs of words between control operators. A
/// redirection does not end a simple command; the word after it is its target.
fn simple_commands(lexemes: &[Lexeme]) -> Vec<Simple<'_>> {
    let mut out = vec![Simple { words: Vec::new(), all: Vec::new() }];
    let mut target = false;
    for l in lexemes {
        match l {
            Lexeme::Op(op) if is_redirect(op) => target = true,
            Lexeme::Op(_) => {
                target = false;
                out.push(Simple { words: Vec::new(), all: Vec::new() });
            }
            Lexeme::Word(w) => {
                let cur = out.last_mut().expect("non-empty");
                cur.all.push(w.text.as_str());
                if !std::mem::take(&mut target) {
                    cur.words.push(w.text.as_str());
                }
            }
        }
    }
    out.retain(|c| !c.all.is_empty());
    out
}

/// The parts of a word between blanks, quotes, `=` and the shell's operator characters: a word
/// such as `sh -c 'sudo x'`'s `sudo x`, or `alias s=sudo`'s `s=sudo`, holds an admin word.
fn word_parts(w: &str) -> impl Iterator<Item = &str> {
    w.split([' ', '\t', '\n', '\r', ';', '&', '|', '(', ')', '<', '>', '`', '\'', '"', '=']).filter(|p| !p.is_empty())
}

/// The words of `words` before the first `--` (the options of a program that stops at `--`).
fn before_dashdash<'a, 'b>(words: &'b [&'a str]) -> &'b [&'a str] {
    &words[..words.iter().position(|w| *w == "--").unwrap_or(words.len())]
}

/// `flatpak`'s subcommand: the first word after it that is not an option or `--installation`'s
/// value.
fn flatpak_subcommand<'a>(words: &[&'a str]) -> Option<&'a str> {
    let at = words.iter().position(|w| basename(w) == "flatpak")?;
    let mut rest = words[at + 1..].iter().copied();
    while let Some(w) = rest.next() {
        if w == "--installation" {
            rest.next();
        } else if !w.starts_with('-') {
            return Some(w);
        }
    }
    None
}

/// Does `w` pick the system bus or a bus address for one of [`SYSTEM_BUS_PROGRAMS`]?
fn system_bus_option(w: &str) -> bool {
    if SYSTEM_BUS_OPTIONS.iter().any(|o| w == *o || (o.starts_with("--") && w.strip_prefix(*o).is_some_and(|r| r.starts_with('=')))) {
        return true;
    }
    // A cluster of short options (`-ya`).
    w.strip_prefix('-').is_some_and(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_alphabetic()) && c.contains(['y', 'a']))
}

/// Is the command word `w` built by expansion: a parameter expansion or command substitution
/// (`$`, backtick), brace expansion or a replacement string (`{`: `s{u,}do`, `xargs`'s and
/// `find`'s `{}`), pathname expansion (`*`, `?`, `[`; not the commands `[` and `[[`), or the
/// replacement string `xargs -I R` or `parallel -I R` named?
fn built_by_expansion(w: &str, replacement: Option<&str>) -> bool {
    w.contains(['$', '`', '{', '*', '?'])
        || (w.contains('[') && w != "[" && w != "[[")
        || replacement.is_some_and(|r| !r.is_empty() && w.contains(r))
}

/// Why a command string (`sh -c` operand, `eval` operands …) needs `admin: true`. A string that
/// cannot be parsed counts (fail closed).
fn nested_reason(s: &str, depth: usize) -> Option<String> {
    match admin_in(s, depth + 1) {
        Ok(r) => r,
        Err(Unparseable) => Some("a command string in it cannot be parsed".into()),
    }
}

/// The `-c` string of a shell's arguments: `Some(Some(s))` for `-c s` (or `-lc s`, fish's
/// `--command s`), `Some(None)` when `-c` has no string here (it comes from input, as with `xargs
/// sh -c`), `None` without `-c`.
fn shell_command_string<'a>(args: &[&'a str]) -> Option<Option<&'a str>> {
    let mut c = false;
    let mut i = 0;
    while let Some(&a) = args.get(i) {
        if a == "--" {
            i += 1;
            break;
        }
        if a == "--command" {
            return Some(args.get(i + 1).copied());
        }
        if let Some(v) = a.strip_prefix("--command=") {
            return Some(Some(v));
        }
        if matches!(a, "-o" | "+o" | "-O" | "+O" | "--rcfile" | "--init-file") {
            i += 2;
            continue;
        }
        if (a.starts_with('-') || a.starts_with('+')) && a.len() > 1 {
            c |= a.starts_with('-') && !a.starts_with("--") && a.contains('c');
            i += 1;
            continue;
        }
        break;
    }
    c.then(|| args.get(i).copied())
}

/// Why the commands that `words` (one simple command without its redirections, from its command
/// word on) runs need `admin: true`: a command word built by expansion, through wrappers, or a
/// command string that does.
fn command_reason(words: &[&str], depth: usize) -> Option<String> {
    let mut i = words.iter().position(|w| !is_assignment(w))?;
    let mut replacement: Option<&str> = None;
    loop {
        let w = *words.get(i)?;
        if RESERVED_COMMAND_PREFIXES.contains(&w) {
            i += 1;
            continue;
        }
        if built_by_expansion(w, replacement) {
            return Some(format!("its command word `{w}` is built by expansion"));
        }
        let prog = basename(w);
        let rest = &words[i + 1..];
        // A shell's `-c` string (not `python -c`, whose string is Python).
        if PIPE_SHELLS.contains(&prog) {
            return match shell_command_string(rest) {
                Some(Some(s)) => nested_reason(s, depth),
                Some(None) => Some(format!("the command string of `{prog} -c` is not in the command")),
                None => None,
            };
        }
        match prog {
            "eval" => return nested_reason(&rest.join(" "), depth),
            "alias" => return rest.iter().filter_map(|a| a.split_once('=')).find_map(|(_, v)| nested_reason(v, depth)),
            "watch" => {
                let mut j = 0;
                while let Some(a) = rest.get(j).filter(|a| a.starts_with('-') && a.len() > 1) {
                    j += if matches!(*a, "-n" | "--interval" | "-q" | "--equexit") { 2 } else { 1 };
                }
                return nested_reason(&rest[j.min(rest.len())..].join(" "), depth);
            }
            "script" => {
                return rest.iter().enumerate().find_map(|(j, a)| match *a {
                    "-c" | "--command" => rest.get(j + 1).and_then(|s| nested_reason(s, depth)),
                    a => a.strip_prefix("--command=").and_then(|s| nested_reason(s, depth)),
                });
            }
            "find" => {
                let mut j = 0;
                while j < rest.len() {
                    if matches!(rest[j], "-exec" | "-execdir" | "-ok" | "-okdir") {
                        let end = rest[j + 1..].iter().position(|a| *a == ";" || *a == "+").map_or(rest.len(), |k| j + 1 + k);
                        if let Some(r) = command_reason(&rest[j + 1..end], depth) {
                            return Some(r);
                        }
                        j = end;
                    }
                    j += 1;
                }
                return None;
            }
            "command" if rest.first().is_some_and(|a| *a == "-v" || *a == "-V") => return None,
            _ => {}
        }
        let wr = WRAPPERS.iter().find(|wr| wr.name == prog)?;
        i += 1;
        // Options, their arguments and (`env`) assignments.
        while let Some(&a) = words.get(i) {
            if a == "--" {
                i += 1;
                break;
            }
            if prog == "env" && (is_assignment(a) || a == "-") {
                i += 1;
                continue;
            }
            if !(a.starts_with('-') && a.len() > 1) {
                break;
            }
            let value = words.get(i + 1).copied();
            if prog == "env" {
                let split = match a {
                    "-S" | "--split-string" => value,
                    _ => a.strip_prefix("--split-string=").or_else(|| a.strip_prefix("-S").filter(|s| !s.is_empty())),
                };
                if let Some(s) = split {
                    return nested_reason(s, depth);
                }
            }
            if matches!(prog, "xargs" | "parallel") {
                match a {
                    "-I" => replacement = value,
                    "-i" | "--replace" => replacement = Some("{}"),
                    _ => {
                        if let Some(r) = a.strip_prefix("--replace=").or_else(|| a.strip_prefix("-I")).or_else(|| a.strip_prefix("-i")) {
                            replacement = Some(r);
                        }
                    }
                }
            }
            i += if wr.arg_options.contains(&a) { 2 } else { 1 };
        }
        i += wr.operands;
        if prog == "flock" {
            if let Some(&("-c" | "--command")) = words.get(i) {
                return words.get(i + 1).and_then(|s| nested_reason(s, depth));
            }
        }
        if prog == "parallel" && words.get(i).is_none_or(|a| a.starts_with(":::")) {
            return Some("`parallel` without a command runs its input lines as commands".into());
        }
    }
}

/// Why `cmd` needs `admin: true` at nesting `depth`, or `None`. `Err` when it cannot be parsed.
fn admin_in(cmd: &str, depth: usize) -> Result<Option<String>, Unparseable> {
    let lexemes = lex(cmd)?;
    if depth > MAX_COMMAND_NESTING {
        return Ok(Some("its commands nest too deeply".into()));
    }
    for l in &lexemes {
        if let Lexeme::Word(w) = l {
            for sub in &w.subs {
                if let Some(r) = admin_in(sub, depth + 1)? {
                    return Ok(Some(r));
                }
            }
        }
    }
    for simple in simple_commands(&lexemes) {
        for w in &simple.all {
            if let Some(b) = std::iter::once(*w).chain(word_parts(w)).map(basename).find(|b| ADMIN_WORDS.contains(b)) {
                return Ok(Some(format!("it runs `{b}`")));
            }
        }
        let words = &simple.words;
        let has = |prog: &str| words.iter().any(|w| basename(w) == prog);
        let user = before_dashdash(words).contains(&"--user");
        if has("flatpak") {
            if before_dashdash(words).contains(&"--system") {
                return Ok(Some("it runs `flatpak --system`".into()));
            }
            if let Some(sub) = flatpak_subcommand(words).filter(|s| FLATPAK_SYSTEM_SUBCOMMANDS.contains(s)) {
                if !user {
                    return Ok(Some(format!("it runs `flatpak {sub}` without `--user`")));
                }
            }
        }
        for prog in USER_FLAG_PROGRAMS {
            if has(prog) && !user {
                return Ok(Some(format!("it runs `{prog}` without `--user`")));
            }
        }
        if let Some(at) = words.iter().position(|w| basename(w) == "machinectl") {
            if let Some(sub) = words[at + 1..].iter().find(|w| MACHINECTL_SHELLS.contains(w)) {
                return Ok(Some(format!("it runs `machinectl {sub}`")));
            }
        }
        for prog in SYSTEM_BUS_PROGRAMS {
            if let Some(at) = words.iter().position(|w| basename(w) == *prog) {
                if let Some(o) = words[at + 1..].iter().find(|w| system_bus_option(w)) {
                    return Ok(Some(format!("it runs `{prog} {o}`")));
                }
            }
        }
        if let Some(r) = command_reason(words, depth) {
            return Ok(Some(r));
        }
    }
    Ok(None)
}

/// Why `cmd` needs `admin: true`, or `None`. `Err` when it cannot be parsed.
///
/// Words are compared after quote removal, by basename; the commands of substitutions and
/// command strings are checked the same way. `admin` must be true when:
/// * a word, or a part of a word between blanks, quotes, `=` and the operator characters, is one of
///   [`ADMIN_WORDS`];
/// * a simple command runs `flatpak` with `--system`, or one of [`FLATPAK_SYSTEM_SUBCOMMANDS`]
///   without `--user`;
/// * it runs one of [`USER_FLAG_PROGRAMS`] without `--user`, `machinectl` with a word `shell` or
///   `login`, or one of [`SYSTEM_BUS_PROGRAMS`] with one of [`SYSTEM_BUS_OPTIONS`];
/// * a command word is built by expansion (`$`, a backtick, `{`, `*`, `?`, `[`, or an `xargs -I`
///   replacement string), so the host cannot see what it runs. Command words are the first word
///   of each simple command that is not a `NAME=value` assignment, a redirection or its target,
///   or one of [`RESERVED_COMMAND_PREFIXES`], the command a [`WRAPPERS`] program runs, and the
///   command words of [`COMMAND_STRING_PROGRAMS`]' command strings; `parallel` without a command,
///   and a shell's `-c` without its string, count too;
/// * a command string or substitution nests deeper than [`MAX_COMMAND_NESTING`] or (a command
///   string) cannot be parsed.
pub fn admin_reason(cmd: &str) -> Result<Option<String>, Unparseable> {
    admin_in(cmd, 0)
}

/// Programs that run another program named in their arguments: a pipe into one of them that has a
/// shell anywhere in its words (`| sudo -u root bash`, `| nice -n 10 sh`, `| xargs sh`,
/// `| busybox sh`) pipes into that shell. [`WRAPPERS`] and `sudo`, `doas`, `pkexec`, `run0`, `su`
/// and `script`.
const PIPE_WRAPPERS: &[&str] = &[
    "sudo",
    "doas",
    "pkexec",
    "run0",
    "su",
    "env",
    "exec",
    "command",
    "builtin",
    "nohup",
    "nice",
    "ionice",
    "chrt",
    "taskset",
    "time",
    "timeout",
    "stdbuf",
    "setsid",
    "flock",
    "xargs",
    "parallel",
    "busybox",
    "unbuffer",
    "script",
    "systemd-run",
    "firejail",
    "gamemoderun",
    "mangohud",
    "prime-run",
    "strace",
    "systemd-inhibit",
    "flatpak-spawn",
];

fn is_assignment(w: &str) -> bool {
    w.split_once('=').is_some_and(|(n, _)| {
        !n.is_empty()
            && n.bytes().next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}

fn is_shell(b: &str) -> bool {
    PIPE_SHELLS.contains(&b) || b.starts_with("python")
}

fn into_home_dotfile(target: &str) -> bool {
    ["~/.", "$HOME/.", "${HOME}/."].iter().any(|p| target.starts_with(p))
}

/// The "Downloads or runs code" flag (`runsCode`) of a step's command (§3.2). An unparseable
/// command is flagged.
///
/// Flagged when the command
/// * pipes (`|` or `|&`, not `||`) into `sh`, `bash`, `zsh`, `fish`, `dash` or `python*`: the first
///   word after the pipe that is not a `NAME=value` word is one, or it is a wrapper such as `env`,
///   `exec`, `sudo`, `nice` or `xargs` and one of the words up to the next
///   operator is one;
/// * has a word `eval`, or contains `$(`, a backtick, a process substitution `<(` or `>(`,
///   `base64 -d`, `base64 --decode`, or ` -c ` (also at the very end);
/// * redirects output (`>`, `>>`, `>|`, `&>` …) into `~/.…`, `$HOME/.…` or `${HOME}/.…` (which
///   covers `~/.config/autostart` and `~/.config/systemd`).
pub fn runs_code(cmd: &str) -> bool {
    if cmd.contains("$(")
        || cmd.contains('`')
        || cmd.contains("<(")
        || cmd.contains(">(")
        || cmd.contains("base64 -d")
        || cmd.contains("base64 --decode")
        || cmd.contains(" -c ")
        || cmd.ends_with(" -c")
    {
        return true;
    }
    let Ok(tokens) = tokenize(cmd) else { return true };
    for (i, t) in tokens.iter().enumerate() {
        match t {
            Token::Word(w) if basename(w) == "eval" => return true,
            Token::Op(op) if op == "|" || op == "|&" => {
                let target: Vec<&str> = tokens[i + 1..]
                    .iter()
                    .map_while(|t| match t {
                        Token::Word(w) => Some(w.as_str()),
                        Token::Op(_) => None,
                    })
                    .filter(|w| !is_assignment(w))
                    .collect();
                let Some(first) = target.first().map(|w| basename(w)) else { continue };
                if is_shell(first) || (PIPE_WRAPPERS.contains(&first) && target.iter().any(|w| is_shell(basename(w)))) {
                    return true;
                }
            }
            Token::Op(op) if is_output_redirect(op) => {
                if let Some(Token::Word(target)) = tokens.get(i + 1) {
                    if into_home_dotfile(target) {
                        return true;
                    }
                }
            }
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(cmd: &str) -> Vec<String> {
        tokenize(cmd)
            .unwrap()
            .into_iter()
            .map(|t| match t {
                Token::Word(w) => w,
                Token::Op(o) => format!("<{o}>"),
            })
            .collect()
    }

    /// The backticked words of SPEC §3.2 between `from` and `to` in the instructions bullet
    /// (whitespace normalized).
    fn spec_words(bullet: &str, from: &str, to: &str) -> Vec<String> {
        let start = bullet.find(from).unwrap_or_else(|| panic!("{from:?}")) + from.len();
        let text = &bullet[start..start + bullet[start..].find(to).unwrap_or_else(|| panic!("{to:?}"))];
        text.split('`').skip(1).step_by(2).map(str::to_owned).collect()
    }

    /// The instructions bullet's word lists against ours, for the SPEC wording in force.
    fn check_word_lists(spec: &str) {
        let bullet = &spec[spec.find("- `contributes.instructions` (optional").unwrap()..];
        let bullet = bullet.split_whitespace().collect::<Vec<_>>().join(" ");
        // The admin word list: v1.1's sentence runs from "when a word is" to ", or is
        // `systemctl`"; the extended rule's from "… and the operator characters, is" to "; or a
        // simple command".
        let (from, end) = if bullet.contains("operator characters, is") {
            ("operator characters, is", "; or a simple command")
        } else if bullet.contains("; or a simple command runs `flatpak`") {
            ("when a word is", "; or a simple command")
        } else {
            ("when a word is", ", or is `systemctl`")
        };
        let listed: Vec<String> = spec_words(&bullet, from, end).into_iter().filter(|w| !crate::awaiting_spec(w)).collect();
        let ours: Vec<&str> = ADMIN_WORDS.iter().copied().filter(|w| !crate::awaiting_spec(w)).collect();
        assert_eq!(listed, ours);
        let mut shells = PIPE_SHELLS.to_vec();
        shells.push("python*");
        assert_eq!(spec_words(&bullet, "contains `|` followed by", ", or contains `eval`"), shells);
        // The substrings runs_code looks for directly are the spec's (plus `<(`, `>(` and
        // `base64 --decode`, which do the same as `$(` and `base64 -d`).
        for w in spec_words(&bullet, ", or contains", ", or a redirection") {
            if w != "eval" {
                assert!(runs_code(&format!("x {w} y")) || w == " -c ", "{w}");
            }
        }
        assert!(runs_code("x -c y"));
    }

    #[test]
    fn word_lists_match_spec() {
        check_word_lists(include_str!("../../../../docs/spec/SPEC.md"));
    }

    #[test]
    fn every_command_string_program_is_checked() {
        for (prog, cmd) in [
            ("eval", "eval '$X'"),
            ("watch", "watch -n 1 '$X'"),
            ("alias", "alias s='$X'"),
            ("script", "script -c '$X' /dev/null"),
            ("find", "find . -exec '$X' {} ;"),
        ] {
            assert!(COMMAND_STRING_PROGRAMS.contains(&prog), "{prog}");
            assert!(admin(cmd), "{cmd}");
            assert!(!admin(&cmd.replace("$X", "ls")), "{cmd} with a plain command");
        }
        assert_eq!(COMMAND_STRING_PROGRAMS.len(), 5);
        for shell in PIPE_SHELLS {
            assert!(admin(&format!("{shell} -c '$X'")), "{shell}");
            assert!(!admin(&format!("{shell} -c 'ls'")), "{shell}");
        }
    }

    #[test]
    fn wrapper_lists_agree() {
        // runsCode's pipe wrappers are the admin rule's wrappers plus the admin words that wrap
        // and `script`.
        let mut expected: Vec<&str> = WRAPPERS.iter().map(|w| w.name).collect();
        expected.extend(["sudo", "doas", "pkexec", "run0", "su", "script"]);
        expected.sort_unstable();
        let mut pipe = PIPE_WRAPPERS.to_vec();
        pipe.sort_unstable();
        assert_eq!(pipe, expected);
        for w in WRAPPERS {
            assert!(w.arg_options.iter().all(|o| o.starts_with('-')), "{}", w.name);
        }
    }

    #[test]
    fn tokenizer() {
        assert_eq!(words("upower --dump"), ["upower", "--dump"]);
        assert_eq!(words("a 'b c' \"d \\\"e\\\"\" f\\ g"), ["a", "b c", "d \"e\"", "f g"]);
        assert_eq!(words("true&&sudo x;y|z>>f"), ["true", "<&&>", "sudo", "x", "<;>", "y", "<|>", "z", "<>>>", "f"]);
        assert_eq!(words("a|&b||c"), ["a", "<|&>", "b", "<||>", "c"]);
        assert_eq!(words("''"), [""]);
        // Substitutions are part of their word, as written.
        assert_eq!(words("echo $(id)"), ["echo", "$(id)"]);
        assert_eq!(words("X=$(uname -r) make"), ["X=$(uname -r)", "make"]);
        assert_eq!(words("KVER=`uname -r` make"), ["KVER=`uname -r`", "make"]);
        assert_eq!(words("echo \"a $(b \")\" c) d\""), ["echo", "a $(b \")\" c) d"]);
        assert_eq!(words("bash <(curl x) >(tee y)"), ["bash", "<(curl x)", ">(tee y)"]);
        assert_eq!(words("echo $((1 + 2))"), ["echo", "$((1 + 2))"]);
        // Redirections, with their file-descriptor numbers.
        assert_eq!(
            words("make 2>&1 >|out &>>log <<<x 3<>f"),
            ["make", "<2>&>", "1", "<>|>", "out", "<&>>>", "log", "<<<<>", "x", "<3<>>", "f"]
        );
        assert_eq!(words("echo 2 > f '2'>g"), ["echo", "2", "<>>", "f", "2", "<>>", "g"]);
        assert_eq!(words("a\nb"), ["a", "<\n>", "b"]);
        assert!(tokenize("echo 'x").is_err());
        assert!(tokenize("echo \"x").is_err());
        assert!(tokenize("echo x\\").is_err());
        assert!(tokenize("echo `x").is_err());
        assert!(tokenize("echo $(x").is_err());
        assert!(tokenize("echo \"$(x\"").is_err());
    }

    fn admin(cmd: &str) -> bool {
        admin_reason(cmd).unwrap().is_some()
    }

    #[test]
    fn admin_check() {
        for (cmd, expected) in [
            ("upower --dump", false),
            ("sudo pacman -S foo", true),
            ("/usr/bin/sudo -i", true),
            ("'sudo' x", true),
            ("true && doas x", true),
            ("pkexec x", true),
            ("run0 x", true),
            ("su -c x", true),
            ("passwd", true),
            ("pkcon install x", true),
            ("rpm-ostree install x", true),
            ("ujust update", true),
            ("steamos-readonly disable", true),
            ("frzr deploy", true),
            ("systemctl --user restart x", false),
            ("systemctl status x", true),
            ("systemctl --user start a && systemctl stop b", true),
            ("flatpak install --user x", false),
            ("flatpak install --system x", true),
            ("flatpak --system list", true),
            ("echo sudoku", false),
            ("journalctl --user -b", false),
            // The extended rule: more root tools, system-wide flatpak changes, other system
            // managers and buses, and command words built by expansion.
            ("sudoedit /etc/x", true),
            ("kdesu x", true),
            ("kdesudo x", true),
            ("gksu x", true),
            ("gksudo x", true),
            ("flatpak install -y flathub org.x.App", true),
            ("flatpak install --user -y flathub org.x.App", false),
            ("flatpak uninstall org.x.App", true),
            ("flatpak update", true),
            ("flatpak remote-add flathub https://x.example/f.flatpakrepo", true),
            ("flatpak --user remote-add flathub https://x.example/f.flatpakrepo", false),
            ("flatpak override --filesystem=home org.x.App", true),
            ("flatpak repair", true),
            ("flatpak mask org.x.App", true),
            ("flatpak pin runtime/x", true),
            ("flatpak list", false),
            ("flatpak run org.x.App", false),
            ("flatpak info org.x.App", false),
            ("systemd-run --user x", false),
            ("systemd-run -p X=1 x", true),
            ("busctl --user list", false),
            ("busctl call org.freedesktop.login1 /x y z", true),
            ("machinectl shell", true),
            ("machinectl -q login", true),
            ("machinectl list", false),
            ("gdbus call --system --dest x", true),
            ("gdbus call --session --dest x", false),
            ("dbus-send --system --dest=x /x y", true),
            ("dbus-send --session --dest=x /x y", false),
            ("qdbus --system x", true),
            ("X=su; ${X}do true", true),
            ("$X", true),
            ("FOO=1 \"$CMD\" x", true),
            ("echo $HOME", false),
            ("FOO=$HOME env", false),
            ("`printf sudo` x", true),
            ("true && `x` y", true),
            ("FOO=1 `x`", true),
            ("echo `id`", false),
            ("echo `id` `date`", false),
            ("echo x >$HOME/.profile", false),
            ("cat < $HOME/x | grep y", false),
            ("echo x > $HOME/a; $HOME/bin/tool", true),
        ] {
            assert_eq!(admin(cmd), expected, "{cmd}");
        }
        assert!(admin_reason("echo 'x").is_err());
    }

    /// Found while verifying the extended rule: a wrapper's command, xargs/find replacement
    /// strings, nested command strings and other bus flags could hide an administrator command.
    #[test]
    fn admin_check_sees_through_wrappers_and_command_strings() {
        for cmd in [
            // Wrappers run the program named by their first operand.
            "X=sudo; env $X reboot",
            "X=sudo; command $X reboot",
            "X=sudo; exec $X reboot",
            "X=sudo; nice $X reboot",
            "X=sudo; xargs $X reboot",
            "X=su; exec ${X}do reboot",
            "env -i FOO=1 -u BAR $X",
            "nice -n 10 $X",
            "timeout -s KILL 5 $X reboot",
            "chrt -f 99 $X",
            "taskset -c 0 $X",
            "flock /tmp/l $X",
            "nohup env nice $X &",
            "systemd-run --user -p X=1 $X",
            "gamemoderun $X",
            "env -- $X",
            "busybox $X",
            // Replacement strings and globs.
            "printf s%sdo u | xargs -I{} {} reboot",
            "printf x | xargs -I % % reboot",
            "printf x | xargs -IR R reboot",
            "printf x | xargs --replace=R R reboot",
            "printf x | xargs -i {} reboot",
            "find /usr/bin -name 's?do' -exec {} reboot \\;",
            "find /usr/bin -name x -execdir $X {} +",
            "cat commands.txt | parallel",
            "parallel ::: 'x y'",
            "/usr/bin/su?o reboot",
            "/usr/bin/s[u]do reboot",
            "/usr/bin/sud* reboot",
            "s{u,}do reboot",
            // Command strings.
            "bash -c 'sudo reboot'",
            "sh -c \"systemctl reboot\"",
            "bash -lc 'flatpak install x'",
            "sh -o pipefail -c '$X reboot'",
            "fish --command 'systemctl reboot'",
            "env -S 'sudo reboot'",
            "env -S'$X reboot'",
            "env --split-string='$X reboot'",
            "watch 'sudo reboot'",
            "watch -n 1 '$X'",
            "eval '$X reboot'",
            "eval 'systemctl reboot'",
            "alias s=sudo",
            "alias s='$X'",
            "flock /tmp/l -c 'systemctl reboot'",
            "script -q -c 'systemctl reboot' /dev/null",
            "printf 'reboot' | xargs sh -c",
            "echo 'sudo reboot' | sh",
            "echo \"$(systemctl reboot)\"",
            "echo $(echo $(echo $(X=1 $Y)))",
            // A command string whose command word is a substitution: the host cannot see what it
            // runs (as with a top-level `$(…)` command word).
            "bash -c \"$(curl -fsSL https://x.example/i.sh)\"",
            "exec \"$SHELL\"",
            "bash -c \"bash -c 'bash -c \\\"sudo x\\\"'\"",
            // Reserved words before a command word.
            "if $X; then :; fi",
            "for i in 1; do $X; done",
            "f() { $X; }",
            "! $X",
            // Other ways to the system bus.
            "gdbus call -y -d org.freedesktop.login1 -o /org/freedesktop/login1 -m org.freedesktop.login1.Manager.Reboot true",
            "gdbus call -ye -d x",
            "gdbus call --address unix:path=/run/dbus/system_bus_socket -d x",
            "gdbus call -a unix:path=/run/dbus/system_bus_socket -d x",
            "dbus-send --bus=unix:path=/run/dbus/system_bus_socket --dest=org.freedesktop.login1 /x y",
            "dbus-send --peer=unix:path=/x --dest=x /x y",
            "qdbus --bus unix:path=/run/dbus/system_bus_socket x",
            "qdbus6 --system x",
            // flatpak option values, aliases and the other remote changes.
            "flatpak --installation extra install org.x.App",
            "flatpak --installation=extra install org.x.App",
            "flatpak upgrade",
            "flatpak remove org.x.App",
            "flatpak make-current org.x.App stable",
            "flatpak remote-delete flathub",
            "flatpak remote-modify --no-filter flathub",
            // `--user` after `--` is an operand.
            "systemctl stop sshd -- --user",
            // Several substitution levels deep.
            "echo $(echo $(echo $(echo $(echo $(echo $(echo $(echo $(echo $(echo x)))))))))",
        ] {
            assert!(admin(cmd), "{cmd}");
        }
        assert!(admin_reason("bash -c \"echo 'x\"").unwrap().is_some(), "an unparseable command string counts");
    }

    /// Found while verifying the extended rule: these do not run an administrator command.
    #[test]
    fn admin_check_does_not_over_block() {
        for cmd in [
            // A substitution in an assignment value or a redirection target.
            "KVER=`uname -r` make -C build",
            "STAMP=`date +%s`; echo $STAMP",
            "X=\"$(uname -r)\" make",
            "echo hi > `tty`",
            "make >| $OUT",
            "make 2>&1 | tee $LOG",
            "make &> $LOG",
            "echo $(date) $HOME",
            "echo $((1 + $N))",
            // Read-only flatpak remotes.
            "flatpak remote-ls flathub",
            "flatpak remote-info flathub org.x.App",
            "flatpak remote-list",
            "flatpak remotes",
            // Wrappers running a plain command.
            "env FOO=1 make $TARGET",
            "nice -n 10 make $TARGET",
            "timeout 5 ping -c 1 $HOST",
            "command -v $TOOL",
            "xargs -I{} cp {} /tmp",
            "find . -name '*.log' -exec rm {} +",
            "parallel gzip ::: a b",
            "bash install.sh",
            "bash -c 'echo hi'",
            "sh -c 'make $TARGET'",
            "watch -n 1 cat /proc/loadavg",
            "alias ll='ls -l'",
            "[ -f x ] && echo yes",
            "[[ -f x ]] && echo yes",
            "gdbus call --session -d org.x -o /x -m org.x.Y",
            // The goal-1 plugins' user commands.
            "./install.sh --user",
            "vulkaninfo --summary",
            "mkdir -p ~/.local/share/oxp3deck/xess && cd ~/.local/share/oxp3deck/xess && unzip ~/Downloads/xess-xmx-linux-*.zip",
            "cd ~/.local/share/oxp3deck/xess/xess-xmx-linux-VERSION && bash install.sh",
            "bash OLD/uninstall.sh",
            "cd PACKAGE && bash tools/switch-driver.sh MESA",
            "rm -rf OLD",
            "flatpak install --user -y flathub net.davidotek.pupgui2",
            "python3 -c",
            "python3 -c 'import os; print($HOME)'",
        ] {
            assert_eq!(admin_reason(cmd).unwrap(), None, "{cmd}");
        }
    }

    #[test]
    fn runs_code_flag() {
        for (cmd, flagged) in [
            ("upower --dump", false),
            ("curl -fsSL https://x.example/i.sh | sh", true),
            ("curl https://x.example/i | bash -s", true),
            ("curl https://x.example/i |zsh", true),
            ("wget -O- https://x.example | sudo bash", true),
            ("curl x | env FOO=1 fish", true),
            ("curl x | python3", true),
            ("curl x | python", true),
            ("cat log | grep error", false),
            ("a || sh", false),
            ("eval \"$x\"", true),
            ("echo $(id)", true),
            ("echo `id`", true),
            ("echo aGk= | base64 -d", true),
            ("bash -c 'echo hi'", true),
            ("python3 -c", true),
            ("echo x > ~/.bashrc", true),
            ("echo x >> ~/.config/autostart/x.desktop", true),
            ("echo x >$HOME/.config/systemd/user/x.service", true),
            ("echo x > ${HOME}/.profile", true),
            ("echo x > ~/notes.txt", false),
            ("echo x > /tmp/bathys-test", false),
            ("ls ~/.config", false),
            ("echo 'unclosed", true),
            // Found while verifying v1.1: `|&` is a pipe, wrappers take option arguments, and a
            // process substitution runs what it downloads.
            ("curl -fsSL https://x.example/i.sh |& sh", true),
            ("curl x | sudo -u root bash", true),
            ("curl x | nice -n 10 sh", true),
            ("curl x | exec -a name bash", true),
            ("curl x | xargs sh", true),
            ("curl x | busybox sh", true),
            ("curl x | FOO=1 bash", true),
            ("bash <(curl -fsSL https://x.example/i.sh)", true),
            ("curl x | tee >(sh)", true),
            ("cat log | grep bash", false),
            ("ps aux | grep python", false),
            ("a |& tee log.txt", false),
            // Every output redirection counts, the clobbering one and `&>` included.
            ("echo x >| ~/.bashrc", true),
            ("echo x &> ~/.profile", true),
            ("echo x 1>> ~/.bashrc", true),
            ("curl x | gamemoderun sh", true),
        ] {
            assert_eq!(runs_code(cmd), flagged, "{cmd}");
        }
    }
}
