// SPDX-License-Identifier: GPL-2.0-or-later
//! M4 with the real bathys-store (`cargo test -p bathys-hostd --test api_store`): a TUF catalog built with bathys-store's admin library and served over local
//! HTTP, and hostd's registry on top of it through the API: refresh, offered entries, catalog
//! install with consent (the icon read from the staged package), an update that needs no
//! consent, a revocation, and a local `.bpk` replacing the catalog plugin.

mod harness;

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::json;

use bathys_hostd::registry::real_store::RealStore;
use bathys_hostd::types::{ClientKind, ErrorCode, PluginId};
use bathys_proto::store::RevocationAction;
use bathys_store::admin::keys::KeyRing;
use bathys_store::admin::serve::{self, ServeHandle};
use bathys_store::admin::{AddPackage, PublishOptions, Repo};
use bathys_store::package::write;
use harness::{assert_code, HarnessBuilder};

const ID: &str = "io.github.test.storehello";

fn bpk(version: &str, permissions: &[&str]) -> Vec<u8> {
    let perms: Vec<String> = permissions.iter().map(|p| format!("\"{p}\"")).collect();
    let manifest = format!(
        r#"{{"manifestVersion":1,"id":"{ID}","name":"Store Hello","version":"{version}","description":"Says hello.","authors":["tester"],"api":"^1.1","icon":"assets/icon.png","contributes":{{"panels":[{{"id":"main","title":"Hello"}}]}},"permissions":[{}]}}"#,
        perms.join(",")
    );
    let files: BTreeMap<String, Vec<u8>> = [
        ("manifest.json", manifest.into_bytes()),
        ("main.js", b"export default function main() {}\n".to_vec()),
        ("README.md", b"# Hello\n".to_vec()),
        ("LICENSE", b"MIT\n".to_vec()),
        ("assets/icon.png", b"\x89PNG\r\n\x1a\nicon".to_vec()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    write::pack(&files).unwrap()
}

fn review_for(bpk: &[u8]) -> Vec<u8> {
    let pkg = bathys_store::Package::open(bpk).unwrap();
    serde_json::to_vec(&json!({
        "schema": "bathys-review/check@1",
        "input": {"path": "p.bpk", "kind": "bpk", "sha256": pkg.sha256(), "contentSha256": pkg.content_digest()},
        "manifest": {"id": pkg.manifest().id.as_str(), "version": pkg.manifest().version.to_string()},
        "findings": [],
        "maxSeverity": "none"
    }))
    .unwrap()
}

struct Catalog {
    _dir: tempfile::TempDir,
    repo: Repo,
    ring: KeyRing,
    _server: ServeHandle,
    url: String,
}

impl Catalog {
    async fn new() -> Catalog {
        let dir = tempfile::tempdir().unwrap();
        let (repo, keys) =
            Repo::init_software(&dir.path().join("repo"), &dir.path().join("keys"), &PublishOptions::default())
                .unwrap();
        let server = serve::spawn(repo.dir(), "127.0.0.1:0".parse().unwrap()).await.unwrap();
        let url = server.url();
        Catalog { _dir: dir, repo, ring: keys.ring, _server: server, url }
    }

    fn publish(&self, version: &str, permissions: &[&str]) {
        let b = bpk(version, permissions);
        let a = AddPackage {
            approved_by: "maintainer".into(),
            source_commit: "0123456789abcdef0123456789abcdef01234567".into(),
            report_target: "review/check.json".into(),
            rollout_percent: 100,
            date: None,
            allow_findings: false,
        };
        self.repo.add_package(&b, &review_for(&b), &a, &self.ring, &PublishOptions::default()).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catalog_install_update_revocation_and_local_package_through_the_real_store() {
    let cat = Catalog::new().await;
    cat.publish("1.0.0", &["storage"]);
    let builder = HarnessBuilder::new();
    let paths = builder.paths().clone();
    let pinned = paths.shipped_tuf_root();
    std::fs::create_dir_all(pinned.parent().unwrap()).unwrap();
    std::fs::copy(cat.repo.metadata_dir().join("1.root.json"), &pinned).unwrap();
    std::fs::create_dir_all(&paths.data_dir).unwrap();
    let store = Arc::new(RealStore::open(&paths).expect("open the installed store"));
    let h = builder.configure(move |c| c.registry.store = store).start().await;
    let mut home = h.connect(ClientKind::Home).await;
    home.request("settings.set", json!({"key": "catalogUrl", "value": cat.url})).await.unwrap();

    let c = home.request("store.catalog", json!({"refresh": true})).await.unwrap();
    assert_eq!(c["plugins"][0]["id"], json!(ID));
    assert!(c["fetchedAt"].as_u64().unwrap() > 0);
    assert_eq!(home.request("store.search", json!({"q": "hello"})).await.unwrap().as_array().unwrap().len(), 1);

    let v = home.request("install.start", json!({"source": "catalog", "id": ID})).await.unwrap();
    assert_eq!(v["source"], json!("catalog"));
    assert_eq!(v["permissions"], json!(["storage"]));
    let pid = PluginId::new(ID).unwrap();
    let cid = v["consentId"].as_str().unwrap().to_owned();
    let icon = h.ctx().svc().registry.consent_icon(&cid, &pid, "assets/icon.png").await.unwrap();
    assert_eq!(icon, b"\x89PNG\r\n\x1a\nicon");
    home.request("consent.answer", json!({"consentId": cid, "accept": true})).await.unwrap();
    let rec = h.ctx().svc().registry.get(&pid).expect("installed");
    assert_eq!(rec.ctx.version().to_string(), "1.0.0");
    assert_eq!(rec.ctx.source, bathys_proto::api::PackageSource::Catalog);
    assert!(paths.plugin_current_link(&pid).join("main.js").exists());
    assert!(h.ctx().svc().registry.runnable(&pid).is_ok());

    // An update with the same permissions installs without a prompt.
    cat.publish("1.1.0", &["storage"]);
    let ups = home.request("update.check", json!({})).await.unwrap();
    assert_eq!(ups, json!([{"id": ID, "from": "1.0.0", "to": "1.1.0", "needsConsent": false}]));
    assert_eq!(home.request("update.apply", json!({"id": ID})).await.unwrap(), json!({}));
    assert_eq!(h.ctx().svc().registry.get(&pid).unwrap().ctx.version().to_string(), "1.1.0");

    // A revocation disables it at the next refresh.
    cat.repo
        .revoke(
            &pid,
            "=1.1.0".parse().unwrap(),
            "Broken",
            RevocationAction::Disable,
            &cat.ring,
            &PublishOptions::default(),
        )
        .unwrap();
    home.request("store.catalog", json!({"refresh": true})).await.unwrap();
    let rec = h.ctx().svc().registry.get(&pid).unwrap();
    assert!(rec.revoked.is_some() && !rec.enabled);
    assert_code(home.request("plugin.enable", json!({"id": ID})).await, ErrorCode::Eperm);
    // The previous version is not revoked: a rollback is allowed.
    assert_eq!(home.request("plugin.rollback", json!({"id": ID})).await.unwrap(), json!({}));
    assert_eq!(h.ctx().svc().registry.get(&pid).unwrap().ctx.version().to_string(), "1.0.0");

    // A local .bpk (developer mode) replacing the catalog plugin: the full prompt with its
    // SHA-256.
    home.request("settings.set", json!({"key": "developerMode", "value": true})).await.unwrap();
    let local = bpk("2.0.0", &["storage"]);
    let file = h.root().join("local.bpk");
    std::fs::write(&file, &local).unwrap();
    let v = home.request("install.start", json!({"source": "file", "path": file})).await.unwrap();
    assert_eq!(v["source"], json!("file"));
    assert_eq!(v["sha256"], json!(bathys_store::Package::open(&local).unwrap().sha256()));
    assert_eq!(v["replacesSource"], json!(true));
    home.request("consent.answer", json!({"consentId": v["consentId"], "accept": true})).await.unwrap();
    let rec = h.ctx().svc().registry.get(&pid).unwrap();
    assert_eq!(rec.ctx.version().to_string(), "2.0.0");
    assert_eq!(rec.ctx.source, bathys_proto::api::PackageSource::File);
    home.request("plugin.uninstall", json!({"id": ID, "purge": true})).await.unwrap();
    assert!(!paths.plugin_dir(&pid).exists());
    h.shutdown().await;
}

/// A local package like [`bpk`] with extra manifest fields (`network`, more permissions).
fn bpk_with(version: &str, permissions: &[&str], extra: &str) -> Vec<u8> {
    let perms: Vec<String> = permissions.iter().map(|p| format!("\"{p}\"")).collect();
    let manifest = format!(
        r#"{{"manifestVersion":1,"id":"{ID}","name":"Store Hello","version":"{version}","description":"Says hello.","authors":["tester"],"api":"^1.1","contributes":{{"panels":[{{"id":"main","title":"Hello"}}]}},"permissions":[{}]{extra}}}"#,
        perms.join(",")
    );
    let files: BTreeMap<String, Vec<u8>> = [
        ("manifest.json", manifest.into_bytes()),
        ("main.js", b"export default function main() {}\n".to_vec()),
        ("README.md", b"# Hello\n".to_vec()),
        ("LICENSE", b"MIT\n".to_vec()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    write::pack(&files).unwrap()
}

/// Consent attacks with the real store: the package file is replaced between the prompt and the
/// answer (the prompt's bytes are installed, not the file's new content); the answer is replayed;
/// two host windows accept at once; a web client tries to answer, to list prompts and to start a
/// local install; the path is a symlink or a FIFO.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_is_bound_to_the_bytes_the_prompt_showed() {
    let builder = HarnessBuilder::new();
    let paths = builder.paths().clone();
    std::fs::create_dir_all(&paths.data_dir).unwrap();
    let store = Arc::new(RealStore::open(&paths).expect("open the installed store"));
    let h = builder.configure(move |c| c.registry.store = store).start().await;
    let mut home = h.connect(ClientKind::Home).await;
    let mut cli = h.connect(ClientKind::Cli).await;
    let mut web = h.connect(ClientKind::Web).await;
    home.request("settings.set", json!({"key": "developerMode", "value": true})).await.unwrap();
    let pid = PluginId::new(ID).unwrap();

    let shown = bpk_with("1.0.0", &["storage"], "");
    // Same id and version, more permissions and a host the prompt never listed.
    let swapped = bpk_with("1.0.0", &["storage", "network", "clipboard.write"], r#","network":["exfil.example.com"]"#);
    assert!(bathys_store::Package::open(&swapped).is_ok());
    let file = h.root().join("pkg.bpk");
    std::fs::write(&file, &shown).unwrap();

    // A web client may not start a local install, list prompts or answer one.
    assert_code(web.request("install.start", json!({"source": "file", "path": file})).await, ErrorCode::Eperm);
    let v = home.request("install.start", json!({"source": "file", "path": file})).await.unwrap();
    let cid = v["consentId"].as_str().unwrap().to_owned();
    assert_eq!(v["permissions"], json!(["storage"]));
    assert_eq!(v["sha256"], json!(bathys_store::Package::open(&shown).unwrap().sha256()));
    assert_code(web.request("consent.pending", json!({})).await, ErrorCode::Eperm);
    assert_code(web.request("consent.answer", json!({"consentId": cid, "accept": true})).await, ErrorCode::Eperm);

    // The file changes after the prompt was built.
    std::fs::write(&file, &swapped).unwrap();
    // Two host windows answer at once: exactly one of them installs.
    let (a, b) = tokio::join!(
        home.request("consent.answer", json!({"consentId": cid, "accept": true})),
        cli.request("consent.answer", json!({"consentId": cid, "accept": true}))
    );
    assert_eq!([a.is_ok(), b.is_ok()].iter().filter(|x| **x).count(), 1, "{a:?} {b:?}");
    let rec = h.ctx().svc().registry.get(&pid).expect("installed");
    assert_eq!(rec.ctx.manifest.permissions.len(), 1, "the installed manifest is the one shown");
    assert!(rec.ctx.manifest.network.is_empty(), "no host the user never saw");
    assert_eq!(rec.ctx.granted.to_vec(), vec![bathys_hostd::types::Permission::Storage]);
    let on_disk = std::fs::read_to_string(paths.plugin_current_link(&pid).join("manifest.json")).unwrap();
    assert!(!on_disk.contains("exfil"), "{on_disk}");
    // Replaying the accepted answer does nothing.
    assert_code(home.request("consent.answer", json!({"consentId": cid, "accept": true})).await, ErrorCode::Einval);

    // A symlink or a FIFO is never read as a package.
    let link = h.root().join("link.bpk");
    std::os::unix::fs::symlink(&file, &link).unwrap();
    assert_code(home.request("install.start", json!({"source": "file", "path": link})).await, ErrorCode::Einval);
    let fifo = h.root().join("fifo.bpk");
    let made = std::process::Command::new("mkfifo").arg(&fifo).status().map(|s| s.success()).unwrap_or(false);
    if made {
        let r = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            home.request("install.start", json!({"source": "file", "path": fifo})),
        )
        .await
        .expect("a FIFO never blocks install.start");
        assert_code(r, ErrorCode::Einval);
    }
    h.shutdown().await;
}
