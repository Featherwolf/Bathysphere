// SPDX-License-Identifier: GPL-2.0-or-later
//! bathys-doctor against kit v0's fixture devices (ported), a private D-Bus with bathys-system's
//! fakes, Xvfb, the real sandbox and a fake DevTools endpoint.

mod support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use bathys_doctor::bus::{Bus, BusKind, ZbusBus};
use bathys_doctor::env::{allowed, Env, Runner};
use bathys_doctor::{BinaryConfig, DoctorConfig, RunOptions};
use serde_json::{json, Value};
use support::fixtures::{self, Fixture};

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn bins(root: &Path) -> BinaryConfig {
    BinaryConfig {
        sandbox_exec: root.join("prefix/bin/bathys-sandbox"),
        runtime_wasm: root.join("prefix/share/bathysphere/runtime.wasm"),
        module_cache: root.join("cache/modules"),
        prefix: root.join("prefix"),
        state_dir: root.join("state"),
        cold_start_samples: 3,
        sandbox: false,
        cgroup_scope: false,
        cdp: ("127.0.0.1".into(), 1),
        l2_on: Some(false),
        x_display: None,
        hostd_reachable: None,
    }
}

fn opts(profile: &str) -> RunOptions {
    RunOptions { profile: profile.into(), consent: BTreeMap::new(), ids: None, alias: Some("tester-a".into()) }
}

/// Validate with Python's jsonschema (draft 2020-12) when it is installed.
fn schema_check(schema: &str, doc: &str) -> Option<Vec<String>> {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("doc.json");
    std::fs::write(&f, doc).unwrap();
    let script = "import json,sys\ntry:\n import jsonschema\nexcept ImportError:\n print('NOJSONSCHEMA'); sys.exit(0)\ns=json.load(open(sys.argv[1]))\nd=json.load(open(sys.argv[2]))\nfor e in jsonschema.Draft202012Validator(s).iter_errors(d): print(list(e.path), e.message[:200])\n";
    let out = Command::new("python3")
        .arg("-I")
        .arg("-c")
        .arg(script)
        .arg(workspace().join("schemas").join(schema))
        .arg(&f)
        .output()
        .ok()?;
    let t = String::from_utf8_lossy(&out.stdout).into_owned();
    if t.contains("NOJSONSCHEMA") {
        eprintln!("SKIP: python3 jsonschema not installed");
        return None;
    }
    Some(t.lines().map(str::to_owned).collect())
}

fn run_fixture(
    mut fx: Fixture,
    profile: &str,
) -> (tempfile::TempDir, bathys_doctor::DoctorRun, Arc<bathys_doctor::ScriptedRunner>, Fixture) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    fx.build(&root);
    let (env, runner) = Fixture::env(&mut fx, &root);
    let bus: Arc<dyn Bus> = Arc::new(fx.bus.clone());
    let cfg = DoctorConfig {
        env,
        bus,
        binaries: bins(&dir.path().join("bathys")),
        reports_dir: dir.path().join("reports"),
        allow_root: false,
    };
    let before = fixtures::snapshot(&root);
    let col = bathys_doctor::collect(&cfg, &opts(profile)).unwrap_or_else(|e| panic!("{}: {e}", fx.name));
    let run = col.finish().unwrap_or_else(|e| panic!("{}: {e}", fx.name));
    assert_eq!(before, fixtures::snapshot(&root), "{}: the doctor changed the fixture tree", fx.name);
    (dir, run, runner, fx)
}

#[test]
fn fixtures_kit_v0_and_v1() {
    let checklist = bathys_doctor::checklist::checklist();
    for (fx, profile) in
        fixtures::all().into_iter().map(|f| (f, "v0")).chain(fixtures::all().into_iter().map(|f| (f, "v1")))
    {
        let name = fx.name;
        let (_dir, run, runner, fx) = run_fixture(fx, profile);
        let facts: Value = serde_json::from_str(&run.file("logs/facts.json").unwrap()).unwrap();
        for (ptr, want) in &fx.expect {
            assert_eq!(
                facts.pointer(ptr),
                Some(want),
                "{name}: {ptr} in {}",
                serde_json::to_string(&facts.pointer(ptr.rsplit_once('/').unwrap().0)).unwrap()
            );
        }
        // Nothing personal in any file.
        for (f, bytes) in &run.files {
            let text = String::from_utf8_lossy(bytes);
            for bad in &fx.forbidden {
                assert!(!text.contains(bad.as_str()), "{name}: {bad:?} in {f}");
            }
        }
        let all: String = run.files.iter().map(|(_, b)| String::from_utf8_lossy(b).into_owned()).collect();
        for tag in &fx.expect_redacted {
            assert!(all.contains(tag), "{name}: {tag} never replaced anything");
        }
        let notes = facts["notes"].as_array().unwrap();
        for n in &fx.expect_notes {
            assert!(notes.iter().any(|x| x.as_str().unwrap().contains(n)), "{name}: note {n:?} missing in {notes:?}");
        }
        for n in &fx.forbid_notes {
            assert!(!notes.iter().any(|x| x.as_str().unwrap().contains(n)), "{name}: note {n:?} must not be there");
        }
        let report: Value = serde_json::from_str(&run.report_json()).unwrap();
        for (id, st) in &fx.expect_status {
            if !checklist.profile(profile).any(|i| i.id == *id) {
                continue;
            }
            let r = report["results"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == *id)
                .unwrap_or_else(|| panic!("{name}: no result {id}"));
            assert_eq!(r["status"], *st, "{name}: {id}: {}", r["observed"]);
        }
        // report.json: the schema, proto's rules, and the privacy rules (fail closed).
        if let Some(errs) = schema_check("doctor-report.schema.json", &run.report_json()) {
            assert!(errs.is_empty(), "{name}: {errs:?}");
        }
        let parsed: bathys_proto::doctor::DoctorReport = serde_json::from_value(report.clone()).unwrap();
        assert!(parsed.issues().is_empty(), "{name}: {:?}", parsed.issues());
        // proto's own check, unchanged (§10.1: dotted versions only under version keys and in
        // device.packages), finds nothing in the report or in the facts log.
        assert_eq!(bathys_proto::doctor::privacy_issues(&report, false), Vec::<String>::new(), "{name}");
        assert_eq!(bathys_proto::doctor::privacy_issues(&facts, false), Vec::<String>::new(), "{name}");
        // The versions stay where §10.1 lets them stand.
        if let Some(v) = facts.pointer("/gamescope/version").and_then(Value::as_str) {
            assert!(!v.contains("[ip]"), "{name}: {v}");
            assert!(run.summary.contains(&format!("gamescope version: {v}")), "{name}: the summary keeps it");
        }
        for (pkg, v) in report["device"]["packages"].as_object().unwrap() {
            assert!(!v.as_str().unwrap().contains("[ip]"), "{name}: {pkg} {v}");
        }
        // The fixtures plant no address where a result's text is written: a "[ip]" there is a
        // version the doctor put in free text, where the privacy pass must take it for one.
        for r in report["results"].as_array().unwrap() {
            assert!(!r["observed"].as_str().unwrap().contains("[ip]"), "{name}: {}: {}", r["id"], r["observed"]);
        }
        assert_eq!(report["tester"]["profile"], profile);
        assert_eq!(report["runs"][0]["mode"], if fx.vars.contains_key("DISPLAY") { "gamemode" } else { "desktop" });
        // Only read-only commands ran.
        for c in runner.calls() {
            let argv: Vec<&str> = c.iter().map(String::as_str).collect();
            assert!(allowed(&argv), "{name}: ran {c:?}");
        }
        // D-Bus: no call to a name without an owner.
        let calls = fx.bus.calls.lock().unwrap().clone();
        for (m, bus, n) in calls {
            if m != "NameHasOwner" {
                assert!(fx.bus.owned.iter().any(|(b, x)| *b == bus && *x == n), "{name}: {m} on {n} without an owner");
            }
        }
        assert!(run.summary.contains("== Summary =="));
        assert!(run.archive_name.starts_with(&format!("bathys-report-0.1.0-tester-{profile}-")));
    }
}

#[test]
fn archive_written_and_clean() {
    let (dir, run, _, fx) = run_fixture(fixtures::oxp3_with_som(), "v1");
    let p = run.write_archive().unwrap();
    assert!(p.starts_with(dir.path().join("reports")));
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::metadata(dir.path().join("reports")).unwrap().permissions().mode() & 0o777, 0o700);
    let x = dir.path().join("x");
    std::fs::create_dir(&x).unwrap();
    let st = Command::new("tar").arg("-xzf").arg(&p).arg("-C").arg(&x).status().unwrap();
    assert!(st.success());
    let top = x.join(run.archive_name.trim_end_matches(".tar.gz"));
    for f in [
        "report.json",
        "summary.txt",
        "consent.json",
        "redaction.json",
        "logs/facts.json",
        "logs/doctor.jsonl",
        "SHA256SUMS",
    ] {
        assert!(top.join(f).is_file(), "{f}");
    }
    let sums = std::fs::read_to_string(top.join("SHA256SUMS")).unwrap();
    let ok = Command::new("sha256sum").arg("-c").arg("--quiet").current_dir(&top).stdin(Stdio::piped()).spawn().map(
        |mut c| {
            use std::io::Write;
            c.stdin.take().unwrap().write_all(sums.as_bytes()).unwrap();
            c.wait().unwrap().success()
        },
    );
    assert!(ok.unwrap_or(true), "SHA256SUMS");
    let listing = String::from_utf8(Command::new("tar").arg("-tvzf").arg(&p).output().unwrap().stdout).unwrap();
    assert!(!listing.contains("featherfan") && listing.contains("0/0"), "numeric owner only: {listing}");
    let raw = Command::new("sh").arg("-c").arg(format!("gzip -dc '{}'", p.display())).output().unwrap().stdout;
    let raw = String::from_utf8_lossy(&raw);
    for bad in &fx.forbidden {
        assert!(!raw.contains(bad.as_str()), "{bad} in the archive");
    }
    // Kit v1 results: the binaries are missing in this fake install.
    let report: Value = serde_json::from_str(&run.report_json()).unwrap();
    let k1 = report["results"].as_array().unwrap().iter().find(|r| r["id"] == "K1").unwrap();
    assert_eq!(k1["status"], "fail");
    let steps: Vec<String> = bathys_doctor::checklist::guided_steps(
        &bathys_doctor::checklist::checklist(),
        "v1",
        &BTreeMap::new(),
        "cachyos-oxp3",
        false,
    )
    .into_iter()
    .map(|s| s.step.id)
    .collect();
    assert!(steps.contains(&"L0-9.a".to_string()) && steps.contains(&"L1-13.e".to_string()));
}

#[test]
fn answers_and_refusals() {
    let dir = tempfile::tempdir().unwrap();
    let mut fx = fixtures::deck_webpack();
    let root = dir.path().join("root");
    fx.build(&root);
    let (env, _) = Fixture::env(&mut fx, &root);
    let cfg = DoctorConfig {
        env: env.clone(),
        bus: Arc::new(fx.bus.clone()),
        binaries: bins(dir.path()),
        reports_dir: dir.path().join("r"),
        allow_root: false,
    };
    let mut o = opts("v1");
    o.consent.insert("telemetry".into(), true);
    assert!(
        matches!(bathys_doctor::collect(&cfg, &o), Err(bathys_doctor::DoctorError::Usage(_))),
        "unknown consent flag"
    );
    assert!(matches!(bathys_doctor::collect(&cfg, &opts("v9")), Err(bathys_doctor::DoctorError::Usage(_))));
    let mut root_env = env.clone();
    root_env.uid = 0;
    let root_cfg = DoctorConfig { env: root_env, ..cfg.clone() };
    assert!(matches!(bathys_doctor::collect(&root_cfg, &opts("v1")), Err(bathys_doctor::DoctorError::Root)));
    let mut col = bathys_doctor::collect(&cfg, &opts("v1")).unwrap();
    let steps = col.guided_steps();
    assert!(steps.iter().any(|s| s.step.id == "HS1.a"));
    col.answer("HS1.a", "yes", &format!("my name is {} and my persona {}", "deck", fixtures::PERSONA)).unwrap();
    assert!(col.answer("HS1.a", "maybe", "").is_err());
    assert!(col.answer("ZZ.a", "yes", "").is_err());
    let run = col.finish().unwrap();
    let report: Value = serde_json::from_str(&run.report_json()).unwrap();
    assert_eq!(report["answers"][0]["step"], "HS1.a");
    assert!(report["answers"][0]["note"].as_str().unwrap().contains("[persona]"), "notes are redacted too");
    assert!(!run.report_json().contains(fixtures::PERSONA));
    // Kit v1 without consent: skips name the flag; excluded items are excluded.
    let r = |id: &str| report["results"].as_array().unwrap().iter().find(|r| r["id"] == id).cloned();
    assert_eq!(r("L0-6").unwrap()["status"], "skip");
    assert!(r("L0-6").unwrap()["observed"].as_str().unwrap().contains("display"));
    assert!(r("HS7G").is_none(), "guided-only items have answers, not results");
    if let Some(errs) = schema_check("doctor-report.schema.json", &run.report_json()) {
        assert!(errs.is_empty(), "{errs:?}");
    }
}

#[test]
fn kit_v0_uses_the_same_version_keys() {
    // SPEC §10.1: kit v0 (tools/device-probe) and the doctor treat a dotted four-part number as a
    // version under the same keys, bathys-proto's VERSION_KEYS.
    let probe = std::fs::read_to_string(workspace().join("tools/device-probe/bathys-probe.sh")).unwrap();
    let line =
        probe.lines().find(|l| l.contains(", vk, \" \")")).expect("bathys-probe.sh splits its version keys into vk");
    let list = line.split('"').nth(1).unwrap();
    assert_eq!(list.split(' ').collect::<Vec<_>>(), bathys_proto::doctor::VERSION_KEYS);
}

#[test]
fn h3_says_why_logind_was_not_asked() {
    let result = |fx: Fixture| {
        let (_dir, run, _, _) = run_fixture(fx, "v0");
        let report: Value = serde_json::from_str(&run.report_json()).unwrap();
        report["results"].as_array().unwrap().iter().find(|r| r["id"] == "H3").cloned().unwrap()
    };
    // No system bus at all (a container, a chroot): na with the reason, not an error.
    let mut fx = fixtures::deck_webpack();
    fx.bus.buses = vec![BusKind::Session];
    fx.bus.logind = None;
    let h3 = result(fx);
    assert_eq!(h3["status"], "na", "{h3}");
    assert!(h3["observed"].as_str().unwrap().contains("no system bus"), "{h3}");
    assert_eq!(h3["data"]["unknown"], "no-system-bus");
    // logind owns its name but gives no answer: that is an error.
    let mut fx = fixtures::deck_webpack();
    fx.bus = std::mem::take(&mut fx.bus).own(BusKind::System, "org.freedesktop.login1");
    fx.bus.logind = None;
    let h3 = result(fx);
    assert_eq!(h3["status"], "error", "{h3}");
    assert!(h3["observed"].as_str().unwrap().contains("did not answer"), "{h3}");
}

#[test]
fn shipped_checklist_matches_schema() {
    if let Some(errs) = schema_check("tester-checklist.schema.json", bathys_doctor::checklist::CHECKLIST_JSON) {
        assert!(errs.is_empty(), "{errs:?}");
    }
}

#[test]
fn this_machine() {
    // The real system (this test container): everything must still produce a valid, private report.
    let Some(mut env) = Env::from_process() else { return };
    env.vars.remove("DISPLAY");
    let dir = tempfile::tempdir().unwrap();
    let bus = Arc::new(ZbusBus::connect(
        None,
        None,
        std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some(),
        Path::new("/run/dbus/system_bus_socket").exists(),
    ));
    let cfg = DoctorConfig {
        env,
        bus,
        binaries: bins(dir.path()),
        reports_dir: dir.path().join("reports"),
        allow_root: true,
    };
    let run = bathys_doctor::collect(&cfg, &opts("v0")).unwrap().finish().unwrap();
    if let Some(errs) = schema_check("doctor-report.schema.json", &run.report_json()) {
        assert!(errs.is_empty(), "{errs:?}");
    }
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    let host = host.trim();
    if host.len() >= 3 && !["localhost", "steamdeck"].contains(&host) {
        for (f, b) in &run.files {
            assert!(!String::from_utf8_lossy(b).contains(host), "host name in {f}");
        }
    }
    let facts: Value = serde_json::from_str(&run.file("logs/facts.json").unwrap()).unwrap();
    assert!(facts["sandbox"]["landlock"]["method"] == "syscall");
}

// ---------------------------------------------------------------------------------------------
// D-Bus: a private bus with bathys-system's fakes and a fake steamos-manager.
// ---------------------------------------------------------------------------------------------

struct PrivateBus {
    child: std::process::Child,
    address: String,
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn private_bus(dir: &Path, services: Option<&Path>) -> Option<PrivateBus> {
    let conf = dir.join("bus.conf");
    let sd = services.map(|s| format!("<servicedir>{}</servicedir>", s.display())).unwrap_or_default();
    std::fs::write(&conf, format!("<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN\" \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\">\n<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen>{sd}<policy context=\"default\"><allow send_destination=\"*\" eavesdrop=\"true\"/><allow eavesdrop=\"true\"/><allow own=\"*\"/></policy></busconfig>\n")).unwrap();
    let mut child = match Command::new("dbus-daemon")
        .arg(format!("--config-file={}", conf.display()))
        .arg("--nofork")
        .arg("--print-address=1")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("SKIP: no dbus-daemon: {e}");
            return None;
        }
    };
    let mut line = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(child.stdout.take().unwrap()), &mut line).unwrap();
    Some(PrivateBus { child, address: line.trim().to_owned() })
}

struct Tdp;
#[zbus::interface(name = "com.steampowered.SteamOSManager1.TdpLimit1")]
impl Tdp {
    #[zbus(property)]
    fn tdp_limit(&self) -> u32 {
        15
    }
    #[zbus(property)]
    fn tdp_limit_min(&self) -> u32 {
        3
    }
    #[zbus(property)]
    fn tdp_limit_max(&self) -> u32 {
        15
    }
}

struct Remote;
#[zbus::interface(name = "com.steampowered.SteamOSManager1.RemoteInterface1")]
impl Remote {
    #[zbus(property)]
    fn remote_interfaces(&self) -> Vec<String> {
        vec!["com.steampowered.SteamOSManager1.TdpLimit1".into()]
    }
}

#[test]
fn private_bus_read_only_discovery() {
    let dir = tempfile::tempdir().unwrap();
    let Some(bus) = private_bus(dir.path(), None) else { return };
    let addr = bus.address.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let a2 = addr.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(async move {
            let c = || async { zbus::connection::Builder::address(a2.as_str()).unwrap().build().await.unwrap() };
            let ppd = c().await;
            bathys_system::bus_fakes::ppd::serve(&ppd, "multiple").await.unwrap();
            let logind = c().await;
            bathys_system::bus_fakes::logind::serve(&logind, 1000).await.unwrap();
            let hw1 = c().await;
            bathys_system::bus_fakes::hw1::serve(&hw1, bathys_system::hw1::FakeHw1::oxp3()).await.unwrap();
            let som = c().await;
            som.object_server().at("/com/steampowered/SteamOSManager1", Tdp).await.unwrap();
            som.object_server().at("/com/steampowered/SteamOSManager1", Remote).await.unwrap();
            som.request_name("com.steampowered.SteamOSManager1").await.unwrap();
            tx.send(()).unwrap();
            std::future::pending::<()>().await;
        });
    });
    rx.recv_timeout(Duration::from_secs(20)).unwrap();
    let zb = ZbusBus::connect(Some(&addr), Some(&addr), false, false);
    assert!(zb.available(BusKind::Session) && zb.available(BusKind::System));
    let mut fx = fixtures::oxp3_without_som();
    let root = dir.path().join("root");
    fx.build(&root);
    let (env, _) = Fixture::env(&mut fx, &root);
    let facts = bathys_doctor::facts::collect(&env, &zb);
    let d = &facts.data;
    assert_eq!(facts.s.som_running, "yes");
    for i in ["TdpLimit1", "RemoteInterface1"] {
        assert!(facts.s.som_interfaces.iter().any(|x| x == i), "{:?}", facts.s.som_interfaces);
    }
    assert!(facts.s.tdp_limit1);
    assert_eq!(facts.s.som_relayed, vec!["com.steampowered.SteamOSManager1.TdpLimit1".to_string()]);
    let tdp = d["steamosManager"]["interfaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["name"] == "com.steampowered.SteamOSManager1.TdpLimit1")
        .unwrap();
    assert!(
        tdp["properties"].as_array().unwrap().iter().any(|p| p["name"] == "TdpLimit" && p["value"] == "15"),
        "{tdp}"
    );
    assert_eq!(facts.s.ppd_owned, Some(true));
    assert_eq!(d["phaseH"]["powerProfilesDaemon"]["busName"], "org.freedesktop.UPower.PowerProfiles");
    assert!(d["phaseH"]["powerProfilesDaemon"]["properties"]["ActiveProfile"].as_str().unwrap().contains("balanced"));
    assert_eq!(facts.s.logind_ok, Some(true), "{}", d["phaseH"]["logind"]);
    assert!(facts.s.hw1_present);
    assert_eq!(d["phaseH"]["hw1"]["apiVersion"], 1);
    assert!(!d["phaseH"]["hw1"]["knobs"].as_array().unwrap().is_empty());
}

#[test]
fn activatable_services_are_never_woken() {
    let dir = tempfile::tempdir().unwrap();
    let svc = dir.path().join("services");
    std::fs::create_dir(&svc).unwrap();
    let marker = dir.path().join("woken");
    for name in [
        "com.steampowered.SteamOSManager1",
        "org.freedesktop.UPower.PowerProfiles",
        "io.github.featherwolf.Bathysphere.Hw1",
        "org.shadowblip.InputPlumber",
    ] {
        std::fs::write(
            svc.join(format!("{name}.service")),
            format!("[D-BUS Service]\nName={name}\nExec=/bin/sh -c 'echo {name} >> {}'\n", marker.display()),
        )
        .unwrap();
    }
    let Some(bus) = private_bus(dir.path(), Some(&svc)) else { return };
    let zb = ZbusBus::connect(Some(&bus.address), Some(&bus.address), false, false);
    let mut fx = fixtures::deck_webpack();
    let root = dir.path().join("root");
    fx.build(&root);
    let (env, _) = Fixture::env(&mut fx, &root);
    let facts = bathys_doctor::facts::collect(&env, &zb);
    std::thread::sleep(Duration::from_millis(300));
    assert!(!marker.exists(), "a service was started: {:?}", std::fs::read_to_string(&marker));
    assert_eq!(facts.s.som_running, "no");
    assert_eq!(facts.s.ppd_owned, Some(false));
}

// ---------------------------------------------------------------------------------------------
// Xvfb: gamescope's root atoms.
// ---------------------------------------------------------------------------------------------

struct Xvfb {
    child: std::process::Child,
    display: String,
}

impl Drop for Xvfb {
    fn drop(&mut self) {
        // SIGTERM lets Xvfb remove its socket and lock file; SIGKILL only if it does not exit.
        // SAFETY: signals our own child.
        unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
        for _ in 0..100 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(n) = self.display.strip_prefix(':') {
            let _ = std::fs::remove_file(format!("/tmp/.X11-unix/X{n}"));
            let _ = std::fs::remove_file(format!("/tmp/.X{n}-lock"));
        }
    }
}

fn xvfb() -> Option<Xvfb> {
    if Command::new("Xvfb").arg("-help").stderr(Stdio::null()).stdout(Stdio::null()).status().is_err() {
        eprintln!("SKIP: no Xvfb");
        return None;
    }
    for n in 140..180 {
        if Path::new(&format!("/tmp/.X11-unix/X{n}")).exists() || Path::new(&format!("/tmp/.X{n}-lock")).exists() {
            continue;
        }
        let child = Command::new("Xvfb")
            .arg(format!(":{n}"))
            .args(["-screen", "0", "1280x800x24", "-nolisten", "tcp", "-noreset"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let display = format!(":{n}");
        for _ in 0..100 {
            if x11rb::connect(Some(&display)).is_ok() {
                return Some(Xvfb { child, display });
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        return None;
    }
    None
}

fn set_root_cardinal(display: &str, atom: &str, values: &[u32]) {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, PropMode};
    use x11rb::wrapper::ConnectionExt as _;
    let (c, s) = x11rb::connect(Some(display)).unwrap();
    let root = c.setup().roots[s].root;
    let a = c.intern_atom(false, atom.as_bytes()).unwrap().reply().unwrap().atom;
    c.change_property32(PropMode::REPLACE, root, a, AtomEnum::CARDINAL, values).unwrap();
    c.flush().unwrap();
    c.sync().unwrap();
}

/// An X server that accepts the connection and then never answers (stopped, wedged): the
/// gamescope probe and the root-size read give up instead of hanging the doctor, and a fake
/// system root never reaches the machine's own displays.
#[test]
fn wedged_x_server_does_not_hang() {
    let Some((n, listener)) = (190..240).find_map(|n| {
        let p = format!("/tmp/.X11-unix/X{n}");
        if Path::new(&p).exists() || Path::new(&format!("/tmp/.X{n}-lock")).exists() {
            return None;
        }
        std::fs::create_dir_all("/tmp/.X11-unix").ok()?;
        std::os::unix::net::UnixListener::bind(&p).ok().map(|l| (n, (l, p)))
    }) else {
        eprintln!("SKIP: no free X display number");
        return;
    };
    let display = format!(":{n}");
    let t = std::time::Instant::now();
    assert_eq!(bathys_doctor::facts::x_root_size(&display), None);
    assert!(t.elapsed() < Duration::from_secs(6), "root size gave up: {:?}", t.elapsed());
    let dir = tempfile::tempdir().unwrap();
    let mut fx = fixtures::deck_webpack();
    let root = dir.path().join("root");
    fx.build(&root);
    let (env, _) = Fixture::env(&mut fx, &root);
    let facts = bathys_doctor::facts::collect(&env, &fx.bus);
    let mut b = bins(dir.path());
    b.x_display = Some(display);
    let t = std::time::Instant::now();
    let p = bathys_doctor::binaries::gamescope(&b, &env, &facts, false);
    assert!(t.elapsed() < Duration::from_secs(12), "gamescope probe gave up: {:?}", t.elapsed());
    assert_ne!(p.status, bathys_proto::doctor::CheckStatus::Pass, "{}", p.observed);
    assert_eq!(p.data["rootIsGamescope"], false);
    drop(listener.0);
    let _ = std::fs::remove_file(&listener.1);
}

#[test]
fn gamescope_atoms_under_xvfb() {
    // A made-up app id that no measured value in the report can contain by chance, as a short id
    // like 620 can (a time of 1.620 ms).
    const APPID: u32 = 3_965_291_517;
    let Some(x) = xvfb() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut fx = fixtures::deck_webpack();
    let root = dir.path().join("root");
    fx.build(&root);
    let (env, _) = Fixture::env(&mut fx, &root);
    let facts = bathys_doctor::facts::collect(&env, &fx.bus);
    let mut b = bins(dir.path());
    b.x_display = Some(x.display.clone());
    // A plain X server is not gamescope.
    let p = bathys_doctor::binaries::gamescope(&b, &env, &facts, false);
    assert_eq!(p.status, bathys_proto::doctor::CheckStatus::Fail, "{}", p.observed);
    set_root_cardinal(&x.display, "GAMESCOPE_XWAYLAND_SERVER_ID", &[0]);
    set_root_cardinal(&x.display, "GAMESCOPE_FOCUSED_APP", &[APPID]);
    set_root_cardinal(&x.display, "GAMESCOPE_FOCUSABLE_APPS", &[APPID, 769]);
    let p = bathys_doctor::binaries::gamescope(&b, &env, &facts, false);
    assert_eq!(p.status, bathys_proto::doctor::CheckStatus::Pass, "{} {}", p.observed, p.data);
    assert_eq!(p.data["rootSize"], json!({"width": 1280, "height": 800}));
    assert_eq!(p.data["focusedAppPresent"], true);
    assert_eq!(p.data["focusableApps"], 2);
    assert!(p.data.get("focusedAppid").is_none(), "no app ids without includeGameNames");
    assert!(!p.data.to_string().contains(&APPID.to_string()));
    let p = bathys_doctor::binaries::gamescope(&b, &env, &facts, true);
    assert_eq!(p.data["focusedAppid"], APPID);
    // Through the whole run (kit v1), with includeGameNames off the report has no app id.
    let cfg = DoctorConfig {
        env,
        bus: Arc::new(fx.bus.clone()),
        binaries: b,
        reports_dir: dir.path().join("r"),
        allow_root: false,
    };
    let run = bathys_doctor::collect(&cfg, &opts("v1")).unwrap().finish().unwrap();
    let report: Value = serde_json::from_str(&run.report_json()).unwrap();
    let l05 = report["results"].as_array().unwrap().iter().find(|r| r["id"] == "L0-5").unwrap();
    assert_eq!(l05["status"], "pass", "{l05}");
    assert!(!report.to_string().contains(&APPID.to_string()));
    // L1-5 (the overlay's gamescope rule) is in the overlay profile now.
    assert!(!report["results"].as_array().unwrap().iter().any(|r| r["id"] == "L1-5"));
    let run = bathys_doctor::collect(&cfg, &opts("overlay")).unwrap().finish().unwrap();
    let report: Value = serde_json::from_str(&run.report_json()).unwrap();
    let l15 = report["results"].as_array().unwrap().iter().find(|r| r["id"] == "L1-5").unwrap();
    assert_eq!(l15["status"], "pass", "{l15}");
}

// ---------------------------------------------------------------------------------------------
// Home shortcut, CDP.
// ---------------------------------------------------------------------------------------------

#[test]
fn home_shortcut_presence() {
    let dir = tempfile::tempdir().unwrap();
    let mut fx = fixtures::deck_webpack();
    let root = dir.path().join("root");
    fx.build(&root);
    let (env, _) = Fixture::env(&mut fx, &root);
    let b = bins(dir.path());
    let p = bathys_doctor::binaries::home_shortcut(&b, &env);
    assert_eq!(p.status, bathys_proto::doctor::CheckStatus::Warn, "{}", p.observed);
    let vdf = root.join(format!("home/deck/.local/share/Steam/userdata/{}/config/shortcuts.vdf", fixtures::ACCOUNT_ID));
    let spec = bathys_steam::shortcuts::ShortcutSpec::home("/home/deck/.local/lib/bathysphere/bin/bathys-overlay");
    bathys_steam::shortcuts::upsert_owned_shortcut(&vdf, &spec, false).unwrap();
    let p = bathys_doctor::binaries::home_shortcut(&b, &env);
    assert_eq!(p.status, bathys_proto::doctor::CheckStatus::Pass, "{}", p.observed);
    assert_eq!(p.data["ownedHomeShortcuts"], 1);
    assert!(!p.data.to_string().contains("appid"));
}

fn fake_devtools(shared: bool) -> (u16, std::thread::JoinHandle<()>) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let h = std::thread::spawn(move || {
        // Never block the test forever: give up accepting after 20 s.
        l.set_nonblocking(true).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        for _ in 0..2 {
            let mut s = loop {
                match l.accept() {
                    Ok((s, _)) => break s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && std::time::Instant::now() < deadline => {
                        std::thread::sleep(std::time::Duration::from_millis(10))
                    }
                    Err(_) => return,
                }
            };
            s.set_nonblocking(false).unwrap();
            s.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
            let mut buf = [0u8; 2048];
            let n = std::io::Read::read(&mut s, &mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let body = if req.starts_with("GET /json/version") {
                json!({"Browser": "Chrome/126.0.6478.183", "Protocol-Version": "1.3", "webSocketDebuggerUrl": "ws://127.0.0.1/devtools/browser/0f8e2c1a-7d3b-4c5e-9f00-112233445566"}).to_string()
            } else {
                let title = if shared { "SharedJSContext" } else { "Steam" };
                json!([{"id": "AB", "title": title, "type": "page", "url": "https://steamloopback.host/routes/", "webSocketDebuggerUrl": "ws://127.0.0.1:8080/devtools/page/AB"},
                       {"id": "CD", "title": "Some Game Store Page", "type": "page", "url": "https://store.steampowered.com/app/620"}]).to_string()
            };
            let _ = std::io::Write::write_all(&mut s, format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
        }
    });
    (port, h)
}

/// Run one step of a test on its own thread; a step that hangs fails the test, naming the step,
/// instead of stalling the whole run.
fn within<T: Send + 'static>(step: &str, limit: Duration, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    match rx.recv_timeout(limit) {
        Ok(v) => v,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => panic!("{step} did not finish within {limit:?}"),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => panic!("{step} panicked"),
    }
}

/// Join a helper thread, failing the test if it is still running after `limit`.
fn join_within(step: &str, h: std::thread::JoinHandle<()>, limit: Duration) {
    let deadline = std::time::Instant::now() + limit;
    while !h.is_finished() {
        assert!(std::time::Instant::now() < deadline, "{step} did not finish within {limit:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
    h.join().unwrap_or_else(|_| panic!("{step} panicked"));
}

#[test]
fn cdp_only_while_l2_is_on() {
    // Every step has its own deadline (the probe's own reads give up after 3 s each).
    let step = Duration::from_secs(30);
    let dir = tempfile::tempdir().unwrap();
    let mut fx = fixtures::oxp3_with_som();
    let root = dir.path().join("root");
    fx.build(&root);
    let (env, _) = Fixture::env(&mut fx, &root);
    let bus = fx.bus.clone();
    let env2 = env.clone();
    let facts = within("facts", step, move || bathys_doctor::facts::collect(&env2, &bus));
    let mut b = bins(dir.path());
    let (b1, f1) = (b.clone(), facts.clone());
    let p = within("cdp with L2 off", step, move || bathys_doctor::binaries::cdp(&b1, &f1));
    assert_eq!(p.status, bathys_proto::doctor::CheckStatus::Skip, "L2 off");
    let (port, h) = fake_devtools(true);
    b.l2_on = Some(true);
    b.cdp = ("127.0.0.1".into(), port);
    let (b1, f1) = (b.clone(), facts.clone());
    let p = within("cdp with L2 on", step, move || bathys_doctor::binaries::cdp(&b1, &f1));
    join_within("the fake DevTools endpoint", h, step);
    assert_eq!(p.status, bathys_proto::doctor::CheckStatus::Pass, "{}", p.observed);
    assert_eq!(p.data["sharedJsContext"], true);
    assert_eq!(p.data["targets"], 2);
    let s = p.data.to_string();
    assert!(
        !s.contains("Some Game") && !s.contains("devtools/page") && !s.contains("0f8e2c1a"),
        "no titles, URLs or ids: {s}"
    );
    // Through the run: kit v2 with the l2 consent.
    let mut o = opts("v2");
    o.consent.insert("l2".into(), true);
    let (port, h) = fake_devtools(true);
    b.cdp.1 = port;
    let cfg = DoctorConfig {
        env,
        bus: Arc::new(fx.bus.clone()),
        binaries: b,
        reports_dir: dir.path().join("r"),
        allow_root: false,
    };
    let run = within("the kit v2 run", Duration::from_secs(120), move || {
        bathys_doctor::collect(&cfg, &o).unwrap().finish().unwrap()
    });
    join_within("the fake DevTools endpoint", h, step);
    let report: Value = serde_json::from_str(&run.report_json()).unwrap();
    let r = report["results"].as_array().unwrap().iter().find(|r| r["id"] == "L2-1").unwrap();
    assert_eq!(r["status"], "pass", "{r}");
}

// ---------------------------------------------------------------------------------------------
// The real sandbox: escape selftest under a per-run token, cold start and memory.
// ---------------------------------------------------------------------------------------------

fn real_binaries() -> Option<(PathBuf, PathBuf)> {
    let exec = std::env::var_os("BATHYS_TEST_SANDBOX")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace().join("target/debug/bathys-sandbox"));
    let wasm = std::env::var_os("BATHYS_TEST_RUNTIME_WASM")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace().join("target/wasm32-wasip1/release-wasm/bathys-runtime.wasm"));
    if exec.is_file() && wasm.is_file() {
        return Some((exec, wasm));
    }
    let msg = format!("build bathys-sandbox and runtime.wasm first ({} / {})", exec.display(), wasm.display());
    // CI sets BATHYS_TEST_REQUIRE_SANDBOX=1, so a missing build fails there instead of skipping.
    assert!(std::env::var_os("BATHYS_TEST_REQUIRE_SANDBOX").is_none_or(|v| v != "1"), "{msg}");
    eprintln!("SKIP: {msg}");
    None
}

#[test]
fn real_sandbox_selftest_and_cold_start() {
    let Some((exec, wasm)) = real_binaries() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut b = bins(dir.path());
    b.sandbox_exec = exec;
    b.runtime_wasm = wasm;
    b.sandbox = true;
    let p = bathys_doctor::binaries::sandbox_selftest(&b);
    assert_eq!(p.status, bathys_proto::doctor::CheckStatus::Pass, "{} {}", p.observed, p.data);
    assert_eq!(p.data["tokenChecked"], true);
    assert!(p.data["attempts"].as_array().unwrap().len() > 10);
    let (p, m) = bathys_doctor::binaries::cold_start(&b);
    assert!(
        matches!(p.status, bathys_proto::doctor::CheckStatus::Pass | bathys_proto::doctor::CheckStatus::Warn),
        "{} {}",
        p.observed,
        p.data
    );
    assert_eq!(m.len(), 2);
    assert_eq!(m[0].samples.len(), 3);
    assert!(m[1].samples.iter().all(|r| *r > 1.0), "resident memory measured: {:?}", m[1].samples);
    eprintln!("cold start: {} ({})", p.observed, p.data);
    // Without a token the exec refuses the selftest (exit 64).
    let out = Command::new(&b.sandbox_exec).args(["--selftest", "escape"]).output().unwrap();
    assert_eq!(out.status.code(), Some(64));
}

/// A scope that limits nothing (it only runs the command): what a broken user manager would give.
#[derive(Debug)]
struct PlainScope;

impl bathys_sandbox::ScopeRunner for PlainScope {
    fn prefix(&self, _unit: &str, _limits: &bathys_sandbox::CgroupLimits) -> Result<Vec<std::ffi::OsString>, String> {
        Ok(["/bin/sh", "-c", "exec \"$@\"", "sh"].iter().map(Into::into).collect())
    }
}

/// Where no user manager runs (containers), a stand-in for systemd-run's scope: a cgroup v1
/// memory cgroup below this process's own, with the scope's MemoryMax and no swap, so the
/// kernel's OOM killer does what the scope's does.
#[derive(Debug)]
struct MemoryCgroupScope {
    dir: PathBuf,
}

impl MemoryCgroupScope {
    fn new(tag: &str) -> Option<MemoryCgroupScope> {
        let own = std::fs::read_to_string("/proc/self/cgroup").ok()?;
        let rel = own.lines().find_map(|l| {
            let mut f = l.splitn(3, ':');
            let _ = f.next();
            let ctrl = f.next()?;
            let path = f.next()?;
            ctrl.split(',').any(|c| c == "memory").then(|| path.trim_start_matches('/').to_owned())
        })?;
        let dir =
            Path::new("/sys/fs/cgroup/memory").join(rel).join(format!("bathys-doctor-{tag}-{}", std::process::id()));
        std::fs::create_dir(&dir).ok()?;
        Some(MemoryCgroupScope { dir })
    }
}

impl bathys_sandbox::ScopeRunner for MemoryCgroupScope {
    fn prefix(&self, _unit: &str, limits: &bathys_sandbox::CgroupLimits) -> Result<Vec<std::ffi::OsString>, String> {
        let bytes = (u64::from(limits.memory_max_mb) << 20).to_string();
        std::fs::write(self.dir.join("memory.limit_in_bytes"), &bytes).map_err(|e| e.to_string())?;
        // No swap, where the kernel accounts it.
        let _ = std::fs::write(self.dir.join("memory.memsw.limit_in_bytes"), &bytes);
        let _ = std::fs::write(self.dir.join("memory.swappiness"), "0");
        let join = format!("echo $$ > '{}/cgroup.procs' && exec \"$@\"", self.dir.display());
        Ok(vec!["/bin/sh".into(), "-c".into(), join.into(), "sh".into()])
    }
}

impl Drop for MemoryCgroupScope {
    fn drop(&mut self) {
        for _ in 0..50 {
            if std::fs::remove_dir(&self.dir).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[test]
fn memory_max_stops_a_sandbox_past_its_scope() {
    let Some((exec, wasm)) = real_binaries() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut b = bins(dir.path());
    b.sandbox_exec = exec;
    b.runtime_wasm = wasm;
    b.sandbox = true;
    use bathys_proto::doctor::CheckStatus;
    // No scope at all: nothing limits the sandbox, and the probe says so.
    let p = bathys_doctor::binaries::memory_max_with(&b, Arc::new(bathys_sandbox::NoScope));
    assert_eq!(p.status, CheckStatus::Fail, "{} {}", p.observed, p.data);
    assert_eq!(p.data["cgroup"], false);
    assert!(p.observed.contains("without a cgroup scope"), "{}", p.observed);
    // A scope that limits nothing: the selftest grows past MemoryMax (its own cap is above it).
    let p = bathys_doctor::binaries::memory_max_with(&b, Arc::new(PlainScope));
    assert_eq!(p.status, CheckStatus::Fail, "{} {}", p.observed, p.data);
    assert_eq!((p.data["cgroup"].clone(), p.data["memoryMaxMiB"].clone()), (json!(true), json!(128)));
    assert!(p.data["grantedMiB"].as_u64().unwrap() >= 144, "{}", p.data);
    assert!(p.observed.contains("did not stop it"), "{}", p.observed);
    // A memory cgroup with the scope's MemoryMax: the kernel kills the sandbox.
    match MemoryCgroupScope::new("hs8") {
        Some(scope) => {
            let p = bathys_doctor::binaries::memory_max_with(&b, Arc::new(scope));
            assert_eq!(p.status, CheckStatus::Pass, "{} {}", p.observed, p.data);
            assert_eq!(p.data["exit"], "Signal(9)");
            assert_eq!(p.data["cgroup"], true);
            assert_eq!(p.data["tokenChecked"], true);
        }
        None => eprintln!("SKIP: no writable cgroup v1 memory controller for the kill case"),
    }
}

/// Where no user manager runs, a stand-in for a scope's `CPUQuota`: a cgroup v1 `cpu` cgroup with
/// a fixed quota (far below the media scope's 50%, so decodes run out of their 2 s budget).
#[derive(Debug)]
struct CpuQuotaScope {
    dir: PathBuf,
}

impl CpuQuotaScope {
    fn new(tag: &str, percent: u32) -> Option<CpuQuotaScope> {
        let root = Path::new("/sys/fs/cgroup/cpu");
        if !root.join("cpu.cfs_quota_us").is_file() {
            return None;
        }
        let dir = root.join(format!("bathys-doctor-{tag}-{}", std::process::id()));
        std::fs::create_dir(&dir).ok()?;
        let scope = CpuQuotaScope { dir };
        std::fs::write(scope.dir.join("cpu.cfs_period_us"), "100000").ok()?;
        std::fs::write(scope.dir.join("cpu.cfs_quota_us"), (percent * 1000).to_string()).ok()?;
        Some(scope)
    }
}

impl bathys_sandbox::ScopeRunner for CpuQuotaScope {
    fn prefix(&self, _unit: &str, _limits: &bathys_sandbox::CgroupLimits) -> Result<Vec<std::ffi::OsString>, String> {
        let join = format!("echo $$ > '{}/cgroup.procs' && exec \"$@\"", self.dir.display());
        Ok(vec!["/bin/sh".into(), "-c".into(), join.into(), "sh".into()])
    }
}

impl Drop for CpuQuotaScope {
    fn drop(&mut self) {
        for _ in 0..50 {
            if std::fs::remove_dir(&self.dir).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[test]
fn media_timing_records_requests_that_do_not_come_back() {
    // HS9 is the measurement the decode budget is set from: a request that runs out of time
    // must still show how long it took and why, and the summary must name its image.
    let (Some((exec, wasm)), Some(media)) = (real_binaries(), media_wasm()) else { return };
    let Some(scope) = CpuQuotaScope::new("hs9", 5) else {
        eprintln!("SKIP: no writable cgroup v1 cpu controller");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mut b = bins(dir.path());
    b.sandbox_exec = exec;
    b.runtime_wasm = wasm;
    b.sandbox = true;
    let (p, _m) = bathys_doctor::binaries::media_timing_with(&b, &media, Arc::new(scope));
    eprintln!("media timing at 5% CPU: {} {}", p.observed, p.data);
    let images = p.data["images"].as_array().unwrap_or_else(|| panic!("{} {}", p.observed, p.data));
    let mut not_back = 0;
    for img in images {
        let id = img["id"].as_str().unwrap();
        let ms = img["ms"].as_array().unwrap_or_else(|| panic!("{id}: no per-request times in {img}"));
        assert_eq!(ms.len(), bathys_doctor::binaries::MEDIA_SAMPLES, "{id}: every request is timed: {img}");
        let statuses = img["status"].as_array().unwrap();
        if statuses.iter().any(|s| s != "ok") {
            not_back += 1;
            assert!(p.observed.contains(id), "{id} did not come back, the summary must say so: {}", p.observed);
            assert!(!img["errors"].as_array().unwrap().is_empty(), "{id}: why it did not come back: {img}");
        }
    }
    if not_back == 0 {
        eprintln!("SKIP: every image decoded within the budget even at 5% CPU");
        return;
    }
    assert_eq!(p.status, bathys_proto::doctor::CheckStatus::Warn, "{}", p.observed);
}

fn media_wasm() -> Option<PathBuf> {
    // The release profile, as shipped (installer/release/artifacts.tsv).
    let p = std::env::var_os("BATHYS_TEST_MEDIA_WASM").map(PathBuf::from).or_else(|| {
        let p = workspace().join("target/wasm32-wasip1/release/bathys-media.wasm");
        p.is_file().then_some(p)
    });
    if p.is_none() {
        eprintln!("SKIP: build media.wasm first (cargo build -p bathys-media --target wasm32-wasip1 --release)");
    }
    p
}

#[test]
fn media_timing_through_the_real_worker() {
    let (Some((exec, wasm)), Some(media)) = (real_binaries(), media_wasm()) else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut b = bins(dir.path());
    b.sandbox_exec = exec;
    b.runtime_wasm = wasm;
    b.sandbox = true;
    use bathys_proto::doctor::CheckStatus;
    let (p, m) = bathys_doctor::binaries::media_timing_with(&b, &media, Arc::new(bathys_sandbox::NoScope));
    eprintln!("media timing: {} {}", p.observed, p.data);
    // Without a scope the numbers do not show the CPU quota: never a plain pass.
    assert_eq!(p.status, CheckStatus::Warn, "{} {}", p.observed, p.data);
    assert!(p.observed.contains("without a cgroup scope"), "{}", p.observed);
    let images = p.data["images"].as_array().unwrap();
    assert_eq!(images.len(), 2);
    for (img, (id, w, h)) in images.iter().zip(bathys_doctor::binaries::MEDIA_IMAGES) {
        assert_eq!(
            (img["id"].as_str().unwrap(), img["width"].as_u64().unwrap(), img["height"].as_u64().unwrap()),
            (*id, u64::from(*w), u64::from(*h))
        );
        assert_eq!(img["status"].as_array().unwrap().len(), bathys_doctor::binaries::MEDIA_SAMPLES, "{img}");
    }
    // The 1080p JPEG always fits the budget; it comes back re-encoded at full size.
    assert!(images[0]["status"].as_array().unwrap().iter().all(|s| s == "ok"), "{}", images[0]);
    assert_eq!(
        (images[0]["output"]["width"].clone(), images[0]["output"]["height"].clone()),
        (json!(1920), json!(1080))
    );
    assert!(m.iter().any(|m| m.id == "HS9.jpeg1080p" && m.samples.len() == bathys_doctor::binaries::MEDIA_SAMPLES));
    // In a run: HS8, HS9 and SO5 get their probes' results, and the timings become measurement files.
    let mut fx = fixtures::deck_webpack();
    let root = dir.path().join("root");
    fx.build(&root);
    let (env, _) = Fixture::env(&mut fx, &root);
    let share = b.prefix.join("share/bathysphere");
    std::fs::create_dir_all(&share).unwrap();
    std::fs::copy(&media, share.join("media.wasm")).unwrap();
    let cfg = DoctorConfig {
        env,
        bus: Arc::new(fx.bus.clone()),
        binaries: b,
        reports_dir: dir.path().join("r"),
        allow_root: true,
    };
    let mut o = opts("v1");
    o.ids = Some(vec!["HS8".into(), "HS9".into(), "SO5".into()]);
    let run = bathys_doctor::collect(&cfg, &o).unwrap().finish().unwrap();
    let report: Value = serde_json::from_str(&run.report_json()).unwrap();
    let r = |id: &str| report["results"].as_array().unwrap().iter().find(|r| r["id"] == id).cloned().unwrap();
    assert_eq!(r("HS8")["status"], "fail", "no scope in this configuration: {}", r("HS8"));
    assert_eq!(r("HS9")["status"], "warn", "{}", r("HS9"));
    assert_eq!(r("SO5")["status"], "skip", "{}", r("SO5"));
    assert!(run.file("measurements/media-jpeg1080p.csv").is_some_and(|c| c.starts_with("sample,ms\n")));
    assert!(report["measurements"].as_array().unwrap().iter().any(|m| m["id"] == "HS9.jpeg1080p"));
}

/// Personal data planted where the shared fixtures have none: a friend's own group the user was
/// added to, machine-id and boot id, LAN addresses in text about versions, a SteamID3, a
/// controller battery named after its MAC, the user name in capitals, and the persona inside a
/// folder name. None of it may reach the archive (SPEC §10.1), whichever kit profile runs.
#[test]
fn planted_personal_data_never_reaches_the_archive() {
    for profile in ["v0", "v1"] {
        let mut fx = fixtures::oxp3_with_som();
        let user = fx.user.clone();
        fx.file(
            "/proc/self/status",
            "Name:\tsh\nUid:\t1000\t1000\t1000\t1000\nGroups:\t998 1000 1001 1002\nNoNewPrivs:\t0\n",
        );
        fx.file(
            "/etc/group",
            format!(
                "root:x:0:\nvideo:x:998:{user}\n{user}:x:1000:\nmargaretsmith:x:1001:{user}\nkidsroom:x:1002:{user}\n"
            ),
        );
        fx.file("/etc/machine-id", "4f0c9e2b7d1a46c3b5e8f9a0c1d2e3f4\n");
        fx.file("/proc/sys/kernel/random/boot_id", "6b1e2c3d-4f5a-4b6c-8d7e-9f0a1b2c3d4e\n");
        fx.file(
            "~/homebrew/plugins/lan/plugin.json",
            "{\"name\": \"LAN version checker 192.168.50.7 169.254.10.20\"}\n",
        );
        fx.file(
            "~/homebrew/plugins/sid3/plugin.json",
            format!("{{\"name\": \"Friends of [U:1:{}]\"}}\n", fixtures::ACCOUNT_ID),
        );
        fx.file(
            "~/homebrew/plugins/shout/plugin.json",
            format!("{{\"name\": \"THEME BY {}\"}}\n", user.to_uppercase()),
        );
        fx.file(&format!("~/homebrew/plugins/{}-pack/plugin.json", fixtures::PERSONA), "{\"name\": \"pack\"}\n");
        fx.file("/sys/class/power_supply/ps-controller-battery-aa:bb:cc:11:22:33/type", "Battery\n");
        fx.file("/sys/class/power_supply/ps-controller-battery-aa:bb:cc:11:22:33/capacity", "40\n");
        let planted = [
            "margaretsmith",
            "kidsroom",
            "4f0c9e2b7d1a46c3b5e8f9a0c1d2e3f4",
            "6b1e2c3d-4f5a-4b6c-8d7e-9f0a1b2c3d4e",
            "192.168.50.7",
            "169.254.10.20",
            "aa:bb:cc:11:22:33",
            fixtures::ACCOUNT_ID,
            fixtures::PERSONA,
        ];
        let (dir, run, _, fx) = run_fixture(fx, profile);
        let p = run.write_archive().unwrap();
        let raw = Command::new("sh").arg("-c").arg(format!("gzip -dc '{}'", p.display())).output().unwrap().stdout;
        let raw = String::from_utf8_lossy(&raw);
        let lower = raw.to_lowercase();
        for bad in planted.iter().map(|s| s.to_string()).chain(fx.forbidden.iter().cloned()) {
            assert!(!lower.contains(&bad.to_lowercase()), "{profile}: {bad} in the archive");
        }
        assert!(!lower.contains(&user.to_lowercase()), "{profile}: the user name (any case) in the archive");
        // The probes still ran: the facts say which kinds of group the user is in.
        let facts = run.file("logs/facts.json").expect("facts");
        assert!(
            facts.contains("\"video\"") && facts.contains("\"user-group\"") && facts.contains("\"user-range-group\""),
            "{profile}: group kinds missing"
        );
        drop(dir);
    }
}

/// `bathys doctor --logs`: hostd's health without its appid, the last 200 lines of hostd's log, the
/// plugins' logs only with includeGameNames, and this boot's journal of hostd's unit and the root
/// helper, all through the archive's redaction; a line the privacy check still flags is left out.
#[test]
fn logs_are_redacted_and_plugin_logs_need_consent() {
    let mut fx = fixtures::bazzite_ally();
    let logs = "~/.local/state/bathysphere/logs";
    let mut hostd: Vec<String> = (1..=250).map(|i| format!("hostd line {i:04}")).collect();
    hostd.push("sandbox at /var/home/allyuser/.local/lib/bathysphere/bin/bathys-sandbox".into());
    hostd.push(format!("peer {} of {}", fixtures::LAN_IP, fixtures::PERSONA));
    hostd.push("read /home/someone-else/notes.txt".into());
    fx.file(&format!("{logs}/hostd.log"), hostd.join("\n") + "\n");
    fx.file(&format!("{logs}/hostd.log.1"), "rotated line\n");
    fx.file(
        &format!("{logs}/io.github.featherwolf.enhancedgv.log"),
        "{\"msg\":\"get_all(1145360) timed out: Hades II\"}\n",
    );
    fx.rule(
        "journalctl --user -u bathysphere-hostd.service -b -n 50",
        0,
        "Dec 05 ally-of-zorblax systemd[900]: Started bathysphere-hostd.service.\n",
    );
    fx.rule(
        "journalctl --system -u bathysphere-helper.service -u bathysphere-helper.socket -b -n 100",
        0,
        "Dec 05 ally-of-zorblax bathys-helper[77]: {\"exe\":\"/var/home/allyuser/.local/lib/bathysphere/bin/bathys-hostd\",\"outcome\":\"ran\"}\n",
    );
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    fx.build(&root);
    let (env, runner) = Fixture::env(&mut fx, &root);
    let at = Path::new("/var/home/allyuser/.local/state/bathysphere/logs");
    let health = json!({"layers": {"l3": {"state": "ok"}}, "focusAppid": 1145360, "l3": {"points": [{"point": "gamePage", "ok": true}]}});
    let out = bathys_doctor::logs::logs(&env, at, Some(health), false);
    for want in [
        "== Logs ==",
        "\"gamePage\"",
        "hostd line 0054",
        "sandbox at ~/.local/lib/bathysphere/bin/bathys-sandbox",
        "peer [ip] of [persona]",
        "[left out by the privacy check]",
        "the plugins' logs are left out",
        "[host] systemd[900]: Started bathysphere-hostd.service.",
        "\"exe\":\"~/.local/lib/bathysphere/bin/bathys-hostd\",\"outcome\":\"ran\"",
    ] {
        assert!(out.contains(want), "{want} missing:\n{out}");
    }
    for gone in ["hostd line 0053", "rotated line", "1145360", "Hades II", "someone-else"] {
        assert!(!out.contains(gone), "{gone} in:\n{out}");
    }
    for bad in &fx.forbidden {
        assert!(!out.to_lowercase().contains(&bad.to_lowercase()), "{bad} in:\n{out}");
    }
    assert_eq!(runner.calls().iter().filter(|c| c[0] == "journalctl").count(), 2);
    let out = bathys_doctor::logs::logs(&env, at, None, true);
    assert!(out.contains("hostd did not answer"), "{out}");
    assert!(
        out.contains("-- io.github.featherwolf.enhancedgv's log, last 100 lines\n{\"msg\":\"get_all(1145360) timed out: Hades II\"}"),
        "{out}"
    );
}
