// SPDX-License-Identifier: GPL-2.0-or-later
//! Command-line parsing (no dependencies): global flags anywhere, `--name value` or
//! `--name=value` options, positionals, and `--` to end options. Each command says which options
//! it takes; anything else is a usage error (exit 2).

use std::collections::BTreeMap;

/// Options that take a value.
const VALUED: &[&str] = &[
    "file",
    "version",
    "lines",
    "category",
    "profile",
    "consent",
    "alias",
    "only",
    "accept-permissions",
    "accept-sha256",
    "accept-consent",
    "account",
];

/// Flags (no value).
const FLAGS: &[&str] = &["json", "yes", "allow-root", "purge", "keep-data", "report", "steps", "refresh", "help"];

/// Parsed command line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Args {
    /// `--json`.
    pub json: bool,
    /// `--yes`.
    pub yes: bool,
    /// `--allow-root` (hidden; containers and tests only).
    pub allow_root: bool,
    /// `--help` / `-h`.
    pub help: bool,
    /// Positionals (command words and their arguments).
    pub words: Vec<String>,
    /// Options and command flags by name (flags map to `None`).
    pub opts: BTreeMap<String, Option<String>>,
}

/// A usage error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage(pub String);

impl Args {
    /// Parse `argv` (without the program name).
    pub fn parse(argv: &[String]) -> Result<Args, Usage> {
        let mut a = Args::default();
        let mut it = argv.iter();
        let mut rest = false;
        while let Some(t) = it.next() {
            if rest || t == "-" || !t.starts_with('-') {
                a.words.push(t.clone());
                continue;
            }
            if t == "--" {
                rest = true;
                continue;
            }
            if t == "-h" {
                a.help = true;
                continue;
            }
            let Some(body) = t.strip_prefix("--") else {
                return Err(Usage(format!("unknown option `{}`", crate::text::esc(t))));
            };
            let (name, inline) = match body.split_once('=') {
                Some((n, v)) => (n, Some(v.to_owned())),
                None => (body, None),
            };
            if VALUED.contains(&name) {
                let v = match inline {
                    Some(v) => v,
                    None => it.next().cloned().ok_or_else(|| Usage(format!("`--{name}` needs a value")))?,
                };
                if a.opts.insert(name.to_owned(), Some(v)).is_some() {
                    return Err(Usage(format!("`--{name}` given twice")));
                }
            } else if FLAGS.contains(&name) {
                if inline.is_some() {
                    return Err(Usage(format!("`--{name}` takes no value")));
                }
                match name {
                    "json" => a.json = true,
                    "yes" => a.yes = true,
                    "allow-root" => a.allow_root = true,
                    "help" => a.help = true,
                    _ => {
                        a.opts.insert(name.to_owned(), None);
                    }
                }
            } else {
                return Err(Usage(format!("unknown option `--{}`", crate::text::esc(name))));
            }
        }
        Ok(a)
    }

    /// Fail unless every option given is one of `allowed`.
    pub fn only(&self, allowed: &[&str]) -> Result<(), Usage> {
        match self.opts.keys().find(|k| !allowed.contains(&k.as_str())) {
            Some(k) => Err(Usage(format!("`--{k}` does not apply to `{}`", self.words.join(" ")))),
            None => Ok(()),
        }
    }

    /// Value of option `name`.
    pub fn opt(&self, name: &str) -> Option<&str> {
        self.opts.get(name).and_then(|v| v.as_deref())
    }

    /// Is flag `name` set?
    pub fn flag(&self, name: &str) -> bool {
        self.opts.contains_key(name)
    }

    /// A comma-separated list option (`""` and `none` are the empty list).
    pub fn list(&self, name: &str) -> Option<Vec<String>> {
        let v = self.opt(name)?;
        if v.trim().is_empty() || v.trim() == "none" {
            return Some(Vec::new());
        }
        Some(v.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect())
    }
}

/// `--help` text.
pub const HELP: &str = "\
bathys: control Bathysphere (talks to bathys-hostd over its unix socket)

Usage: bathys [--json] [--yes] <command> ...

  status                          Is hostd running; version, safe mode, plugin count
  health                          hostd's health report (layers, sandbox, Steam, gamescope, CDP)
  plugins [list]                  Installed plugins
  plugins enable|disable <id>
  plugins uninstall <id> [--purge]
  plugins rollback <id>           Go back to the previous version (may ask for consent)
  plugins logs <id> [--lines N]
  install --file <plugin.bpk>     Install a local package (developer mode)
  install <id> [--version V]      Install from the catalog
        [--keep-data]             Keep the plugin's data when a local package replaces a catalog one
        [--accept-permissions a,b] With --yes and no terminal: the exact permission list to allow
        [--accept-sha256 HEX]     Also require this package checksum
        [--accept-consent HEX]    Also require this consent digest (printed with every prompt)
  update check | update apply <id>
  store search <words> [--category C] | store list [--refresh]
  settings get [key] | settings set <key> <value>
  overlay toggle|show|hide
  remote pair | remote devices | remote revoke <device-id>
  home add | home remove          Add or remove the Bathysphere Home shortcut in Steam
        [--account ID]            Steam account (when several use this device)
  doctor [--profile v0|v1|v2] [--consent a,b] [--alias A] [--only ID,ID] [--steps] [--report]
  safe-mode on|off
  version

Consent prompts need an interactive terminal; with --yes, --accept-permissions must list exactly
the permissions the plugin asks for, and a plugin that also asks for servers, media, events, the
background, launch options, files, variables, services or instructions needs --accept-consent
(or, for a local package, --accept-sha256) to pin all of it. Output is for people; --json prints
JSON for scripts.
Exit status: 0 done, 1 failed, 2 usage, 3 hostd not reachable, 4 refused.
";

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &[&str]) -> Result<Args, Usage> {
        Args::parse(&s.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn parses() {
        let a = p(&["install", "--json", "--file=/tmp/x.bpk", "--yes", "--accept-permissions", "a,b"]).unwrap();
        assert!(a.json && a.yes);
        assert_eq!(a.words, ["install"]);
        assert_eq!(a.opt("file"), Some("/tmp/x.bpk"));
        assert_eq!(a.list("accept-permissions").unwrap(), ["a", "b"]);
        assert_eq!(
            p(&["x", "--accept-permissions="]).unwrap().list("accept-permissions").unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            p(&["settings", "set", "catalogUrl", "--", "--weird"]).unwrap().words,
            ["settings", "set", "catalogUrl", "--weird"]
        );
        assert!(p(&["--nope"]).is_err());
        assert!(p(&["--file"]).is_err());
        assert!(p(&["--json=1"]).is_err());
        assert!(p(&["--lines", "1", "--lines", "2"]).is_err());
        assert!(p(&["-x"]).is_err());
        let a = p(&["plugins", "uninstall", "a.b", "--purge"]).unwrap();
        assert!(a.flag("purge"));
        assert!(a.only(&["purge"]).is_ok() && a.only(&[]).is_err());
    }
}
