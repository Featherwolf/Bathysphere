// SPDX-License-Identifier: MIT
use super::*;
use crate::layers::Layer;
use serde_json::json;

fn v(s: &str) -> Version {
    Version::parse(s).unwrap()
}

fn r(s: &str) -> VersionReq {
    VersionReq::parse(s).unwrap()
}

/// Vectors computed independently with Python's hashlib:
/// `int.from_bytes(sha256(seed + id + version)[:2], "big") % 100`.
#[test]
fn rollout_matches_reference_vectors() {
    let seq: Vec<u8> = (0u8..32).collect();
    let cases: [(&[u8], &str, &str, u16); 5] = [
        (b"", "io.github.alice.notes", "1.2.0", 22),
        (&[0u8; 32], "io.github.alice.notes", "1.2.0", 56),
        (&seq, "io.github.alice.battery-notes", "1.2.0", 93),
        (&seq, "io.github.alice.battery-notes", "1.2.1", 57),
        (b"seed", "com.example.x", "2.0.0-beta.1+build.5", 42),
    ];
    for (seed, id, version, bucket) in cases {
        assert_eq!(rollout_bucket(seed, id, version), bucket, "{id} {version}");
        assert!(!in_rollout(seed, id, version, bucket as u8), "bucket < percent is strict");
        assert!(in_rollout(seed, id, version, bucket as u8 + 1));
        assert!(!in_rollout(seed, id, version, 0));
        assert!(in_rollout(seed, id, version, 100));
        assert!(in_rollout(seed, id, version, 255));
    }
}

#[test]
fn rollout_is_monotonic_and_roughly_uniform() {
    let mut counts = [0u32; 100];
    for i in 0u32..20_000 {
        let seed = i.to_be_bytes();
        let b = rollout_bucket(&seed, "io.github.alice.notes", "1.0.0");
        counts[b as usize] += 1;
        if i >= 500 {
            continue;
        }
        for p in 0..=100u8 {
            assert_eq!(in_rollout(&seed, "io.github.alice.notes", "1.0.0", p), b < u16::from(p));
        }
    }
    // 200 expected per bucket; the u16 % 100 bias is < 0.2 %, sampling noise ~ ±14.
    assert!(counts.iter().all(|&c| (120..=290).contains(&c)), "{counts:?}");
    let in_25: u32 = counts[..25].iter().sum();
    assert!((4600..=5400).contains(&in_25), "{in_25}");
}

#[test]
fn install_seed_codec() {
    let seed = [0xabu8; INSTALL_SEED_BYTES];
    let hex = format_install_seed(&seed);
    assert_eq!(hex.len(), 64);
    assert_eq!(parse_install_seed(&hex).unwrap(), seed.to_vec());
    assert_eq!(parse_install_seed(&hex.to_uppercase()), Err(StoreError::InstallSeed));
    assert_eq!(parse_install_seed("abcd"), Err(StoreError::InstallSeed));
}

#[test]
fn range_contains_agrees_with_semver_for_releases() {
    let reqs = [
        "*",
        "1",
        "1.2",
        "1.2.3",
        "=1",
        "=1.2",
        "=1.2.3",
        ">1",
        ">1.2",
        ">1.2.3",
        ">=1",
        ">=1.2",
        ">=1.2.3",
        "<1",
        "<1.2",
        "<1.2.3",
        "<=1",
        "<=1.2",
        "<=1.2.3",
        "~1",
        "~1.2",
        "~1.2.3",
        "^0",
        "^0.0",
        "^0.0.3",
        "^0.2",
        "^0.2.3",
        "^1",
        "^1.2",
        "^1.2.3",
        "1.*",
        "1.2.*",
        ">=1.0, <1.5",
        ">=1.2, <1.4",
        "~0.3",
        "^0.0.0",
        "<0.1",
    ];
    let mut versions = Vec::new();
    for ma in 0..3 {
        for mi in 0..5 {
            for pa in 0..5 {
                versions.push(Version::new(ma, mi, pa));
            }
        }
    }
    for req in reqs {
        let req = r(req);
        for ver in &versions {
            assert_eq!(range_contains(&req, ver), req.matches(ver), "{req} vs {ver}");
        }
    }
}

#[test]
fn range_contains_covers_prereleases_by_precedence() {
    let cases = [
        ("<1.2.1", "1.2.1-beta.1", true),
        ("<1.2.1", "1.0.0-rc.1", true),
        ("<=1.2.1", "1.2.1-beta", true),
        ("<1.2", "1.2.0-alpha", true),
        (">=1.2.0", "1.2.0-rc.1", true),
        (">=1.2.0", "1.1.9-rc.1", false),
        (">1.2.0", "1.2.1-alpha", true),
        (">1.2.0", "1.2.0-alpha", false),
        ("^1.2.3", "1.9.0-beta", true),
        ("^1.2.3", "2.0.0-alpha", false),
        ("~1.2", "1.2.5-x", true),
        ("~1.2", "1.3.0-x", false),
        ("=1.2.3", "1.2.3-x", false),
        ("=1.2.3-x", "1.2.3-x", true),
        ("=1.2", "1.2.7-x", true),
        ("1.*", "1.4.0-x", true),
        ("1.*", "2.0.0-x", false),
        ("*", "0.0.1-x", true),
        (">=1.0.0-beta.2", "1.0.0-beta.10", true),
        (">=1.0.0-beta.2", "1.0.0-beta.1", false),
    ];
    for (req, ver, expected) in cases {
        assert_eq!(range_contains(&r(req), &v(ver)), expected, "{req} contains {ver}");
    }
    // Build metadata is ignored.
    assert!(range_contains(&r("=1.2.3"), &v("1.2.3+build.7")));
}

#[test]
fn revocations() {
    let json = json!({"revoked": [
        {"id": "io.github.alice.notes", "versions": "<1.2.1", "reason": "data loss", "action": "disable"},
        {"id": "io.github.alice.notes", "versions": "=1.1.0", "reason": "malware", "action": "uninstall"},
        {"id": "io.github.bob.timer", "versions": "*", "reason": "abandoned", "action": "disable"}
    ]});
    let revs: Revocations = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(serde_json::to_value(&revs).unwrap(), json);
    assert_eq!(revs.find("io.github.alice.notes", &v("1.1.0")).unwrap().action, RevocationAction::Uninstall);
    assert_eq!(revs.find("io.github.alice.notes", &v("1.2.0")).unwrap().reason, "data loss");
    assert_eq!(revs.find("io.github.alice.notes", &v("1.2.1-rc.1")).unwrap().action, RevocationAction::Disable);
    assert!(!revs.is_revoked("io.github.alice.notes", &v("1.2.1")));
    assert!(revs.is_revoked("io.github.bob.timer", &v("9.9.9-x")));
    assert!(!revs.is_revoked("io.github.carol.x", &v("1.0.0")));
    let bad = json!({"revoked": [{"id": "x", "versions": "*", "reason": "", "action": "disable"}]});
    assert!(serde_json::from_value::<Revocations>(bad).is_err(), "invalid plugin id");
    let bad = json!({"revoked": [{"id": "a.b.c", "versions": "*", "reason": "", "action": "delete"}]});
    assert!(serde_json::from_value::<Revocations>(bad).is_err(), "unknown action");
    // Strict: unknown fields, blank or overlong reasons and bad provider names are errors.
    let provider = json!({"name": "oxp3-hw", "versions": "<0.2.0", "reason": "writes the wrong fan register"});
    let mut with = json.clone();
    with["providers"] = json!([provider]);
    let revs = Revocations::parse(with.to_string().as_bytes()).unwrap();
    assert_eq!(serde_json::to_value(&revs).unwrap(), with);
    assert_eq!(revs.find_provider("oxp3-hw", &v("0.1.0")).unwrap().reason, "writes the wrong fan register");
    assert!(revs.find_provider("oxp3-hw", &v("0.2.0")).is_none());
    assert!(revs.find_provider("oxp3-hw", &v("0.2.0-rc.1")).is_some(), "pre-releases inside the range");
    assert!(revs.find_provider("other", &v("0.1.0")).is_none());
    assert!(serde_json::to_value(Revocations::default()).unwrap().get("providers").is_none());
    for (ptr, bad) in [
        ("/extra", json!(1)),
        ("/revoked/0/extra", json!(1)),
        ("/revoked/0/reason", json!("  ")),
        ("/revoked/0/reason", json!("r".repeat(301))),
        ("/revoked/0/reason", json!("a\u{7}b")),
        ("/providers/0/name", json!("OXP3-HW")),
        ("/providers/0/name", json!("-x")),
        ("/providers/0/name", json!("a".repeat(33))),
        ("/providers/0/versions", json!("nope")),
        ("/providers/0/reason", json!("")),
        ("/providers/0/x", json!(1)),
    ] {
        let mut b = with.clone();
        let (parent, key) = ptr.rsplit_once('/').unwrap();
        let target = if parent.is_empty() { &mut b } else { b.pointer_mut(parent).unwrap() };
        target[key] = bad.clone();
        assert!(Revocations::parse(b.to_string().as_bytes()).is_err(), "{ptr}: {bad}");
    }
    assert!(is_provider_name("oxp3-hw") && is_provider_name("a") && !is_provider_name("") && !is_provider_name("a_b"));
    let twice = r#"{"revoked": [{"id": "a.b.c", "versions": "*", "reason": "x", "action": "disable", "action": "uninstall"}]}"#;
    assert!(Revocations::parse(twice.as_bytes()).unwrap_err().contains("/revoked/0/action"));
}

/// Found while verifying the strict decoders: decoding through a `serde_json::Map` kept the last
/// copy of a repeated top-level member, so `{"revoked": [entry], "revoked": []}` revoked nothing.
/// The plain serde path refuses it now, as the derived decoder before it did; arrays stay refused.
#[test]
fn revocations_refuse_a_repeated_member_on_the_plain_serde_path() {
    let entry = r#"{"id": "a.b.c", "versions": "*", "reason": "malware", "action": "uninstall"}"#;
    let twice = format!(r#"{{"revoked": [{entry}], "revoked": []}}"#);
    let e = serde_json::from_str::<Revocations>(&twice).unwrap_err();
    assert!(e.to_string().contains("duplicate field `revoked`"), "{e}");
    assert!(Revocations::parse(twice.as_bytes()).is_err());
    let providers_twice = r#"{"revoked": [], "providers": [], "providers": []}"#;
    assert!(serde_json::from_str::<Revocations>(providers_twice).is_err());
    assert!(serde_json::from_str::<Revocations>(&format!("[[{entry}], []]")).is_err(), "an array is not an object");
    assert_eq!(serde_json::from_str::<Revocations>(&format!(r#"{{"revoked": [{entry}]}}"#)).unwrap().revoked.len(), 1);
    // A JSON `Value` (already deduplicated) still decodes.
    let v: serde_json::Value = serde_json::from_str(&format!(r#"{{"revoked": [{entry}]}}"#)).unwrap();
    assert_eq!(serde_json::from_value::<Revocations>(v).unwrap().revoked.len(), 1);
}

#[test]
fn catalog_parse_refuses_repeated_members() {
    let entry = json!({"id": "a.b.c", "name": "N", "description": "D", "versions": [
        {"version": "1.0.0", "api": "^1.1", "robustness": "outsideSteam"}
    ]});
    let ok = json!({"catalogVersion": 1, "plugins": [entry]}).to_string();
    let c = Catalog::parse(ok.as_bytes()).unwrap();
    assert_eq!(c.plugins.len(), 1);
    // The derived decoder refuses a repeated field it reads; `parse` also refuses repeated
    // members it would ignore or keep in a map.
    let twice = ok.replacen("\"plugins\"", "\"plugins\":[],\"plugins\"", 1);
    assert!(serde_json::from_str::<Catalog>(&twice).is_err());
    assert!(matches!(Catalog::parse(twice.as_bytes()), Err(StoreError::Invalid { field, .. }) if field == "/plugins"));
    let unknown_twice = ok.replacen("{\"catalogVersion\"", "{\"x\":1,\"x\":2,\"catalogVersion\"", 1);
    assert!(serde_json::from_str::<Catalog>(&unknown_twice).is_ok(), "unknown members are ignored by the derive");
    assert!(Catalog::parse(unknown_twice.as_bytes()).is_err());
    assert!(Catalog::parse(b"\xff").is_err());
    assert!(matches!(Catalog::parse(br#"{"catalogVersion": 2, "plugins": []}"#), Err(StoreError::CatalogVersion(2))));
}

fn manifest() -> Manifest {
    Manifest::from_value(&json!({
        "manifestVersion": 1, "id": "io.github.alice.notes", "name": "Notes", "version": "1.2.0",
        "description": "d", "api": "^1.0", "permissions": ["storage", "network"], "network": ["api.example.com"],
        "contributes": {"panels": [{"id": "main", "title": "Main"}]}
    }))
    .unwrap()
}

fn review() -> Review {
    Review { report_target: "reviews/io.github.alice.notes-1.2.0.json".into(), approved_by: "alice".into(), date: "2026-11-01".into() }
}

#[test]
fn target_custom_metadata() {
    let m = manifest();
    let t = TargetCustom::from_manifest(&m, "a".repeat(40), review(), Rollout { percent: 25, since: "2026-11-02".into() });
    t.validate().unwrap();
    t.verify_manifest(&m).unwrap();
    assert_eq!(t.layers, LayerSet::of(&[Layer::L1]));
    let v = serde_json::to_value(&t).unwrap();
    assert_eq!(
        v,
        json!({
            "id": "io.github.alice.notes", "version": "1.2.0", "api": "^1.0",
            "permissions": ["storage", "network"], "network": ["api.example.com"],
            "robustness": "outsideSteam", "layers": ["l1"], "sourceCommit": "a".repeat(40),
            "review": {"reportTarget": "reviews/io.github.alice.notes-1.2.0.json", "approvedBy": "alice", "date": "2026-11-01"},
            "rollout": {"percent": 25, "since": "2026-11-02"}
        })
    );
    let back: TargetCustom = serde_json::from_value(v).unwrap();
    assert_eq!(back, t);
    assert_eq!(t.offered(&[0u8; 32]), in_rollout(&[0u8; 32], "io.github.alice.notes", "1.2.0", 25));
    assert_eq!(t.to_catalog_version().version, m.version);

    let mut other = m.clone();
    other.version = Version::new(1, 2, 1);
    assert_eq!(t.verify_manifest(&other), Err(StoreError::Mismatch { field: "version" }));
    let mut other = m.clone();
    other.permissions.push(Permission::Secrets);
    assert_eq!(t.verify_manifest(&other), Err(StoreError::Mismatch { field: "permissions" }));
    let mut reordered = m.clone();
    reordered.permissions.reverse();
    assert!(t.verify_manifest(&reordered).is_ok(), "permission order does not matter");

    let mut bad = t.clone();
    bad.source_commit = "xyz".into();
    assert!(bad.validate().is_err());
    let mut bad = t.clone();
    bad.rollout.percent = 101;
    assert!(bad.validate().is_err());
    let mut bad = t.clone();
    bad.robustness = Robustness::MayPause;
    assert!(bad.validate().is_err());
    let mut bad = t.clone();
    bad.rollout.since = "yesterday".into();
    assert!(bad.validate().is_err());
    let mut ok = t.clone();
    ok.rollout.since = "2026-11-02T10:00:00Z".into();
    ok.source_commit = "b".repeat(64);
    assert!(ok.validate().is_ok());
}

#[test]
fn phase_d_fields_are_in_the_metadata_and_must_match() {
    let m = Manifest::from_value(&json!({
        "manifestVersion": 1, "id": "io.github.alice.notes", "name": "Notes", "version": "1.2.0", "description": "d", "api": "^1.2",
        "backend": "main.py", "programs": ["/usr/bin/ffprobe", "bin/hrir-convert"],
        "actions": [{"id": "ntp-on", "title": "Set the clock automatically", "type": "time.ntp-on", "params": {}}],
        "upstream": {"repo": "https://github.com/alice/notes-decky", "commit": "0123456789abcdef0123456789abcdef01234567"},
        "permissions": ["steam.shim"], "steamWrites": [{"method": "Apps.SetAppResolutionOverride"}],
        "contributes": {"routes": [{"id": "big", "title": "Big view", "path": "/notes/:appid"}]}
    }))
    .unwrap();
    let t = TargetCustom::from_manifest(&m, "a".repeat(40), review(), Rollout { percent: 100, since: "2026-11-02".into() });
    t.validate().unwrap();
    t.verify_manifest(&m).unwrap();
    let v = serde_json::to_value(&t).unwrap();
    assert_eq!(v["backend"], json!(true));
    assert_eq!(v["programs"], json!(["/usr/bin/ffprobe", "bin/hrir-convert"]));
    assert_eq!(v["actions"], json!([{"id": "ntp-on", "title": "Set the clock automatically", "type": "time.ntp-on", "params": {}}]));
    assert_eq!(
        v["upstream"],
        json!({"repo": "https://github.com/alice/notes-decky", "commit": "0123456789abcdef0123456789abcdef01234567"})
    );
    assert_eq!(serde_json::from_value::<TargetCustom>(v).unwrap(), t);
    let cv = t.to_catalog_version();
    assert_eq!((cv.backend, &cv.programs, &cv.actions, &cv.upstream), (true, &m.programs, &m.actions, &m.upstream));
    assert_eq!((&cv.steam_writes, &cv.routes), (&m.steam_writes, &m.contributes.routes));
    let mut reordered = m.clone();
    reordered.programs.reverse();
    assert!(t.verify_manifest(&reordered).is_ok(), "program order does not matter");
    // A package that runs more, or other, than its signed metadata says is refused, field by field.
    let mut no_backend = m.clone();
    no_backend.backend = None;
    let mut more_programs = m.clone();
    more_programs.programs.push("bin/other".into());
    let mut other_action = m.clone();
    other_action.actions[0].params.insert("unit".into(), json!("sshd.service"));
    let mut no_upstream = m.clone();
    no_upstream.upstream = None;
    let mut background = m.clone();
    background.steam_writes[0].background = true;
    let mut other_route = m.clone();
    other_route.contributes.routes[0].path = "/notes".into();
    let pairs = [(no_backend, "backend"), (more_programs, "programs"), (other_action, "actions"), (no_upstream, "upstream")];
    for (other, field) in pairs.into_iter().chain([(background, "steamWrites"), (other_route, "routes")]) {
        assert_eq!(t.verify_manifest(&other), Err(StoreError::Mismatch { field }));
    }
}

#[test]
fn catalog_index() {
    let m = manifest();
    let tv = TargetCustom::from_manifest(&m, "a".repeat(40), review(), Rollout { percent: 100, since: "2026-11-02".into() });
    let mut newer = tv.to_catalog_version();
    newer.version = v("2.0.0");
    newer.api = r("^2.0");
    let catalog = Catalog {
        catalog_version: CATALOG_VERSION,
        plugins: vec![CatalogEntry {
            id: m.id.clone(),
            name: m.name.clone(),
            description: "Keep notes per game.".into(),
            authors: vec!["alice".into()],
            categories: vec!["utilities".into()],
            icon: Some(icon_target(&m.id)),
            versions: vec![newer, tv.to_catalog_version()],
        }],
    };
    catalog.validate().unwrap();
    let json = serde_json::to_value(&catalog).unwrap();
    assert_eq!(json["catalogVersion"], 1);
    assert_eq!(json["plugins"][0]["icon"], "icons/io.github.alice.notes.png");
    assert_eq!(serde_json::from_value::<Catalog>(json).unwrap(), catalog);

    let e = catalog.get("io.github.alice.notes").unwrap();
    assert_eq!(e.newest_compatible(&crate::HOST_API_VERSION, |_| true).unwrap().version, v("1.2.0"));
    assert!(e.newest_compatible(&crate::HOST_API_VERSION, |cv| cv.version != v("1.2.0")).is_none());
    assert!(e.matches_search("NOTES", None));
    assert!(e.matches_search("alice", Some("utilities")));
    assert!(!e.matches_search("alice", Some("games")));
    assert!(e.matches_search("  ", None));
    assert!(!e.matches_search("timer", None));

    assert_eq!(package_target(&m.id, &m.version), "packages/io.github.alice.notes/io.github.alice.notes-1.2.0.bpk");
    let mut dup = catalog.clone();
    dup.plugins.push(dup.plugins[0].clone());
    assert!(dup.validate().is_err());
    let mut wrong = catalog.clone();
    wrong.catalog_version = 2;
    assert_eq!(wrong.validate(), Err(StoreError::CatalogVersion(2)));
    let mut empty = catalog.clone();
    empty.plugins[0].versions.clear();
    assert!(empty.validate().is_err());
}

#[test]
fn revocation_ranges_at_u64_limits_do_not_overflow() {
    // semver components are u64; bumping the last part of `1.18446744073709551615` must carry
    // (to 2.0.0) or mean "no upper bound", never panic or wrap to 0.
    const M: &str = "18446744073709551615";
    let v = |s: &str| Version::parse(s).unwrap();
    let cases: &[(String, &[(&str, bool)])] = &[
        (format!(">1.{M}"), &[("2.0.0", true), ("1.5.0", false), ("1.0.0", false)]),
        (format!("<=1.{M}"), &[("1.18446744073709551615.7", true), ("1.0.0", true), ("2.0.0", false), ("2.0.0-rc.1", false)]),
        (format!("~1.{M}"), &[("1.18446744073709551615.3", true), ("2.0.0-0", false), ("1.2.0", false)]),
        (format!("^0.{M}"), &[("0.18446744073709551615.9", true), ("1.0.0", false)]),
        (format!("^0.0.{M}"), &[("0.0.18446744073709551615", true), ("0.1.0", false)]),
        (format!(">{M}"), &[("18446744073709551615.18446744073709551615.18446744073709551615", false), ("1.0.0", false)]),
        (format!("^{M}"), &[("18446744073709551615.5.0", true), ("18446744073709551614.0.0", false)]),
        (format!("={M}"), &[("18446744073709551615.3.0", true), ("1.0.0", false)]),
        (format!("{M}.*"), &[("18446744073709551615.0.1", true), ("1.0.0", false)]),
        (format!("<=1.2.{M}"), &[("1.2.18446744073709551615", true), ("1.3.0", false)]),
        (format!(">1.2.{M}"), &[("1.3.0", true), ("1.2.18446744073709551615", false)]),
    ];
    for (range, expect) in cases {
        let req = VersionReq::parse(range).unwrap();
        for (version, covered) in *expect {
            assert_eq!(range_contains(&req, &v(version)), *covered, "{range} ∋ {version}");
        }
    }
}

#[test]
fn package_assets() {
    let ok = [
        ("manifest.json", 10),
        ("main.js", 100),
        ("assets/icon.png", 10),
        ("assets/warm.cube", 10),
        ("assets/a/b.jpeg", 1),
        ("assets/strings.json", 1),
        ("assets/notes.txt", 1),
        ("assets/x.webp", 1),
        ("assets/x.jpg", 1),
        ("i18n/de.json", 1),
    ];
    assert_eq!(check_package_assets(ok), Ok(()));
    for bad in ["assets/shader.fx", "assets/x.js", "assets/x.PNG", "assets/noext", "assets/.png", "assets/x.png.zip", "assets/dir/.json"] {
        assert!(check_package_assets([(bad, 1)]).is_err(), "{bad}");
    }
    assert!(check_package_assets([("assets/a.png", MAX_ASSETS_BYTES), ("assets/b.png", 0)]).is_ok());
    assert!(check_package_assets([("assets/a.png", MAX_ASSETS_BYTES), ("assets/b.png", 1)]).is_err());
    // Files outside assets/ are not asset files (main.js and i18n have their own rules).
    assert!(check_package_assets([("README.md", 1), ("x.fx", 1)]).is_ok());
    // The list matches §3.1 (plus jpeg, which §3.2 and §6.2 accept for icons and images).
    let spec = include_str!("../../../../docs/spec/SPEC.md");
    let line = spec.lines().find(|l| l.starts_with("assets/")).unwrap();
    for ext in ASSET_EXTENSIONS.iter().filter(|e| **e != "jpeg") {
        assert!(line.contains(ext), "{ext}: {line}");
    }
}
