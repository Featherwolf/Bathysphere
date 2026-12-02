// SPDX-License-Identifier: GPL-2.0-or-later
//! The real binary under Xvfb against a fake hostd (SPEC §8.2, §8.3): `--mode overlay` must set
//! `STEAM_OVERLAY=1` and `STEAM_INPUT_FOCUS=1` while shown at full root width, `0` and unmapped
//! when hidden, hide itself on B at the root screen and show again on `overlay.visibility`;
//! keyboard (xdotool) drives navigation, a panel, a click, a host dialog and the consent prompt;
//! screenshots (xwd → png) and RSS/idle-CPU figures are written to
//! `$CARGO_TARGET_TMPDIR/overlay-screens/`. Skipped (with a note) when Xvfb, xdotool, xwd,
//! xprop or ImageMagick's `convert` are missing.

#![recursion_limit = "512"]

#[path = "support/fake_hostd.rs"]
mod fake_hostd;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, MapState};

use fake_hostd::FakeHostd;

/// Xvfb tests run one at a time (CPU figures need a quiet machine).
static SERIAL: Mutex<()> = Mutex::new(());

const BIN: &str = env!("CARGO_BIN_EXE_bathys-overlay");

fn have(tool: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(tool).is_file()))
}

fn tools_present() -> bool {
    let missing: Vec<&str> = ["Xvfb", "xdotool", "xwd", "xprop", "convert"].into_iter().filter(|t| !have(t)).collect();
    if !missing.is_empty() {
        eprintln!("SKIP: missing {missing:?}");
    }
    missing.is_empty()
}

struct Xvfb {
    display: String,
    child: Child,
}

impl Xvfb {
    fn start(w: u32, h: u32) -> Xvfb {
        for n in 140..240 {
            if Path::new(&format!("/tmp/.X11-unix/X{n}")).exists() || Path::new(&format!("/tmp/.X{n}-lock")).exists() {
                continue;
            }
            let child = Command::new("Xvfb")
                .args([
                    format!(":{n}"),
                    "-screen".into(),
                    "0".into(),
                    format!("{w}x{h}x24"),
                    "-nolisten".into(),
                    "tcp".into(),
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("start Xvfb");
            let sock = format!("/tmp/.X11-unix/X{n}");
            let end = Instant::now() + Duration::from_secs(10);
            while Instant::now() < end && !Path::new(&sock).exists() {
                std::thread::sleep(Duration::from_millis(50));
            }
            assert!(Path::new(&sock).exists(), "Xvfb :{n} did not come up");
            return Xvfb { display: format!(":{n}"), child };
        }
        panic!("no free X display");
    }
}

impl Drop for Xvfb {
    fn drop(&mut self) {
        // SIGTERM, so Xvfb removes its socket and lock file; SIGKILL only if it hangs.
        let _ = Command::new("kill").args(["-TERM", &self.child.id().to_string()]).status();
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn out_dir(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("overlay-screens").join(name);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn wait_until(timeout: Duration, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + timeout;
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    f()
}

fn key(display: &str, keys: &[&str]) {
    let st =
        Command::new("xdotool").env("DISPLAY", display).args(["key", "--delay", "120"]).args(keys).status().unwrap();
    assert!(st.success());
    std::thread::sleep(Duration::from_millis(150));
}

fn click(display: &str, x: i32, y: i32) {
    let st = Command::new("xdotool")
        .env("DISPLAY", display)
        .args(["mousemove", &x.to_string(), &y.to_string(), "click", "1"])
        .status()
        .unwrap();
    assert!(st.success());
}

fn shot(display: &str, dir: &Path, name: &str) -> PathBuf {
    let png = dir.join(format!("{name}.png"));
    let xwd = Command::new("xwd").args(["-root", "-silent", "-display", display]).output().unwrap();
    assert!(xwd.status.success());
    let mut conv =
        Command::new("convert").args(["xwd:-", png.to_str().unwrap()]).stdin(Stdio::piped()).spawn().unwrap();
    use std::io::Write as _;
    conv.stdin.take().unwrap().write_all(&xwd.stdout).unwrap();
    assert!(conv.wait().unwrap().success());
    eprintln!("screenshot {}", png.display());
    png
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WinState {
    window: u32,
    steam_overlay: Option<u32>,
    input_focus: Option<u32>,
    external: Option<u32>,
    viewable: bool,
    x: i16,
    y: i16,
    width: u16,
    height: u16,
    root_width: u16,
    root_height: u16,
}

/// The overlay window: the top-level window carrying `STEAM_OVERLAY` or
/// `GAMESCOPE_EXTERNAL_OVERLAY` (read with x11rb).
fn overlay_window(display: &str) -> Option<WinState> {
    let (c, screen) = x11rb::connect(Some(display)).ok()?;
    let root = c.setup().roots[screen].root;
    let rg = c.get_geometry(root).ok()?.reply().ok()?;
    let atom = |n: &str| c.intern_atom(false, n.as_bytes()).ok()?.reply().ok().map(|r| r.atom);
    let (so, sf, ext) = (atom("STEAM_OVERLAY")?, atom("STEAM_INPUT_FOCUS")?, atom("GAMESCOPE_EXTERNAL_OVERLAY")?);
    let card = |w: u32, a: u32| -> Option<u32> {
        let r = c.get_property(false, w, a, AtomEnum::ANY, 0, 1).ok()?.reply().ok()?;
        r.value32().and_then(|mut v| v.next())
    };
    for w in c.query_tree(root).ok()?.reply().ok()?.children {
        let (o, e) = (card(w, so), card(w, ext));
        if o.is_none() && e.is_none() {
            continue;
        }
        let g = c.get_geometry(w).ok()?.reply().ok()?;
        let a = c.get_window_attributes(w).ok()?.reply().ok()?;
        return Some(WinState {
            window: w,
            steam_overlay: o,
            input_focus: card(w, sf),
            external: e,
            viewable: a.map_state == MapState::VIEWABLE,
            x: g.x,
            y: g.y,
            width: g.width,
            height: g.height,
            root_width: rg.width,
            root_height: rg.height,
        });
    }
    None
}

fn xprop(display: &str, window: u32) -> String {
    let o = Command::new("xprop")
        .env("DISPLAY", display)
        .args(["-id", &window.to_string(), "STEAM_OVERLAY", "STEAM_INPUT_FOCUS", "GAMESCOPE_EXTERNAL_OVERLAY"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// (RSS kB, CPU ticks utime+stime) of `pid`.
fn proc_stats(pid: u32) -> (u64, u64) {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    let rss = status
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))
        .and_then(|v| v.split_whitespace().next()?.parse().ok())
        .unwrap_or(0);
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let after = stat.rsplit_once(')').map_or("", |(_, r)| r);
    let f: Vec<&str> = after.split_whitespace().collect();
    let ticks = f.get(11).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0)
        + f.get(12).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    (rss, ticks)
}

/// CPU use of `pid` over `secs` seconds, in percent of one core.
fn cpu_percent(pid: u32, secs: f64) -> f64 {
    let hz = 100.0; // USER_HZ on Linux
    let (_, a) = proc_stats(pid);
    std::thread::sleep(Duration::from_secs_f64(secs));
    let (_, b) = proc_stats(pid);
    (b.saturating_sub(a)) as f64 / hz / secs * 100.0
}

fn home_dir() -> tempfile::TempDir {
    // A short path: the socket path must fit sockaddr_un.
    tempfile::Builder::new().prefix("bathys-").tempdir_in("/tmp").unwrap()
}

fn start_overlay(display: &str, home: &Path, args: &[&str], log: &Path) -> Proc {
    start_overlay_logging(display, home, args, log, "info")
}

/// [`start_overlay`] with this `RUST_LOG`.
fn start_overlay_logging(display: &str, home: &Path, args: &[&str], log: &Path, rust_log: &str) -> Proc {
    let logf = std::fs::File::create(log).unwrap();
    let child = Command::new(BIN)
        .args(args)
        .env("DISPLAY", display)
        .env("BATHYS_HOME", home)
        .env("RUST_LOG", rust_log)
        .env_remove("WAYLAND_DISPLAY")
        .stdout(Stdio::null())
        .stderr(logf)
        .spawn()
        .expect("start bathys-overlay");
    Proc(child)
}

fn has(f: &FakeHostd, op: &str, since: Instant, pred: impl Fn(&Value) -> bool) -> bool {
    f.ops(op).iter().any(|r| r.at >= since && pred(&r.p))
}

#[test]
fn overlay_mode_atoms_navigation_consent_and_hiding_1280x800() {
    if !tools_present() {
        return;
    }
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let x = Xvfb::start(1280, 800);
    let d = &x.display;
    let home = home_dir();
    let fake = FakeHostd::start(home.path());
    let dir = out_dir("1280x800");
    let mut proc = start_overlay(d, home.path(), &["--mode", "overlay"], &dir.join("overlay.log"));
    let pid = proc.0.id();

    assert!(
        wait_until(Duration::from_secs(30), || fake.hellos().iter().any(|c| c == "overlay")),
        "no hello from the overlay"
    );
    // Shown: full root size at 0,0, STEAM_OVERLAY=1, STEAM_INPUT_FOCUS=1, mapped.
    assert!(
        wait_until(Duration::from_secs(15), || overlay_window(d)
            .is_some_and(|w| w.viewable && w.input_focus == Some(1))),
        "overlay window not shown with input focus: {:?}",
        overlay_window(d)
    );
    let w = overlay_window(d).unwrap();
    assert_eq!(w.steam_overlay, Some(1));
    assert_eq!(w.external, None, "the external slot is only the probe fallback");
    assert_eq!((w.x, w.y, w.width, w.height), (0, 0, w.root_width, w.root_height), "{w:?}");
    let xp = xprop(d, w.window);
    assert!(xp.contains("STEAM_OVERLAY(CARDINAL) = 1"), "{xp}");
    assert!(xp.contains("STEAM_INPUT_FOCUS(CARDINAL) = 1"), "{xp}");
    assert!(wait_until(Duration::from_secs(10), || !fake.ops("plugins.list").is_empty()));
    std::thread::sleep(Duration::from_millis(800));
    let mut shots = vec![shot(d, &dir, "01-plugins")];

    // Navigate: rail -> plugin row -> open its page; the first panel opens.
    let t = Instant::now();
    key(d, &["Right", "Return"]);
    assert!(
        fake.wait_for("surface.open", t, Duration::from_secs(10), |p| p["surface"] == "panel"
            && p["id"] == "main"
            && p["ctx"] == json!({}))
            .is_some(),
        "the panel was not opened"
    );
    assert!(fake.wait_for("plugin.settings.get", t, Duration::from_secs(5), |p| p["id"] == fake_hostd::DEMO).is_some());
    std::thread::sleep(Duration::from_millis(900));
    shots.push(shot(d, &dir, "02-plugin-page"));

    // Focus is on the page's tab strip: down to the panel chooser, down to "Increment", A.
    let t = Instant::now();
    key(d, &["Down", "Down", "Return"]);
    let ev = fake
        .wait_for("ui.event", t, Duration::from_secs(5), |p| p["handler"] == "h:1")
        .expect("Increment sent ui.event h:1");
    assert_eq!(ev.p["plugin"], fake_hostd::DEMO);
    assert_eq!(ev.p["surface"], "panel");
    assert!(ev.p["inst"].as_u64().is_some(), "ui.event carries the instance");
    // Down to the toggle, A: the new value goes out.
    let t = Instant::now();
    key(d, &["Down", "Return"]);
    assert!(
        fake.wait_for("ui.event", t, Duration::from_secs(5), |p| p["handler"] == "h:2" && p["value"] == json!(true))
            .is_some(),
        "toggle"
    );
    // Down to the slider, Right: one step up (an integral value goes out as a JSON integer).
    let t = Instant::now();
    key(d, &["Down", "Right"]);
    assert!(
        fake.wait_for("ui.event", t, Duration::from_secs(5), |p| p["handler"] == "h:3" && p["value"] == json!(4))
            .is_some(),
        "slider step"
    );
    std::thread::sleep(Duration::from_millis(600));
    shots.push(shot(d, &dir, "03-panel-after-input"));

    // A host dialog: OK is focused for a plain confirm.
    let t = Instant::now();
    fake.push(
        "dialog.open",
        json!({"dialogId": "0123456789abcdef0123456789abcdef", "plugin": fake_hostd::DEMO, "pluginName": "Demo Notes", "kind": "confirm", "title": "Delete this note?", "body": "It cannot be restored.", "ok": "Delete", "cancel": "Keep"}),
    );
    std::thread::sleep(Duration::from_millis(700));
    shots.push(shot(d, &dir, "04-dialog"));
    key(d, &["Return"]);
    assert!(
        fake.wait_for("dialog.answer", t, Duration::from_secs(5), |p| p
            == &json!({"dialogId": "0123456789abcdef0123456789abcdef", "value": true}))
            .is_some(),
        "dialog.answer"
    );

    // Consent: input ignored for 1 s, focus on "Don't allow", Allow only after moving to it.
    std::thread::sleep(Duration::from_millis(300));
    let t = Instant::now();
    fake.push("consent.request", fake_hostd::consent_request("c-xvfb"));
    std::thread::sleep(Duration::from_millis(250));
    key(d, &["Return"]);
    std::thread::sleep(Duration::from_millis(300));
    shots.push(shot(d, &dir, "05-consent"));
    assert!(!has(&fake, "consent.answer", t, |_| true), "A during the first second must do nothing");
    std::thread::sleep(Duration::from_millis(900));
    let t_allow = Instant::now();
    key(d, &["Right"]);
    std::thread::sleep(Duration::from_millis(300));
    shots.push(shot(d, &dir, "06-consent-allow-focused"));
    key(d, &["Return"]);
    let ans = fake.wait_for("consent.answer", t, Duration::from_secs(5), |_| true).expect("consent.answer");
    assert!(ans.at >= t_allow);
    assert_eq!(ans.p, json!({"consentId": "c-xvfb", "accept": true}));
    std::thread::sleep(Duration::from_millis(800));
    shots.push(shot(d, &dir, "07-after-consent-toast"));

    // B twice: back to the root screen, then the overlay hides itself.
    let t = Instant::now();
    key(d, &["Escape"]);
    std::thread::sleep(Duration::from_millis(400));
    key(d, &["Escape"]);
    assert!(
        fake.wait_for("overlay.hide", t, Duration::from_secs(5), |_| true).is_some(),
        "B at the root sends overlay.hide"
    );
    assert!(
        wait_until(Duration::from_secs(10), || overlay_window(d)
            .is_some_and(|w| !w.viewable && w.input_focus == Some(0))),
        "hidden: STEAM_INPUT_FOCUS=0 and unmapped: {:?}",
        overlay_window(d)
    );
    let w = overlay_window(d).unwrap();
    let xp = xprop(d, w.window);
    assert!(xp.contains("STEAM_INPUT_FOCUS(CARDINAL) = 0"), "{xp}");
    assert!(xp.contains("STEAM_OVERLAY(CARDINAL) = 1"), "{xp}");
    shots.push(shot(d, &dir, "08-hidden"));
    std::thread::sleep(Duration::from_millis(1500));
    let (rss_hidden, _) = proc_stats(pid);
    let cpu_hidden = cpu_percent(pid, 5.0);

    // Shown again by hostd.
    fake.push("overlay.visibility", json!({"shown": true}));
    assert!(
        wait_until(Duration::from_secs(10), || overlay_window(d)
            .is_some_and(|w| w.viewable && w.input_focus == Some(1) && w.width == w.root_width)),
        "re-shown: {:?}",
        overlay_window(d)
    );
    std::thread::sleep(Duration::from_millis(800));
    shots.push(shot(d, &dir, "09-shown-again"));
    std::thread::sleep(Duration::from_millis(1500));
    let (rss_shown, _) = proc_stats(pid);
    let cpu_shown = cpu_percent(pid, 5.0);

    // A click on the rail's "Health" entry (6th item: 74 + 60*5 + 26 at scale 1).
    let t = Instant::now();
    click(d, 110, 400);
    assert!(fake.wait_for("health", t, Duration::from_secs(5), |_| true).is_some(), "clicking Health opens it");
    std::thread::sleep(Duration::from_millis(700));
    shots.push(shot(d, &dir, "10-health-clicked"));

    let report = json!({
        "screen": "1280x800",
        "build": if cfg!(debug_assertions) { "debug" } else { "release" },
        "rssKiB": {"shownIdle": rss_shown, "hidden": rss_hidden},
        "cpuPercentOfOneCore": {"shownIdle5s": cpu_shown, "hidden5s": cpu_hidden},
        "screenshots": shots.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
    });
    std::fs::write(dir.join("measurements.json"), serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    eprintln!("{report:#}");
    assert!(proc.0.try_wait().unwrap().is_none(), "the overlay is still running");
    let _ = proc.0.kill();
    let log = std::fs::read_to_string(dir.join("overlay.log")).unwrap_or_default();
    assert!(!log.contains("panicked"), "{log}");
}

#[test]
fn overlay_scales_to_1920x1200_and_external_slot_fallback() {
    if !tools_present() {
        return;
    }
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let x = Xvfb::start(1920, 1200);
    let d = &x.display;
    let home = home_dir();
    let fake = FakeHostd::start(home.path());
    let dir = out_dir("1920x1200");
    let proc =
        start_overlay(d, home.path(), &["--mode", "overlay", "--overlay-slot", "external"], &dir.join("overlay.log"));
    assert!(wait_until(Duration::from_secs(30), || fake.hellos().iter().any(|c| c == "overlay")));
    assert!(wait_until(Duration::from_secs(15), || overlay_window(d)
        .is_some_and(|w| w.viewable && w.input_focus == Some(1))));
    let w = overlay_window(d).unwrap();
    assert_eq!((w.width, w.height), (1920, 1200));
    assert_eq!(w.external, Some(1), "--overlay-slot external sets GAMESCOPE_EXTERNAL_OVERLAY");
    assert_eq!(w.steam_overlay, None);
    std::thread::sleep(Duration::from_millis(1000));
    let mut shots = vec![shot(d, &dir, "01-plugins")];
    let t = Instant::now();
    key(d, &["Right", "Return"]);
    assert!(fake.wait_for("surface.open", t, Duration::from_secs(10), |p| p["id"] == "main").is_some());
    std::thread::sleep(Duration::from_millis(1200));
    shots.push(shot(d, &dir, "02-plugin-page"));
    key(d, &["Down", "Right", "Return"]);
    std::thread::sleep(Duration::from_millis(1200));
    shots.push(shot(d, &dir, "03-media-panel"));
    std::thread::sleep(Duration::from_millis(1000));
    let (rss, _) = proc_stats(proc.0.id());
    let cpu = cpu_percent(proc.0.id(), 5.0);
    let report = json!({"screen": "1920x1200", "build": if cfg!(debug_assertions) { "debug" } else { "release" }, "rssKiB": {"shownIdle": rss}, "cpuPercentOfOneCore": {"shownIdle5s": cpu}, "screenshots": shots.iter().map(|p| p.display().to_string()).collect::<Vec<_>>()});
    std::fs::write(dir.join("measurements.json"), serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    eprintln!("{report:#}");
    // A pre-started hidden overlay never shows a full-width window before it is asked to.
    drop(proc);
    let home2 = home_dir();
    let fake2 = FakeHostd::start(home2.path());
    let _proc2 =
        start_overlay(d, home2.path(), &["--mode", "overlay", "--start-hidden"], &dir.join("overlay-hidden.log"));
    assert!(wait_until(Duration::from_secs(30), || fake2.hellos().iter().any(|c| c == "overlay")));
    std::thread::sleep(Duration::from_millis(1500));
    let w = overlay_window(d).expect("window exists");
    assert!(!w.viewable && w.input_focus == Some(0), "{w:?}");
    fake2.push("overlay.visibility", json!({"shown": true}));
    assert!(
        wait_until(Duration::from_secs(10), || overlay_window(d)
            .is_some_and(|w| w.viewable && w.input_focus == Some(1) && w.width == 1920 && w.height == 1200)),
        "shown at full size on request: {:?}",
        overlay_window(d)
    );
}

#[test]
fn home_mode_ignores_shortcut_arguments_and_runs_the_tester() {
    if !tools_present() {
        return;
    }
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let x = Xvfb::start(1280, 800);
    let d = &x.display;
    let home = home_dir();
    let fake = FakeHostd::start(home.path());
    let dir = out_dir("home");
    let _proc =
        start_overlay(d, home.path(), &["--mode", "home", "--bathys-shortcut=home", "--tester"], &dir.join("home.log"));
    assert!(wait_until(Duration::from_secs(30), || fake.hellos().iter().any(|c| c == "home")));
    let hello = fake.ops("hello").into_iter().next().unwrap();
    assert_eq!(hello.p["client"], "home");
    assert!(hello.p.get("homeAppid").is_none(), "no Steam here, so no shortcut appid");
    // No window manager: give the window the keyboard (gamescope does this in Game Mode), once
    // it is mapped (focusing an unmapped window is an X error).
    let focused = wait_until(Duration::from_secs(15), || {
        Command::new("xdotool")
            .env("DISPLAY", d)
            .args(["search", "--onlyvisible", "--name", "^Bathysphere$", "windowfocus", "--sync"])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    });
    assert!(focused, "could not focus the Home window");
    std::thread::sleep(Duration::from_millis(800));
    let mut shots = vec![shot(d, &dir, "01-tester")];
    // To the content, then down to "Run the checks".
    key(d, &["Right"]);
    let t = Instant::now();
    for _ in 0..14 {
        key(d, &["Down"]);
    }
    key(d, &["Return"]);
    assert!(
        fake.wait_for("doctor.run", t, Duration::from_secs(5), |p| p["consent"]["l2"] == json!(false)).is_some(),
        "doctor.run"
    );
    assert!(
        fake.wait_for("doctor.status", t, Duration::from_secs(5), |p| p["runId"] == "r1").is_some(),
        "doctor.status polled"
    );
    std::thread::sleep(Duration::from_millis(1200));
    shots.push(shot(d, &dir, "02-tester-step"));
    let log = std::fs::read_to_string(dir.join("home.log")).unwrap_or_default();
    assert!(log.contains("ignoring arguments: [\"--bathys-shortcut=home\"]"), "{log}");
    eprintln!("{shots:?}");
}

/// The Key test screen of Home `--tester` (§8.3, D-KEY-TEST-APP) in the real binary: it reads the
/// window's X11 key events next to winit's, so keys egui has no name for (`XF86Launch9`, the
/// chord's key, and the modifiers) are listed by keysym, presses and releases; Escape (B) still
/// leaves the screen.
#[test]
fn home_key_test_screen_lists_x11_keysyms() {
    if !tools_present() {
        return;
    }
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let x = Xvfb::start(1280, 800);
    let d = &x.display;
    let home = home_dir();
    let fake = FakeHostd::start(home.path());
    let dir = out_dir("keytest");
    let log = dir.join("home.log");
    let _proc = start_overlay_logging(
        d,
        home.path(),
        &["--mode", "home", "--tester"],
        &log,
        "info,bathys_overlay::app=debug,bathys_overlay::keytest=debug",
    );
    assert!(wait_until(Duration::from_secs(30), || fake.hellos().iter().any(|c| c == "home")));
    let focused = wait_until(Duration::from_secs(15), || {
        Command::new("xdotool")
            .env("DISPLAY", d)
            .args(["search", "--onlyvisible", "--name", "^Bathysphere$", "windowfocus", "--sync"])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    });
    assert!(focused, "could not focus the Home window");
    std::thread::sleep(Duration::from_millis(800));
    let text = || std::fs::read_to_string(&log).unwrap_or_default();
    key(d, &["Right"]);
    assert!(press_until(d, &log, "Right", "tester:keytest", 4), "to Key test: {}", last_focus(&log));
    key(d, &["Return"]);
    assert!(
        wait_until(Duration::from_secs(10), || text().contains("reading this window's X11 key events")),
        "the X11 listener started: {}",
        text()
    );
    // xdotool maps a spare keycode for a keysym the keymap lacks (MappingNotify).
    key(d, &["F13", "ctrl+shift+XF86Launch9"]);
    for want in
        ["Key press F13", "Key release F13", "Key press Control_L", "Key press XF86Launch9", "Key release XF86Launch9"]
    {
        assert!(wait_until(Duration::from_secs(5), || text().contains(want)), "{want}: {}", text());
    }
    std::thread::sleep(Duration::from_millis(600));
    // Each key once down and once up: Xvfb sends a KeyRelease and KeyPress pair for an XTest
    // key's first press, which is not a release.
    let t = text();
    for k in ["F13", "Control_L", "Shift_L", "XF86Launch9"] {
        for what in ["press", "release"] {
            let line = format!("key test: Key {what} {k}\n");
            assert_eq!(t.matches(&line).count(), 1, "{line:?}: {t}");
        }
    }
    let shots = vec![shot(d, &dir, "01-key-test")];
    key(d, &["Escape"]);
    assert!(
        wait_until(Duration::from_secs(5), || last_focus(&log) == "tester:keytest"),
        "B leaves the Key test screen: {}",
        last_focus(&log)
    );
    eprintln!("{shots:?}");
}

/// 100 show/hide cycles (B at the root and hostd's `overlay.visibility`, alternately): after each
/// step the window is mapped at full root size with STEAM_OVERLAY=1 and STEAM_INPUT_FOCUS=1, or
/// unmapped with STEAM_INPUT_FOCUS=0. RSS is sampled through the cycles and through 400 tree
/// pushes to an open panel (memory over time). Then hostd dies while the overlay is shown: the
/// overlay must give the input back at once (unmapped, STEAM_INPUT_FOCUS=0) and exit, so a
/// restarted hostd never finds a second overlay next to its own.
#[test]
fn overlay_100_show_hide_cycles_memory_and_hostd_crash_while_shown() {
    if !tools_present() {
        return;
    }
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let x = Xvfb::start(1280, 800);
    let d = &x.display;
    let home = home_dir();
    let fake = FakeHostd::start(home.path());
    let dir = out_dir("stress");
    let mut proc = start_overlay(d, home.path(), &["--mode", "overlay"], &dir.join("overlay.log"));
    let pid = proc.0.id();
    assert!(wait_until(Duration::from_secs(30), || fake.hellos().iter().any(|c| c == "overlay")));
    let shown = |w: &WinState| {
        w.viewable
            && w.input_focus == Some(1)
            && w.steam_overlay == Some(1)
            && (w.x, w.y, w.width, w.height) == (0, 0, w.root_width, w.root_height)
    };
    let hidden = |w: &WinState| !w.viewable && w.input_focus == Some(0) && w.steam_overlay == Some(1);
    assert!(wait_until(Duration::from_secs(15), || overlay_window(d).is_some_and(|w| shown(&w))));
    std::thread::sleep(Duration::from_millis(1500));
    let window = overlay_window(d).unwrap().window;
    let mut rss: Vec<(String, u64)> = vec![("start".into(), proc_stats(pid).0)];
    let t0 = Instant::now();
    for i in 0..100 {
        let t = Instant::now();
        if i % 2 == 0 {
            key(d, &["Escape"]);
            assert!(fake.wait_for("overlay.hide", t, Duration::from_secs(5), |_| true).is_some(), "cycle {i}: B");
        } else {
            fake.push("overlay.visibility", json!({"shown": false}));
        }
        assert!(
            wait_until(Duration::from_secs(5), || overlay_window(d).is_some_and(|w| hidden(&w))),
            "cycle {i}: not hidden: {:?}",
            overlay_window(d)
        );
        fake.push("overlay.visibility", json!({"shown": true}));
        assert!(
            wait_until(Duration::from_secs(5), || overlay_window(d).is_some_and(|w| shown(&w))),
            "cycle {i}: not shown: {:?}",
            overlay_window(d)
        );
        assert_eq!(overlay_window(d).unwrap().window, window, "cycle {i}: one window, never recreated");
        if i % 10 == 9 {
            rss.push((format!("after {} cycles", i + 1), proc_stats(pid).0));
        }
    }
    let cycles_s = t0.elapsed().as_secs_f64();
    let xp = xprop(d, window);
    assert!(xp.contains("STEAM_OVERLAY(CARDINAL) = 1") && xp.contains("STEAM_INPUT_FOCUS(CARDINAL) = 1"), "{xp}");
    let mut shots = vec![shot(d, &dir, "01-after-100-cycles")];

    // Memory over time on a busy panel: open it and push 400 trees (counter changes each time).
    let t = Instant::now();
    key(d, &["Right", "Return"]);
    assert!(fake.wait_for("surface.open", t, Duration::from_secs(10), |p| p["id"] == "main").is_some());
    std::thread::sleep(Duration::from_millis(1500));
    let inst = fake.ops("surface.open").len() as u64;
    rss.push(("panel open".into(), proc_stats(pid).0));
    for n in 0..400u64 {
        fake.push(
            "surface.tree",
            json!({"plugin": fake_hostd::DEMO, "surface": "panel", "id": "main", "inst": inst,
                   "tree": fake_hostd::main_tree(n, n % 2 == 0, (n % 11) as f64, "a", "all", "one")}),
        );
        std::thread::sleep(Duration::from_millis(25));
        if n % 100 == 99 {
            rss.push((format!("after {} trees", n + 1), proc_stats(pid).0));
        }
    }
    std::thread::sleep(Duration::from_millis(800));
    shots.push(shot(d, &dir, "02-after-400-trees"));
    let log = std::fs::read_to_string(dir.join("overlay.log")).unwrap_or_default();
    assert!(!log.contains("invalid tree"), "every pushed tree drew: {log}");

    // hostd dies while the overlay is shown.
    assert!(overlay_window(d).is_some_and(|w| shown(&w)));
    let t_kill = Instant::now();
    fake.kill();
    assert!(
        wait_until(Duration::from_secs(3), || overlay_window(d).is_none_or(|w| hidden(&w))),
        "the input goes back at once: {:?}",
        overlay_window(d)
    );
    let hidden_after = t_kill.elapsed();
    let exited = wait_until(Duration::from_secs(10), || proc.0.try_wait().ok().flatten().is_some());
    let status = proc.0.try_wait().ok().flatten();
    assert!(exited, "the overlay outlived its hostd");
    assert!(status.is_some_and(|s| s.success()), "clean exit: {status:?}");
    assert!(overlay_window(d).is_none(), "its window is gone");
    shots.push(shot(d, &dir, "03-after-hostd-crash"));
    let log = std::fs::read_to_string(dir.join("overlay.log")).unwrap_or_default();
    assert!(!log.contains("panicked"), "{log}");
    assert!(log.contains("hostd is gone"), "{log}");

    // The restarted hostd starts its own overlay, which is the only one.
    let fake2 = FakeHostd::start(home.path());
    let _proc2 = start_overlay(d, home.path(), &["--mode", "overlay"], &dir.join("overlay2.log"));
    assert!(wait_until(Duration::from_secs(30), || fake2.hellos().iter().any(|c| c == "overlay")));
    assert!(wait_until(Duration::from_secs(15), || overlay_window(d).is_some_and(|w| shown(&w))));
    std::thread::sleep(Duration::from_millis(800));
    shots.push(shot(d, &dir, "04-new-overlay"));

    let first = rss[0].1;
    let after_cycles = rss.iter().find(|r| r.0 == "after 100 cycles").unwrap().1;
    let panel_open = rss.iter().find(|r| r.0 == "panel open").unwrap().1;
    let after_trees = rss.last().unwrap().1;
    let report = json!({
        "build": if cfg!(debug_assertions) { "debug" } else { "release" },
        "cycles": 100,
        "cyclesSeconds": cycles_s,
        "rssKiB": rss.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
        "hiddenAfterKillMs": hidden_after.as_millis() as u64,
        "screenshots": shots.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
    });
    std::fs::write(dir.join("measurements.json"), serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    eprintln!("{report:#}");
    // No growth that scales with the number of cycles or trees: the decoded-texture cache is
    // bounded (96 MiB), so a leak shows as growth well past it.
    let samples: Vec<u64> =
        rss.iter().filter(|r| r.0.starts_with("after") && r.0.ends_with("cycles")).map(|r| r.1).collect();
    assert!(after_cycles < first + 48 * 1024, "show/hide cycles grew RSS from {first} to {after_cycles} KiB");
    assert!(
        samples.windows(2).skip(2).all(|w| w[1] < w[0] + 8 * 1024),
        "RSS keeps growing over the cycles: {samples:?}"
    );
    assert!(after_trees < panel_open + 48 * 1024, "tree pushes grew RSS from {panel_open} to {after_trees} KiB");
}

/// The last focus change the overlay logged (`focus -> <key>`, debug level).
fn last_focus(log: &Path) -> String {
    let t = std::fs::read_to_string(log).unwrap_or_default();
    let mut clean = String::with_capacity(t.len());
    let mut it = t.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' {
            for c2 in it.by_ref() {
                if c2.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            clean.push(c);
        }
    }
    clean.lines().rev().find_map(|l| l.split("focus -> ").nth(1)).map(|s| s.trim().to_owned()).unwrap_or_default()
}

/// Press `key_name` until the focused key contains `want` (at most `max` presses).
fn press_until(d: &str, log: &Path, key_name: &str, want: &str, max: usize) -> bool {
    for _ in 0..max {
        if last_focus(log).contains(want) {
            return true;
        }
        key(d, &[key_name]);
    }
    last_focus(log).contains(want)
}

/// Every section, plugin-page tab and host layer, screenshotted at both target screens (SPEC
/// §8.3: Deck 1280x800, OXP3 1920x1200), for a person to look at; plus Home without hostd. The
/// consent prompts include one written to deceive ([`fake_hostd::consent_request_hostile`]).
#[test]
fn screenshot_tour_of_every_screen_at_both_sizes() {
    if !tools_present() {
        return;
    }
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = Vec::new();
    for (w, h, scale) in [(1280u32, 800u32, 1.0f32), (1920, 1200, 1.5)] {
        let x = Xvfb::start(w, h);
        let d = &x.display;
        let home = home_dir();
        let fake = FakeHostd::start(home.path());
        let dir = out_dir(&format!("tour-{w}x{h}"));
        let log = dir.join("overlay.log");
        let logf = std::fs::File::create(&log).unwrap();
        let _proc = Proc(
            Command::new(BIN)
                .args(["--mode", "overlay", "--tester"])
                .env("DISPLAY", d)
                .env("BATHYS_HOME", home.path())
                .env("RUST_LOG", "info,bathys_overlay::app=debug")
                .env_remove("WAYLAND_DISPLAY")
                .stdout(Stdio::null())
                .stderr(logf)
                .spawn()
                .unwrap(),
        );
        assert!(wait_until(Duration::from_secs(30), || fake.hellos().iter().any(|c| c == "overlay")));
        assert!(wait_until(Duration::from_secs(15), || overlay_window(d).is_some_and(|w| w.viewable)));
        std::thread::sleep(Duration::from_millis(1200));
        let mut shots = Vec::new();
        let mut snap = |name: &str| {
            std::thread::sleep(Duration::from_millis(700));
            shots.push(shot(d, &dir, name));
        };
        let rail = |i: i32| ((110.0 * scale) as i32, ((74.0 + 60.0 * i as f32 + 26.0) * scale) as i32);
        let sections = ["plugins", "store", "updates", "settings", "hardware", "health", "tester"];
        for (i, name) in sections.iter().enumerate() {
            let (cx, cy) = rail(i as i32);
            click(d, cx, cy);
            snap(&format!("{:02}-section-{name}", i + 1));
            if ["settings", "health", "tester"].contains(name) {
                key(d, &["Right"]);
                for _ in 0..30 {
                    key(d, &["Down"]);
                }
                snap(&format!("{:02}-section-{name}-bottom", i + 1));
            }
        }
        // The plugin page and its tabs.
        let (cx, cy) = rail(0);
        click(d, cx, cy);
        std::thread::sleep(Duration::from_millis(500));
        key(d, &["Right", "Return"]);
        snap("20-plugin-panels");
        assert!(press_until(d, &log, "Down", "k:rt", 60), "to the rich text: {}", last_focus(&log));
        snap("21-plugin-panels-bottom");
        assert!(press_until(d, &log, "Up", "ptabs:", 80), "back to the page tabs: {}", last_focus(&log));
        for t in 0..6 {
            key(d, &["e"]);
            snap(&format!("{:02}-plugin-tab-{}", 22 + t, t + 2));
        }
        key(d, &["e"]);
        std::thread::sleep(Duration::from_millis(600));
        // Layers above the panel.
        assert!(press_until(d, &log, "Down", "k:sel", 20), "select: {}", last_focus(&log));
        key(d, &["Return"]);
        snap("30-select-popup");
        key(d, &["Escape"]);
        assert!(press_until(d, &log, "Up", "k:inc", 20), "inc: {}", last_focus(&log));
        key(d, &["y"]);
        snap("31-details");
        key(d, &["Escape"]);
        assert!(press_until(d, &log, "Down", "k:instr", 60), "instructions: {}", last_focus(&log));
        key(d, &["Return"]);
        snap("32-run-this-yourself");
        key(d, &["Escape"]);
        assert!(press_until(d, &log, "Down", "k:img", 20), "image: {}", last_focus(&log));
        key(d, &["Return"]);
        snap("33-viewer");
        key(d, &["Escape"]);
        // hostd's dialogs.
        let dialogs = [
            (
                "34-confirm-destructive",
                json!({"kind": "confirm", "title": "Delete every note?", "body": "This removes 42 notes. It cannot be undone.", "ok": "Delete", "cancel": "Keep", "destructive": true}),
            ),
            (
                "35-openurl",
                json!({"kind": "openUrl", "title": "Open this page?", "url": "https://www.example.com/guide/very/long/path/that/keeps/going?step=2&lang=en", "domain": "example.com", "confirm": true}),
            ),
            (
                "36-hardware",
                json!({"kind": "hardware", "knob": "fan", "title": "Let Demo Notes set the fan to Quiet?", "body": "The fan returns to Auto at 90 °C, before sleep and when Demo Notes stops.", "ok": "Allow", "cancel": "Cancel"}),
            ),
            (
                "37-details",
                json!({"kind": "details", "title": "What this does", "body": "A longer explanation that wraps over several lines so the dialog has to grow with it.", "lines": ["First point", "Second point", "Third point"]}),
            ),
        ];
        for (n, (name, extra)) in dialogs.into_iter().enumerate() {
            let mut p =
                json!({"dialogId": format!("{:032x}", n + 1), "plugin": fake_hostd::DEMO, "pluginName": "Demo Notes"});
            p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            fake.push("dialog.open", p);
            snap(name);
            std::thread::sleep(Duration::from_millis(600));
            key(d, &["Escape"]);
        }
        fake.push("modal.open", json!({"plugin": fake_hostd::DEMO, "pluginName": "Demo Notes", "modalId": "m:9", "surface": "panel", "id": "main", "inst": 1, "tree": {"type": "panel", "title": "Pick a preset", "children": [{"type": "text", "text": "Presets change TDP and the fan together."}, {"type": "button", "key": "p1", "label": "Quiet", "onClick": "h:41"}, {"type": "button", "key": "p2", "label": "Balanced", "onClick": "h:42"}]}}));
        snap("38-modal");
        key(d, &["Escape"]);
        fake.push("toast", json!({"plugin": fake_hostd::DEMO, "pluginName": "Demo Notes", "title": "Saved", "body": "Your note was saved and synced to your other devices."}));
        snap("39-toast");
        // Consent prompts.
        std::thread::sleep(Duration::from_millis(2500));
        fake.push("consent.request", fake_hostd::consent_request("c-tour"));
        snap("40-consent");
        std::thread::sleep(Duration::from_millis(800));
        assert!(press_until(d, &log, "Down", ":deny", 30), "to Don't allow: {}", last_focus(&log));
        key(d, &["Right"]);
        snap("41-consent-allow-focused");
        key(d, &["Escape"]);
        fake.push("consent.request", fake_hostd::consent_request_hostile("c-evil"));
        snap("42-consent-hostile");
        std::thread::sleep(Duration::from_millis(800));
        for _ in 0..5 {
            key(d, &["Down"]);
        }
        snap("43-consent-hostile-middle");
        assert!(press_until(d, &log, "Down", ":deny", 30), "to the footer: {}", last_focus(&log));
        snap("44-consent-hostile-end");
        key(d, &["Escape"]);
        std::thread::sleep(Duration::from_millis(400));
        all.extend(shots);
        let log = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(!log.contains("panicked"), "{log}");
    }
    // Home without hostd.
    let x = Xvfb::start(1280, 800);
    let home = home_dir();
    let dir = out_dir("tour-home");
    let _p = start_overlay(&x.display, home.path(), &["--mode", "home"], &dir.join("home.log"));
    std::thread::sleep(Duration::from_millis(3500));
    all.push(shot(&x.display, &dir, "50-home-no-hostd"));
    let list: Vec<String> = all.iter().map(|p| p.display().to_string()).collect();
    std::fs::write(out_dir("tour-home").join("../tour.json"), serde_json::to_vec_pretty(&list).unwrap()).unwrap();
    eprintln!("{} screenshots", list.len());
}
