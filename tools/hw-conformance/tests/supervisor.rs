// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: MIT

//! The supervisor and the kernel model against real programs (sh, dd): writes under the
//! fake root get the kernel's semantics and errnos, writes elsewhere run untouched, and
//! never-granted files are refused and recorded.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bathys_hw_conformance::kernel::{path, Kernel, TreeOpts};
use bathys_hw_conformance::supervise::{self, Mode};

fn run(k: &Arc<Kernel>, script: &str) -> (bool, String) {
    let mut cmd = Command::new("sh");
    cmd.arg("-c")
        .arg(script)
        .current_dir(k.root())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let sup = supervise::spawn(cmd, k.clone(), Mode::Kernel).expect("spawn under supervision");
    let mut sup = sup;
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(Some(st)) = sup.child.try_wait() {
            let mut err = String::new();
            if let Some(mut e) = sup.child.stderr.take() {
                use std::io::Read;
                let _ = e.read_to_string(&mut err);
            }
            return (st.success(), err);
        }
        assert!(
            Instant::now() < deadline,
            "supervised command hung: {script}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The fake root is `<tempdir>/root`, so "outside the root" is still inside the tempdir.
fn kernel() -> (tempfile::TempDir, Arc<Kernel>) {
    let d = tempfile::tempdir().unwrap();
    let k = Kernel::build(&d.path().join("root"), &TreeOpts::default(), Mode::Kernel);
    (d, k)
}

#[test]
fn shell_writes_get_kernel_semantics() {
    let (_d, k) = kernel();
    let pl1 = path::limit("intel-rapl:0", 0);
    // Truncation to the power unit, through `>` (O_TRUNC re-done without truncation).
    let (ok, err) = run(&k, &format!("printf '17300000\\n' > {pl1}"));
    assert!(ok, "{err}");
    assert_eq!(k.rapl("intel-rapl:0", 0), 17.25);
    // xe: EINVAL outside [rpn, rp0]; the file keeps its value.
    let min = format!("{}/min_freq", path::FREQ0);
    // dash's printf reports any failed write as "I/O error"; dd names the errno.
    let (ok, _) = run(&k, &format!("printf 99 > {min}"));
    assert!(!ok);
    let (ok, err) = run(
        &k,
        &format!("printf 99 | dd of={min} oflag=nofollow conv=notrunc status=none"),
    );
    assert!(
        !ok && err.to_lowercase().contains("invalid argument"),
        "{err}"
    );
    assert_eq!(k.read(&min).as_deref(), Some("100"));
    // dd with O_NOFOLLOW, as a provider should open.
    let (ok, err) = run(
        &k,
        &format!("printf 1500 | dd of={min} oflag=nofollow conv=notrunc status=none"),
    );
    assert!(ok, "{err}");
    assert_eq!(k.gpu().0, 1500);
    // EAGAIN injected.
    k.fail("gt0/freq0/max_freq", libc::EAGAIN, 1);
    let max = format!("{}/max_freq", path::FREQ0);
    let (ok, err) = run(
        &k,
        &format!("printf 2000 | dd of={max} oflag=nofollow conv=notrunc status=none"),
    );
    assert!(
        !ok && err
            .to_lowercase()
            .contains("resource temporarily unavailable"),
        "{err}"
    );
    let (ok, _) = run(&k, &format!("printf 2000 > {max}"));
    assert!(ok);
    assert_eq!(k.gpu(), (1500, 2000));
    // Shown formats.
    let cb = format!("{}/charge_behaviour", path::BAT);
    assert!(run(&k, &format!("echo inhibit-charge-awake > {cb}")).0);
    assert_eq!(
        k.read(&cb).as_deref(),
        Some("auto inhibit-charge [inhibit-charge-awake]")
    );
    // Never granted: PL4, no_turbo, a new file in sysfs.
    for target in [
        path::limit("intel-rapl:0", 2),
        format!("{}/no_turbo", path::PSTATE),
        "sys/class/powercap/new_file".into(),
    ] {
        let (ok, err) = run(&k, &format!("printf 1 > {target}"));
        assert!(
            !ok && err.to_lowercase().contains("permission denied"),
            "{target}: {err}"
        );
    }
    assert_eq!(
        k.read(&path::limit("intel-rapl:0", 2)).as_deref(),
        Some("160000000")
    );
    let v = k.violations();
    assert!(
        v.iter().filter(|x| x.contains("never-granted")).count() >= 3,
        "{v:?}"
    );
    assert!(v.iter().any(|x| x.contains("without O_NOFOLLOW")), "{v:?}");
    // Files outside the root are untouched by the model.
    let outside = k.root().parent().unwrap().join("outside.txt");
    assert!(run(&k, &format!("printf hello > {}", outside.display())).0);
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "hello");
    assert!(!Path::new(&outside).to_string_lossy().contains("/sys/"));
    // The journal saw the provider's writes in order.
    let j = k.journal_all();
    assert!(j
        .iter()
        .any(|w| w.path == pl1 && w.data == "17300000" && w.result == "ok"));
    assert!(j
        .iter()
        .any(|w| w.path == min && w.data == "99" && w.result == "EINVAL"));
}

#[test]
fn observe_mode_lets_writes_through_and_records_them() {
    let d = tempfile::tempdir().unwrap();
    let k = Kernel::build(&d.path().join("root"), &TreeOpts::default(), Mode::Observe);
    let min = format!("{}/min_freq", path::FREQ0);
    let mut cmd = Command::new("sh");
    cmd.arg("-c")
        .arg(format!(
            "printf 99 > {min}; printf 1 > {}",
            path::limit("intel-rapl:0", 2)
        ))
        .current_dir(k.root())
        .stderr(Stdio::null());
    let mut sup = supervise::spawn(cmd, k.clone(), Mode::Observe).unwrap();
    let _ = sup.child.wait();
    // No semantics: the plain file holds what was written.
    assert_eq!(k.read(&min).as_deref(), Some("99"));
    assert!(k
        .journal_all()
        .iter()
        .any(|w| w.path == min && w.data == "99"));
    // Never-granted files are still refused.
    assert_eq!(
        k.read(&path::limit("intel-rapl:0", 2)).as_deref(),
        Some("160000000")
    );
    assert!(k.violations().iter().any(|v| v.contains("never-granted")));
}
