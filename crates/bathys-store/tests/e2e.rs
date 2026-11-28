// SPDX-License-Identifier: GPL-2.0-or-later
//! End-to-end: a catalog repository built with the admin library (what `bathys-catalog` runs),
//! served over local HTTP, and the real client (`Store`) against it. Covers publish and install,
//! update with staged rollout, revocation and the disable signal, expired timestamp, freeze,
//! rollback (older timestamp+snapshot, older snapshot alone, damaged datastore), mix-and-match,
//! wrong hash, oversized targets, bad signatures, custom metadata that disagrees with the
//! manifest, provider refusals, and offline behaviour. A hostile mirror (tests/support/hostile.rs)
//! adds slow retrieval, stalls and endless data; a timestamp+snapshot key holder tries rollback,
//! mix-and-match and forged targets.

mod support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use bathys_proto::manifest::PluginId;
use bathys_proto::paths::Paths;
use bathys_proto::store::{
    format_install_seed, package_target, rollout_bucket, RevocationAction, TargetCustom,
    CATALOG_TARGET, REVOCATIONS_TARGET,
};
use bathys_store::admin::keys::{KeyRing, SoftKey};
use bathys_store::admin::serve::{self, ServeHandle};
use bathys_store::admin::{AddPackage, Bump, PublishOptions, Repo, RootKeysUpdate};
use bathys_store::package::write;
use bathys_store::revocation::ProviderRevocation;
use bathys_store::{ClientConfig, InstallSource, Store, StoreBackend, StoreError};
use semver::{Version, VersionReq};
use sha2::{Digest, Sha256};

const ID: &str = "io.github.test.hello";
const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

fn manifest(version: &str, permissions: &[&str], network: &[&str]) -> String {
    let perms: Vec<String> = permissions.iter().map(|p| format!("\"{p}\"")).collect();
    let net: Vec<String> = network.iter().map(|h| format!("\"{h}\"")).collect();
    format!(
        r#"{{"manifestVersion":1,"id":"{ID}","name":"Hello","version":"{version}","description":"Says hello.","authors":["tester"],"api":"^1.1","icon":"assets/icon.png","contributes":{{"panels":[{{"id":"main","title":"Hello"}}]}},"permissions":[{}],"network":[{}]}}"#,
        perms.join(","),
        net.join(",")
    )
}

fn bpk(version: &str, permissions: &[&str], network: &[&str]) -> Vec<u8> {
    let files: BTreeMap<String, Vec<u8>> = [
        (
            "manifest.json",
            manifest(version, permissions, network).into_bytes(),
        ),
        (
            "main.js",
            format!("export default function main() {{ return \"{version}\"; }}\n").into_bytes(),
        ),
        ("README.md", b"# Hello\n".to_vec()),
        ("LICENSE", b"MIT\n".to_vec()),
        ("assets/icon.png", b"\x89PNG\r\n\x1a\nfake".to_vec()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    write::pack(&files).unwrap()
}

/// A tools/review check report for a package (what CI's review job produces).
fn review_for(bpk: &[u8]) -> Vec<u8> {
    let pkg = bathys_store::Package::open(bpk).unwrap();
    serde_json::to_vec(&serde_json::json!({
        "schema": "bathys-review/check@1",
        "input": {"path": "p.bpk", "kind": "bpk", "sha256": pkg.sha256(), "contentSha256": pkg.content_digest()},
        "manifest": {"id": pkg.manifest().id.as_str(), "version": pkg.manifest().version.to_string()},
        "findings": [],
        "maxSeverity": "none"
    }))
    .unwrap()
}

fn add(percent: u8) -> AddPackage {
    AddPackage {
        approved_by: "maintainer".into(),
        source_commit: COMMIT.into(),
        report_target: "review/check.json".into(),
        rollout_percent: percent,
        date: None,
        allow_findings: false,
    }
}

struct Fx {
    _dir: tempfile::TempDir,
    root: PathBuf,
    repo: Repo,
    ring: KeyRing,
    server: Option<ServeHandle>,
    url: String,
}

impl Fx {
    async fn new() -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let (repo, keys) = Repo::init_software(
            &root.join("repo"),
            &root.join("keys"),
            &PublishOptions::default(),
        )
        .unwrap();
        let server = serve::spawn(repo.dir(), "127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let url = server.url();
        Fx {
            _dir: dir,
            root,
            repo,
            ring: keys.ring,
            server: Some(server),
            url,
        }
    }

    fn publish(&self, version: &str, percent: u8) -> TargetCustom {
        let b = bpk(version, &["storage"], &[]);
        self.repo
            .add_package(
                &b,
                &review_for(&b),
                &add(percent),
                &self.ring,
                &PublishOptions::default(),
            )
            .unwrap()
    }

    /// A device: its own BATHYS_HOME with the pinned root installed.
    fn device(&self, name: &str, seed: [u8; 32]) -> (Store, Paths) {
        let home = self.root.join(name);
        let paths = Paths::under(&home);
        let pinned = paths.shipped_tuf_root();
        std::fs::create_dir_all(pinned.parent().unwrap()).unwrap();
        if !pinned.exists() {
            std::fs::copy(self.repo.metadata_dir().join("1.root.json"), &pinned).unwrap();
        }
        let config = ClientConfig::new(&paths, &self.url, &format_install_seed(&seed)).unwrap();
        let (store, recovery) = Store::open(&paths, config).unwrap();
        assert!(recovery.is_clean());
        (store, paths)
    }

    fn meta(&self, f: &str) -> PathBuf {
        self.repo.metadata_dir().join(f)
    }

    fn target(&self, f: &str) -> PathBuf {
        self.repo.targets_dir().join(f)
    }
}

fn id() -> PluginId {
    PluginId::new(ID).unwrap()
}

fn v(s: &str) -> Version {
    Version::parse(s).unwrap()
}

const SEED: [u8; 32] = [7; 32];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn publish_install_update_with_rollout() {
    let fx = Fx::new().await;
    fx.publish("1.0.0", 100);
    let (store, paths) = fx.device("dev", SEED);
    let r = store.refresh().await.unwrap();
    assert_eq!(r.offered_plugins, 1);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);

    let offer = store.resolve(ID, None).await.unwrap();
    assert_eq!(offer.version, v("1.0.0"));
    assert_eq!(
        offer.consent.permissions,
        vec![bathys_proto::Permission::Storage]
    );
    assert_eq!(
        offer.icon.as_deref(),
        Some("icons/io.github.test.hello.png")
    );
    let verified = store.download_and_verify(&offer).await.unwrap();
    assert_eq!(verified.package.manifest().version, v("1.0.0"));
    assert_eq!(hex::encode(Sha256::digest(&verified.bytes)), offer.sha256);
    let inst = store
        .install_bytes(
            &verified.bytes,
            InstallSource::Catalog(Box::new(offer.custom.clone())),
        )
        .await
        .unwrap();
    assert_eq!(inst.version, v("1.0.0"));
    assert!(paths.plugin_current_link(&id()).join("main.js").exists());
    assert_eq!(store.search("hello", None).unwrap().len(), 1);
    assert_eq!(store.search("nothing-like-this", None).unwrap().len(), 0);

    // 1.1.0 at 0%: published but offered to nobody.
    fx.publish("1.1.0", 0);
    store.refresh().await.unwrap();
    assert_eq!(store.resolve(ID, None).await.unwrap().version, v("1.0.0"));
    assert!(matches!(
        store.resolve(ID, Some(&v("1.1.0"))).await,
        Err(StoreError::NotOffered { .. })
    ));
    assert_eq!(
        store.catalog().unwrap().catalog.plugins[0].versions.len(),
        1,
        "only offered versions are listed"
    );

    // Rollout exactly at this device's bucket: still out (bucket < percent is the rule).
    let bucket = rollout_bucket(&SEED, ID, "1.1.0") as u8;
    fx.repo
        .rollout(
            &id(),
            &v("1.1.0"),
            bucket,
            &fx.ring,
            &PublishOptions::default(),
        )
        .unwrap();
    store.refresh().await.unwrap();
    assert!(matches!(
        store.resolve(ID, Some(&v("1.1.0"))).await,
        Err(StoreError::NotOffered { .. })
    ));
    // One more percent: in.
    fx.repo
        .rollout(
            &id(),
            &v("1.1.0"),
            bucket + 1,
            &fx.ring,
            &PublishOptions::default(),
        )
        .unwrap();
    store.refresh().await.unwrap();
    let offer = store.resolve(ID, None).await.unwrap();
    assert_eq!(offer.version, v("1.1.0"));
    // A device whose bucket is above the percentage is not offered it.
    let other = (0u8..=255)
        .map(|b| [b; 32])
        .find(|s| rollout_bucket(s, ID, "1.1.0") as u8 > bucket + 1)
        .expect("some seed outside");
    let (store2, _) = fx.device("dev2", other);
    store2.refresh().await.unwrap();
    assert_eq!(store2.resolve(ID, None).await.unwrap().version, v("1.0.0"));

    let verified = store.download_and_verify(&offer).await.unwrap();
    let inst = store.install_verified(&verified).await.unwrap();
    assert_eq!(inst.version, v("1.1.0"));
    assert_eq!(inst.previous, Some(v("1.0.0")));
    let back = store.rollback(&id()).await.unwrap();
    assert_eq!(back.version, v("1.0.0"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoke_disables_installed_and_survives_restart_offline() {
    let mut fx = Fx::new().await;
    fx.publish("1.0.0", 100);
    let (store, paths) = fx.device("dev", SEED);
    store.refresh().await.unwrap();
    let offer = store.resolve(ID, None).await.unwrap();
    let verified = store.download_and_verify(&offer).await.unwrap();
    store.install_verified(&verified).await.unwrap();

    fx.repo
        .revoke(
            &id(),
            VersionReq::parse("<1.0.1").unwrap(),
            "Sends data it does not disclose",
            RevocationAction::Disable,
            &fx.ring,
            &PublishOptions::default(),
        )
        .unwrap();
    let r = store.refresh().await.unwrap();
    assert_eq!(r.revoked_installed.len(), 1);
    let ri = &r.revoked_installed[0];
    assert_eq!(
        (ri.id.as_str(), &ri.version, ri.current, ri.action),
        (ID, &v("1.0.0"), true, RevocationAction::Disable)
    );
    assert!(matches!(
        store.resolve(ID, None).await,
        Err(StoreError::Revoked { .. })
    ));
    assert!(
        store.catalog().unwrap().catalog.plugins.is_empty(),
        "revoked versions are not offered"
    );
    // Installing the revoked bytes is refused too (consent may have been pending).
    assert!(matches!(
        store
            .install_bytes(
                &verified.bytes,
                InstallSource::Catalog(Box::new(offer.custom.clone()))
            )
            .await,
        Err(StoreError::Revoked { .. })
    ));
    // Pre-releases below the range bound are revoked as well (precedence, fail closed).
    assert!(store
        .revocations()
        .unwrap()
        .list
        .find(ID, &v("1.0.1-beta.1"))
        .is_some());

    // Restart while the catalog is unreachable: the cached revocation still applies at start.
    drop(store);
    fx.server.take().unwrap().stop();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let config = ClientConfig::new(&paths, &fx.url, &format_install_seed(&SEED)).unwrap();
    let (store, _) = Store::open(&paths, config).unwrap();
    let rs = store.revocations().unwrap();
    assert!(rs.verified && !rs.fresh);
    assert!(rs.list.find(ID, &v("1.0.0")).is_some());
    assert_eq!(store.revoked_installed().unwrap().len(), 1);
    let err = store.refresh().await.unwrap_err();
    assert!(err.is_offline(), "offline, not a security error: {err}");
    let cached = store.catalog().unwrap();
    assert!(!cached.fresh);
    assert!(
        matches!(
            store.download_and_verify(&offer).await,
            Err(StoreError::NotRefreshed)
        ),
        "downloads need a fresh refresh"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_timestamp_is_refused() {
    let fx = Fx::new().await;
    fx.publish("1.0.0", 100);
    let past = PublishOptions {
        timestamp_expires: Some("2020-01-01T00:00:00Z".parse().unwrap()),
        ..PublishOptions::default()
    };
    fx.repo.refresh_timestamp(&fx.ring, &past, false).unwrap();
    let (store, _) = fx.device("dev", SEED);
    match store.refresh().await {
        Err(StoreError::Expired { role }) => assert_eq!(role, "timestamp"),
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn freeze_attack_is_detected_once_metadata_expires() {
    let fx = Fx::new().await;
    fx.publish("1.0.0", 100);
    let soon = PublishOptions {
        timestamp_expires: Some(
            jiff::Timestamp::from_second(jiff::Timestamp::now().as_second() + 2).unwrap(),
        ),
        ..PublishOptions::default()
    };
    fx.repo.refresh_timestamp(&fx.ring, &soon, false).unwrap();
    let (store, _) = fx.device("dev", SEED);
    store.refresh().await.unwrap();
    let offer = store.resolve(ID, None).await.unwrap();
    // The mirror stops updating (serves the same metadata forever).
    tokio::time::sleep(Duration::from_millis(3200)).await;
    assert!(matches!(
        store.refresh().await,
        Err(StoreError::Expired { .. })
    ));
    assert!(
        matches!(
            store.download_and_verify(&offer).await,
            Err(StoreError::Expired { .. })
        ),
        "downloads check expiry too"
    );
}

fn copy(from: &Path, to: &Path) {
    std::fs::copy(from, to).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rollback_attacks_are_refused() {
    let fx = Fx::new().await;
    fx.publish("1.0.0", 100);
    let old = fx.root.join("old");
    std::fs::create_dir_all(&old).unwrap();
    for f in [
        "timestamp.json",
        "snapshot.json",
        "targets.json",
        "plugins.json",
    ] {
        copy(&fx.meta(f), &old.join(f));
    }
    fx.publish("1.1.0", 100);
    let (store, paths) = fx.device("dev", SEED);
    store.refresh().await.unwrap();
    let saved: Vec<(String, Vec<u8>)> = [
        "timestamp.json",
        "snapshot.json",
        "targets.json",
        "plugins.json",
    ]
    .iter()
    .map(|f| (f.to_string(), std::fs::read(fx.meta(f)).unwrap()))
    .collect();

    // 1. Replay an older (still unexpired, validly signed) timestamp + snapshot.
    copy(&old.join("timestamp.json"), &fx.meta("timestamp.json"));
    copy(&old.join("snapshot.json"), &fx.meta("snapshot.json"));
    let e = store.refresh().await.unwrap_err();
    assert!(matches!(e, StoreError::Rollback(_)), "{e}");

    // 2. An older snapshot under the current timestamp: its hash is not the one signed.
    for (f, b) in &saved {
        std::fs::write(fx.meta(f), b).unwrap();
    }
    copy(&old.join("snapshot.json"), &fx.meta("snapshot.json"));
    let e = store.refresh().await.unwrap_err();
    assert!(matches!(e, StoreError::Integrity(_)), "{e}");

    // 3. tough's datastore copies lost (crash, cleanup): our own version floor still refuses.
    for (f, b) in &saved {
        std::fs::write(fx.meta(f), b).unwrap();
    }
    store.refresh().await.unwrap();
    for f in ["timestamp.json", "snapshot.json"] {
        std::fs::remove_file(paths.tuf_dir().join(f)).unwrap();
    }
    for f in [
        "timestamp.json",
        "snapshot.json",
        "targets.json",
        "plugins.json",
    ] {
        copy(&old.join(f), &fx.meta(f));
    }
    let e = store.refresh().await.unwrap_err();
    assert!(matches!(e, StoreError::Rollback(_)), "{e}");

    // Restoring the real metadata recovers.
    for (f, b) in &saved {
        std::fs::write(fx.meta(f), b).unwrap();
    }
    store.refresh().await.unwrap();
    assert_eq!(store.resolve(ID, None).await.unwrap().version, v("1.1.0"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mix_and_match_is_refused() {
    let fx = Fx::new().await;
    fx.publish("1.0.0", 100);
    let old_targets = std::fs::read(fx.meta("targets.json")).unwrap();
    let old_plugins = std::fs::read(fx.meta("plugins.json")).unwrap();
    fx.publish("1.1.0", 100);
    let (store, _) = fx.device("dev", SEED);
    let good_targets = std::fs::read(fx.meta("targets.json")).unwrap();
    // Current timestamp and snapshot, older (validly signed) targets.json.
    std::fs::write(fx.meta("targets.json"), &old_targets).unwrap();
    assert!(matches!(
        store.refresh().await,
        Err(StoreError::Integrity(_))
    ));
    std::fs::write(fx.meta("targets.json"), &good_targets).unwrap();
    // Older plugins.json (the delegation that lists packages).
    std::fs::write(fx.meta("plugins.json"), &old_plugins).unwrap();
    assert!(matches!(
        store.refresh().await,
        Err(StoreError::Integrity(_))
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wrong_hash_and_oversized_targets_are_refused() {
    let fx = Fx::new().await;
    fx.publish("1.0.0", 100);
    let (store, _) = fx.device("dev", SEED);
    store.refresh().await.unwrap();
    let offer = store.resolve(ID, None).await.unwrap();
    let path = fx.target(&package_target(&id(), &v("1.0.0")));
    let good = std::fs::read(&path).unwrap();

    // Same length, different bytes (another package swapped in).
    let mut evil = bpk("1.0.0", &["storage", "network"], &["evil.example.com"]);
    evil.resize(good.len(), 0);
    let mut flipped = good.clone();
    flipped[good.len() / 2] ^= 0xff;
    for wrong in [evil, flipped] {
        std::fs::write(&path, &wrong).unwrap();
        let e = store.download_and_verify(&offer).await.unwrap_err();
        assert!(matches!(e, StoreError::Integrity(_)), "{e}");
    }
    // Longer than signed (endless-data attack).
    std::fs::write(&path, [good.clone(), vec![0u8; 4096]].concat()).unwrap();
    let e = store.download_and_verify(&offer).await.unwrap_err();
    assert!(matches!(e, StoreError::Integrity(_)), "{e}");
    // Shorter than signed.
    std::fs::write(&path, &good[..good.len() - 1]).unwrap();
    assert!(matches!(
        store.download_and_verify(&offer).await,
        Err(StoreError::Integrity(_))
    ));
    std::fs::write(&path, &good).unwrap();
    store.download_and_verify(&offer).await.unwrap();

    // An oversized index target fails the refresh (and the old view stays).
    let cat = fx.target(CATALOG_TARGET);
    let c = std::fs::read(&cat).unwrap();
    std::fs::write(&cat, [c.clone(), vec![b' '; 100]].concat()).unwrap();
    assert!(matches!(
        store.refresh().await,
        Err(StoreError::Integrity(_))
    ));
    assert_eq!(store.resolve(ID, None).await.unwrap().version, v("1.0.0"));
    std::fs::write(&cat, &c).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bad_signature_is_refused() {
    let fx = Fx::new().await;
    fx.publish("1.0.0", 100);
    let (store, _) = fx.device("dev", SEED);
    // Re-sign timestamp.json with a key the root does not list.
    let mut ts: tough::schema::Signed<tough::schema::Timestamp> =
        serde_json::from_slice(&std::fs::read(fx.meta("timestamp.json")).unwrap()).unwrap();
    let (rogue, _) = SoftKey::generate().unwrap();
    use tough::schema::Role;
    ts.signed.version = ts.signed.version.checked_add(1).unwrap();
    ts.signatures = vec![rogue.sign(&ts.signed.canonical_form().unwrap())];
    std::fs::write(fx.meta("timestamp.json"), serde_json::to_vec(&ts).unwrap()).unwrap();
    let e = store.refresh().await.unwrap_err();
    assert!(matches!(e, StoreError::Signature(_)), "{e}");
    assert!(e.is_security());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn custom_metadata_must_match_the_manifest() {
    let fx = Fx::new().await;
    // Publish a package whose signed custom metadata understates its permissions: the manifest
    // asks for network access, the metadata (and so the store page) says only storage.
    let real = bpk("1.0.0", &["storage", "network"], &["api.example.com"]);
    let honest = bpk("1.0.0", &["storage"], &[]);
    let pkg = bathys_store::Package::open(&honest).unwrap();
    let custom = TargetCustom::from_manifest(
        pkg.manifest(),
        COMMIT,
        bathys_proto::store::Review {
            report_target: "r".into(),
            approved_by: "m".into(),
            date: "2026-01-01".into(),
        },
        bathys_proto::store::Rollout {
            percent: 100,
            since: "2026-01-01".into(),
        },
    );
    let name = package_target(&id(), &v("1.0.0"));
    let cv = custom.to_catalog_version_with(pkg.manifest());
    fx.repo
        .publish(&fx.ring, &PublishOptions::default(), Bump::default(), |e| {
            e.add_package(&name, real.clone(), &custom)?;
            e.catalog.plugins.push(bathys_proto::store::CatalogEntry {
                id: id(),
                name: "Hello".into(),
                description: "Says hello.".into(),
                authors: vec![],
                categories: vec![],
                icon: None,
                versions: vec![cv.clone()],
            });
            Ok(())
        })
        .unwrap();
    let (store, _) = fx.device("dev", SEED);
    store.refresh().await.unwrap();
    let offer = store.resolve(ID, None).await.unwrap();
    match store.download_and_verify(&offer).await {
        Err(StoreError::Mismatch(bathys_proto::store::StoreError::Mismatch { field })) => {
            assert_eq!(field, "permissions")
        }
        other => panic!("{other:?}"),
    }
    // The same check guards install_bytes for catalog sources.
    assert!(matches!(
        store
            .install_bytes(&real, InstallSource::Catalog(Box::new(custom.clone())))
            .await,
        Err(StoreError::Mismatch(_))
    ));
    // As a local package (developer mode, full consent from its own manifest) it installs.
    store
        .install_bytes(&real, InstallSource::Local)
        .await
        .unwrap();

    // A catalog entry that disagrees with the signed target is not offered (and is reported).
    let mut lying = cv.clone();
    lying.version = v("2.0.0");
    let b2 = bpk("2.0.0", &["storage"], &[]);
    let p2 = bathys_store::Package::open(&b2).unwrap();
    let c2 = TargetCustom {
        version: v("2.0.0"),
        ..custom.clone()
    };
    let n2 = package_target(&id(), &v("2.0.0"));
    assert_eq!(
        c2.verify_manifest(p2.manifest()).map_err(|e| e.to_string()),
        Ok(())
    );
    lying.permissions = vec![];
    fx.repo
        .publish(&fx.ring, &PublishOptions::default(), Bump::default(), |e| {
            e.add_package(&n2, b2.clone(), &c2)?;
            e.catalog.plugins[0].versions.insert(0, lying.clone());
            Ok(())
        })
        .unwrap();
    let r = store.refresh().await.unwrap();
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("2.0.0") && w.contains("disagrees")),
        "{:?}",
        r.warnings
    );
    assert_eq!(store.resolve(ID, None).await.unwrap().version, v("1.0.0"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn provider_refusals_only_narrow() {
    let fx = Fx::new().await;
    fx.publish("1.0.0", 100);
    let home = fx.root.join("dev");
    let paths = Paths::under(&home);
    std::fs::create_dir_all(paths.shipped_tuf_root().parent().unwrap()).unwrap();
    copy(
        &fx.repo.metadata_dir().join("1.root.json"),
        &paths.shipped_tuf_root(),
    );
    let mut config = ClientConfig::new(&paths, &fx.url, &format_install_seed(&SEED)).unwrap();
    config.shipped_provider_refusals = vec![ProviderRevocation {
        name: "oxp3-hw".into(),
        versions: VersionReq::parse("<0.2.0").unwrap(),
        reason: "shipped: fan revert bug".into(),
    }];
    let (store, _) = Store::open(&paths, config).unwrap();

    // Before any refresh, the shipped table already applies.
    assert!(store
        .revocations()
        .unwrap()
        .providers
        .is_refused("oxp3-hw", "0.1.5"));
    store.refresh().await.unwrap();
    let p = store.revocations().unwrap().providers;
    assert!(
        p.is_refused("oxp3-hw", "0.1.5"),
        "an empty catalog list keeps the shipped entry"
    );
    assert!(!p.is_refused("oxp3-hw", "0.4.0"));

    fx.repo
        .revoke_provider(
            ProviderRevocation {
                name: "oxp3-hw".into(),
                versions: VersionReq::parse(">=0.4.0, <0.4.2").unwrap(),
                reason: "catalog: stops reverting on sleep".into(),
            },
            &fx.ring,
            &PublishOptions::default(),
        )
        .unwrap();
    let r = store.refresh().await.unwrap();
    assert_eq!(r.providers.len(), 2);
    let p = store.revocations().unwrap().providers;
    assert!(p.is_refused("oxp3-hw", "0.4.1"));
    assert!(p.is_refused("oxp3-hw", "0.1.5"));
    assert!(!p.is_refused("oxp3-hw", "0.4.2"));
    let check = p.clone().check_fn();
    assert!(check("oxp3-hw", "0.4.0") && !check("other-provider", "0.4.0"));

    // A revocation list the client cannot read (here: validly signed, but with a field that
    // would grant something) fails the refresh, and the last good refusals stay in force.
    sign_tampered_index(&fx, REVOCATIONS_TARGET, br#"{"revoked":[],"providers":[{"name":"oxp3-hw","versions":"*","reason":"x","grant":true}]}"#);
    let e = store.refresh().await.unwrap_err();
    assert!(matches!(e, StoreError::Metadata(_)), "{e}");
    assert!(
        store
            .revocations()
            .unwrap()
            .providers
            .is_refused("oxp3-hw", "0.4.1"),
        "previous refusals stay in force"
    );
    // The admin tooling refuses to publish anything on top of an unreadable list (fail closed):
    // the release job must publish a corrected list first.
    assert!(fx
        .repo
        .refresh_timestamp(&fx.ring, &PublishOptions::default(), false)
        .is_err());
    assert!(fx
        .repo
        .revoke(
            &id(),
            VersionReq::parse("*").unwrap(),
            "x",
            RevocationAction::Disable,
            &fx.ring,
            &PublishOptions::default()
        )
        .is_err());
}

/// Put `bytes` at target `name` and sign it into targets.json, snapshot.json and timestamp.json
/// with the repository's keys, bypassing the admin tooling's own validation (a release job that
/// signs whatever it is given).
fn sign_tampered_index(fx: &Fx, name: &str, bytes: &[u8]) {
    use std::collections::HashMap;
    use tough::schema::decoded::Decoded;
    use tough::schema::{Hashes, Metafile, Role, RoleType, Signed, Snapshot, Targets, Timestamp};
    let read = |f: &str| std::fs::read(fx.meta(f)).unwrap();
    let root = fx.repo.published().unwrap().root;
    let key = |role: RoleType| fx.ring.get(&root.signed.roles[&role].keyids[0]).unwrap();
    let meta = |version: std::num::NonZeroU64, b: &[u8]| Metafile {
        length: Some(b.len() as u64),
        hashes: Some(Hashes {
            sha256: Decoded::from(Sha256::digest(b).to_vec()),
            _extra: HashMap::new(),
        }),
        version,
        _extra: HashMap::new(),
    };
    std::fs::write(fx.target(name), bytes).unwrap();
    let mut t: Signed<Targets> = serde_json::from_slice(&read("targets.json")).unwrap();
    t.signed.targets.insert(
        tough::TargetName::new(name).unwrap(),
        bathys_store::admin::target_of(bytes, HashMap::new()),
    );
    t.signed.version = t.signed.version.checked_add(1).unwrap();
    t.signatures = vec![key(RoleType::Targets).sign(&t.signed.canonical_form().unwrap())];
    let tb = bathys_store::admin::sorted_json(&t).unwrap();
    std::fs::write(fx.meta("targets.json"), &tb).unwrap();
    let mut s: Signed<Snapshot> = serde_json::from_slice(&read("snapshot.json")).unwrap();
    s.signed
        .meta
        .insert("targets.json".into(), meta(t.signed.version, &tb));
    s.signed.version = s.signed.version.checked_add(1).unwrap();
    s.signatures = vec![key(RoleType::Snapshot).sign(&s.signed.canonical_form().unwrap())];
    let sb = bathys_store::admin::sorted_json(&s).unwrap();
    std::fs::write(fx.meta("snapshot.json"), &sb).unwrap();
    let mut ts: Signed<Timestamp> = serde_json::from_slice(&read("timestamp.json")).unwrap();
    ts.signed
        .meta
        .insert("snapshot.json".into(), meta(s.signed.version, &sb));
    ts.signed.version = ts.signed.version.checked_add(1).unwrap();
    ts.signatures = vec![key(RoleType::Timestamp).sign(&ts.signed.canonical_form().unwrap())];
    std::fs::write(
        fx.meta("timestamp.json"),
        bathys_store::admin::sorted_json(&ts).unwrap(),
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signed_but_invalid_catalog_is_refused() {
    let fx = Fx::new().await;
    fx.publish("1.0.0", 100);
    let (store, _) = fx.device("dev", SEED);
    store.refresh().await.unwrap();
    sign_tampered_index(&fx, CATALOG_TARGET, br#"{"catalogVersion":2,"plugins":[]}"#);
    let e = store.refresh().await.unwrap_err();
    assert!(matches!(e, StoreError::Metadata(_)), "{e}");
    // The previous view is still served.
    assert_eq!(store.resolve(ID, None).await.unwrap().version, v("1.0.0"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verify_command_checks_everything() {
    let fx = Fx::new().await;
    fx.publish("1.0.0", 100);
    fx.publish("1.1.0", 30);
    let r = bathys_store::admin::verify::verify_repo(fx.repo.dir(), None)
        .await
        .unwrap();
    assert!(r.ok(), "{:?}", r.problems);
    assert_eq!(r.packages, 2);
    // Corrupt a published package: verify reports it.
    let p = fx.target(&package_target(&id(), &v("1.1.0")));
    let mut b = std::fs::read(&p).unwrap();
    b[20] ^= 1;
    std::fs::write(&p, &b).unwrap();
    let r = bathys_store::admin::verify::verify_repo(fx.repo.dir(), None)
        .await
        .unwrap();
    assert_eq!(r.problems.len(), 1, "{:?}", r.problems);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn registry_driven_flow_and_mirror_switch() {
    // What hostd's registry does: it applies rollout and revocation itself, downloads a specific
    // version, extracts it, writes grants, then moves `current`.
    let fx = Fx::new().await;
    fx.publish("1.0.0", 0);
    let (store, paths) = fx.device("dev", SEED);
    store.refresh().await.unwrap();
    let view = store.client().view().unwrap();
    assert!(view.refreshed_at_ms().unwrap() > 1_700_000_000_000);
    let customs = view.target_customs();
    assert_eq!(customs.len(), 1);
    assert_eq!(customs[0].rollout.percent, 0);
    assert!(
        !customs[0].offered(&SEED),
        "hostd's own rollout check agrees"
    );
    assert!(matches!(
        store.resolve(ID, None).await,
        Err(StoreError::NotOffered { .. })
    ));
    let verified = store
        .client()
        .download_target(ID, &v("1.0.0"))
        .await
        .unwrap();
    assert_eq!(verified.package.manifest().version, v("1.0.0"));
    let rec = store
        .installed()
        .add_version(&verified.package, bathys_proto::api::PackageSource::Catalog)
        .unwrap();
    assert_eq!(rec.sha256, verified.offer.sha256);
    assert!(store
        .installed()
        .get(&id())
        .unwrap()
        .unwrap()
        .current
        .is_none());
    store.installed().set_current(&id(), &v("1.0.0")).unwrap();
    assert!(paths
        .plugin_current_link(&id())
        .join("manifest.json")
        .exists());

    // Switch to a mirror of the same repository: same root, same floor, works.
    let mirror = serve::spawn(fx.repo.dir(), "127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    store.client().set_catalog_url(&mirror.url()).unwrap();
    assert!(
        matches!(
            store.client().download_target(ID, &v("1.0.0")).await,
            Err(StoreError::NotRefreshed)
        ),
        "the old URL's repository is dropped"
    );
    store.refresh().await.unwrap();
    store
        .client()
        .download_target(ID, &v("1.0.0"))
        .await
        .unwrap();
    assert!(matches!(
        store.client().set_catalog_url("http://example.com/"),
        Err(StoreError::Config(_))
    ));
    assert!(matches!(
        store.client().download_target(ID, &v("9.9.9")).await,
        Err(StoreError::NotFound(_))
    ));
}

/// Write timestamp.json at `version` for the current snapshot, signed by `key`.
fn write_timestamp(fx: &Fx, version: u64, key: &SoftKey) {
    use std::collections::HashMap;
    use tough::schema::decoded::Decoded;
    use tough::schema::{Hashes, Metafile, Role, Signed, Snapshot, Timestamp};
    let sb = std::fs::read(fx.meta("snapshot.json")).unwrap();
    let snap: Signed<Snapshot> = serde_json::from_slice(&sb).unwrap();
    let expires = jiff::Timestamp::from_second(jiff::Timestamp::now().as_second() + 3600).unwrap();
    let mut t = Timestamp::new(
        "1.0.0".into(),
        std::num::NonZeroU64::new(version).unwrap(),
        expires,
    );
    t.meta.insert(
        "snapshot.json".into(),
        Metafile {
            length: Some(sb.len() as u64),
            hashes: Some(Hashes {
                sha256: Decoded::from(Sha256::digest(&sb).to_vec()),
                _extra: HashMap::new(),
            }),
            version: snap.signed.version,
            _extra: HashMap::new(),
        },
    );
    let signed = Signed {
        signatures: vec![key.sign(&t.canonical_form().unwrap())],
        signed: t,
    };
    std::fs::write(
        fx.meta("timestamp.json"),
        bathys_store::admin::sorted_json(&signed).unwrap(),
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn root_renewal_and_timestamp_key_rotation() {
    let mut fx = Fx::new().await;
    fx.publish("1.0.0", 100);
    let (store, paths) = fx.device("dev", SEED);
    store.refresh().await.unwrap();
    let root_keys: Vec<SoftKey> = (1..=5)
        .map(|i| SoftKey::load(&fx.root.join(format!("keys/root-{i}.pem"))).unwrap())
        .collect();

    // 1. Renewal: root v2 with the same keys, 3 of 5 signatures.
    let req = fx
        .repo
        .stage_root_update(
            &RootKeysUpdate::default(),
            &fx.root.join("root-2.req.json"),
            &PublishOptions::default(),
        )
        .unwrap();
    assert!(
        fx.repo
            .stage_root_update(
                &RootKeysUpdate::default(),
                &fx.root.join("again.json"),
                &PublishOptions::default()
            )
            .is_err(),
        "one staged root at a time"
    );
    let st = fx
        .repo
        .attach_root_signatures(&[
            req.sign(&root_keys[0]).unwrap(),
            req.sign(&root_keys[1]).unwrap(),
        ])
        .unwrap();
    assert!(!st.published && st.have == 2 && st.need == 3);
    let st = fx
        .repo
        .attach_root_signatures(&[req.sign(&root_keys[4]).unwrap()])
        .unwrap();
    assert!(st.published);
    assert_eq!((st.have_previous, st.need_previous), (3, 3));
    let r = store.refresh().await.unwrap();
    assert_eq!(
        r.root_version, 2,
        "the pinned v1 root chains to v2 through 2.root.json"
    );
    assert!(paths.tuf_dir().join("root.json").exists());

    // 2. Rotate the timestamp key in root v3 and restart timestamp versions at 1: after a key
    // rotation TUF drops the trusted timestamp and snapshot, and the version floor follows.
    let (new_ts, _) = SoftKey::generate().unwrap();
    let req = fx
        .repo
        .stage_root_update(
            &RootKeysUpdate {
                timestamp: Some(vec![new_ts.tuf_key().clone()]),
                ..Default::default()
            },
            &fx.root.join("root-3.req.json"),
            &PublishOptions::default(),
        )
        .unwrap();
    let sigs: Vec<_> = root_keys[2..5]
        .iter()
        .map(|k| req.sign(k).unwrap())
        .collect();
    assert!(fx.repo.attach_root_signatures(&sigs).unwrap().published);
    let old_ts = SoftKey::load(&fx.root.join("keys/timestamp.pem")).unwrap();
    write_timestamp(&fx, 1, &old_ts);
    let e = store.refresh().await.unwrap_err();
    assert!(
        matches!(e, StoreError::Signature(_)),
        "the rotated-out key no longer signs timestamps: {e}"
    );
    write_timestamp(&fx, 1, &new_ts);
    let r = store.refresh().await.unwrap();
    assert_eq!((r.root_version, r.timestamp_version), (3, 1));
    // The tooling signs with the new key from now on, versions continuing from 1.
    fx.ring.push(new_ts);
    fx.repo
        .refresh_timestamp(&fx.ring, &PublishOptions::default(), false)
        .unwrap();
    assert_eq!(store.refresh().await.unwrap().timestamp_version, 2);
    // Without a rotation, a reset is still a rollback.
    let key = fx
        .ring
        .get(
            &fx.repo.published().unwrap().root.signed.roles[&tough::schema::RoleType::Timestamp]
                .keyids[0],
        )
        .unwrap();
    write_timestamp(&fx, 1, key);
    assert!(matches!(
        store.refresh().await,
        Err(StoreError::Rollback(_))
    ));
    fx.repo
        .refresh_timestamp(&fx.ring, &PublishOptions::default(), false)
        .unwrap();
    store.refresh().await.unwrap();

    // 3. Replace all five root keys (root v4): 3 signatures from the new keys and 3 from the
    // current ones are both required. The request names both key sets.
    let new_root: Vec<SoftKey> = (0..5).map(|_| SoftKey::generate().unwrap().0).collect();
    let update = RootKeysUpdate {
        root: Some(new_root.iter().map(|k| k.tuf_key().clone()).collect()),
        ..Default::default()
    };
    let req = fx
        .repo
        .stage_root_update(
            &update,
            &fx.root.join("root-4.req.json"),
            &PublishOptions::default(),
        )
        .unwrap();
    assert_eq!((req.previous_keyids.len(), req.previous_threshold), (5, 3));
    let new_sigs: Vec<_> = new_root[..3].iter().map(|k| req.sign(k).unwrap()).collect();
    let st = fx.repo.attach_root_signatures(&new_sigs).unwrap();
    assert!(
        !st.published && st.have == 3 && st.have_previous == 0,
        "new keys alone are not enough: {st:?}"
    );
    let old_sigs: Vec<_> = root_keys[..2]
        .iter()
        .map(|k| req.sign(k).unwrap())
        .collect();
    let st = fx.repo.attach_root_signatures(&old_sigs).unwrap();
    assert!(!st.published && st.have_previous == 2, "{st:?}");
    let st = fx
        .repo
        .attach_root_signatures(&[req.sign(&root_keys[4]).unwrap()])
        .unwrap();
    assert!(st.published, "{st:?}");
    assert_eq!(store.refresh().await.unwrap().root_version, 4);
    // A fresh device with the original pinned v1 root still walks 1 → 2 → 3 → 4.
    let (fresh, _) = fx.device("fresh", SEED);
    assert_eq!(fresh.refresh().await.unwrap().root_version, 4);
    // A key that is in neither root cannot sign the request.
    assert!(req.sign(&SoftKey::generate().unwrap().0).is_err());
}

// ---------------------------------------------------------------------------------------------
// Network and mirror attackers (adversarial review)
// ---------------------------------------------------------------------------------------------

impl Fx {
    /// A device that fetches from `url` with the given timeouts.
    fn device_at(&self, name: &str, url: &str, t: bathys_store::client::Timeouts) -> Store {
        let home = self.root.join(name);
        let paths = Paths::under(&home);
        let pinned = paths.shipped_tuf_root();
        std::fs::create_dir_all(pinned.parent().unwrap()).unwrap();
        if !pinned.exists() {
            std::fs::copy(self.repo.metadata_dir().join("1.root.json"), &pinned).unwrap();
        }
        let mut config = ClientConfig::new(&paths, url, &format_install_seed(&SEED)).unwrap();
        config.timeouts = t;
        Store::open(&paths, config).unwrap().0
    }
}

fn quick_timeouts() -> bathys_store::client::Timeouts {
    bathys_store::client::Timeouts {
        connect: Duration::from_secs(2),
        read: Duration::from_secs(30),
        grace: Duration::from_secs(1),
        min_rate: 1024,
        refresh: Duration::from_secs(60),
    }
}

/// Run `f`, failing the test (instead of hanging) if it takes longer than `secs`.
async fn within<T>(secs: u64, f: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(secs), f)
        .await
        .unwrap_or_else(|_| panic!("still running after {secs} s: slow retrieval not cut off"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slow_retrieval_stalls_and_endless_data_are_cut_off() {
    use support::hostile::{Hostile, Misbehave};
    let fx = Fx::new().await;
    fx.publish("1.0.0", 100);
    let mirror = Hostile::spawn(fx.repo.dir()).await;
    let store = fx.device_at("dev", &mirror.url(), quick_timeouts());
    store.refresh().await.unwrap();
    let offer = store.resolve(ID, None).await.unwrap();

    // A trickling timestamp.json: one byte every 100 ms keeps a 30 s read timeout happy forever
    // (the file is over 1 KiB: minutes per refresh, and a mirror can trickle every refresh).
    mirror.set(
        "/metadata/timestamp.json",
        Misbehave::Trickle {
            every: Duration::from_millis(100),
        },
    );
    let t0 = std::time::Instant::now();
    let e = within(15, store.refresh()).await.unwrap_err();
    assert!(
        matches!(&e, StoreError::Offline(m) if m.contains("slow retrieval")),
        "{e}"
    );
    eprintln!("trickled timestamp refused after {:?}: {e}", t0.elapsed());

    // A mirror that accepts the request and never answers.
    mirror.set("/metadata/timestamp.json", Misbehave::Stall);
    let e = within(15, store.refresh()).await.unwrap_err();
    assert!(
        matches!(&e, StoreError::Offline(m) if m.contains("slow retrieval")),
        "{e}"
    );

    // Endless data: tough's size limit cuts it.
    mirror.set("/metadata/timestamp.json", Misbehave::Endless);
    let e = within(30, store.refresh()).await.unwrap_err();
    assert!(matches!(e, StoreError::Integrity(_)), "{e}");

    // The verified view and its revocations stay usable through all of it.
    assert_eq!(store.resolve(ID, None).await.unwrap().version, v("1.0.0"));

    // Package downloads: trickled, stalled and endless bodies all fail fast.
    mirror.clear();
    store.refresh().await.unwrap();
    for m in [
        Misbehave::Trickle {
            every: Duration::from_millis(100),
        },
        Misbehave::Stall,
        Misbehave::Endless,
    ] {
        mirror.set(".bpk", m);
        let e = within(30, store.download_and_verify(&offer))
            .await
            .unwrap_err();
        match m {
            Misbehave::Endless => assert!(matches!(e, StoreError::Integrity(_)), "{m:?}: {e}"),
            _ => assert!(matches!(e, StoreError::Offline(_)), "{m:?}: {e}"),
        }
    }
    mirror.clear();
    store.download_and_verify(&offer).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refresh_has_an_overall_deadline() {
    use support::hostile::{Hostile, Misbehave};
    let fx = Fx::new().await;
    fx.publish("1.0.0", 100);
    let mirror = Hostile::spawn(fx.repo.dir()).await;
    // Each file is fast enough for the rate floor, but the mirror makes the refresh as a whole
    // take minutes: the refresh deadline ends it.
    let t = bathys_store::client::Timeouts {
        min_rate: 1,
        refresh: Duration::from_secs(2),
        ..quick_timeouts()
    };
    let store = fx.device_at("dev", &mirror.url(), t);
    mirror.set(
        "timestamp.json",
        Misbehave::Trickle {
            every: Duration::from_millis(50),
        },
    );
    let e = within(15, store.refresh()).await.unwrap_err();
    assert!(
        matches!(&e, StoreError::Offline(m) if m.contains("did not finish")),
        "{e}"
    );
    // The lock was released: the next refresh, against an honest mirror, works.
    mirror.clear();
    store.refresh().await.unwrap();
}

/// Re-sign snapshot.json and timestamp.json (the online roles) with the repository's own keys,
/// after `edit` changed the snapshot's meta: what an attacker holding only those two keys can do.
fn sign_online_roles(
    fx: &Fx,
    edit: impl FnOnce(&mut std::collections::HashMap<String, tough::schema::Metafile>),
) {
    use std::collections::HashMap;
    use tough::schema::decoded::Decoded;
    use tough::schema::{Hashes, Metafile, Role, RoleType, Signed, Snapshot, Timestamp};
    let root = fx.repo.published().unwrap().root;
    let key = |role: RoleType| fx.ring.get(&root.signed.roles[&role].keyids[0]).unwrap();
    let mut s: Signed<Snapshot> =
        serde_json::from_slice(&std::fs::read(fx.meta("snapshot.json")).unwrap()).unwrap();
    edit(&mut s.signed.meta);
    s.signed.version = s.signed.version.checked_add(1).unwrap();
    s.signatures = vec![key(RoleType::Snapshot).sign(&s.signed.canonical_form().unwrap())];
    let sb = bathys_store::admin::sorted_json(&s).unwrap();
    std::fs::write(fx.meta("snapshot.json"), &sb).unwrap();
    let mut ts: Signed<Timestamp> =
        serde_json::from_slice(&std::fs::read(fx.meta("timestamp.json")).unwrap()).unwrap();
    ts.signed.meta.insert(
        "snapshot.json".into(),
        Metafile {
            length: Some(sb.len() as u64),
            hashes: Some(Hashes {
                sha256: Decoded::from(Sha256::digest(&sb).to_vec()),
                _extra: HashMap::new(),
            }),
            version: s.signed.version,
            _extra: HashMap::new(),
        },
    );
    ts.signed.version = ts.signed.version.checked_add(1).unwrap();
    ts.signatures = vec![key(RoleType::Timestamp).sign(&ts.signed.canonical_form().unwrap())];
    std::fs::write(
        fx.meta("timestamp.json"),
        bathys_store::admin::sorted_json(&ts).unwrap(),
    )
    .unwrap();
}

fn metafile_of(fx: &Fx, f: &str) -> tough::schema::Metafile {
    use tough::schema::decoded::Decoded;
    use tough::schema::{Hashes, Metafile, Signed, Targets};
    let b = std::fs::read(fx.meta(f)).unwrap();
    let t: Signed<Targets> = serde_json::from_slice(&b).unwrap();
    Metafile {
        length: Some(b.len() as u64),
        hashes: Some(Hashes {
            sha256: Decoded::from(Sha256::digest(&b).to_vec()),
            _extra: std::collections::HashMap::new(),
        }),
        version: t.signed.version,
        _extra: std::collections::HashMap::new(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timestamp_and_snapshot_keys_alone_cannot_hide_a_revocation() {
    let fx = Fx::new().await;
    fx.publish("1.0.0", 100);
    let old: Vec<(String, Vec<u8>)> = ["targets.json", "plugins.json"]
        .iter()
        .map(|f| (f.to_string(), std::fs::read(fx.meta(f)).unwrap()))
        .collect();
    let old_revocations = std::fs::read(fx.target(REVOCATIONS_TARGET)).unwrap();
    fx.repo
        .revoke(
            &id(),
            VersionReq::parse("=1.0.0").unwrap(),
            "Leaks the notes file",
            RevocationAction::Disable,
            &fx.ring,
            &PublishOptions::default(),
        )
        .unwrap();
    let (store, _) = fx.device("dev", SEED);
    store.refresh().await.unwrap();
    let revoked = |s: &Store| {
        s.revocations()
            .unwrap()
            .list
            .find(ID, &v("1.0.0"))
            .is_some()
    };
    assert!(revoked(&store));
    let current: Vec<(String, Vec<u8>)> = [
        "targets.json",
        "plugins.json",
        "snapshot.json",
        "timestamp.json",
    ]
    .iter()
    .map(|f| (f.to_string(), std::fs::read(fx.meta(f)).unwrap()))
    .collect();
    let restore = |fx: &Fx| {
        for (f, b) in &current {
            std::fs::write(fx.meta(f), b).unwrap();
        }
    };

    // 1. Serve the pre-revocation targets.json (validly signed by the targets key) under a fresh
    //    snapshot and timestamp: a rollback of targets.json.
    for (f, b) in &old {
        std::fs::write(fx.meta(f), b).unwrap();
    }
    let (t, p) = (
        metafile_of(&fx, "targets.json"),
        metafile_of(&fx, "plugins.json"),
    );
    sign_online_roles(&fx, |m| {
        m.insert("targets.json".into(), t);
        m.insert("plugins.json".into(), p);
    });
    let e = store.refresh().await.unwrap_err();
    assert!(matches!(e, StoreError::Rollback(_)), "{e}");
    assert!(revoked(&store));

    // 2. Drop the delegation from the snapshot.
    restore(&fx);
    sign_online_roles(&fx, |m| {
        m.remove("plugins.json");
    });
    let e = store.refresh().await.unwrap_err();
    assert!(matches!(e, StoreError::Rollback(_)), "{e}");

    // 3. Swap in the old revocations.json: its hash is pinned in targets.json, which these keys
    //    cannot sign.
    restore(&fx);
    std::fs::write(fx.target(REVOCATIONS_TARGET), &old_revocations).unwrap();
    sign_online_roles(&fx, |_| {});
    let e = store.refresh().await.unwrap_err();
    assert!(matches!(e, StoreError::Integrity(_)), "{e}");
    assert!(revoked(&store));

    // 4. A targets.json signed with the snapshot key (a key the root does not give targets).
    restore(&fx);
    std::fs::write(fx.target(REVOCATIONS_TARGET), b"{\"revoked\":[]}").unwrap();
    {
        use tough::schema::{Role, RoleType, Signed, Targets};
        let root = fx.repo.published().unwrap().root;
        let snap_key = fx
            .ring
            .get(&root.signed.roles[&RoleType::Snapshot].keyids[0])
            .unwrap();
        let mut t: Signed<Targets> =
            serde_json::from_slice(&std::fs::read(fx.meta("targets.json")).unwrap()).unwrap();
        t.signed.targets.insert(
            tough::TargetName::new(REVOCATIONS_TARGET).unwrap(),
            bathys_store::admin::target_of(b"{\"revoked\":[]}", Default::default()),
        );
        t.signed.version = t.signed.version.checked_add(1).unwrap();
        t.signatures = vec![snap_key.sign(&t.signed.canonical_form().unwrap())];
        std::fs::write(
            fx.meta("targets.json"),
            bathys_store::admin::sorted_json(&t).unwrap(),
        )
        .unwrap();
    }
    let t = metafile_of(&fx, "targets.json");
    sign_online_roles(&fx, |m| {
        m.insert("targets.json".into(), t);
    });
    let e = store.refresh().await.unwrap_err();
    assert!(matches!(e, StoreError::Signature(_)), "{e}");
    assert!(revoked(&store), "the revocation stays in force throughout");
    assert!(store.client().view().is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catalog_origin_needs_the_signed_bytes() {
    // "From the catalog" decides whether a plugin's data carries over (§4). Bytes with a manifest
    // that matches the signed metadata, but which are not the signed package (another build, a
    // local file), must not be installed under that origin.
    let fx = Fx::new().await;
    fx.publish("1.0.0", 100);
    let (store, _) = fx.device("dev", SEED);
    store.refresh().await.unwrap();
    let offer = store.resolve(ID, None).await.unwrap();
    let mut files = bathys_store::Package::open(&bpk("1.0.0", &["storage"], &[]))
        .unwrap()
        .files()
        .clone();
    files.insert(
        "main.js".into(),
        b"export default function main() { return \"not what was reviewed\"; }\n".to_vec(),
    );
    let other = write::pack(&files).unwrap();
    let e = store
        .install_bytes(
            &other,
            InstallSource::Catalog(Box::new(offer.custom.clone())),
        )
        .await
        .unwrap_err();
    assert!(matches!(e, StoreError::Integrity(_)), "{e}");
    // The same bytes as a local package (developer mode) install, recorded as such.
    store
        .install_bytes(&other, InstallSource::Local)
        .await
        .unwrap();
    // The signed bytes install from the catalog.
    let verified = store.download_and_verify(&offer).await.unwrap();
    store
        .install_bytes(
            &verified.bytes,
            InstallSource::Catalog(Box::new(offer.custom.clone())),
        )
        .await
        .unwrap();
}
