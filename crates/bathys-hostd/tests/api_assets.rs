// SPDX-License-Identifier: GPL-2.0-or-later
//! M4: static paths over the unix socket (§8.1 "Static (both sockets)"): the web UI files, and
//! `/plugin-assets/` with the media worker re-encoding package images (raster assets under
//! `assets/` only, the §8.1 asset headers, the icon of a pending consent's package).

mod api_support;
mod harness;

use std::path::PathBuf;

use serde_json::json;
use tokio::net::UnixStream;

use api_support::{get_over, HttpResponse};
use bathys_hostd::broker::media::{tiny_png, MediaSettings};
use bathys_hostd::broker::ImageWant;
use bathys_hostd::types::ClientKind;
use harness::{manifest, profile_dir, Harness, HarnessBuilder};

async fn unix_get(h: &Harness, path: &str) -> HttpResponse {
    let s = UnixStream::connect(h.paths.socket_path()).await.expect("connect");
    get_over(s, path, &[("Host", "localhost")]).await
}

/// The media worker built in this target directory, if it can run here.
fn media_settings() -> Option<MediaSettings> {
    let exec = std::env::var_os("BATHYS_TEST_SANDBOX")
        .map(PathBuf::from)
        .unwrap_or_else(|| profile_dir().join("bathys-sandbox"));
    let wasm = std::env::var_os("BATHYS_TEST_MEDIA_WASM")
        .map(PathBuf::from)
        .unwrap_or_else(|| profile_dir().parent().unwrap().join("wasm32-wasip1/release/bathys-media.wasm"));
    if !exec.is_file() || !wasm.is_file() {
        assert!(!harness::sandbox_required(), "media worker not built and BATHYS_TEST_REQUIRE_SANDBOX=1");
        eprintln!("SKIP: media worker not built (cargo build -p bathys-sandbox; cargo build -p bathys-media --target wasm32-wasip1 --release)");
        return None;
    }
    Some(MediaSettings {
        enabled: true,
        exec,
        media_wasm: wasm,
        bwrap: bathys_sandbox::probe::find_in_path("bwrap"),
        cgroup_scope: false,
    })
}

#[tokio::test]
async fn web_ui_over_the_unix_socket_needs_no_token() {
    let h = Harness::start().await;
    let web = h.paths.web_dir();
    std::fs::create_dir_all(web.join("app")).unwrap();
    std::fs::write(web.join("index.html"), b"<!doctype html>").unwrap();
    let r = unix_get(&h, "/").await;
    assert_eq!(r.status, 200);
    assert!(r.header("content-security-policy").unwrap().starts_with("default-src 'none'"));
    assert!(r.header("set-cookie").is_none(), "cookies are for TCP clients");
    assert!(r.header("cross-origin-resource-policy").is_none(), "CORP is a TCP header");
    assert_eq!(unix_get(&h, "/app/none.js").await.status, 404);
    assert_eq!(unix_get(&h, "/elsewhere").await.status, 404);
    // Assets of plugins that are not installed, and non-raster or non-asset paths, are 404.
    let id = h
        .install_dir(&h.write_plugin(
            "assets",
            &manifest("io.example.assets.one", json!({})),
            "export {}",
            &[("assets/notes.json", b"{}")],
        ))
        .await;
    for p in [
        "/plugin-assets/io.example.assets.none/assets/a.png".to_owned(),
        format!("/plugin-assets/{id}/assets/notes.json"),
        format!("/plugin-assets/{id}/main.js"),
        format!("/plugin-assets/{id}/manifest.json"),
        format!("/plugin-assets/{id}/assets/../manifest.json"),
        format!("/media/{id}"),
        format!("/media/{id}?u=https%3A%2F%2Fnot.delivered.example%2Fa.png"),
    ] {
        assert_eq!(unix_get(&h, &p).await.status, 404, "{p}");
    }
    h.shutdown().await;
}

#[tokio::test]
async fn plugin_assets_are_reencoded_with_the_asset_headers() {
    let Some(media) = media_settings() else { return };
    let h = HarnessBuilder::new().configure(move |c| c.broker.media = media).start().await;
    let png = tiny_png(8, 8, [10, 200, 30, 255]);
    // Check the worker runs on this machine at all (it refuses without bwrap or Landlock).
    if let Err(e) = h.ctx().svc().media.reencode(png.clone(), ImageWant::Auto).await {
        assert!(
            !harness::sandbox_required(),
            "the media worker cannot run here ({e}) and BATHYS_TEST_REQUIRE_SANDBOX=1"
        );
        eprintln!("SKIP: the media worker cannot run here: {e}");
        return;
    }
    let m = manifest("io.example.assets.img", json!({"icon": "assets/icon.png"}));
    let dir = h.write_plugin("img", &m, "export {}", &[("assets/icon.png", &png)]);
    let id = h.install_dir(&dir).await;
    let r = unix_get(&h, &format!("/plugin-assets/{id}/assets/icon.png")).await;
    assert_eq!(r.status, 200, "{r:?}");
    assert!(matches!(r.header("content-type"), Some("image/png") | Some("image/webp")));
    assert_eq!(r.header("content-security-policy"), Some("sandbox; default-src 'none'"));
    assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
    assert!(!r.body.is_empty());

    // A pending consent's icon is served from the staged package.
    let mut home = h.connect(ClientKind::Home).await;
    home.request("settings.set", json!({"key": "developerMode", "value": true})).await.unwrap();
    let m2 = manifest("io.example.assets.staged", json!({"icon": "assets/icon.png"}));
    let dir2 = h.write_plugin("staged", &m2, "export {}", &[("assets/icon.png", &png)]);
    let v = home.request("install.start", json!({"source": "file", "path": dir2})).await.unwrap();
    let icon = v["plugin"]["icon"].as_str().unwrap().to_owned();
    let r = unix_get(&h, &icon).await;
    assert_eq!(r.status, 200, "{icon}: {r:?}");
    assert_eq!(r.header("content-security-policy"), Some("sandbox; default-src 'none'"));
    // A wrong consent id is 404; answered requests stop serving.
    assert_eq!(unix_get(&h, &icon.replace("consent=", "consent=0")).await.status, 404);
    home.request("consent.answer", json!({"consentId": v["consentId"], "accept": false})).await.unwrap();
    assert_eq!(unix_get(&h, &icon).await.status, 404);
    h.shutdown().await;
}
