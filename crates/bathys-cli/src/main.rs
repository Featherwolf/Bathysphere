// SPDX-License-Identifier: GPL-2.0-or-later
//! `bathys`: the Bathysphere command line. It talks to bathys-hostd over its unix socket (a
//! trusted client, SPEC §8.1/§8.2), writes the Home shortcut (§8.3) and runs the doctor
//! (§10.1). Output is for people by default; `--json` prints ASCII-only JSON for scripts.
//! Exit status: 0 done, 1 failed, 2 usage, 3 hostd not reachable, 4 refused.

mod args;
mod client;
mod cmd;
mod consent;
mod doctor;
mod home;
mod l3;
mod text;

use std::io::Write;

use serde_json::{json, Value};

use args::{Args, Usage};

/// Done.
pub const EXIT_OK: i32 = 0;
/// Something failed.
pub const EXIT_FAILED: i32 = 1;
/// Bad command line.
pub const EXIT_USAGE: i32 = 2;
/// hostd is not running.
pub const EXIT_UNREACHABLE: i32 = 3;
/// Refused (consent not given, Steam running or not restarted, developer mode off, root).
pub const EXIT_REFUSED: i32 = 4;

/// A finished command: text for people, JSON for scripts.
#[derive(Debug)]
pub struct Done {
    /// Human output.
    pub text: String,
    /// `--json` output.
    pub json: Value,
}

/// A failed command.
#[derive(Debug)]
pub struct Fail {
    /// Exit status.
    pub code: i32,
    /// Message (already escaped where it carries foreign text).
    pub message: String,
    /// Extra JSON for `--json` (merged into the error object).
    pub json: Option<Value>,
}

impl Fail {
    /// A failure with `code` and `message`.
    pub fn new(code: i32, message: impl Into<String>) -> Fail {
        Fail { code, message: message.into(), json: None }
    }
}

impl From<Usage> for Fail {
    fn from(u: Usage) -> Fail {
        Fail::new(EXIT_USAGE, u.0)
    }
}

impl From<client::CallError> for Fail {
    fn from(e: client::CallError) -> Fail {
        let code = match &e {
            client::CallError::Unreachable(_) => EXIT_UNREACHABLE,
            client::CallError::Invalid(_) => EXIT_USAGE,
            _ => EXIT_FAILED,
        };
        let mut f = Fail::new(code, e.to_string());
        if let client::CallError::Op { code, message } = &e {
            f.json = Some(json!({"code": code, "hostdMessage": message}));
        }
        f
    }
}

fn is_root() -> bool {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() == 0 }
}

/// Run with `argv` (without the program name); returns the exit status.
fn run(argv: &[String]) -> i32 {
    let a = match Args::parse(argv) {
        Ok(a) => a,
        Err(u) => {
            eprintln!("bathys: {}\nTry `bathys --help`.", u.0);
            return EXIT_USAGE;
        }
    };
    if a.help || a.words.is_empty() || a.words[0] == "help" {
        print!("{}", args::HELP);
        return if a.words.is_empty() && !a.help { EXIT_USAGE } else { EXIT_OK };
    }
    let json_mode = a.json;
    let out = if is_root() && !a.allow_root {
        Err(Fail::new(EXIT_REFUSED, "bathys runs as your normal user, never as root (SPEC §1)"))
    } else {
        dispatch(&a)
    };
    let mut stdout = std::io::stdout().lock();
    match out {
        Ok(d) => {
            if json_mode {
                let _ = writeln!(stdout, "{}", text::ascii_json(&d.json));
            } else {
                let _ = write!(stdout, "{}", text::terminal_safe(&d.text));
            }
            let _ = stdout.flush();
            EXIT_OK
        }
        Err(f) => {
            if json_mode {
                let mut e = json!({"exit": f.code, "message": f.message});
                if let (Some(Value::Object(extra)), Some(m)) = (f.json, e.as_object_mut()) {
                    m.extend(extra);
                }
                let _ = writeln!(stdout, "{}", text::ascii_json(&json!({"error": e})));
                let _ = stdout.flush();
            }
            eprintln!("bathys: {}", text::terminal_safe(&f.message));
            f.code
        }
    }
}

fn dispatch(a: &Args) -> Result<Done, Fail> {
    let w0 = a.words[0].as_str();
    match w0 {
        "home" => cmd::home(a),
        "doctor" => doctor::run(a),
        "version" => cmd::version(a),
        "l3" => l3::run(a),
        "status" | "health" | "plugins" | "plugin" | "install" | "update" | "store" | "settings" | "overlay"
        | "remote" | "safe-mode" | "steam" | "consent" => cmd::hostd(a),
        other => Err(Fail::new(EXIT_USAGE, format!("unknown command `{}`; see `bathys --help`", text::esc(other)))),
    }
}

fn main() {
    let argv: Vec<String> = std::env::args_os().skip(1).map(|s| s.to_string_lossy().into_owned()).collect();
    std::process::exit(run(&argv));
}
