// SPDX-License-Identifier: GPL-2.0-or-later
//! `bathys-overlay --mode home|overlay` (SPEC §8.3).

use std::ffi::OsString;
use std::process::ExitCode;
use std::sync::mpsc;

use bathys_overlay::app::{App, Config};
use bathys_overlay::args::{self, Mode};
use bathys_overlay::client::{Client, ClientConfig};
use eframe::egui;

/// Set on the re-executed process after the first GL attempt failed (never read from outside).
const SOFTWARE_GL: &str = "LIBGL_ALWAYS_SOFTWARE";

fn main() -> ExitCode {
    let raw: Vec<OsString> = std::env::args_os().skip(1).collect();
    let args = args::parse(raw.clone());
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,winit=warn,eframe=warn,egui_glow=warn".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    if !args.ignored.is_empty() {
        tracing::info!("ignoring arguments: {:?}", args.ignored);
    }
    // Home reads no BATHYS_* variable except BATHYS_HOME (§8.3); the overlay is started by hostd
    // and may use the usual overrides.
    let paths = match args.mode {
        Mode::Home => bathys_proto::Paths::from_vars(|k| {
            if k.starts_with("BATHYS_") && k != "BATHYS_HOME" {
                None
            } else {
                std::env::var_os(k)
            }
        }),
        Mode::Overlay => bathys_proto::Paths::from_env(),
    };
    let paths = match paths {
        Ok(p) => p,
        Err(e) => {
            eprintln!("bathys-overlay: {e}");
            return ExitCode::from(2);
        }
    };
    let home_dir = std::env::var_os("HOME").map(std::path::PathBuf::from).filter(|p| p.is_absolute());
    let home_appid = match (args.mode, &home_dir) {
        (Mode::Home, Some(h)) => bathys_overlay::home::detect_home_appid(h),
        _ => None,
    };
    let root = bathys_overlay::window::root_size(None);
    tracing::info!("mode {:?}, root {:?}, socket {}", args.mode, root, paths.socket_path().display());
    let (w, h) = root.map_or((1280.0, 800.0), |(w, h)| (f32::from(w), f32::from(h)));
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(match args.mode {
            Mode::Home => "Bathysphere",
            Mode::Overlay => "Bathysphere overlay",
        })
        .with_app_id("bathysphere")
        .with_decorations(false)
        .with_position(egui::pos2(0.0, 0.0));
    viewport = match args.mode {
        // Full root width while shown (§8.3). A pre-started hidden overlay starts tiny so the
        // single map eframe does after its first frame cannot qualify as gamescope's overlay.
        Mode::Overlay if args.start_hidden => viewport.with_inner_size([1.0, 1.0]),
        Mode::Overlay => viewport.with_inner_size([w, h]),
        Mode::Home => viewport.with_inner_size([w, h]).with_fullscreen(true),
    };
    let opts = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        vsync: true,
        persist_window: false,
        ..Default::default()
    };
    let cfg = Config { args: args.clone(), paths: paths.clone(), home_dir, home_appid };
    let kind = match args.mode {
        Mode::Home => bathys_proto::api::ClientKind::Home,
        Mode::Overlay => bathys_proto::api::ClientKind::Overlay,
    };
    let result = eframe::run_native(
        "bathysphere",
        opts,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            let (tx, rx) = mpsc::channel();
            let wake_ctx = ctx.clone();
            let client = Client::start(
                ClientConfig {
                    socket: paths.socket_path(),
                    kind,
                    version: bathys_overlay::VERSION.to_owned(),
                    home_appid: home_appid.and_then(|a| (a != 0).then_some(bathys_proto::rpc::AppId(a))),
                },
                tx,
                move || wake_ctx.request_repaint(),
            );
            let (ptx, prx) = mpsc::channel();
            let mut app = App::new(cfg, Some(client), Some(rx), Some(prx));
            let pad_ctx = ctx.clone();
            let _ = bathys_overlay::input::spawn_gamepad_thread(ptx, app.key_test_sender(), move || {
                pad_ctx.request_repaint()
            });
            app.set_root_size(root);
            app.setup(&ctx);
            Ok(Box::new(app))
        }),
    );
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("bathys-overlay: cannot open the window: {e}");
            // Software GL fallback (§8.3): Mesa's llvmpipe needs no GPU driver. Re-run once.
            if std::env::var_os(SOFTWARE_GL).is_none() {
                use std::os::unix::process::CommandExt as _;
                eprintln!("bathys-overlay: retrying with software rendering");
                let exe = std::env::current_exe().unwrap_or_else(|_| "bathys-overlay".into());
                let err = std::process::Command::new(exe).args(raw).env(SOFTWARE_GL, "1").exec();
                eprintln!("bathys-overlay: {err}");
            }
            ExitCode::from(1)
        }
    }
}
