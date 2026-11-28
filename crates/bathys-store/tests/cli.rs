// SPDX-License-Identifier: GPL-2.0-or-later
//! `bathys-catalog` as CI runs it: init, add-package with a tools/review report, rollout,
//! revoke, refresh-timestamp, verify and serve, with a client installing over HTTP from the
//! served repository; and the key ceremony (offline root keys signing a request, 3 of 5).

mod support;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use bathys_proto::paths::Paths;
use bathys_proto::store::format_install_seed;
use bathys_store::admin::keys::SoftKey;
use bathys_store::package::write;
use bathys_store::{ClientConfig, InstallSource, Store, StoreBackend};

const BIN: &str = env!("CARGO_BIN_EXE_bathys-catalog");
const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

fn run(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(BIN).args(args).output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn ok(args: &[&str]) -> String {
    let (code, out, err) = run(args);
    assert_eq!(code, 0, "bathys-catalog {args:?} failed:\n{out}\n{err}");
    out
}

/// [`ok`] in another working directory (relative paths such as a bare `req.json`).
fn ok_in(dir: &Path, args: &[&str]) -> String {
    let o = Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "bathys-catalog {args:?} in {} failed:\n{}",
        dir.display(),
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn plugin_dir(root: &Path, version: &str) -> PathBuf {
    let d = root.join(format!("plugin-{version}"));
    std::fs::create_dir_all(d.join("assets")).unwrap();
    // api ^1.0 includes host API 1.1.0 (tools/review still checks ranges against 1.0.0).
    let manifest = format!(
        r#"{{"manifestVersion":1,"id":"io.github.test.hello","name":"Hello","version":"{version}","description":"Says hello.","authors":["tester"],"license":"MIT","source":"https://github.com/test/hello","api":"^1.0","icon":"assets/icon.png","contributes":{{"panels":[{{"id":"main","title":"Hello"}}]}}}}"#
    );
    std::fs::write(d.join("manifest.json"), manifest).unwrap();
    std::fs::write(d.join("main.js"), "globalThis.__bathys.onInvoke(() => ({ type: \"panel\", title: \"Hello\", children: [] }));\n").unwrap();
    std::fs::write(d.join("README.md"), "# Hello\n").unwrap();
    std::fs::write(d.join("LICENSE"), "MIT\n").unwrap();
    std::fs::write(d.join("assets/icon.png"), b"\x89PNG\r\n\x1a\nfake").unwrap();
    d
}

/// The tools/review check report for `bpk`: the real tool when it is built, else the same shape
/// computed here.
fn review(bpk: &Path, out: &Path) -> bool {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cli = repo.join("tools/review/dist/src/cli.js");
    if cli.exists() && support::craft::have("node") {
        let o = Command::new("node")
            .arg(&cli)
            .arg("check")
            .arg(bpk)
            .arg("--no-schema")
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "tools/review check failed: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        std::fs::write(out, &o.stdout).unwrap();
        return true;
    }
    let pkg = bathys_store::Package::open(&std::fs::read(bpk).unwrap()).unwrap();
    let j = serde_json::json!({
        "schema": "bathys-review/check@1",
        "input": {"path": bpk, "kind": "bpk", "sha256": pkg.sha256(), "contentSha256": pkg.content_digest()},
        "manifest": {"id": pkg.manifest().id.as_str(), "version": pkg.manifest().version.to_string()},
        "findings": [], "maxSeverity": "none"
    });
    std::fs::write(out, serde_json::to_vec(&j).unwrap()).unwrap();
    false
}

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn serve(repo: &Path) -> (Server, String) {
    let mut child = Command::new(BIN)
        .args(["serve", repo.to_str().unwrap(), "--addr", "127.0.0.1:0"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let url = line.trim().rsplit(' ').next().unwrap().to_owned();
    assert!(url.starts_with("http://127.0.0.1:"), "{line}");
    (Server(child), url)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn software_repo_publish_serve_install() {
    let d = tempfile::tempdir().unwrap();
    let repo = d.path().join("repo");
    let keys = d.path().join("keys");
    let r = repo.to_str().unwrap();
    let k = keys.to_str().unwrap();
    ok(&["init", r, "--generate-keys", k]);
    let key_before = std::fs::read(keys.join("plugins.pem")).unwrap();
    assert!(
        run(&["init", r, "--generate-keys", k]).0 != 0,
        "init refuses an existing repository"
    );
    assert_eq!(
        std::fs::read(keys.join("plugins.pem")).unwrap(),
        key_before,
        "a refused init leaves the keys alone"
    );
    let other_repo = d.path().join("repo2");
    assert!(
        run(&["init", other_repo.to_str().unwrap(), "--generate-keys", k]).0 != 0,
        "existing key files are never replaced"
    );
    assert_eq!(std::fs::read(keys.join("plugins.pem")).unwrap(), key_before);

    let bpk = d.path().join("hello-1.0.0.bpk");
    std::fs::write(
        &bpk,
        write::pack_dir(&plugin_dir(d.path(), "1.0.0")).unwrap(),
    )
    .unwrap();
    let check = d.path().join("check.json");
    let real = review(&bpk, &check);
    eprintln!(
        "review report from {}",
        if real { "tools/review" } else { "the test" }
    );
    let b = bpk.to_str().unwrap();
    let c = check.to_str().unwrap();
    // A report about another package is refused.
    let other = d.path().join("hello-1.0.1.bpk");
    std::fs::write(
        &other,
        write::pack_dir(&plugin_dir(d.path(), "1.0.1")).unwrap(),
    )
    .unwrap();
    let (code, _, err) = run(&[
        "add-package",
        r,
        other.to_str().unwrap(),
        "--review",
        c,
        "--approved-by",
        "maint",
        "--source-commit",
        COMMIT,
        "--keys",
        k,
    ]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("other content"), "{err}");
    // Usage errors exit 2.
    assert_eq!(run(&["add-package", r, b, "--keys", k]).0, 2);

    let out = ok(&[
        "add-package",
        r,
        b,
        "--review",
        c,
        "--approved-by",
        "maint",
        "--source-commit",
        COMMIT,
        "--keys",
        k,
        "--rollout",
        "100",
    ]);
    assert!(
        out.contains("published io.github.test.hello 1.0.0"),
        "{out}"
    );
    let (code, _, err) = run(&[
        "add-package",
        r,
        b,
        "--review",
        c,
        "--approved-by",
        "maint",
        "--source-commit",
        COMMIT,
        "--keys",
        k,
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("immutable"), "{err}");
    let out = ok(&["verify", r]);
    assert!(
        out.contains("1 packages checked") && out.contains("ok"),
        "{out}"
    );

    let (_server, url) = serve(&repo);
    let home = d.path().join("device");
    let paths = Paths::under(&home);
    std::fs::create_dir_all(paths.shipped_tuf_root().parent().unwrap()).unwrap();
    std::fs::copy(repo.join("metadata/1.root.json"), paths.shipped_tuf_root()).unwrap();
    let (store, _) = Store::open(
        &paths,
        ClientConfig::new(&paths, &url, &format_install_seed(&[1; 32])).unwrap(),
    )
    .unwrap();
    store.refresh().await.unwrap();
    let offer = store.resolve("io.github.test.hello", None).await.unwrap();
    let v = store.download_and_verify(&offer).await.unwrap();
    let inst = store
        .install_bytes(
            &v.bytes,
            InstallSource::Catalog(Box::new(offer.custom.clone())),
        )
        .await
        .unwrap();
    assert_eq!(inst.version.to_string(), "1.0.0");

    // Publish 1.0.1 at 0 %, then roll it out; revoke 1.0.0; the client sees all of it.
    let check2 = d.path().join("check2.json");
    review(&other, &check2);
    ok(&[
        "add-package",
        r,
        other.to_str().unwrap(),
        "--review",
        check2.to_str().unwrap(),
        "--approved-by",
        "maint",
        "--source-commit",
        COMMIT,
        "--keys",
        k,
        "--rollout",
        "0",
    ]);
    store.refresh().await.unwrap();
    assert_eq!(
        store
            .resolve("io.github.test.hello", None)
            .await
            .unwrap()
            .version
            .to_string(),
        "1.0.0"
    );
    ok(&[
        "rollout",
        r,
        "io.github.test.hello",
        "1.0.1",
        "100",
        "--keys",
        k,
    ]);
    ok(&[
        "revoke",
        r,
        "io.github.test.hello",
        "--versions",
        "<1.0.1",
        "--reason",
        "Broken on SteamOS 3.7",
        "--keys",
        k,
    ]);
    ok(&[
        "revoke",
        r,
        "--provider",
        "oxp3-hw",
        "--versions",
        "<0.2.0",
        "--reason",
        "Fan revert bug",
        "--keys",
        k,
    ]);
    let out = ok(&["refresh-timestamp", r, "--keys", k]);
    assert!(out.contains("signed timestamp.json"), "{out}");
    let report = store.refresh().await.unwrap();
    assert_eq!(report.revoked_installed.len(), 1);
    assert_eq!(
        store
            .resolve("io.github.test.hello", None)
            .await
            .unwrap()
            .version
            .to_string(),
        "1.0.1"
    );
    assert!(store
        .revocations()
        .unwrap()
        .providers
        .is_refused("oxp3-hw", "0.1.0"));
    ok(&["verify", r]);
    // An expired timestamp makes verify fail.
    ok(&[
        "refresh-timestamp",
        r,
        "--keys",
        k,
        "--expires",
        "2020-01-01T00:00:00Z",
    ]);
    let (code, _, err) = run(&["verify", r]);
    assert_eq!(code, 1);
    assert!(err.contains("expired"), "{err}");
    ok(&["sign", r, "--keys", k, "--role", "timestamp"]);
    ok(&["verify", r]);
}

#[test]
fn key_ceremony_root_three_of_five() {
    let d = tempfile::tempdir().unwrap();
    let offline = d.path().join("offline");
    let online = d.path().join("online");
    let public = d.path().join("public");
    for p in [&offline, &online, &public] {
        std::fs::create_dir_all(p).unwrap();
    }
    let mut pubs: BTreeMap<String, PathBuf> = BTreeMap::new();
    for name in [
        "root-1",
        "root-2",
        "root-3",
        "root-4",
        "root-5",
        "targets",
        "plugins",
        "snapshot",
        "timestamp",
    ] {
        let (k, pem) = SoftKey::generate().unwrap();
        let dir = if name.starts_with("root") {
            &offline
        } else {
            &online
        };
        std::fs::write(dir.join(format!("{name}.pem")), pem).unwrap();
        let p = public.join(format!("{name}.pub.pem"));
        std::fs::write(&p, k.public_pem()).unwrap();
        pubs.insert(name.to_owned(), p);
    }
    let repo = d.path().join("repo");
    let req = d.path().join("root-1.request.json");
    // A bare relative request path (written into the working directory).
    let mut args: Vec<String> = vec![
        "init".into(),
        repo.to_str().unwrap().into(),
        "--ceremony".into(),
        "--request".into(),
        "root-1.request.json".into(),
    ];
    for i in 1..=5 {
        args.push("--root-key".into());
        args.push(pubs[&format!("root-{i}")].to_str().unwrap().into());
    }
    for role in ["targets", "plugins", "snapshot", "timestamp"] {
        args.push(format!("--{role}-key"));
        args.push(pubs[role].to_str().unwrap().into());
    }
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    ok_in(d.path(), &argv);
    assert!(req.exists());
    assert!(
        !repo.join("metadata/root.json").exists(),
        "nothing published before the ceremony"
    );
    let r = repo.to_str().unwrap();
    // Publishing needs the root first.
    assert_eq!(run(&["sign", r, "--keys", online.to_str().unwrap()]).0, 1);

    let sign = |i: usize| -> PathBuf {
        let out = d.path().join(format!("sig-{i}.json"));
        ok(&[
            "sign",
            "--request",
            req.to_str().unwrap(),
            "--key",
            offline.join(format!("root-{i}.pem")).to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ]);
        out
    };
    // A non-root key cannot sign the request.
    let (code, _, err) = run(&[
        "sign",
        "--request",
        req.to_str().unwrap(),
        "--key",
        online.join("targets.pem").to_str().unwrap(),
        "--out",
        d.path().join("x.json").to_str().unwrap(),
    ]);
    assert_eq!(code, 1, "{err}");
    let s1 = sign(1);
    let s4 = sign(4);
    let out = ok(&[
        "sign",
        r,
        "--root-signature",
        s1.to_str().unwrap(),
        "--root-signature",
        s4.to_str().unwrap(),
    ]);
    assert!(out.contains("2 of 3"), "{out}");
    // A forged signature (right key id, wrong bytes) is refused.
    let mut forged: serde_json::Value =
        serde_json::from_slice(&std::fs::read(sign(2)).unwrap()).unwrap();
    forged["sig"] = serde_json::Value::String("00".repeat(64));
    let fp = d.path().join("forged.json");
    std::fs::write(&fp, serde_json::to_vec(&forged).unwrap()).unwrap();
    assert_eq!(
        run(&["sign", r, "--root-signature", fp.to_str().unwrap()]).0,
        1
    );
    let s5 = sign(5);
    let out = ok(&["sign", r, "--root-signature", s5.to_str().unwrap()]);
    assert!(out.contains("published with 3 of 3"), "{out}");
    assert!(repo.join("metadata/1.root.json").exists());

    // The online keys create the first targets, snapshot and timestamp.
    let out = ok(&["sign", r, "--keys", online.to_str().unwrap()]);
    assert!(out.contains("timestamp.json version 1"), "{out}");
    let out = ok(&["verify", r]);
    assert!(out.contains("ok"), "{out}");
    let root: serde_json::Value =
        serde_json::from_slice(&std::fs::read(repo.join("metadata/root.json")).unwrap()).unwrap();
    assert_eq!(root["signed"]["roles"]["root"]["threshold"], 3);
    assert_eq!(
        root["signed"]["roles"]["root"]["keyids"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    assert_eq!(root["signatures"].as_array().unwrap().len(), 3);

    // Renewal: root version 2, same keys, signed offline the same way.
    let req2 = d.path().join("root-2.request.json");
    let out = ok(&[
        "sign",
        r,
        "--stage-root",
        "--request",
        req2.to_str().unwrap(),
    ]);
    assert!(out.contains("staged root version 2"), "{out}");
    let sign2 = |i: usize| -> String {
        let out = d.path().join(format!("sig2-{i}.json"));
        ok(&[
            "sign",
            "--request",
            req2.to_str().unwrap(),
            "--key",
            offline.join(format!("root-{i}.pem")).to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ]);
        out.to_str().unwrap().to_owned()
    };
    let (a1, a2, a3) = (sign2(1), sign2(2), sign2(3));
    let out = ok(&[
        "sign",
        r,
        "--root-signature",
        &a1,
        "--root-signature",
        &a2,
        "--root-signature",
        &a3,
    ]);
    assert!(
        out.contains("root version 2 published") && out.contains("current root's keys: 3 of 3"),
        "{out}"
    );
    assert!(repo.join("metadata/2.root.json").exists());
    let out = ok(&[
        "verify",
        r,
        "--root",
        repo.join("metadata/1.root.json").to_str().unwrap(),
    ]);
    assert!(out.contains("root v2"), "{out}");
}
