// SPDX-License-Identifier: GPL-2.0-or-later
//! The action-binding client and the control-protocol looks against a mock gamescope
//! Wayland server built with wayland-server from the same protocol XMLs. The mock records
//! every request (decoding the keysym arrays and reading the LUT fds) and can emit
//! `triggered` events, so request encoding and event delivery are checked end to end.

mod common;

use std::collections::HashMap;
use std::io::Read;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use bathys_system::gamescope::action_binding::{ActionBindingClient, BindFlags, TriggerEvent};
use bathys_system::gamescope::keysym::{decode_trigger, Keysym, Modifiers};
use bathys_system::gamescope::looks::{
    identity_cube, GamescopeLooks, Look, LookControl, LookMethod,
};
use bathys_system::gamescope::session::{GamescopeSession, SessionSource};
use bathys_system::gamescope::version::{
    arm_flag, no_block_decision, NoBlockDecision, NoBlockSemantics,
};
use bathys_system::gamescope::wayland::{probe_wayland, FEATURE_LOOK};
use bathys_system::gamescope::x11::GamescopeX11;
use wayland_server::backend::ClientData;
use wayland_server::{
    Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
};

#[allow(unused_imports)]
mod srv {
    pub mod action_binding {
        use wayland_server;
        use wayland_server::protocol::*;
        pub mod __interfaces {
            use wayland_server::backend as wayland_backend;
            use wayland_server::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!("protocol/gamescope-action-binding.xml");
        }
        use self::__interfaces::*;
        wayland_scanner::generate_server_code!("protocol/gamescope-action-binding.xml");
    }
    pub mod control {
        use wayland_server;
        use wayland_server::protocol::*;
        pub mod __interfaces {
            use wayland_server::backend as wayland_backend;
            use wayland_server::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!("protocol/gamescope-control.xml");
        }
        use self::__interfaces::*;
        wayland_scanner::generate_server_code!("protocol/gamescope-control.xml");
    }
}

use srv::action_binding::gamescope_action_binding::{
    self as ab, GamescopeActionBinding as SrvBinding,
};
use srv::action_binding::gamescope_action_binding_manager::{
    self as abm, GamescopeActionBindingManager as SrvManager,
};
use srv::control::gamescope_control::{self as gc, GamescopeControl as SrvControl};

#[derive(Default)]
struct Recorded {
    log: Vec<String>,
    triggers: HashMap<usize, Vec<Vec<Keysym>>>,
    bindings: Vec<SrvBinding>,
    looks: Vec<(String, String)>,
}

struct ServerState {
    rec: Arc<Mutex<Recorded>>,
    look_feature: bool,
}

struct Cfg {
    action_binding: bool,
    control_version: Option<u32>,
    look_feature: bool,
}

enum Cmd {
    Trigger {
        binding: usize,
        sequence: u32,
        time: u64,
    },
}

struct NoData;
impl ClientData for NoData {}

/// A mock gamescope listening on `<dir>/gamescope-0`.
struct MockGamescope {
    path: PathBuf,
    rec: Arc<Mutex<Recorded>>,
    cmds: mpsc::Sender<Cmd>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    _dir: tempfile::TempDir,
}

impl MockGamescope {
    fn start(cfg: Cfg) -> MockGamescope {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gamescope-0");
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let rec: Arc<Mutex<Recorded>> = Arc::default();
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (rec2, stop2) = (rec.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            let mut display: Display<ServerState> = Display::new().unwrap();
            let dh = display.handle();
            if cfg.action_binding {
                dh.create_global::<ServerState, SrvManager, ()>(1, ());
            }
            if let Some(v) = cfg.control_version {
                dh.create_global::<ServerState, SrvControl, ()>(v, ());
            }
            let mut state = ServerState {
                rec: rec2,
                look_feature: cfg.look_feature,
            };
            while !stop2.load(Ordering::SeqCst) {
                while let Ok((stream, _)) = listener.accept() {
                    display
                        .handle()
                        .insert_client(stream, Arc::new(NoData))
                        .unwrap();
                }
                display.dispatch_clients(&mut state).unwrap();
                while let Ok(Cmd::Trigger {
                    binding,
                    sequence,
                    time,
                }) = rx.try_recv()
                {
                    let rec = state.rec.lock().unwrap();
                    rec.bindings[binding].triggered(
                        sequence,
                        time as u32,
                        (time >> 32) as u32,
                        ab::TriggerFlag::Keyboard,
                    );
                }
                display.flush_clients().unwrap();
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        MockGamescope {
            path,
            rec,
            cmds: tx,
            stop,
            thread: Some(thread),
            _dir: dir,
        }
    }

    fn log(&self) -> Vec<String> {
        self.rec.lock().unwrap().log.clone()
    }

    fn session(&self, x_display: Option<String>) -> GamescopeSession {
        GamescopeSession {
            wayland_display: self.path.to_str().unwrap().to_string(),
            x_display,
            runtime_dir: None,
            source: SessionSource::Environment,
        }
    }
}

impl Drop for MockGamescope {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl GlobalDispatch<SrvManager, ()> for ServerState {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<SrvManager>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<SrvManager, ()> for ServerState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &SrvManager,
        request: abm::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let mut rec = state.rec.lock().unwrap();
        match request {
            abm::Request::CreateActionBinding { callback } => {
                let idx = rec.bindings.len();
                let b = data_init.init(callback, idx);
                rec.bindings.push(b);
                rec.log.push(format!("create {idx}"));
            }
            abm::Request::Destroy => rec.log.push("manager destroy".into()),
        }
    }
}

impl Dispatch<SrvBinding, usize> for ServerState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &SrvBinding,
        request: ab::Request,
        idx: &usize,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let mut rec = state.rec.lock().unwrap();
        let idx = *idx;
        match request {
            ab::Request::SetDescription { description } => {
                rec.log.push(format!("{idx} description {description}"))
            }
            ab::Request::AddKeyboardTrigger { keysyms } => {
                let keys = decode_trigger(&keysyms);
                rec.log.push(format!(
                    "{idx} trigger {}",
                    keys.iter()
                        .map(|k| k.to_string())
                        .collect::<Vec<_>>()
                        .join("+")
                ));
                rec.triggers.entry(idx).or_default().push(keys);
            }
            ab::Request::ClearTriggers => rec.log.push(format!("{idx} clear")),
            ab::Request::Arm { arm_flags } => {
                let bits = match arm_flags {
                    WEnum::Value(f) => f.bits(),
                    WEnum::Unknown(v) => v,
                };
                rec.log.push(format!("{idx} arm {bits:#x}"));
            }
            ab::Request::Disarm => rec.log.push(format!("{idx} disarm")),
            ab::Request::Destroy => rec.log.push(format!("{idx} destroy")),
        }
    }
}

impl GlobalDispatch<SrvControl, ()> for ServerState {
    fn bind(
        state: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<SrvControl>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let c = data_init.init(resource, ());
        // What gamescope's gamescope_control_bind announces (wlserver.cpp).
        for f in [1u32, 2, 3, 4, 5] {
            c.feature_support(f, 1, 0);
        }
        if state.look_feature {
            c.feature_support(FEATURE_LOOK, 1, 0);
        }
        c.feature_support(7, 1, 0);
        c.feature_support(0, 0, 0);
    }
}

impl Dispatch<SrvControl, ()> for ServerState {
    fn request(
        state: &mut Self,
        _: &Client,
        r: &SrvControl,
        request: gc::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let mut rec = state.rec.lock().unwrap();
        match request {
            gc::Request::SetLook {
                lut3d_g22,
                lut3d_pq,
                flags,
            } => {
                let read = |fd: std::os::fd::OwnedFd| {
                    let mut s = String::new();
                    std::fs::File::from(fd).read_to_string(&mut s).unwrap();
                    s
                };
                let flags = match flags {
                    WEnum::Value(f) => f.bits(),
                    WEnum::Unknown(v) => v,
                };
                rec.log
                    .push(format!("set_look v{} flags {flags}", r.version()));
                let looks = (read(lut3d_g22), read(lut3d_pq));
                rec.looks.push(looks);
            }
            gc::Request::UnsetLook => rec.log.push("unset_look".into()),
            gc::Request::Destroy => rec.log.push("control destroy".into()),
            other => rec.log.push(format!("control {other:?}")),
        }
    }
}

fn inverted() -> NoBlockDecision {
    no_block_decision(None, Some(7))
}

async fn eventually(mock: &MockGamescope, pred: impl Fn(&[String]) -> bool) {
    for _ in 0..500 {
        if pred(&mock.log()) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("condition not met; log: {:#?}", mock.log());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bind_encodes_requests_and_streams_triggers() {
    let mock = MockGamescope::start(Cfg {
        action_binding: true,
        control_version: Some(7),
        look_feature: true,
    });

    let probe = probe_wayland(&mock.path, Duration::from_secs(3))
        .await
        .unwrap();
    assert_eq!(probe.action_binding, Some(1));
    assert_eq!(probe.control, Some(7));
    assert!(probe.supports_control_looks());
    assert_eq!(probe.control_features.len(), 7);

    let client = ActionBindingClient::connect(&mock.path, inverted())
        .await
        .unwrap();
    assert!(client.is_connected());

    // SPEC §8.4 default chord, swallowed: Inverted semantics -> arm(NO_BLOCK).
    let mut chord = client
        .bind(
            &[Keysym::XF86_LAUNCH9],
            Modifiers::CTRL | Modifiers::SHIFT,
            BindFlags::BLOCK,
        )
        .unwrap();
    assert!(chord.blocks());
    assert_eq!(chord.arm_flags(), arm_flag::NO_BLOCK);
    // A pass-through one-shot binding.
    let mut f16 = client
        .bind_described(
            &[Keysym::F16],
            Modifiers::empty(),
            BindFlags::ONE_SHOT,
            "test f16",
        )
        .unwrap();
    assert_eq!(f16.arm_flags(), arm_flag::ONE_SHOT);
    client.sync().await.unwrap();

    // The probe's own connection bound and destroyed gamescope_control first.
    let log = mock.log();
    let log = log[log.iter().position(|l| l == "create 0").unwrap()..].to_vec();
    assert_eq!(log[1], "0 description Bathysphere");
    assert_eq!(log.iter().filter(|l| l.starts_with("0 trigger")).count(), 4);
    assert!(log.contains(&"0 arm 0x2".to_string()), "{log:#?}");
    assert!(log.contains(&"1 description test f16".to_string()));
    assert!(log.contains(&"1 trigger F16".to_string()));
    assert!(log.contains(&"1 arm 0x1".to_string()));
    // Requests arrive in order: description, triggers, then arm.
    let arm_pos = log.iter().position(|l| l == "0 arm 0x2").unwrap();
    assert!(log.iter().position(|l| l.starts_with("0 trigger")).unwrap() < arm_pos);

    // The decoded keysym sets are exactly the four left/right combinations.
    {
        let rec = mock.rec.lock().unwrap();
        let mut sets = rec.triggers[&0].clone();
        for s in &mut sets {
            s.sort();
        }
        sets.sort();
        let mut want: Vec<Vec<Keysym>> = [
            [Keysym::CONTROL_L, Keysym::SHIFT_L],
            [Keysym::CONTROL_L, Keysym::SHIFT_R],
            [Keysym::CONTROL_R, Keysym::SHIFT_L],
            [Keysym::CONTROL_R, Keysym::SHIFT_R],
        ]
        .iter()
        .map(|m| {
            let mut v = vec![m[0], m[1], Keysym::XF86_LAUNCH9];
            v.sort();
            v
        })
        .collect();
        want.sort();
        assert_eq!(sets, want);
    }

    // gamescope fires binding 0: the event reaches that stream only.
    mock.cmds
        .send(Cmd::Trigger {
            binding: 0,
            sequence: 7,
            time: 0x1_0000_0002,
        })
        .unwrap();
    let ev = tokio::time::timeout(Duration::from_secs(5), chord.next())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        ev,
        TriggerEvent {
            sequence: 7,
            time_ns: 0x1_0000_0002,
            keyboard: true
        }
    );
    assert!(tokio::time::timeout(Duration::from_millis(200), f16.next())
        .await
        .is_err());

    // Stream trait works too.
    mock.cmds
        .send(Cmd::Trigger {
            binding: 1,
            sequence: 8,
            time: 5,
        })
        .unwrap();
    use futures_util::StreamExt;
    let ev = tokio::time::timeout(Duration::from_secs(5), StreamExt::next(&mut f16))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ev.sequence, 8);

    // Re-arm after one-shot, disarm, drop.
    f16.rearm();
    f16.disarm();
    drop(f16);
    client.sync().await.unwrap();
    let log = mock.log();
    let tail: Vec<&str> = log.iter().rev().take(3).rev().map(String::as_str).collect();
    assert_eq!(tail, vec!["1 arm 0x1", "1 disarm", "1 destroy"]);

    // gamescope exits (the whole server and its sockets go away): every stream ends and
    // the client reports disconnected.
    drop(mock);
    let end = tokio::time::timeout(Duration::from_secs(5), chord.next())
        .await
        .unwrap();
    assert_eq!(end, None);
    for _ in 0..100 {
        if !client.is_connected() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!client.is_connected());
    assert!(client
        .bind(&[Keysym::F16], Modifiers::empty(), BindFlags::empty())
        .is_err());
}

#[tokio::test]
async fn both_no_block_meanings_on_the_wire() {
    let mock = MockGamescope::start(Cfg {
        action_binding: true,
        control_version: None,
        look_feature: false,
    });
    // A gamescope that follows the XML: swallowing means arm(0).
    let documented = ActionBindingClient::connect(
        &mock.path,
        NoBlockDecision::overridden(NoBlockSemantics::AsDocumented),
    )
    .await
    .unwrap();
    let a = documented
        .bind(&[Keysym::F13], Modifiers::empty(), BindFlags::BLOCK)
        .unwrap();
    let b = documented
        .bind(&[Keysym::F14], Modifiers::empty(), BindFlags::empty())
        .unwrap();
    documented.sync().await.unwrap();
    // 3.16.5-3.16.11: cannot swallow; flags as Inverted, blocks() false.
    let old = ActionBindingClient::connect(
        &mock.path,
        no_block_decision(
            Some(bathys_system::gamescope::version::GamescopeVersion::new(
                3, 16, 8,
            )),
            None,
        ),
    )
    .await
    .unwrap();
    let c = old
        .bind(&[Keysym::F15], Modifiers::empty(), BindFlags::BLOCK)
        .unwrap();
    old.sync().await.unwrap();
    assert_eq!((a.arm_flags(), a.blocks()), (0, true));
    assert_eq!((b.arm_flags(), b.blocks()), (arm_flag::NO_BLOCK, false));
    assert_eq!((c.arm_flags(), c.blocks()), (arm_flag::NO_BLOCK, false));
    let log = mock.log();
    assert!(log.contains(&"0 arm 0x0".to_string()), "{log:#?}");
    assert!(log.contains(&"1 arm 0x2".to_string()), "{log:#?}");
    assert!(log.contains(&"2 arm 0x2".to_string()), "{log:#?}");
}

#[tokio::test]
async fn missing_manager_is_unsupported() {
    let mock = MockGamescope::start(Cfg {
        action_binding: false,
        control_version: Some(4),
        look_feature: false,
    });
    let err = ActionBindingClient::connect(&mock.path, inverted())
        .await
        .unwrap_err();
    assert_eq!(err.code(), "ENOTSUP", "{err}");
    // Nothing listening at all.
    let err = ActionBindingClient::connect(Path::new("/nonexistent/gamescope-0"), inverted())
        .await
        .unwrap_err();
    assert_eq!(err.code(), "ENOTSUP", "{err}");
}

fn cube_files(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let g22 = dir.join("warm.cube");
    std::fs::write(&g22, identity_cube(3)).unwrap();
    let pq = dir.join("warm-pq.cube");
    std::fs::write(&pq, identity_cube(2)).unwrap();
    let bad = dir.join("bad.cube");
    std::fs::write(&bad, "LUT_3D_SIZE 3\n0 0 0\n").unwrap();
    (g22, pq, bad)
}

#[tokio::test]
async fn looks_through_gamescope_control() {
    let mock = MockGamescope::start(Cfg {
        action_binding: true,
        control_version: Some(7),
        look_feature: true,
    });
    let dir = tempfile::tempdir().unwrap();
    let (g22, pq, bad) = cube_files(dir.path());
    let looks = GamescopeLooks::new(mock.session(None));

    let support = looks.probe().await.unwrap();
    assert!(support.control);
    assert!(!support.root_atom);
    assert_eq!(support.preferred, Some(LookMethod::ControlProtocol));

    assert_eq!(
        looks
            .apply(&Look {
                g22: g22.clone(),
                pq: None
            })
            .await
            .unwrap(),
        LookMethod::ControlProtocol
    );
    assert_eq!(
        looks
            .apply(&Look {
                g22: g22.clone(),
                pq: Some(pq.clone())
            })
            .await
            .unwrap(),
        LookMethod::ControlProtocol
    );
    // Invalid LUTs never reach gamescope.
    let before = mock.rec.lock().unwrap().looks.len();
    assert_eq!(
        looks
            .apply(&Look {
                g22: bad.clone(),
                pq: None
            })
            .await
            .unwrap_err()
            .code(),
        "EINVAL"
    );
    assert_eq!(
        looks
            .apply(&Look {
                g22: g22.clone(),
                pq: Some(bad)
            })
            .await
            .unwrap_err()
            .code(),
        "EINVAL"
    );
    assert_eq!(
        looks
            .apply(&Look {
                g22: dir.path().join("missing.cube"),
                pq: None
            })
            .await
            .unwrap_err()
            .code(),
        "EINVAL"
    );
    assert_eq!(mock.rec.lock().unwrap().looks.len(), before);
    looks.clear().await.unwrap();

    eventually(&mock, |l| l.iter().any(|x| x == "unset_look")).await;
    let rec = mock.rec.lock().unwrap();
    // g22 only: PQ fd is /dev/null (empty) so gamescope leaves HDR alone.
    assert_eq!(rec.looks[0], (identity_cube(3), String::new()));
    assert_eq!(rec.looks[1], (identity_cube(3), identity_cube(2)));
    assert!(
        rec.log.iter().any(|l| l == "set_look v7 flags 0"),
        "{:#?}",
        rec.log
    );
    assert!(rec.log.iter().any(|l| l == "control destroy"));
}

#[tokio::test]
async fn looks_fall_back_to_root_atoms() {
    let Some(x) = common::Xvfb::start() else {
        return;
    };
    // gamescope 3.16.5-3.16.12: control v4 has no set_look.
    let mock = MockGamescope::start(Cfg {
        action_binding: true,
        control_version: Some(4),
        look_feature: false,
    });
    let dir = tempfile::tempdir().unwrap();
    let (g22, _, _) = cube_files(dir.path());
    let looks = GamescopeLooks::new(mock.session(Some(x.display.clone())));

    // Plain Xvfb is not gamescope: no method at all.
    assert_eq!(looks.probe().await.unwrap().preferred, None);
    assert_eq!(
        looks
            .apply(&Look {
                g22: g22.clone(),
                pq: None
            })
            .await
            .unwrap_err()
            .code(),
        "ENOTSUP"
    );

    // Mark the root as gamescope's (GAMESCOPE_XWAYLAND_SERVER_ID), as gamescope does.
    {
        use x11rb::connection::Connection as _;
        use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, PropMode};
        use x11rb::wrapper::ConnectionExt as _;
        let (c, screen) = x11rb::connect(Some(&x.display)).unwrap();
        let root = c.setup().roots[screen].root;
        let atom = c
            .intern_atom(false, b"GAMESCOPE_XWAYLAND_SERVER_ID")
            .unwrap()
            .reply()
            .unwrap()
            .atom;
        c.change_property32(PropMode::REPLACE, root, atom, AtomEnum::CARDINAL, &[0])
            .unwrap()
            .check()
            .unwrap();
    }
    let support = looks.probe().await.unwrap();
    assert_eq!(
        (support.control, support.root_atom, support.preferred),
        (false, true, Some(LookMethod::RootAtom))
    );

    assert_eq!(
        looks
            .apply(&Look {
                g22: g22.clone(),
                pq: None
            })
            .await
            .unwrap(),
        LookMethod::RootAtom
    );
    let gs = GamescopeX11::connect(Some(&x.display)).unwrap();
    let st = gs.root_state().unwrap();
    assert_eq!(
        st.look_g22.as_deref(),
        Some(std::fs::canonicalize(&g22).unwrap().to_str().unwrap())
    );
    assert_eq!(st.look_pq, None);
    assert!(
        mock.rec.lock().unwrap().looks.is_empty(),
        "control v4 must not get set_look"
    );

    looks.clear().await.unwrap();
    assert_eq!(gs.root_state().unwrap().look_g22, None);

    // The combined probe sees both halves.
    let p =
        bathys_system::gamescope::probe(Some(mock.session(Some(x.display.clone()))), None).await;
    assert!(p.present());
    assert!(p.action_binding());
    assert_eq!(p.no_block.semantics, NoBlockSemantics::Inverted);
    assert!(
        !p.no_block.blocking_certain,
        "control v4 spans 3.16.5..3.16.12"
    );
    assert_eq!(p.looks.preferred, Some(LookMethod::RootAtom));
}

#[tokio::test]
async fn looks_unsupported_without_gamescope() {
    let dir = tempfile::tempdir().unwrap();
    let (g22, _, _) = cube_files(dir.path());
    let session = GamescopeSession {
        wayland_display: dir.path().join("gamescope-0").to_str().unwrap().into(),
        x_display: None,
        runtime_dir: None,
        source: SessionSource::SocketScan,
    };
    let looks = GamescopeLooks::new(session);
    assert_eq!(looks.probe().await.unwrap().preferred, None);
    assert_eq!(
        looks
            .apply(&Look { g22, pq: None })
            .await
            .unwrap_err()
            .code(),
        "ENOTSUP"
    );
    assert_eq!(looks.clear().await.unwrap_err().code(), "ENOTSUP");
}
