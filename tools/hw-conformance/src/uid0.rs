// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: MIT

//! The uid-0 caller, without root (SPEC §10): the suite re-executes itself
//! (`--internal-uid0`) into a new, unprivileged user namespace whose only mapping is the
//! suite's uid as 0, and runs a whole scenario there: the private bus, the fakes, the
//! provider and the caller all have uid 0 as the bus daemon sees them, and the fake logind's
//! seat0 user is 0. Every authorized call must still be `AccessDenied`. A provider that
//! refuses to start as (namespaced) uid 0 cannot be exercised this way; the check then skips
//! and says so.

use serde::{Deserialize, Serialize};

use crate::checks::{Ctx, T};
use crate::world::{World, WorldOpts};

/// What the child reports.
#[derive(Debug, Serialize, Deserialize)]
pub enum Uid0Result {
    /// Could not run (no user namespaces, or the provider would not start as uid 0).
    Skip(String),
    /// Ran.
    Done {
        /// Failures.
        fails: Vec<String>,
        /// Notes.
        notes: Vec<String>,
    },
}

/// Spawn the child and parse its report.
pub async fn run_child(ctx: &Ctx) -> Result<Uid0Result, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let spec = serde_json::to_string(&ctx.spec).map_err(|e| e.to_string())?;
    let out = tokio::process::Command::new(exe)
        .arg("--internal-uid0")
        .env("HWC_SPEC", spec)
        .env("HWC_KEEP", if ctx.keep { "1" } else { "" })
        .output()
        .await
        .map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().last().unwrap_or("");
    serde_json::from_str(line).map_err(|e| {
        format!(
            "uid-0 child gave no report ({e}): stdout {text:?} stderr {:?}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

/// Enter a new user namespace mapping our uid and gid to 0. Must run before any thread.
fn enter_namespace() -> Result<(), String> {
    // SAFETY: plain getters.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    // SAFETY: unshare(2) with CLONE_NEWUSER, single-threaded at this point.
    if unsafe { libc::unshare(libc::CLONE_NEWUSER) } != 0 {
        return Err(format!(
            "unprivileged user namespaces are not available here: {}",
            std::io::Error::last_os_error()
        ));
    }
    let w = |p: &str, s: String| std::fs::write(p, s).map_err(|e| format!("{p}: {e}"));
    w("/proc/self/setgroups", "deny".into())?;
    w("/proc/self/uid_map", format!("0 {uid} 1"))?;
    w("/proc/self/gid_map", format!("0 {gid} 1"))?;
    Ok(())
}

/// The child's main: prints one JSON line.
pub fn child_main() -> ! {
    let result = (|| -> Uid0Result {
        let spec = match std::env::var("HWC_SPEC")
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
        {
            Some(s) => s,
            None => {
                return Uid0Result::Done {
                    fails: vec!["no provider spec".into()],
                    notes: vec![],
                }
            }
        };
        if let Err(e) = enter_namespace() {
            return Uid0Result::Skip(e);
        }
        let ctx = Ctx {
            spec,
            keep: std::env::var("HWC_KEEP").is_ok_and(|v| v == "1"),
        };
        let rt = match tokio::runtime::Runtime::new() {
            Ok(r) => r,
            Err(e) => {
                return Uid0Result::Done {
                    fails: vec![e.to_string()],
                    notes: vec![],
                }
            }
        };
        rt.block_on(async {
            let opts = WorldOpts {
                session_uid: Some(0),
                ..Default::default()
            };
            let w = match World::new(&ctx.spec, opts, ctx.keep).await {
                Ok(w) => w,
                Err(e) => {
                    return Uid0Result::Skip(format!(
                        "the provider did not start as uid 0 inside an unprivileged user namespace, so the uid-0 caller rule could not be exercised ({})",
                        e.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ").chars().take(400).collect::<String>()
                    ))
                }
            };
            let mut t = T::default();
            let mark = w.kernel.mark();
            for (what, r) in crate::checks::authorized_calls_pub(&w.hostd).await {
                t.err(&r, "AccessDenied", None, &format!("{what} from uid 0 (seat0's user is 0)"));
            }
            t.yes(&w.hostd.describe("fan").await, "Describe from uid 0 (reads are open)");
            t.ok(w.kernel.provider_writes_since(mark).is_empty(), "calls from uid 0 wrote sysfs");
            t.violations(&w);
            let (fails, notes) = t.into_parts();
            Uid0Result::Done { fails, notes }
        })
    })();
    println!("{}", serde_json::to_string(&result).unwrap_or_default());
    std::process::exit(0)
}
