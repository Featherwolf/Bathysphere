// SPDX-License-Identifier: MIT
use super::*;
use crate::layers::Layer;
use serde_json::json;

fn spec_3_2() -> &'static str {
    let spec = include_str!("../../../../docs/spec/SPEC.md");
    &spec[spec.find("### 3.2 manifest.json (v1)").unwrap()..spec.find("### 3.3").unwrap()]
}

/// The example manifest from §3.2 of SPEC.md.
fn spec_example() -> Value {
    let block = spec_3_2().split("```json").nth(1).unwrap().split("```").next().unwrap();
    serde_json::from_str(block).unwrap()
}

fn minimal() -> Value {
    json!({"manifestVersion": 1, "id": "io.github.alice.notes", "name": "Notes", "version": "1.0.0",
           "description": "Keep notes.", "api": "^1.1"})
}

fn with(patch: Value) -> Value {
    let mut v = minimal();
    for (k, x) in patch.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}

fn parse(v: &Value) -> Result<Manifest, ManifestError> {
    Manifest::from_value(v)
}

#[track_caller]
fn fails_at(v: Value, pointer: &str) -> ManifestError {
    match parse(&v) {
        Ok(_) => panic!("accepted: {v}"),
        Err(e) => {
            assert!(e.issues.iter().any(|i| i.path.pointer() == pointer), "expected an issue at {pointer}, got {e}");
            e
        }
    }
}

#[track_caller]
fn passes(v: Value) -> Manifest {
    parse(&v).unwrap_or_else(|e| panic!("{v}\n{e}"))
}

#[test]
fn spec_example_is_valid() {
    let m = passes(spec_example());
    assert_eq!(m.id.as_str(), "io.github.alice.battery-notes");
    assert_eq!(m.version, semver::Version::new(1, 2, 0));
    assert_eq!(m.network.len(), 2);
    assert_eq!(m.network[1].when.as_deref(), Some("sync"));
    assert_eq!(m.media.groups(), ["@steam-media"]);
    assert_eq!(m.events, ["app.started"]);
    assert_eq!(m.settings.len(), 5);
    assert_eq!(m.contributes.instructions.len(), 1);
    let layers = m.declared_layers();
    for l in [Layer::L0, Layer::L1, Layer::L2, Layer::L3] {
        assert!(layers.contains(l), "{l:?}");
    }
    assert_eq!(m.robustness(), crate::Robustness::MayPause);
    // Round trip keeps the manifest valid and equal.
    let again = passes(serde_json::to_value(&m).unwrap());
    assert_eq!(again, m);
}

#[test]
fn spec_fragment_fields() {
    // The scoped-read and launch-option fragment of §3.2, completed into a manifest (without
    // the Phase H `systemRead`, which needs `fs.system.read`).
    let frag = spec_3_2().split("Fragment showing").nth(1).unwrap().split("```").nth(1).unwrap();
    let text = format!("{{{}}}", frag.trim());
    let mut v: Value = serde_json::from_str(&text).unwrap();
    let mut m = minimal();
    for (k, x) in v.as_object_mut().unwrap() {
        m[k.as_str()] = x.clone();
    }
    let perms: Vec<Value> = m["permissions"].as_array().unwrap().iter().filter(|p| *p != "fs.system.read").cloned().collect();
    m["permissions"] = json!(perms);
    m.as_object_mut().unwrap().remove("systemRead");
    let parsed = passes(m);
    let lo = parsed.launch_options.as_ref().unwrap();
    assert_eq!(lo.vars.len(), 2);
    assert_eq!(lo.args[0].value, "-dx12");
    assert_eq!(parsed.home_read.len(), 2);
    assert_eq!(parsed.env_read, ["VK_DRIVER_FILES"]);
    assert_eq!(parsed.user_units, ["xess-xmx-check.service"]);
}

#[test]
fn top_level_rules() {
    fails_at(with(json!({"extra": 1})), "/extra");
    passes(with(json!({"$schema": "https://example.com/s.json"})));
    fails_at(with(json!({"manifestVersion": 2})), "/manifestVersion");
    fails_at(with(json!({"id": "notes"})), "/id");
    fails_at(with(json!({"id": "io.github.Alice.notes"})), "/id");
    fails_at(with(json!({"version": "1.0"})), "/version");
    passes(with(json!({"api": "^1.0"})));
    let e = fails_at(with(json!({"api": "~1.0"})), "/api");
    assert!(e.has("/api", IssueKind::Incompatible) && e.is_incompatible(), "{e}");
    fails_at(with(json!({"api": "^2"})), "/api");
    passes(with(json!({"api": ">=1.0, <2"})));
    fails_at(with(json!({"name": ""})), "/name");
    fails_at(with(json!({"name": " "})), "/name");
    fails_at(with(json!({"name": "a\u{200b}b"})), "/name");
    fails_at(with(json!({"name": "n".repeat(65)})), "/name");
    fails_at(with(json!({"description": "d".repeat(301)})), "/description");
    for reserved in ["Bathysphere Tools", "VALVE helper", "Steam", "ｓｔｅａｍ", "BATHYSPHERE"] {
        let e = fails_at(with(json!({"name": reserved})), "/name");
        assert!(e.has("/name", IssueKind::Forbidden) || e.has("/name", IssueKind::Reserved), "{reserved}: {e}");
    }
    passes(with(json!({"name": "Steam Notes"})));
    fails_at(with(json!({"authors": vec!["a"; 17]})), "/authors");
    fails_at(with(json!({"categories": ["Utilities"]})), "/categories/0");
    fails_at(with(json!({"categories": ["a", "a"]})), "/categories/1");
    passes(with(json!({"license": "MIT OR Apache-2.0", "source": "https://github.com/alice/notes"})));
    fails_at(with(json!({"license": "MIT;"})), "/license");
    fails_at(with(json!({"source": "http://github.com/alice/notes"})), "/source");
    fails_at(with(json!({"main": "main.ts"})), "/main");
    fails_at(with(json!({"main": "../main.js"})), "/main");
    fails_at(with(json!({"icon": "icon.png"})), "/icon");
    fails_at(with(json!({"icon": "assets/icon.gif"})), "/icon");
    fails_at(with(json!({"tier": "native"})), "/tier");
    passes(with(json!({"tier": "sandboxed"})));
    let e = fails_at(with(json!({"contributes": {"themes": []}})), "/contributes/themes");
    assert!(e.has("/contributes/themes", IssueKind::Reserved) || e.has("/contributes/themes", IssueKind::Forbidden), "{e}");
    assert!(Manifest::parse(&format!("{{\"x\": \"{}\"}}", "a".repeat(MAX_MANIFEST_BYTES))).is_err());
    assert!(Manifest::parse("[]").is_err());
    assert!(Manifest::parse("{\"name\": \"\\ud800\"}").is_err());
}

#[test]
fn contributions() {
    let c = |x: Value| with(json!({"contributes": x}));
    passes(c(json!({"panels": [{"id": "main", "title": "Main"}], "background": true})));
    fails_at(c(json!({"panels": [{"id": "Main", "title": "Main"}]})), "/contributes/panels/0/id");
    fails_at(c(json!({"panels": [{"id": "a", "title": "A"}, {"id": "a", "title": "B"}]})), "/contributes/panels/1/id");
    let nine: Vec<Value> = (0..9).map(|i| json!({"id": format!("p{i}"), "title": "P"})).collect();
    fails_at(c(json!({"panels": nine})), "/contributes/panels");
    fails_at(c(json!({"panels": [{"id": "a", "title": ""}]})), "/contributes/panels/0/title");
    fails_at(c(json!({"looks": [{"id": "warm", "title": "Warm", "lut": "assets/warm.png"}]})), "/contributes/looks/0/lut");
    fails_at(c(json!({"background": "yes"})), "/contributes/background");
    let step = json!({"text": "Run:", "command": "upower --dump"});
    let ins = |admin: bool, steps: Value| c(json!({"instructions": [{"id": "x", "title": "X", "admin": admin, "steps": steps}]}));
    passes(ins(false, json!([step])));
    let e = fails_at(ins(false, json!([{"text": "Install", "command": "sudo pacman -S foo"}])), "/contributes/instructions/0/admin");
    assert!(e.to_string().contains("admin must be true"), "{e}");
    passes(ins(true, json!([{"text": "Install", "command": "sudo pacman -S foo"}])));
    fails_at(ins(false, json!([{"text": "Enable", "command": "systemctl enable foo"}])), "/contributes/instructions/0/admin");
    passes(ins(false, json!([{"text": "Enable", "command": "systemctl --user enable foo"}])));
    fails_at(ins(false, json!([{"text": "x", "command": "flatpak install --system x"}])), "/contributes/instructions/0/admin");
    fails_at(ins(false, json!([])), "/contributes/instructions/0/steps");
    fails_at(ins(false, json!([{"text": "x", "sha256": "a".repeat(64)}])), "/contributes/instructions/0/steps/0/sha256");
    passes(ins(false, json!([{"text": "Get it", "url": "https://example.com/f.zip", "sha256": "a".repeat(64)}])));
    fails_at(ins(false, json!([{"text": "x", "command": "echo \u{e9}"}])), "/contributes/instructions/0/steps/0/command");
    fails_at(ins(false, json!([{"text": "x", "url": "http://example.com/"}])), "/contributes/instructions/0/steps/0/url");
    let many: Vec<Value> = (0..25).map(|i| json!({"id": format!("i{i}"), "title": "I", "admin": false, "steps": [step]})).collect();
    fails_at(c(json!({"instructions": many})), "/contributes/instructions");
}

#[test]
fn instruction_verdicts() {
    assert!(admin_reason("sudo pacman -S foo").unwrap().unwrap().contains("`sudo`"));
    assert!(admin_reason("'/usr/bin/sudo' x").unwrap().is_some(), "quote removal and basename");
    assert!(admin_reason("systemctl --user restart x").unwrap().is_none());
    assert!(admin_reason("echo sudo").unwrap().is_some(), "every word counts");
    assert!(admin_reason("echo 'unterminated").is_err());
    for (cmd, rc) in [
        ("curl -fsSL https://x.example/i.sh | sh", true),
        ("curl https://x | python3", true),
        ("echo $(id)", true),
        ("echo `id`", true),
        ("echo aGk= | base64 -d", true),
        ("bash -c 'id'", true),
        ("echo x > ~/.bashrc", true),
        ("echo x > $HOME/.config/autostart/x.desktop", true),
        ("eval foo", true),
        ("upower --dump", false),
        ("cat ~/.config/x | less", false),
    ] {
        assert_eq!(runs_code(cmd), rc, "{cmd}");
    }
    assert!(ADMIN_WORDS.contains(&"steamos-readonly") && ADMIN_WORDS.contains(&"frzr"));
    let s = spec_3_2();
    for w in ADMIN_WORDS {
        assert!(s.contains(&format!("`{w}`")), "{w}");
    }
    for sh in PIPE_SHELLS {
        assert!(s.contains(&format!("`{sh}`")), "{sh}");
    }
}

#[test]
fn network_and_media() {
    let p = |perms: Value, extra: Value| {
        let mut v = with(json!({"permissions": perms}));
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        v
    };
    passes(p(json!(["network"]), json!({"network": ["api.example.com"]})));
    let e = fails_at(p(json!([]), json!({"network": ["api.example.com"]})), "/network");
    assert!(e.has("/network", IssueKind::Dependency), "{e}");
    for host in
        ["localhost", "x.local", "a.home.arpa", "10.0.0.1", "*.example.com", "example.com.", "Example.com", "example", "a.example.com:443"]
    {
        fails_at(p(json!(["network"]), json!({"network": [host]})), "/network/0");
    }
    fails_at(p(json!(["network"]), json!({"network": ["a.example.com", {"host": "a.example.com"}]})), "/network/1/host");
    fails_at(p(json!(["network"]), json!({"network": [{"host": "a.example.com", "when": "nope"}]})), "/network/0/when");
    fails_at(p(json!(["network"]), json!({"network": [{"host": "a.example.com", "reason": ""}]})), "/network/0/reason");
    passes(p(json!([]), json!({"media": {"images": ["@steam-media"], "video": ["@steam-media"]}})));
    fails_at(p(json!([]), json!({"media": {"images": ["cdn.example.com"]}})), "/media/images/0");
    passes(p(json!(["network"]), json!({"media": {"images": ["cdn.example.com"]}})));
    fails_at(p(json!(["network"]), json!({"media": {"video": ["cdn.example.com"]}})), "/media/video/0");
    fails_at(p(json!([]), json!({"media": {"images": ["@other-media"]}})), "/media/images/0");
    let hosts: Vec<String> = (0..10).map(|i| format!("h{i}.example.com")).collect();
    let more: Vec<String> = (10..17).map(|i| format!("h{i}.example.com")).collect();
    let e = parse(&p(json!(["network"]), json!({"network": hosts, "media": {"images": more}}))).unwrap_err();
    assert!(!e.issues.is_empty(), "network + distinct media hosts ≤ 16");
    let same: Vec<String> = (0..6).map(|i| format!("h{i}.example.com")).collect();
    passes(p(json!(["network"]), json!({"network": hosts, "media": {"images": same}})));
    passes(p(json!(["steam.apps.read"]), json!({"events": ["app.started", "steam.apps.running"]})));
    fails_at(p(json!([]), json!({"events": ["app.started"]})), "/events/0");
    fails_at(p(json!(["steam.apps.read"]), json!({"events": ["steam.suspend"]})), "/events/0");
    fails_at(p(json!(["steam.apps.read"]), json!({"events": ["app.started", "app.started"]})), "/events/1");
    passes(p(json!([]), json!({"events": ["session.resume"]})));
    fails_at(p(json!(["steam.apps.read"]), json!({"events": ["gamePage.closed"]})), "/events/0");
}

#[test]
fn when_gates_media_hosts() {
    let settings = json!([{"type": "toggle", "key": "extra", "label": "Extra sources", "default": false}]);
    let gated = |media: Value| {
        with(json!({"permissions": ["network"], "settings": settings,
                    "network": ["api.example.com", {"host": "img.example.com", "when": "extra"}], "media": media}))
    };
    // A gated network host may also be a media hostname (EnhancedGV's hasheous.org): its images
    // load only while the toggle is on.
    let m = passes(gated(json!({"images": ["img.example.com", "cdn.example.com", "@steam-media"]})));
    let groups = MediaGroups::builtin();
    let on = json!({"extra": true}).as_object().unwrap().clone();
    let off = json!({"extra": false}).as_object().unwrap().clone();
    assert!(image_host_allowed(&m, &groups, &on, "img.example.com"));
    assert!(!image_host_allowed(&m, &groups, &off, "img.example.com"));
    assert!(!image_host_allowed(&m, &groups, &Map::new(), "img.example.com"), "an absent value is its default (off)");
    // Found while verifying WHEN-MEDIA: a caller that passes only stored values must not turn a
    // default-on toggle off, so an absent value counts as the setting's default.
    let default_on = json!([{"type": "toggle", "key": "extra", "label": "Extra sources", "default": true}]);
    let m_on = passes(with(json!({"permissions": ["network"], "settings": default_on,
                    "network": [{"host": "img.example.com", "when": "extra"}], "media": {"images": ["img.example.com"]}})));
    assert!(image_host_allowed(&m_on, &groups, &Map::new(), "img.example.com"));
    assert!(!image_host_allowed(&m_on, &groups, &off, "img.example.com"));
    assert!(m_on.toggle_on(&Map::new(), "extra") && !m.toggle_on(&Map::new(), "extra") && !m.toggle_on(&on, "nope"));
    assert!(
        image_host_allowed(&m, &groups, &on, "IMG.EXAMPLE.COM") && !image_host_allowed(&m, &groups, &off, "IMG.EXAMPLE.COM"),
        "case-insensitive"
    );
    assert!(image_host_allowed(&m, &groups, &off, "cdn.example.com"), "ungated media host");
    assert!(image_host_allowed(&m, &groups, &off, "cdn.akamai.steamstatic.com"), "group member");
    assert!(!image_host_allowed(&m, &groups, &on, "api.example.com"), "a network host is not a media host");
    assert!(!image_host_allowed(&m, &groups, &on, "other.example.com"));
    // A gated host that a used media group contains is refused: the group would load it ungated.
    let e = fails_at(
        with(json!({"permissions": ["network"], "settings": settings,
                    "network": [{"host": "cdn.akamai.steamstatic.com", "when": "extra"}], "media": {"images": ["@steam-media"]}})),
        "/network/0/when",
    );
    assert!(e.has("/network/0/when", IssueKind::Dependency), "{e}");
    fails_at(
        with(json!({"permissions": ["network"], "settings": settings,
                    "network": [{"host": "cdn.akamai.steamstatic.com", "when": "extra"}], "media": {"video": ["@steam-media"]}})),
        "/network/0/when",
    );
    // Without the group, or without `when`, the same host is fine.
    passes(with(
        json!({"permissions": ["network"], "settings": settings, "network": [{"host": "cdn.akamai.steamstatic.com", "when": "extra"}]}),
    ));
    passes(with(json!({"permissions": ["network"], "network": ["cdn.akamai.steamstatic.com"], "media": {"images": ["@steam-media"]}})));
}

#[test]
fn launch_options() {
    let lo = |x: Value| with(json!({"permissions": ["steam.apps.launchOptions"], "launchOptions": x}));
    passes(lo(json!({"vars": [{"name": "XESS", "values": "^(0|1)$"}]})));
    passes(lo(json!({"args": [{"value": "-dx12"}]})));
    fails_at(with(json!({"permissions": ["steam.apps.launchOptions"]})), "/permissions/0");
    fails_at(with(json!({"launchOptions": {"args": [{"value": "-dx12"}]}})), "/launchOptions");
    fails_at(lo(json!({})), "/launchOptions");
    fails_at(lo(json!({"vars": [{"name": "LD_PRELOAD", "values": "^x$"}]})), "/launchOptions/vars/0/name");
    fails_at(lo(json!({"vars": [{"name": "xess", "values": "^1$"}]})), "/launchOptions/vars/0/name");
    fails_at(lo(json!({"vars": [{"name": "XESS", "values": "(0|1)"}]})), "/launchOptions/vars/0/values");
    fails_at(lo(json!({"vars": [{"name": "XESS", "values": "^(a{1000}){1000}$"}]})), "/launchOptions/vars/0/values");
    fails_at(lo(json!({"vars": [{"name": "XESS", "values": "^(\u{e9})$"}]})), "/launchOptions/vars/0/values");
    fails_at(lo(json!({"vars": [{"name": "XESS", "values": "^1$"}, {"name": "XESS", "values": "^0$"}]})), "/launchOptions/vars/1/name");
    fails_at(lo(json!({"args": [{"value": "dx12"}]})), "/launchOptions/args/0/value");
    fails_at(lo(json!({"args": [{"value": "-dx12"}, {"value": "-dx12"}]})), "/launchOptions/args/1/value");
    let m = passes(lo(json!({"vars": [{"name": "XESS", "values": "^(0|1)$"}]})));
    let v = &m.launch_options.as_ref().unwrap().vars[0];
    let re = compile_values(&v.values).unwrap();
    assert!(re.is_match("1") && !re.is_match("10") && !re.is_match("x1"));
    let allow = LaunchVarAllowlist::builtin();
    for name in ["XESS", "XESS_FG", "XESS_LOG", "MESA", "force_vk_vendor", "FSR", "FSR_FG", "WINEDLLOVERRIDES", "DXVK_CONFIG"] {
        assert!(allow.get(name).is_some(), "{name}");
        assert!(spec_3_2().contains(&format!("`{name}`")), "{name}");
    }
    for k in allow.vars.keys() {
        assert!(!is_denied_launch_var(k), "{k} is on the CI denylist");
    }
    for d in ["LD_PRELOAD", "ld_library_path", "PROTON_LOG", "VK_ICD_FILENAMES", "PATH", "STEAM_COMPAT_DATA_PATH", "MANGOHUD_CONFIG"] {
        assert!(is_denied_launch_var(d), "{d}");
    }
    assert!(!is_denied_launch_var("XESS") && !is_denied_launch_var("PATHS"));
}

#[test]
fn scoped_reads() {
    let hr = |paths: Value| with(json!({"permissions": ["fs.home.read"], "homeRead": paths}));
    passes(hr(json!([".config/MangoHud/MangoHud.conf", ".local/share/xess/status"])));
    fails_at(with(json!({"permissions": ["fs.home.read"]})), "/permissions/0");
    for bad in [
        ".ssh/id_rsa",
        ".config",
        ".config/",
        ".config/../x",
        "/etc/x",
        ".config/bathysphere/x",
        ".config/Code/User/settings.json",
        ".config/app/token.json",
        ".config/app/id_ed25519",
        ".config/app/x.pem",
        ".config/app/api-keys",
        ".config/app/Session",
        ".local/share/STEAM/x",
        ".config/*.conf",
    ] {
        fails_at(hr(json!([bad])), "/homeRead/0");
    }
    passes(hr(json!([".config/app/monkeys.conf"])));
    let er = |names: Value| with(json!({"permissions": ["session.env.read"], "envRead": names}));
    passes(er(json!(["VK_DRIVER_FILES", "XDG_CURRENT_DESKTOP", "MESA_LOADER_DRIVER_OVERRIDE"])));
    for bad in [
        "lower",
        "GITHUB_TOKEN",
        "MY_SECRET_X",
        "AWS_KEY",
        "DB_PASS",
        "SSH_AUTH_SOCK",
        "PWD",
        "XDG_SESSION_ID",
        "API_URL",
        "HTTP_PROXY",
        "MYAUTHX",
    ] {
        fails_at(er(json!([bad])), "/envRead/0");
    }
    let uu = |names: Value| with(json!({"permissions": ["systemd.user.read"], "userUnits": names}));
    passes(uu(json!(["xess-xmx-check.service", "foo@bar.timer"])));
    for bad in ["foo", "foo.scope", "../x.service", "a b.service"] {
        fails_at(uu(json!([bad])), "/userUnits/0");
    }
    fails_at(with(json!({"userUnits": ["x.service"]})), "/userUnits");
}

#[test]
fn permissions_and_settings() {
    fails_at(with(json!({"permissions": ["storage", "storage"]})), "/permissions/1");
    fails_at(with(json!({"permissions": ["system.reboot"]})), "/permissions/0");
    fails_at(with(json!({"permissions": ["nope"]})), "/permissions/0");
    let s = |x: Value| with(json!({"settings": x}));
    passes(s(json!([{"key": "t", "type": "toggle", "label": "T", "default": true},
                     {"key": "s", "type": "slider", "label": "S", "min": 0, "max": 10, "step": 0.5, "default": 5},
                     {"key": "m", "type": "select", "label": "M", "options": [{"value": "a", "label": "A"}], "default": "a"},
                     {"key": "x", "type": "text", "label": "X", "default": ""}])));
    fails_at(s(json!([{"key": "t", "type": "toggle", "label": "T"}])), "/settings/0/default");
    fails_at(s(json!([{"key": "t", "type": "toggle", "label": "T", "default": 1}])), "/settings/0/default");
    fails_at(s(json!([{"key": "1t", "type": "toggle", "label": "T", "default": true}])), "/settings/0/key");
    fails_at(s(json!([{"key": "s", "type": "slider", "label": "S", "min": 5, "max": 5, "step": 1, "default": 5}])), "/settings/0/max");
    fails_at(s(json!([{"key": "s", "type": "slider", "label": "S", "min": 0, "max": 5, "step": 0, "default": 1}])), "/settings/0/step");
    fails_at(s(json!([{"key": "s", "type": "slider", "label": "S", "min": 0, "max": 5, "step": 1, "default": 6}])), "/settings/0/default");
    fails_at(
        s(json!([{"key": "m", "type": "select", "label": "M", "options": [{"value": "a", "label": "A"}], "default": "b"}])),
        "/settings/0/default",
    );
    fails_at(
        s(
            json!([{"key": "m", "type": "select", "label": "M", "options": [{"value": "a", "label": "A"}, {"value": "a", "label": "B"}], "default": "a"}]),
        ),
        "/settings/0/options/1/value",
    );
    fails_at(s(json!([{"key": "x", "type": "text", "label": "X", "default": "x".repeat(1025)}])), "/settings/0/default");
    fails_at(s(json!([{"key": "x", "type": "color", "label": "X", "default": ""}])), "/settings/0/type");
}

#[test]
fn layers_and_consent() {
    let m = passes(minimal());
    assert_eq!(m.robustness(), crate::Robustness::OutsideSteam);
    let l2 = passes(with(json!({"permissions": ["steam.apps.read"], "events": ["gamePage.opened"]})));
    assert!(l2.declared_layers().contains(Layer::L2));
    assert_eq!(l2.robustness(), crate::Robustness::StableApi);
    let l3 = passes(with(json!({"contributes": {"quickAccessTabs": [{"id": "qam", "title": "Q"}]}})));
    assert!(l3.declared_layers().contains(Layer::L2) && l3.declared_layers().contains(Layer::L3), "L3 implies L2");
    let ins = passes(with(json!({"contributes": {"instructions": [{"id": "x", "title": "X", "admin": false, "steps": [{"text": "t"}]}]}})));
    assert!(ins.declared_layers().contains(Layer::L1));

    let base = passes(with(json!({"permissions": ["network"], "network": ["a.example.com"]})));
    assert!(!base.consent_change(&base).needs_consent());
    let more = passes(with(json!({"permissions": ["network", "storage"], "network": ["a.example.com"]})));
    let c = more.consent_change(&base);
    assert_eq!(c.added_permissions, [Permission::Storage]);
    assert!(c.needs_consent());
    let hosts = passes(with(json!({"permissions": ["network"], "network": ["b.example.com"]})));
    assert_eq!(hosts.consent_change(&base).changed, [ConsentField::Network]);
    let reason = passes(with(json!({"permissions": ["network"], "network": [{"host": "a.example.com", "reason": "Sync"}]})));
    assert_eq!(reason.consent_change(&base).changed, [ConsentField::Network], "a reason is part of the consent");
    let fewer = passes(minimal());
    let c = fewer.consent_change(&base);
    assert!(c.added_permissions.is_empty());
    let s = spec_3_2();
    let fields = &s[s.rfind("An update that adds a permission").unwrap()..];
    for f in ConsentField::ALL {
        let n = f.as_str();
        assert!(fields.contains(&format!("`{n}`")) || fields.contains(&format!("`contributes.{n}`")), "{f:?}");
    }
}

#[test]
fn phase_d_fields() {
    let d = |patch: Value| {
        let mut v = with(patch);
        v["api"] = json!("^1.2");
        v
    };
    let commit = "0123456789abcdef0123456789abcdef01234567";
    let m = passes(d(json!({
        "backend": "main.py",
        "programs": ["/usr/bin/ffprobe", "bin/hrir-convert"],
        "actions": [{"id": "ntp-on", "title": "Set the clock automatically", "type": "time.ntp-on", "params": {"n": 1, "s": "x"}}],
        "permissions": ["steam.shim"],
        "steamWrites": [{"method": "Apps.SetAppHidden", "background": true}, {"method": "Apps.SetAppFavorite"}],
        "upstream": {"repo": "https://github.com/alice/notes-decky", "commit": commit},
        "contributes": {"routes": [{"id": "big", "title": "Big view", "path": "/notes/:appid"}]}
    })));
    let paths: Vec<&str> = m.package_paths().into_iter().map(|(_, p)| p).collect();
    assert_eq!(paths, ["main.js", "main.py", "bin/hrir-convert"], "the backend and package programs must exist");
    assert!(m.has_surface(SurfaceKind::Route, "big") && m.declared_layers().contains(Layer::L3));
    assert!(!m.steam_writes[1].background);
    assert_eq!(passes(serde_json::to_value(&m).unwrap()), m, "the canonical form round-trips");
    // `look` (§3.2): a fork's default is `elements`, any other plugin's `bathysphere`; written, it wins.
    assert_eq!((m.look, m.look()), (None, Look::Elements));
    assert_eq!(passes(d(json!({}))).look(), Look::Bathysphere);
    let written = passes(d(json!({"look": "bathysphere", "upstream": {"repo": "https://github.com/a/b", "commit": commit}})));
    assert_eq!(written.look(), Look::Bathysphere);
    assert_eq!(passes(serde_json::to_value(&written).unwrap()), written);
    assert!(fails_at(d(json!({"look": "decky"})), "/look").has("/look", IssueKind::Enum));
    // Every Phase D field needs an `api` range without host API 1.1.0.
    for (patch, at) in [
        (json!({"backend": "main.py"}), "/backend"),
        (json!({"backend": "main.py", "programs": ["bin/x"]}), "/programs"),
        (json!({"actions": []}), "/actions"),
        (json!({"permissions": ["steam.shim"], "steamWrites": []}), "/steamWrites"),
        (json!({"upstream": {"repo": "https://github.com/a/b", "commit": commit}}), "/upstream"),
        (json!({"contributes": {"routes": []}}), "/contributes/routes"),
        (json!({"look": "elements"}), "/look"),
    ] {
        let e = fails_at(with(patch.clone()), at);
        assert!(e.has(at, IssueKind::Dependency), "{patch}: {e}");
        passes(d(patch));
    }
    let many = |n: usize, f: &dyn Fn(usize) -> Value| Value::Array((0..n).map(f).collect());
    let action = |i: usize| json!({"id": format!("a{i}"), "title": "T", "type": "time.ntp-on", "params": {}});
    let write = |i: usize| json!({"method": format!("Apps.Set{i}")});
    let route = |i: usize| json!({"id": format!("r{i}"), "title": "R", "path": format!("/r{i}")});
    passes(d(json!({"backend": "m.py", "programs": many(16, &|i: usize| json!(format!("bin/p{i}"))), "actions": many(16, &action),
                    "permissions": ["steam.shim"], "steamWrites": many(32, &write), "contributes": {"routes": many(8, &route)}})));
    let routes = |paths: &[&str]| {
        d(
            json!({"contributes": {"routes": paths.iter().enumerate().map(|(i, p)| json!({"id": format!("r{i}"), "title": "R", "path": p})).collect::<Vec<_>>()}}),
        )
    };
    passes(routes(&["/bathysphere-notes/.x", "/x/:a"]));
    // A route path that would match every path, a route page's own path, or a dot segment.
    for path in ["/:a", "/:a/:b/:c", "/bathysphere", "/bathysphere/io.github.bob.other/main", "/..", "/notes/./x"] {
        let e = fails_at(routes(&[path]), "/contributes/routes/0/path");
        assert!(e.has("/contributes/routes/0/path", IssueKind::Pattern), "{path}: {e}");
    }
    let e = fails_at(routes(&["/x", "/x"]), "/contributes/routes/1/path");
    assert!(e.has("/contributes/routes/1/path", IssueKind::Duplicate), "{e}");
    // A steamWrites method is a write (§7.2), neither a read nor a registration, and not on the never-list.
    for method in [
        "Apps.GetAppOverview",
        "Apps.RegisterForAppDetails",
        "URL.ExecuteSteamURL",
        "Apps.SetAppLaunchOptions",
        "Auth.SetPassword",
        "Updates.ApplyUpdates",
        "Settings.SetFoo",
    ] {
        let e = fails_at(d(json!({"permissions": ["steam.shim"], "steamWrites": [{"method": method}]})), "/steamWrites/0/method");
        assert!(e.has("/steamWrites/0/method", IssueKind::Forbidden), "{method}: {e}");
    }
    for (patch, at, kind) in [
        (json!({"backend": "main.js"}), "/backend", IssueKind::Pattern),
        (json!({"backend": "../main.py"}), "/backend", IssueKind::Pattern),
        (json!({"programs": ["/usr/bin/ffprobe"]}), "/programs", IssueKind::Dependency),
        (json!({"backend": "m.py", "programs": ["/usr/lib/x"]}), "/programs/0", IssueKind::Pattern),
        (json!({"backend": "m.py", "programs": ["/bin/sh"]}), "/programs/0", IssueKind::Pattern),
        (json!({"backend": "m.py", "programs": ["tools/x"]}), "/programs/0", IssueKind::Pattern),
        (json!({"backend": "m.py", "programs": ["bin/../x"]}), "/programs/0", IssueKind::Pattern),
        (json!({"backend": "m.py", "programs": ["bin/x", "bin/x"]}), "/programs/1", IssueKind::Duplicate),
        (json!({"backend": "m.py", "programs": many(17, &|i: usize| json!(format!("bin/p{i}")))}), "/programs", IssueKind::TooMany),
        (json!({"actions": [{"id": "Up", "title": "T", "type": "time.ntp-on", "params": {}}]}), "/actions/0/id", IssueKind::Pattern),
        (json!({"actions": [{"id": "up", "title": " ", "type": "time.ntp-on", "params": {}}]}), "/actions/0/title", IssueKind::Pattern),
        (json!({"actions": [{"id": "up", "title": "T", "type": "time", "params": {}}]}), "/actions/0/type", IssueKind::Pattern),
        (json!({"actions": [{"id": "up", "title": "T", "type": "Time.ntp", "params": {}}]}), "/actions/0/type", IssueKind::Pattern),
        (
            json!({"actions": [{"id": "up", "title": "T", "type": "time.ntp-on", "params": {"x": true}}]}),
            "/actions/0/params/x",
            IssueKind::Type,
        ),
        (json!({"actions": [{"id": "up", "title": "T", "type": "time.ntp-on", "params": []}]}), "/actions/0/params", IssueKind::Type),
        (json!({"actions": [{"id": "up", "title": "T", "type": "time.ntp-on"}]}), "/actions/0/params", IssueKind::Required),
        (
            json!({"actions": [{"id": "up", "title": "T", "type": "time.ntp-on", "params": {}, "argv": []}]}),
            "/actions/0/argv",
            IssueKind::UnknownField,
        ),
        (json!({"actions": [action(1), action(1)]}), "/actions/1/id", IssueKind::Duplicate),
        (json!({"actions": many(17, &action)}), "/actions", IssueKind::TooMany),
        (json!({"steamWrites": [{"method": "Apps.SetX"}]}), "/steamWrites", IssueKind::Dependency),
        (json!({"permissions": ["steam.shim"], "steamWrites": [{"method": "SetX"}]}), "/steamWrites/0/method", IssueKind::Pattern),
        (json!({"permissions": ["steam.shim"], "steamWrites": [write(1), write(1)]}), "/steamWrites/1/method", IssueKind::Duplicate),
        (
            json!({"permissions": ["steam.shim"], "steamWrites": [{"method": "Apps.SetX", "background": 1}]}),
            "/steamWrites/0/background",
            IssueKind::Type,
        ),
        (json!({"permissions": ["steam.shim"], "steamWrites": many(33, &write)}), "/steamWrites", IssueKind::TooMany),
        (json!({"upstream": {"repo": "http://github.com/a/b", "commit": commit}}), "/upstream/repo", IssueKind::Pattern),
        (json!({"upstream": {"repo": "https://github.com/a/b", "commit": commit.to_uppercase()}}), "/upstream/commit", IssueKind::Pattern),
        (json!({"upstream": {"repo": "https://github.com/a/b"}}), "/upstream/commit", IssueKind::Required),
        (
            json!({"contributes": {"routes": [{"id": "r", "title": "R", "path": "notes"}]}}),
            "/contributes/routes/0/path",
            IssueKind::Pattern,
        ),
        (json!({"contributes": {"routes": [{"id": "r", "title": "R", "path": "/a b"}]}}), "/contributes/routes/0/path", IssueKind::Pattern),
        (json!({"contributes": {"routes": many(9, &route)}}), "/contributes/routes", IssueKind::TooMany),
    ] {
        let e = fails_at(d(patch.clone()), at);
        assert!(e.has(at, kind), "{patch}: {e}");
    }
    // Each is a consent field (§3.2), and `upstream` is not.
    let base = passes(d(json!({"backend": "main.py", "permissions": ["steam.shim"]})));
    for (patch, field) in [
        (json!({"backend": "other.py"}), Some(ConsentField::Backend)),
        (json!({"programs": ["bin/x"]}), Some(ConsentField::Programs)),
        (json!({"actions": [action(1)]}), Some(ConsentField::Actions)),
        (json!({"steamWrites": [write(1)]}), Some(ConsentField::SteamWrites)),
        (json!({"contributes": {"routes": [route(1)]}}), Some(ConsentField::Routes)),
        (json!({"upstream": {"repo": "https://github.com/a/b", "commit": commit}}), None),
    ] {
        let mut v = serde_json::to_value(&base).unwrap();
        v.as_object_mut().unwrap().extend(patch.as_object().unwrap().clone());
        assert_eq!(passes(v).consent_change(&base).changed, Vec::from_iter(field), "{patch}");
    }
}

#[test]
fn host_plugin_id_is_reserved() {
    for id in ["io.github.featherwolf.bathysphere", "io.github.featherwolf.bathysphere.home", "io.github.featherwolf.bathysphere.x.y"] {
        let e = fails_at(with(json!({"id": id})), "/id");
        assert!(e.has("/id", IssueKind::Forbidden), "{e}");
    }
    for id in ["io.github.featherwolf.bathyspheres", "io.github.featherwolf.enhancedgv", "io.github.featherwolf.bathysphere-tools"] {
        passes(with(json!({"id": id})));
    }
    assert!(crate::api::is_host_plugin_id(crate::api::HOST_PLUGIN_ID));
    assert_eq!(crate::api::HOST_PLUGIN_NAME, "Bathysphere");
}

#[test]
fn media_deserializes_with_validation() {
    let m: Media = serde_json::from_value(json!({"images": ["@steam-media", "cdn.example.com"], "video": ["@steam-media"]})).unwrap();
    assert_eq!(m.images, vec![MediaSource::Group("@steam-media".into()), MediaSource::Host("cdn.example.com".into())]);
    assert_eq!(serde_json::to_value(&m).unwrap(), json!({"images": ["@steam-media", "cdn.example.com"], "video": ["@steam-media"]}));
    assert_eq!(serde_json::from_value::<Media>(json!({})).unwrap(), Media::default());
    for bad in [
        json!({"images": ["localhost"]}),
        json!({"images": ["10.0.0.1"]}),
        json!({"images": ["@Bad"]}),
        json!({"images": ["@"]}),
        json!({"images": ["a.example.com", "a.example.com"]}),
        json!({"video": ["cdn.example.com"]}),
        json!({"images": (0..17).map(|i| format!("h{i}.example.com")).collect::<Vec<_>>()}),
        json!({"audio": []}),
        json!({"images": null}),
        json!(["@steam-media"]),
    ] {
        assert!(serde_json::from_value::<Media>(bad.clone()).is_err(), "{bad}");
    }
    assert!(serde_json::from_value::<MediaSource>(json!("img.example.com")).is_ok());
    assert!(serde_json::from_value::<MediaSource>(json!("*.example.com")).is_err());
    // A manifest's media decodes to the same value.
    let man = passes(with(json!({"permissions": ["network"], "media": {"images": ["@steam-media", "cdn.example.com"]}})));
    let again: Media = serde_json::from_value(serde_json::to_value(&man.media).unwrap()).unwrap();
    assert_eq!(again, man.media);
    // Found while verifying the decoder: a repeated `images` was kept as its last copy.
    let e = serde_json::from_str::<Media>(r#"{"images": ["@steam-media"], "images": []}"#).unwrap_err();
    assert!(e.to_string().contains("duplicate field `images`"), "{e}");
    assert!(serde_json::from_str::<Media>(r#"{"video": [], "video": ["@steam-media"]}"#).is_err());
    assert!(serde_json::from_str::<Media>(r#"["@steam-media"]"#).is_err());
    assert_eq!(serde_json::from_str::<Media>(r#"{"images": ["@steam-media"]}"#).unwrap().images.len(), 1);
}

#[test]
fn repeated_member_names_are_refused() {
    let text = r#"{"manifestVersion": 1, "id": "io.github.alice.notes", "name": "Notes", "version": "1.0.0",
                  "description": "Keep notes.", "api": "^1.1", "permissions": [], "permissions": ["network"]}"#;
    let e = Manifest::parse(text).unwrap_err();
    assert!(e.has("/permissions", IssueKind::Duplicate), "{e}");
    let nested = r#"{"manifestVersion": 1, "id": "io.github.alice.notes", "name": "Notes", "version": "1.0.0",
                    "description": "Keep notes.", "api": "^1.1",
                    "contributes": {"panels": [{"id": "main", "title": "A", "title": "B"}]}}"#;
    let e = Manifest::parse(nested).unwrap_err();
    assert!(e.has("/contributes/panels/0/title", IssueKind::Duplicate), "{e}");
    assert!(Manifest::parse(&minimal().to_string()).is_ok());
}

#[test]
fn lookalike_and_mixed_script_names_and_authors() {
    // UTS #39: a look-alike of a reserved word is reserved too, in `name` and in `authors`, and
    // neither may mix scripts outside the Highly Restrictive profile.
    for (patch, at) in [
        (json!({"name": "B\u{430}thysphere Tools"}), "/name"),
        (json!({"name": "vaIve helper"}), "/name"),
        (json!({"name": "Notes \u{437}\u{430}\u{43c}\u{435}\u{442}\u{43a}\u{438}"}), "/name"),
        (json!({"authors": ["Alice", "Valve Corporation"]}), "/authors/1"),
        (json!({"authors": ["\u{405}team"]}), "/authors/0"),
        (json!({"authors": ["Al\u{456}ce"]}), "/authors/0"),
    ] {
        let e = fails_at(with(patch.clone()), at);
        assert!(e.has(at, IssueKind::Forbidden), "{patch}: {e}");
    }
    for patch in [json!({"name": "Заметки"}), json!({"name": "笔记 Notes"}), json!({"authors": ["Алиса", "Bob", "山田 太郎"]})]
    {
        passes(with(patch));
    }
    // Found while verifying the rule: an author is reserved by the word `Valve`, not by a surname
    // that contains it, and each word of an author (not the whole entry) keeps to one script.
    passes(with(json!({"authors": ["Carlos Valverde", "Ana Valverde-Ruiz", "Naveen Valvekar", "Иван Petrov", "Mohammed علي"]})));
    for (patch, at) in [
        (json!({"authors": ["ValveSoftware"]}), "/authors/0"),
        (json!({"authors": ["Bob", "Gabe @ Valve"]}), "/authors/1"),
        (json!({"authors": ["Иван P\u{435}trov"]}), "/authors/0"),
    ] {
        let e = fails_at(with(patch.clone()), at);
        assert!(e.has(at, IssueKind::Forbidden), "{patch}: {e}");
    }
    // A plugin name keeps the stricter rules.
    fails_at(with(json!({"name": "Valverde Tools"})), "/name");
    fails_at(with(json!({"name": "Иван Petrov"})), "/name");
}
