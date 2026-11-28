// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: MIT

//! `hw-conformance`: run the Hw1 provider conformance suite against a provider binary.
//!
//! ```text
//! hw-conformance --provider PATH [--name oxp3-hw] [--kernel suite|provider]
//!                [--time-scale F] [--arg A]... [--restore-arg A]... [--provider-flag A]...
//!                [--only PREFIX]... [--jobs N] [--json FILE] [--keep] [--list]
//! ```
//!
//! `--provider-flag A` is appended to both the provider's and the restore command line, after
//! their defaults or the `--arg` and `--restore-arg` lists.
//!
//! Exit status: 0 when every check passed or skipped, 1 when one failed, 2 on usage errors.

use std::path::PathBuf;
use std::sync::Arc;

use bathys_hw_conformance::checks::{self, Ctx, Status};
use bathys_hw_conformance::supervise::Mode;
use bathys_hw_conformance::world::ProviderSpec;

fn usage() -> ! {
    eprintln!(
        "usage: hw-conformance --provider PATH [--name NAME] [--kernel suite|provider] [--time-scale F]\n\
         \x20                     [--arg A]... [--restore-arg A]... [--provider-flag A]...\n\
         \x20                     [--only PREFIX]... [--jobs N] [--json FILE] [--keep] [--list]\n\
         defaults: --name oxp3-hw --kernel suite --jobs 2\n\
         \x20         --arg list: --sysfs-root {{root}} --bus {{bus}} --time-scale {{scale}}\n\
         \x20         --restore-arg list: --restore-safe --sysfs-root {{root}}\n\
         --provider-flag A is appended to both lists"
    );
    std::process::exit(2)
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--internal-uid0") {
        bathys_hw_conformance::uid0::child_main();
    }
    let mut provider: Option<PathBuf> = None;
    let mut name = "oxp3-hw".to_string();
    let mut mode = Mode::Kernel;
    let mut scale = 1.0f64;
    let mut args: Vec<String> = Vec::new();
    let mut restore: Vec<String> = Vec::new();
    let mut flags: Vec<String> = Vec::new();
    let mut only: Vec<String> = Vec::new();
    let mut jobs = 2usize;
    let mut json: Option<PathBuf> = None;
    let mut keep = false;
    let mut list = false;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut val = || it.next().unwrap_or_else(|| usage());
        match a.as_str() {
            "--provider" => provider = Some(val().into()),
            "--name" => name = val(),
            "--kernel" => {
                mode = match val().as_str() {
                    "suite" => Mode::Kernel,
                    "provider" => Mode::Observe,
                    _ => usage(),
                }
            }
            "--time-scale" => scale = val().parse().unwrap_or_else(|_| usage()),
            "--arg" => args.push(val()),
            "--restore-arg" => restore.push(val()),
            "--provider-flag" => flags.push(val()),
            "--only" => only.push(val()),
            "--jobs" => jobs = val().parse().unwrap_or_else(|_| usage()),
            "--json" => json = Some(val().into()),
            "--keep" => keep = true,
            "--list" => list = true,
            _ => usage(),
        }
    }
    let all = checks::all();
    if list {
        for c in &all {
            println!("{:<24} {}", c.id, c.what);
        }
        return;
    }
    let Some(binary) = provider else { usage() };
    // SAFETY: geteuid cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("hw-conformance: run it as a normal user: nothing in the suite needs root, and as root file permissions (the provider's grants) are not enforced");
        std::process::exit(2);
    }
    if args.is_empty() {
        args = [
            "--sysfs-root",
            "{root}",
            "--bus",
            "{bus}",
            "--time-scale",
            "{scale}",
        ]
        .map(String::from)
        .to_vec();
    }
    if restore.is_empty() {
        restore = ["--restore-safe", "--sysfs-root", "{root}"]
            .map(String::from)
            .to_vec();
    }
    args.extend(flags.iter().cloned());
    restore.extend(flags);
    let binary = std::fs::canonicalize(&binary).unwrap_or(binary);
    let ctx = Ctx {
        spec: ProviderSpec {
            binary,
            args,
            restore_args: restore,
            mode,
            scale,
            name,
        },
        keep,
    };
    let selected: Vec<_> = all
        .into_iter()
        .filter(|c| only.is_empty() || only.iter().any(|o| c.id.starts_with(o.as_str())))
        .collect();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let results = rt.block_on(async {
        let ctx = Arc::new(ctx);
        let sem = Arc::new(tokio::sync::Semaphore::new(jobs.max(1)));
        let mut handles = Vec::new();
        for c in selected {
            let ctx = ctx.clone();
            let sem = sem.clone();
            handles.push(tokio::spawn(async move {
                let _permit = sem.acquire().await;
                let o = checks::run(&ctx, &c).await;
                let mark = match o.status {
                    Status::Pass => "PASS",
                    Status::Fail => "FAIL",
                    Status::Skip => "SKIP",
                };
                println!("{mark} {:<24} {:>6} ms  {}", o.id, o.ms, o.what);
                for d in &o.details {
                    println!("     - {}", d.replace('\n', "\n       "));
                }
                for n in &o.notes {
                    println!("     · {n}");
                }
                o
            }));
        }
        let mut out = Vec::new();
        for h in handles {
            if let Ok(o) = h.await {
                out.push(o);
            }
        }
        out
    });
    let (pass, fail, skip) = results
        .iter()
        .fold((0, 0, 0), |(p, f, s), o| match o.status {
            Status::Pass => (p + 1, f, s),
            Status::Fail => (p, f + 1, s),
            Status::Skip => (p, f, s + 1),
        });
    println!("\n{pass} passed, {fail} failed, {skip} skipped");
    if let Some(path) = json {
        let doc = serde_json::json!({"schema": "bathys-hw-conformance/1", "passed": pass, "failed": fail, "skipped": skip, "results": results});
        if let Err(e) = std::fs::write(&path, serde_json::to_vec_pretty(&doc).unwrap_or_default()) {
            eprintln!("hw-conformance: {}: {e}", path.display());
        }
    }
    std::process::exit(if fail > 0 { 1 } else { 0 });
}
