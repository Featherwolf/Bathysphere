// SPDX-License-Identifier: GPL-2.0-or-later
//! `bathys-catalog`: catalog repository admin (§9), run by maintainers in CI.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{bail, Context};
use bathys_proto::manifest::PluginId;
use bathys_proto::store::RevocationAction;
use bathys_store::admin::keys::{load_public, DetachedSignature, KeyRing, SigningRequest, SoftKey};
use bathys_store::admin::{serve, verify, AddPackage, Bump, PublishOptions, Repo};
use bathys_store::revocation::ProviderRevocation;
use semver::{Version, VersionReq};

const USAGE: &str = "\
bathys-catalog: Bathysphere catalog repository admin (SPEC §9)

usage:
  bathys-catalog init <repo> --generate-keys <keydir>
      New repository with software keys (root 3-of-5, targets, plugins, snapshot, timestamp).
      For tests and local catalogs: production root keys are offline (see --ceremony).
  bathys-catalog init <repo> --ceremony --root-key <pub> (5x) --targets-key <pub>
                 --plugins-key <pub> --snapshot-key <pub> --timestamp-key <pub> --request <out.json>
      Key-ceremony mode: writes the unsigned root and a signing request for the offline root
      keys. Public keys are PEM (openssl pkey -pubout), TUF key JSON or 64 hex characters.
  bathys-catalog sign --request <req.json> --key <private.pem> --out <sig.json>
      On an offline machine: sign a request with one root key.
  bathys-catalog sign <repo> --stage-root --request <out.json> [--root-key <pub> (5x)]
                 [--targets-key <pub>] [--snapshot-key <pub>] [--timestamp-key <pub>]
      Stage root version N+1: renewal with the same keys, or rotation of the keys given.
  bathys-catalog sign <repo> --root-signature <sig.json>...
      Attach root signatures; the root is published once 3 of its 5 keys (and, for an update,
      3 of the current root's keys) have signed.
  bathys-catalog sign <repo> --keys <dir> [--role targets|plugins|snapshot|timestamp]...
      Re-sign roles with new versions and expiries (all four by default; also creates the
      first targets/snapshot/timestamp after a key ceremony).
  bathys-catalog add-package <repo> <file.bpk> --review <check.json> --approved-by <name>
                 --source-commit <hex> --keys <dir> [--rollout <percent>] [--date YYYY-MM-DD]
                 [--report-target <name>] [--allow-findings]
      Publish a reviewed package: target custom metadata from its manifest, the package under
      targets/packages/, catalog.json and the icon updated, roles re-signed.
  bathys-catalog revoke <repo> <id> --versions <range> --reason <text> [--action disable|uninstall] --keys <dir>
  bathys-catalog revoke <repo> --provider <name> --versions <range> --reason <text> --keys <dir>
  bathys-catalog rollout <repo> <id> <version> <percent> --keys <dir>
  bathys-catalog refresh-timestamp <repo> --keys <dir> [--snapshot]
  bathys-catalog verify <repo> [--root <pinned root.json>]
      Full client-side verification: TUF, index files, every package and icon.
  bathys-catalog serve <repo> [--addr 127.0.0.1:0]
      Serve metadata/ and targets/ over local HTTP (tests and development).

common options: --now <RFC 3339> and --expires <RFC 3339> (timestamp expiry) for tests.
exit codes: 0 ok, 1 error, 2 usage.
";

struct Args {
    pos: Vec<String>,
    opts: BTreeMap<String, Vec<String>>,
    flags: Vec<String>,
}

const FLAGS: [&str; 5] = [
    "--ceremony",
    "--allow-findings",
    "--snapshot",
    "--stage-root",
    "--help",
];

impl Args {
    fn parse(raw: &[String]) -> anyhow::Result<Args> {
        let mut a = Args {
            pos: Vec::new(),
            opts: BTreeMap::new(),
            flags: Vec::new(),
        };
        let mut i = 0;
        while i < raw.len() {
            let s = &raw[i];
            if s == "-h" || FLAGS.contains(&s.as_str()) {
                a.flags.push(if s == "-h" {
                    "--help".into()
                } else {
                    s.clone()
                });
            } else if let Some(name) = s.strip_prefix("--") {
                let (k, v) = match name.split_once('=') {
                    Some((k, v)) => (format!("--{k}"), v.to_owned()),
                    None => {
                        i += 1;
                        (
                            s.clone(),
                            raw.get(i)
                                .cloned()
                                .ok_or_else(|| usage(format!("{s} needs a value")))?,
                        )
                    }
                };
                a.opts.entry(k).or_default().push(v);
            } else {
                a.pos.push(s.clone());
            }
            i += 1;
        }
        Ok(a)
    }

    fn one(&self, k: &str) -> Option<&str> {
        self.opts.get(k).and_then(|v| v.last()).map(String::as_str)
    }

    fn req(&self, k: &str) -> anyhow::Result<&str> {
        self.one(k).ok_or_else(|| usage(format!("missing {k}")))
    }

    fn all(&self, k: &str) -> Vec<&str> {
        self.opts
            .get(k)
            .map(|v| v.iter().map(String::as_str).collect())
            .unwrap_or_default()
    }

    fn flag(&self, k: &str) -> bool {
        self.flags.iter().any(|f| f == k)
    }

    fn check(&self, allowed: &[&str], positional: usize) -> anyhow::Result<()> {
        for k in self.opts.keys() {
            if !allowed.contains(&k.as_str()) && k != "--now" {
                return Err(usage(format!("unknown option {k}")));
            }
        }
        for f in &self.flags {
            if !allowed.contains(&f.as_str()) && f != "--help" {
                return Err(usage(format!("unknown flag {f}")));
            }
        }
        if self.pos.len() != positional {
            return Err(usage(format!(
                "expected {positional} argument(s), got {}",
                self.pos.len()
            )));
        }
        Ok(())
    }

    fn publish_opts(&self) -> anyhow::Result<PublishOptions> {
        let mut o = PublishOptions::default();
        if let Some(now) = self.one("--now") {
            o.now = now.parse().with_context(|| format!("--now {now}"))?;
        }
        if let Some(e) = self.one("--expires") {
            o.timestamp_expires = Some(e.parse().with_context(|| format!("--expires {e}"))?);
        }
        Ok(o)
    }

    fn keys(&self) -> anyhow::Result<KeyRing> {
        let dir = self.req("--keys")?;
        let ring = KeyRing::load_dir(Path::new(dir))?;
        if ring.is_empty() {
            bail!("no private keys in {dir}");
        }
        Ok(ring)
    }
}

#[derive(Debug)]
struct Usage(String);

impl std::fmt::Display for Usage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Usage {}

fn usage(m: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(Usage(m.into()))
}

fn runtime() -> anyhow::Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?)
}

fn print_report(r: &bathys_store::admin::PublishReport) {
    for (f, v) in &r.written {
        println!("signed {f} version {v}");
    }
}

fn read(p: &str) -> anyhow::Result<Vec<u8>> {
    std::fs::read(p).with_context(|| format!("read {p}"))
}

fn run(raw: &[String]) -> anyhow::Result<()> {
    let Some(cmd) = raw.first() else {
        return Err(usage("no command"));
    };
    if cmd == "--help" || cmd == "-h" || cmd == "help" {
        print!("{USAGE}");
        return Ok(());
    }
    let a = Args::parse(&raw[1..])?;
    if a.flag("--help") {
        print!("{USAGE}");
        return Ok(());
    }
    match cmd.as_str() {
        "init" => {
            if a.flag("--ceremony") {
                a.check(
                    &[
                        "--ceremony",
                        "--root-key",
                        "--targets-key",
                        "--plugins-key",
                        "--snapshot-key",
                        "--timestamp-key",
                        "--request",
                    ],
                    1,
                )?;
                let load = |k: &str| -> anyhow::Result<Vec<tough::schema::key::Key>> {
                    a.all(k).iter().map(|p| load_public(Path::new(p))).collect()
                };
                let req = PathBuf::from(a.req("--request")?);
                let repo = Repo::init_ceremony(
                    Path::new(&a.pos[0]),
                    &load("--root-key")?,
                    &load("--targets-key")?,
                    &load("--plugins-key")?,
                    &load("--snapshot-key")?,
                    &load("--timestamp-key")?,
                    &req,
                    &a.publish_opts()?,
                )?;
                println!("created {} (root not yet signed)", repo.dir().display());
                println!("signing request: {}", req.display());
                println!("each root key holder runs: bathys-catalog sign --request <req.json> --key <root key> --out <sig.json>");
                println!(
                    "then: bathys-catalog sign {} --root-signature <sig.json>... (3 of 5)",
                    repo.dir().display()
                );
            } else {
                a.check(&["--generate-keys"], 1)?;
                let keydir = PathBuf::from(a.req("--generate-keys")?);
                let (repo, keys) =
                    Repo::init_software(Path::new(&a.pos[0]), &keydir, &a.publish_opts()?)?;
                println!(
                    "created {} with software keys in {} ({} keys; root 3-of-5)",
                    repo.dir().display(),
                    keys.dir.display(),
                    keys.ring.len()
                );
            }
        }
        "sign" => {
            if a.flag("--stage-root") {
                a.check(
                    &[
                        "--stage-root",
                        "--request",
                        "--root-key",
                        "--targets-key",
                        "--snapshot-key",
                        "--timestamp-key",
                    ],
                    1,
                )?;
                let repo = Repo::open(Path::new(&a.pos[0]))?;
                let load = |k: &str| -> anyhow::Result<Option<Vec<tough::schema::key::Key>>> {
                    let paths = a.all(k);
                    if paths.is_empty() {
                        return Ok(None);
                    }
                    paths
                        .iter()
                        .map(|p| load_public(Path::new(p)))
                        .collect::<anyhow::Result<Vec<_>>>()
                        .map(Some)
                };
                let update = bathys_store::admin::RootKeysUpdate {
                    root: load("--root-key")?,
                    targets: load("--targets-key")?,
                    snapshot: load("--snapshot-key")?,
                    timestamp: load("--timestamp-key")?,
                };
                let req = a.req("--request")?;
                let r = repo.stage_root_update(&update, Path::new(req), &a.publish_opts()?)?;
                println!(
                    "staged root version {} (sha256 {}); signing request: {req}",
                    r.version, r.sha256
                );
            } else if let Some(req) = a.one("--request") {
                a.check(&["--request", "--key", "--out"], 0)?;
                let r: SigningRequest =
                    serde_json::from_slice(&read(req)?).context("not a signing request")?;
                let key = SoftKey::load(Path::new(a.req("--key")?))?;
                let sig = r.sign(&key)?;
                let out = a.req("--out")?;
                std::fs::write(out, serde_json::to_vec_pretty(&sig)?)
                    .with_context(|| format!("write {out}"))?;
                println!(
                    "signed {} version {} (sha256 {}) with key {}",
                    r.role, r.version, r.sha256, sig.keyid
                );
            } else if !a.all("--root-signature").is_empty() {
                a.check(&["--root-signature"], 1)?;
                let repo = Repo::open(Path::new(&a.pos[0]))?;
                let mut sigs: Vec<DetachedSignature> = Vec::new();
                for p in a.all("--root-signature") {
                    sigs.push(
                        serde_json::from_slice(&read(p)?)
                            .with_context(|| format!("{p} is not a signature"))?,
                    );
                }
                let s = repo.attach_root_signatures(&sigs)?;
                let prev = if s.need_previous > 0 {
                    format!(
                        " (current root's keys: {} of {})",
                        s.have_previous, s.need_previous
                    )
                } else {
                    String::new()
                };
                if s.published {
                    println!(
                        "root version {} published with {} of {} signatures{prev}",
                        s.version, s.have, s.need
                    );
                } else {
                    println!(
                        "root version {}: {} of {} signatures{prev}; waiting for more",
                        s.version, s.have, s.need
                    );
                }
            } else {
                a.check(&["--keys", "--role", "--expires"], 1)?;
                let repo = Repo::open(Path::new(&a.pos[0]))?;
                let roles = a.all("--role");
                let bump = if roles.is_empty() {
                    Bump::ALL
                } else {
                    let mut b = Bump::default();
                    for r in roles {
                        match r {
                            "targets" => b.targets = true,
                            "plugins" => b.plugins = true,
                            "snapshot" => b.snapshot = true,
                            "timestamp" => b.timestamp = true,
                            other => return Err(usage(format!("unknown role {other}"))),
                        }
                    }
                    b
                };
                print_report(&repo.resign(&a.keys()?, &a.publish_opts()?, bump)?);
            }
        }
        "add-package" => {
            a.check(
                &[
                    "--review",
                    "--approved-by",
                    "--source-commit",
                    "--keys",
                    "--rollout",
                    "--date",
                    "--report-target",
                    "--allow-findings",
                ],
                2,
            )?;
            let repo = Repo::open(Path::new(&a.pos[0]))?;
            let bpk = read(&a.pos[1])?;
            let review_path = a.req("--review")?;
            let review = read(review_path)?;
            let rollout = match a.one("--rollout") {
                Some(p) => p
                    .parse::<u8>()
                    .ok()
                    .filter(|p| *p <= 100)
                    .ok_or_else(|| usage("--rollout must be 0 to 100"))?,
                None => 100,
            };
            let report_target = match a.one("--report-target") {
                Some(t) => t.to_owned(),
                None => Path::new(review_path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "check.json".into()),
            };
            let opts = AddPackage {
                approved_by: a.req("--approved-by")?.to_owned(),
                source_commit: a.req("--source-commit")?.to_owned(),
                report_target,
                rollout_percent: rollout,
                date: a.one("--date").map(str::to_owned),
                allow_findings: a.flag("--allow-findings"),
            };
            let c = repo.add_package(&bpk, &review, &opts, &a.keys()?, &a.publish_opts()?)?;
            println!(
                "published {} {} (rollout {}%)",
                c.id, c.version, c.rollout.percent
            );
        }
        "revoke" => {
            let repo_dir = a.pos.first().ok_or_else(|| usage("missing <repo>"))?;
            if let Some(name) = a.one("--provider") {
                a.check(&["--provider", "--versions", "--reason", "--keys"], 1)?;
                let repo = Repo::open(Path::new(repo_dir))?;
                let versions: VersionReq = a
                    .req("--versions")?
                    .parse()
                    .map_err(|e| usage(format!("--versions: {e}")))?;
                let p = ProviderRevocation {
                    name: name.to_owned(),
                    versions,
                    reason: a.req("--reason")?.to_owned(),
                };
                repo.revoke_provider(p, &a.keys()?, &a.publish_opts()?)?;
                println!("revoked provider {name}");
            } else {
                a.check(&["--versions", "--reason", "--action", "--keys"], 2)?;
                let repo = Repo::open(Path::new(repo_dir))?;
                let versions: VersionReq = a
                    .req("--versions")?
                    .parse()
                    .map_err(|e| usage(format!("--versions: {e}")))?;
                let id = PluginId::new(a.pos[1].clone()).map_err(|e| usage(e.to_string()))?;
                let action = match a.one("--action").unwrap_or("disable") {
                    "disable" => RevocationAction::Disable,
                    "uninstall" => RevocationAction::Uninstall,
                    other => return Err(usage(format!("--action {other}: disable or uninstall"))),
                };
                repo.revoke(
                    &id,
                    versions,
                    a.req("--reason")?,
                    action,
                    &a.keys()?,
                    &a.publish_opts()?,
                )?;
                println!("revoked {id}");
            }
        }
        "rollout" => {
            a.check(&["--keys"], 4)?;
            let repo = Repo::open(Path::new(&a.pos[0]))?;
            let id = PluginId::new(a.pos[1].clone()).map_err(|e| usage(e.to_string()))?;
            let version: Version = a.pos[2]
                .parse()
                .map_err(|e| usage(format!("version: {e}")))?;
            let percent: u8 = a.pos[3]
                .parse()
                .ok()
                .filter(|p| *p <= 100)
                .ok_or_else(|| usage("percent must be 0 to 100"))?;
            let c = repo.rollout(&id, &version, percent, &a.keys()?, &a.publish_opts()?)?;
            println!("{} {} rollout {}%", c.id, c.version, c.rollout.percent);
        }
        "refresh-timestamp" => {
            a.check(&["--keys", "--snapshot", "--expires"], 1)?;
            let repo = Repo::open(Path::new(&a.pos[0]))?;
            print_report(&repo.refresh_timestamp(
                &a.keys()?,
                &a.publish_opts()?,
                a.flag("--snapshot"),
            )?);
        }
        "verify" => {
            a.check(&["--root"], 1)?;
            let root = a.one("--root").map(PathBuf::from);
            let r =
                runtime()?.block_on(verify::verify_repo(Path::new(&a.pos[0]), root.as_deref()))?;
            println!(
                "root v{}, timestamp v{}, snapshot v{}, targets v{}; {} plugins, {} packages checked",
                r.versions.0, r.versions.1, r.versions.2, r.versions.3, r.plugins, r.packages
            );
            if !r.ok() {
                for p in &r.problems {
                    eprintln!("problem: {p}");
                }
                bail!("{} problem(s)", r.problems.len());
            }
            println!("ok");
        }
        "serve" => {
            a.check(&["--addr"], 1)?;
            let addr: SocketAddr = a
                .one("--addr")
                .unwrap_or("127.0.0.1:0")
                .parse()
                .map_err(|e| usage(format!("--addr: {e}")))?;
            let dir = PathBuf::from(&a.pos[0]);
            Repo::open(&dir)?;
            runtime()?.block_on(async move {
                let h = serve::spawn(&dir, addr).await?;
                println!("serving {} at {}", dir.display(), h.url());
                use std::io::Write;
                std::io::stdout().flush().ok();
                tokio::signal::ctrl_c().await?;
                h.stop();
                anyhow::Ok(())
            })?;
        }
        other => return Err(usage(format!("unknown command {other}"))),
    }
    Ok(())
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    match run(&raw) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.downcast_ref::<Usage>().is_some() => {
            eprintln!("bathys-catalog: {e}\n\n{USAGE}");
            ExitCode::from(2)
        }
        Err(e) => {
            eprintln!("bathys-catalog: error: {e:#}");
            ExitCode::from(1)
        }
    }
}
