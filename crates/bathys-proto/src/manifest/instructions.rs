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
//! * unquoted blanks separate words; unquoted `;`, `&`, `|`, `(`, `)`, `<`, `>` and `` ` `` are
//!   operators (they end a word and are tokens of their own, `&&`, `||`, `|&`, `>>` included);
//! * `'…'` is literal, `"…"` removes the quotes and the backslash before `` $ ` " \ ``, a
//!   backslash outside quotes escapes the next character (quote removal);
//! * an unclosed quote or a trailing backslash makes the command unparseable, and an unparseable
//!   command is refused (fail closed).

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
/// system-wide one (a polkit administrator action). `remote-*` covers every `remote-…`
/// subcommand.
pub const FLATPAK_SYSTEM_SUBCOMMANDS: &[&str] = &["install", "uninstall", "update", "remote-*", "override", "repair", "mask", "pin"];

/// Programs that act on the system manager or system bus unless given `--user`.
pub const USER_FLAG_PROGRAMS: &[&str] = &["systemctl", "systemd-run", "busctl"];

/// Programs that act on the system bus with `--system`.
pub const SYSTEM_BUS_PROGRAMS: &[&str] = &["gdbus", "dbus-send", "qdbus"];

/// `machinectl` subcommands that open a shell (as root by default).
pub const MACHINECTL_SHELLS: &[&str] = &["shell", "login"];

/// Shells (and `python*`) that a pipe into marks a step `runsCode`.
pub const PIPE_SHELLS: &[&str] = &["sh", "bash", "zsh", "fish", "dash"];

/// One token of a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    /// A word after quote removal.
    Word(String),
    /// An unquoted operator (`;`, `&&`, `|`, `>>`, `` ` `` …).
    Op(String),
}

/// The command could not be split into shell words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the command has an unclosed quote or a trailing backslash")]
pub struct Unparseable;

fn is_op_char(c: char) -> bool {
    matches!(c, ';' | '&' | '|' | '(' | ')' | '<' | '>' | '`')
}

/// Split `cmd` into words (quote removal applied) and operators.
pub fn tokenize(cmd: &str) -> Result<Vec<Token>, Unparseable> {
    let mut out = Vec::new();
    let mut word: Option<String> = None;
    let chars: Vec<char> = cmd.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            ' ' | '\t' | '\n' | '\r' => {
                if let Some(w) = word.take() {
                    out.push(Token::Word(w));
                }
                i += 1;
            }
            '\'' => {
                let w = word.get_or_insert_with(String::new);
                let close = chars[i + 1..].iter().position(|&x| x == '\'').ok_or(Unparseable)?;
                w.extend(&chars[i + 1..i + 1 + close]);
                i += close + 2;
            }
            '"' => {
                let w = word.get_or_insert_with(String::new);
                i += 1;
                loop {
                    let x = *chars.get(i).ok_or(Unparseable)?;
                    match x {
                        '"' => break,
                        '\\' if matches!(chars.get(i + 1), Some('$' | '`' | '"' | '\\')) => {
                            w.push(chars[i + 1]);
                            i += 2;
                        }
                        '\\' if chars.get(i + 1) == Some(&'\n') => i += 2,
                        _ => {
                            w.push(x);
                            i += 1;
                        }
                    }
                }
                i += 1;
            }
            '\\' => {
                let next = *chars.get(i + 1).ok_or(Unparseable)?;
                if next != '\n' {
                    word.get_or_insert_with(String::new).push(next);
                }
                i += 2;
            }
            c if is_op_char(c) => {
                if let Some(w) = word.take() {
                    out.push(Token::Word(w));
                }
                let doubled = matches!(c, '&' | '|' | '>' | ';') && chars.get(i + 1) == Some(&c);
                // `|&` (bash: pipe stdout and stderr) is one pipe operator.
                let pipe_amp = c == '|' && chars.get(i + 1) == Some(&'&');
                let op: String = if doubled {
                    [c, c].iter().collect()
                } else if pipe_amp {
                    "|&".into()
                } else {
                    c.to_string()
                };
                i += op.chars().count();
                out.push(Token::Op(op));
            }
            c => {
                word.get_or_insert_with(String::new).push(c);
                i += 1;
            }
        }
    }
    if let Some(w) = word.take() {
        out.push(Token::Word(w));
    }
    Ok(out)
}

/// The basename of a word (`/usr/bin/sudo` → `sudo`).
pub fn basename(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// The simple commands of a token stream: runs of words between operators.
fn simple_commands(tokens: &[Token]) -> Vec<Vec<&str>> {
    let mut out = vec![Vec::new()];
    for t in tokens {
        match t {
            Token::Word(w) => out.last_mut().expect("non-empty").push(w.as_str()),
            Token::Op(_) => out.push(Vec::new()),
        }
    }
    out.retain(|c| !c.is_empty());
    out
}

/// The command word of each simple command: the first word that is not a `NAME=value`
/// assignment. Redirections (`<`, `>`, `>>`) do not end a simple command, and the word after one
/// is its target, not a command word.
fn command_words(tokens: &[Token]) -> Vec<&str> {
    let mut out = Vec::new();
    let mut found = false;
    let mut after_redirect = false;
    for t in tokens {
        match t {
            Token::Op(op) if matches!(op.as_str(), "<" | ">" | ">>") => after_redirect = true,
            Token::Op(_) => {
                found = false;
                after_redirect = false;
            }
            Token::Word(_) if after_redirect => after_redirect = false,
            Token::Word(w) if !found && !is_assignment(w) => {
                out.push(w.as_str());
                found = true;
            }
            Token::Word(_) => {}
        }
    }
    out
}

/// The first word after `prog` (by basename) that is not an option, in one simple command.
fn subcommand_after<'a>(simple: &[&'a str], prog: &str) -> Option<&'a str> {
    let at = simple.iter().position(|w| basename(w) == prog)?;
    simple[at + 1..].iter().copied().find(|w| !w.starts_with('-'))
}

/// An opening backtick in command position: the substitution's output would be run as a command
/// (`` `printf sudo` x ``), so the command word is built by expansion.
fn backtick_command_word(tokens: &[Token]) -> bool {
    let mut open = false;
    // Only assignments since the last operator: the next word would be the command word.
    let mut command_position = true;
    for t in tokens {
        match t {
            Token::Op(op) if op == "`" => {
                if !open && command_position {
                    return true;
                }
                open = !open;
                // A closing backtick ends a substitution inside a word list: what follows is an
                // argument, not a command.
                command_position = open;
            }
            Token::Op(_) => command_position = true,
            Token::Word(w) => command_position &= is_assignment(w),
        }
    }
    false
}

/// Why `cmd` needs `admin: true`, or `None`. `Err` when it cannot be parsed.
///
/// Words are compared after quote removal, by basename. `admin` must be true when:
/// * a word is one of [`ADMIN_WORDS`];
/// * a simple command runs `flatpak` with `--system`, or one of [`FLATPAK_SYSTEM_SUBCOMMANDS`]
///   without `--user`;
/// * it runs one of [`USER_FLAG_PROGRAMS`] without `--user`, `machinectl shell` or `machinectl
///   login`, or one of [`SYSTEM_BUS_PROGRAMS`] with `--system`;
/// * a command word (the first word of a simple command that is not a `NAME=value` assignment)
///   contains `$`, or a backtick substitution stands in command position: the command is built by
///   expansion, so the host cannot see what it runs.
pub fn admin_reason(cmd: &str) -> Result<Option<String>, Unparseable> {
    let tokens = tokenize(cmd)?;
    for simple in simple_commands(&tokens) {
        for w in &simple {
            let b = basename(w);
            if ADMIN_WORDS.contains(&b) {
                return Ok(Some(format!("it runs `{b}`")));
            }
        }
        let has = |prog: &str| simple.iter().any(|w| basename(w) == prog);
        let user = simple.contains(&"--user");
        if has("flatpak") {
            if simple.contains(&"--system") {
                return Ok(Some("it runs `flatpak --system`".into()));
            }
            let sub = subcommand_after(&simple, "flatpak").unwrap_or_default();
            let system_sub =
                FLATPAK_SYSTEM_SUBCOMMANDS.iter().any(|s| s.strip_suffix('*').map_or(*s == sub, |prefix| sub.starts_with(prefix)));
            if system_sub && !user {
                return Ok(Some(format!("it runs `flatpak {sub}` without `--user`")));
            }
        }
        for prog in USER_FLAG_PROGRAMS {
            if has(prog) && !user {
                return Ok(Some(format!("it runs `{prog}` without `--user`")));
            }
        }
        if has("machinectl") {
            if let Some(sub) = subcommand_after(&simple, "machinectl").filter(|s| MACHINECTL_SHELLS.contains(s)) {
                return Ok(Some(format!("it runs `machinectl {sub}`")));
            }
        }
        for prog in SYSTEM_BUS_PROGRAMS {
            if has(prog) && simple.contains(&"--system") {
                return Ok(Some(format!("it runs `{prog} --system`")));
            }
        }
    }
    if let Some(word) = command_words(&tokens).into_iter().find(|w| w.contains('$')) {
        return Ok(Some(format!("its command word `{word}` is built by expansion")));
    }
    if backtick_command_word(&tokens) {
        return Ok(Some("a backtick substitution builds its command word".into()));
    }
    Ok(None)
}

/// Programs that run another program named in their arguments: a pipe into one of them that has a
/// shell anywhere in its words (`| sudo -u root bash`, `| nice -n 10 sh`, `| xargs sh`,
/// `| busybox sh`) pipes into that shell.
const PIPE_WRAPPERS: &[&str] = &[
    "sudo", "doas", "pkexec", "run0", "su", "env", "exec", "command", "builtin", "nohup", "nice", "ionice", "chrt", "taskset", "time",
    "timeout", "stdbuf", "setsid", "flock", "xargs", "parallel", "busybox", "unbuffer", "script", "systemd-run", "firejail",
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
/// * redirects (`>`, `>>`) into `~/.…`, `$HOME/.…` or `${HOME}/.…` (which covers
///   `~/.config/autostart` and `~/.config/systemd`).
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
            Token::Op(op) if op == ">" || op == ">>" => {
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

    /// The backticked words of SPEC §3.2 between `from` and `to` in the instructions bullet.
    fn spec_words(from: &str, to: &str) -> Vec<String> {
        let spec = include_str!("../../../../docs/spec/SPEC.md");
        let bullet = &spec[spec.find("- `contributes.instructions` (optional").unwrap()..];
        let bullet = bullet.split_whitespace().collect::<Vec<_>>().join(" ");
        let start = bullet.find(from).unwrap() + from.len();
        let text = &bullet[start..start + bullet[start..].find(to).unwrap()];
        text.split('`').skip(1).step_by(2).map(str::to_owned).collect()
    }

    #[test]
    fn word_lists_match_spec() {
        // The admin word list: SPEC's sentence ends at "; or a simple command" (or, before the
        // wording with the extended rule lands, at ", or is `systemctl`").
        let spec = include_str!("../../../../docs/spec/SPEC.md");
        let end = if spec.contains("; or a simple command runs `flatpak`") { "; or a simple command" } else { ", or is `systemctl`" };
        let listed: Vec<String> = spec_words("when a word is", end).into_iter().filter(|w| !crate::awaiting_spec(w)).collect();
        let ours: Vec<&str> = ADMIN_WORDS.iter().copied().filter(|w| !crate::awaiting_spec(w)).collect();
        assert_eq!(listed, ours);
        let mut shells = PIPE_SHELLS.to_vec();
        shells.push("python*");
        assert_eq!(spec_words("contains `|` followed by", ", or contains `eval`"), shells);
        // The substrings runs_code looks for directly are the spec's (plus `<(`, `>(` and
        // `base64 --decode`, which do the same as `$(` and `base64 -d`).
        for w in spec_words(", or contains", ", or a redirection") {
            if w != "eval" {
                assert!(runs_code(&format!("x {w} y")) || w == " -c ", "{w}");
            }
        }
        assert!(runs_code("x -c y"));
    }

    #[test]
    fn tokenizer() {
        assert_eq!(words("upower --dump"), ["upower", "--dump"]);
        assert_eq!(words("a 'b c' \"d \\\"e\\\"\" f\\ g"), ["a", "b c", "d \"e\"", "f g"]);
        assert_eq!(words("true&&sudo x;y|z>>f"), ["true", "<&&>", "sudo", "x", "<;>", "y", "<|>", "z", "<>>>", "f"]);
        assert_eq!(words("a|&b||c"), ["a", "<|&>", "b", "<||>", "c"]);
        assert_eq!(words("echo $(id)"), ["echo", "$", "<(>", "id", "<)>"]);
        assert_eq!(words("''"), [""]);
        assert!(tokenize("echo 'x").is_err());
        assert!(tokenize("echo \"x").is_err());
        assert!(tokenize("echo x\\").is_err());
    }

    #[test]
    fn admin_check() {
        for (cmd, admin) in [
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
            assert_eq!(admin_reason(cmd).unwrap().is_some(), admin, "{cmd}");
        }
        assert!(admin_reason("echo 'x").is_err());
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
        ] {
            assert_eq!(runs_code(cmd), flagged, "{cmd}");
        }
    }
}
