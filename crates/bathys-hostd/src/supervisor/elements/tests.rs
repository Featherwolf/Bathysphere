// SPDX-License-Identifier: GPL-2.0-or-later
use super::*;
use crate::broker::UserActivation;
use crate::clients::ClientSink;
use crate::supervisor::surfaces::{Class, ConnMeta, Instance, Pending, Shown};
use crate::supervisor::SupervisorConfig;
use crate::types::{Endpoint, FocusCtx, PluginId, RenderCtx, Surface};
use bathys_proto::api::Push;
use bathys_proto::rpc::broker::RefOp;
use bathys_proto::rpc::View;
use bathys_proto::ui::data_ref;
use bathys_proto::ui::elements::id_prefix;
use serde_json::json;

const M: &str = r#"{"manifestVersion":1,"id":"io.example.elements.t","name":"Elements","version":"1.0.0","description":"d",
    "api":"^1.2","look":"elements","media":{"images":["img.example.com"]},"permissions":["network"],
    "contributes":{"quickAccessTabs":[{"id":"tab","title":"Tab"}],"gamePageSections":[{"id":"s","title":"S"}],
    "routes":[{"id":"page","title":"Page","path":"/page"}]}}"#;
const DATA: &str = "data:image/png;base64,iVBORw0KGgo=";
const WEBM: &str = "https://video.akamai.steamstatic.com/a.webm";

/// Faults [`check`] meets in tests: a tree whose first node's key is `panic` panics it; `slow`, holds it 300 ms more.
pub(super) fn fault(tree: &Value) {
    match tree["children"][0]["key"].as_str() {
        Some("panic") => panic!("a fault in the check"),
        Some("slow") => std::thread::sleep(std::time::Duration::from_millis(300)),
        _ => {}
    }
}

fn plugin() -> Arc<PluginCtx> {
    crate::testing::plugin_ctx(M, &[])
}

fn tree(children: Value) -> Value {
    json!({"type": "elements", "children": children})
}

/// Check `t` in `doc` with the plugin's `others` there, `css` used, the videos `allowed` to sound.
fn run_in(
    t: &Value,
    doc: Doc,
    others: &[(Doc, Arc<Elements>)],
    css: CssUse,
    allowed: &[(&str, &str)],
    activated: bool,
) -> (Delivered, Option<Arc<Elements>>) {
    let allowed = allowed.iter().map(|(k, s)| (k.to_string(), s.to_string())).collect();
    let cx = Context { doc, others: others.to_vec(), css, allowed, activated };
    let d = check(&plugin(), &MediaGroups::builtin(), t, &cx);
    let e = d.elements.as_ref().map(|(_, e)| e.clone());
    (d, e)
}

/// [`run_in`] Steam's main window.
fn run(
    t: &Value,
    others: &[Arc<Elements>],
    css: CssUse,
    allowed: &[(&str, &str)],
    activated: bool,
) -> (Delivered, Option<Arc<Elements>>) {
    let others: Vec<(Doc, Arc<Elements>)> = others.iter().map(|e| (Doc::Main, e.clone())).collect();
    run_in(t, Doc::Main, &others, css, allowed, activated)
}

/// An `svg` whose `g#from` uses `#to`, beside an empty `g#to`.
fn icon(from: &str, to: &str) -> Value {
    tree(json!([{"key": "s", "tag": "svg", "children": [
        {"key": "f", "tag": "g", "props": {"id": from}, "children": [{"key": "u", "tag": "use", "props": {"href": format!("#{to}")}}]},
        {"key": "t", "tag": "g", "props": {"id": to}}]}]))
}

#[test]
fn a_tree_is_delivered_with_host_media_rich_text_and_its_handlers() {
    let t = tree(json!([
        {"key": "st", "tag": "style", "children": [{"key": "css", "text": format!(".card {{ background: url(\"{DATA}\") }}")}]},
        {"key": "img", "tag": "img", "props": {"src": DATA, "id": "logo"}},
        {"key": "far", "tag": "img", "props": {"src": "https://img.example.com/a.png"}},
        {"key": "a", "tag": "a", "props": {"href": "https://example.com/news", "onClick": "h:1"}},
        {"key": "doc", "tag": "div", "html": "<p><a href=\"https://example.com/doc\">d</a></p>"},
        {"key": "v", "tag": "video", "props": {"src": WEBM, "onLoadedData": "h:2"}},
        {"key": "x", "tag": "div", "props": {"srcset": "x"}},
    ]));
    let (d, e) = run(&t, &[], (0, 0), &[], false);
    assert!(d.error.is_none(), "{:?}", d.error);
    let e = e.unwrap();
    let c = &d.tree["children"];
    let r = data_ref(DATA);
    let hex = r.trim_start_matches("data-sha256:");
    assert_eq!(c[1]["props"], json!({"src": r, "id": format!("{}logo", id_prefix("io.example.elements.t"))}));
    assert!(c[0]["children"][0]["text"].as_str().unwrap().contains(&r), "the style element's image is host media too");
    assert_eq!(&*d.data_urls[hex], DATA);
    assert!(d.media.contains(&r) && d.media.contains("https://img.example.com/a.png"));
    assert_eq!(c[4]["doc"]["blocks"][0]["t"], "p", "`html` becomes a doc");
    assert!(d.links.contains("https://example.com/news") && d.links.contains("https://example.com/doc"));
    assert_eq!(c[5]["props"]["muted"], true, "no sound without a user activation");
    assert_eq!(d.handlers[&1], HandlerInfo { node_type: None, prop: "press", section_key: None });
    assert_eq!(d.handlers[&2].prop, "event", "a load is no user activation");
    assert_eq!(e.dropped.0[0].0, "attribute");
    assert_eq!(d.tree_for(true), &e.tree, "the delivered tree is the checked one, for every renderer");

    // A video sounds after a user activation, and stays so while the plugin leaves `muted` out of its key and source.
    let (d, _) = run(&t, &[], (0, 0), &[], true);
    assert!(d.tree["children"][5]["props"].get("muted").is_none());
    let (d, _) = run(&t, &[], (0, 0), &[("v", WEBM)], false);
    assert!(d.tree["children"][5]["props"].get("muted").is_none());
    assert_eq!(unmuted(&d.tree), [("v".to_owned(), WEBM.to_owned())].into_iter().collect());
    let (d, _) = run(&t, &[], (0, 0), &[("v", "https://video.akamai.steamstatic.com/b.webm")], false);
    assert_eq!(d.tree["children"][5]["props"]["muted"], true, "another source under the same key");
    let quiet = tree(json!([{"key": "v", "tag": "video", "props": {"muted": true}}, {"key": "w", "tag": "video"}]));
    let (d, _) = run(&quiet, &[], (0, 0), &[("v", "")], false);
    assert_eq!(
        (&d.tree["children"][0]["props"], &d.tree["children"][1]["props"]),
        (&json!({"muted": true}), &json!({"muted": true}))
    );
}

#[test]
fn trees_are_counted_with_their_document_and_the_plugins_css() {
    let small = run(&tree(json!([{"key": "p", "tag": "p"}])), &[], (0, 0), &[], false).1.unwrap();
    let refused = |d: &Delivered| d.error.as_ref().map(|e| e.to_string()).unwrap_or_default();
    // At most 8 of a plugin's trees in one document.
    let seven = vec![small.clone(); 7];
    assert!(run(&tree(json!([])), &seven, (0, 0), &[], false).1.is_some());
    let (d, e) = run(&tree(json!([])), &[seven, vec![small]].concat(), (0, 0), &[], false);
    assert!(e.is_none() && refused(&d).contains("more than 8"), "{}", refused(&d));
    assert_eq!(d.tree["children"][0]["type"], "badge", "the error card");
    // A cycle through several trees refuses the document; each tree passes alone.
    let a = run(&icon("x", "y"), &[], (0, 0), &[], false).1.unwrap();
    assert!(run(&icon("y", "x"), &[], (0, 0), &[], false).1.is_some());
    let (d, _) = run(&icon("y", "x"), &[a], (0, 0), &[], false);
    assert!(refused(&d).contains("cycle"), "{}", refused(&d));
    // The plugin's CSS: its other sheets and trees, and this tree's style elements.
    let styled = tree(json!([{"key": "st", "tag": "style", "children": [{"key": "c", "text": "p { color: red }"}]}]));
    assert!(run(&styled, &[], (MAX_PLUGIN_CSS_BYTES - 100, MAX_PLUGIN_CSS_RULES - 1), &[], false).1.is_some());
    let (d, _) = run(&styled, &[], (MAX_PLUGIN_CSS_BYTES - 10, 0), &[], false);
    assert!(refused(&d).contains("CSS"), "{}", refused(&d));
    assert!(run(&styled, &[], (0, MAX_PLUGIN_CSS_RULES), &[], false).1.is_none());
}

/// §6.8 rule 3: what the Quick Access menu holds that Steam may draw in its main window (a slot) is counted in both
/// documents, and what is counted in both counts against either.
#[test]
fn what_may_move_is_counted_in_both_documents() {
    let a = run(&icon("x", "y"), &[], (0, 0), &[], false).1.unwrap();
    let refused = |t: &Value, doc: Doc, others: &[(Doc, Arc<Elements>)]| {
        run_in(t, doc, others, (0, 0), &[], false).0.error.is_some_and(|e| e.to_string().contains("cycle"))
    };
    let main = [(Doc::Main, a.clone())];
    assert!(!refused(&icon("y", "x"), Doc::QuickAccess, &main), "the Quick Access menu's document is another");
    let mut slotted = icon("y", "x");
    slotted["children"].as_array_mut().unwrap().push(json!({"key": "c", "tag": "Field", "props": {"label": "L"},
        "children": [{"key": "sl", "slot": "description", "children": [{"key": "b", "tag": "b"}]}]}));
    assert!(refused(&slotted, Doc::QuickAccess, &main));
    let (d, _) = run_in(&slotted, Doc::QuickAccess, &[], (0, 0), &[], false);
    assert_eq!(d.elements.unwrap().0, Doc::Both);
    assert!(refused(&icon("y", "x"), Doc::QuickAccess, &[(Doc::Both, a.clone())]));
    assert!(refused(&icon("y", "x"), Doc::Both, &[(Doc::QuickAccess, a)]));
}

/// What hostd sends shim-l3 fits its message limits (§7.1): the largest delivered tree in a `surface.open` answer, and
/// the plugin's largest stylesheet set in a `styles` push. Checked CSS escapes control characters in strings, but keeps
/// them raw in a declaration's value, where JSON writes each in 6 bytes (`\u0001`).
#[test]
fn the_largest_answers_and_pushes_fit_their_messages() {
    use bathys_proto::shim::{host_message_limit, op_names, push_names, StylesPush};
    // Each id an `aria-*` attribute names takes the plugin's prefix: 4 KB in, 42 KB delivered.
    let ids = vec!["a"; 2000].join(" ");
    let kids: Vec<Value> =
        (0..40).map(|i| json!({"key": format!("d{i}"), "tag": "div", "props": {"aria-labelledby": ids}})).collect();
    let (d, e) = run(&tree(Value::Array(kids)), &[], (0, 0), &[], false);
    assert!(e.is_some(), "{:?}", d.error);
    let answer = serde_json::to_string(&json!({"id": 1, "ok": true, "v": {"inst": 1, "tree": d.tree}})).unwrap();
    assert!(
        answer.len() > 1024 * 1024 && answer.len() <= host_message_limit(op_names::SURFACE_OPEN),
        "{}",
        answer.len()
    );
    assert!(MAX_DELIVERED_TREE_BYTES + 1024 <= host_message_limit(op_names::SURFACE_OPEN));
    // `"` in a CSS string is written `\"`, which JSON writes in twice as many bytes: a push of about 1 MiB.
    let body = "\\\"".repeat(131_030);
    let sheets: Vec<String> = (0..2).map(|i| format!(".a{i}{{content:\"{body}\"}}")).collect();
    let (set, _) = check_sheets(&plugin(), &MediaGroups::builtin(), &sheets, &[], (0, 0)).unwrap();
    let push = StylesPush { plugin: plugin().id.clone(), sheets: set.iter().map(|s| s.text.clone()).collect() };
    let json = serde_json::to_string(&Push::new(push_names::STYLES, &push)).unwrap();
    assert!(json.len() > 1000 * 1024 && json.len() <= host_message_limit(push_names::STYLES), "{}", json.len());
    assert!(MAX_PLUGIN_CSS_BYTES * 6 + 64 * 16 + 1024 <= host_message_limit(push_names::STYLES));
    let controls: String = (0u8..0x20).map(char::from).collect();
    let nasty = [
        format!(".a{{content:\"{controls}\\\"\\\\\"}}"),
        format!(".b{controls}c{{color:red}}"),
        format!("/*{controls}*/.c{{font-family:x{controls}y;--v:\"{controls}\"}}"),
        format!(".d{{background:url(\"{controls}\")}} @media (min-width:1px){{.e{{content:'{controls}'}}}}"),
    ];
    let mut most = 0.0f64;
    for css in nasty {
        let (set, _) =
            check_sheets(&plugin(), &MediaGroups::builtin(), std::slice::from_ref(&css), &[], (0, 0)).unwrap();
        let text = &set[0].text;
        let json = serde_json::to_string(text).unwrap().len() - 2;
        assert!(json <= 6 * text.len(), "{css:?} → {text:?}");
        most = most.max(json as f64 / text.len() as f64);
    }
    assert!(most > 2.0, "a control character in a value stays raw: {most}");
}

/// §5.2: a `layout` report's keys are checked against the keys its tree was delivered with, not by walking the tree
/// under hostd's lock: 100 reports of 2,000 boxes take less than half of what 100 walks of a 10,000-node tree do.
#[tokio::test]
async fn a_layout_report_does_not_walk_the_tree() {
    let s = setup();
    s.open(1, SurfaceKind::Route);
    let many: Vec<Value> = (0..4999)
        .map(|i| json!({"key": format!("k{i}"), "tag": "p", "children": [{"key": format!("t{i}"), "text": "x"}]}))
        .collect();
    s.push(1, tree(Value::Array(many)));
    s.delivered(1, 1).await;
    let d = s.core.lock().slots[&s.pctx.id].instances[&1].shown.views[&s.conn].newest.clone().unwrap();
    assert_eq!(d.keys.len(), 9998);
    let report = || LayoutParams {
        surface: Surface::Route,
        id: "tab".into(),
        inst: Some(1),
        view: View { w: 1280.0, h: 800.0 },
        boxes: (0..2000).map(|i| (format!("k{i}"), [0.0; 8])).collect(),
        layer: None,
    };
    let reports: Vec<LayoutParams> = (0..100).map(|_| report()).collect();
    let t0 = std::time::Instant::now();
    for r in reports {
        s.core.layout(s.conn, &s.pctx.id, r).unwrap();
    }
    let layouts = t0.elapsed();
    let t0 = std::time::Instant::now();
    for _ in 0..100 {
        let keys: HashSet<&str> = nodes(&d.tree).into_iter().filter_map(|n| n["key"].as_str()).collect();
        assert_eq!(keys.len(), 9998);
    }
    let walks = t0.elapsed();
    assert!(layouts < walks / 2, "{layouts:?} for 100 reports, {walks:?} for 100 walks");
}

#[test]
fn stylesheets_are_checked_once_and_within_the_plugins_limits() {
    let (p, g) = (plugin(), MediaGroups::builtin());
    let sheets =
        vec![format!(".a {{ background: url(\"{DATA}\") }}"), "@import url(x.css); .b { color: red }".to_owned()];
    let (first, dropped) = check_sheets(&p, &g, &sheets, &[], (0, 0)).unwrap();
    assert!(first[0].text.starts_with("@scope") && first[0].text.contains(&data_ref(DATA)), "{}", first[0].text);
    assert_eq!(first[0].data_urls.len(), 1);
    assert_eq!(dropped.0, [("rule", "@import".to_owned())]);
    // The same text is not checked again.
    let (again, _) = check_sheets(&p, &g, &sheets[..1], &first, (0, 0)).unwrap();
    assert!(Arc::ptr_eq(&again[0], &first[0]));
    // Over 512 KiB or 10,000 rules with the trees' CSS, or one sheet over its own limits: EQUOTA.
    let e = check_sheets(&p, &g, &sheets, &[], (MAX_PLUGIN_CSS_BYTES, 0)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Equota);
    let e = check_sheets(&p, &g, &[".a{}".repeat(70_000)], &[], (0, 0)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Equota);
}

#[tokio::test(start_paused = true)]
async fn a_plugins_checks_use_a_quarter_of_a_core_after_a_seconds_burst() {
    let mut b = Budget::default();
    assert!(b.settle().is_zero());
    b.owed = Duration::from_millis(1500);
    assert_eq!(b.settle(), Duration::from_secs(2), "half a second over the burst, paid back at a quarter");
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(b.settle(), Duration::from_secs(1));
    let t0 = Instant::now();
    b.admit().await;
    assert_eq!(t0.elapsed(), Duration::from_secs(1));
    assert!(b.settle().is_zero());
}

/// A connection that records its pushes.
#[derive(Debug, Default)]
struct Rec(std::sync::Mutex<Vec<Push>>);

impl ClientSink for Rec {
    fn send(&self, push: &Push) -> bool {
        self.0.lock().unwrap().push(push.clone());
        true
    }
}

impl Rec {
    fn trees(&self, inst: u64) -> Vec<Value> {
        let got = self.0.lock().unwrap();
        got.iter().filter(|p| p.p["inst"] == json!(inst)).map(|p| p.p["tree"].clone()).collect()
    }
}

struct Setup {
    _dir: tempfile::TempDir,
    ctx: crate::HostCtx,
    core: Arc<Core>,
    pctx: Arc<PluginCtx>,
    conn: ConnId,
    rec: Arc<Rec>,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let ctx = crate::testing::ctx(dir.path());
    let core = Core::new(ctx.clone(), SupervisorConfig::fake(ctx.paths()));
    let rec = Arc::new(Rec::default());
    let conn = ctx.clients().register(Endpoint::Shim { injection: 1 }, None, rec.clone());
    Setup { _dir: dir, ctx, core, pctx: plugin(), conn, rec }
}

impl Setup {
    /// An open element-tree instance shim-l3 shows.
    fn open(&self, inst: u64, kind: SurfaceKind) {
        let mut shown =
            Shown::with(self.conn, ConnMeta { class: Class::Shim, home_or_overlay: false, store_page: false });
        shown.elements = Some(Doc::of(kind));
        let i = Instance {
            inst,
            kind,
            id: "tab".into(),
            appid: None,
            ctx: RenderCtx::Focus(FocusCtx::default()),
            shown,
            opening: None,
            pushed: 0,
        };
        self.core.lock().slot(&self.pctx.id).instances.insert(inst, i);
    }

    /// A tree the plugin pushes, as `on_tree` takes it.
    fn push(&self, inst: u64, t: Value) -> u64 {
        let pending = Pending::plugin(self.core.next_tree_seq(), t, self.pctx.clone(), "en".into());
        let pending = Arc::new(pending.activated(self.core.fresh(&self.pctx)));
        let seq = pending.seq;
        let mut st = self.core.lock();
        self.core.publish(st.slot(&self.pctx.id), &self.pctx.id, Target::Inst(inst), pending, &mut Vec::new());
        seq
    }

    async fn delivered(&self, inst: u64, n: usize) -> Vec<Value> {
        let t0 = Instant::now();
        while self.rec.trees(inst).len() < n {
            assert!(t0.elapsed() < Duration::from_secs(10), "{} trees", self.rec.trees(inst).len());
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        self.rec.trees(inst)
    }

    fn log(&self) -> Vec<String> {
        self.core.logs.tail(&self.pctx.id, Some(100), self.ctx.now_ms()).into_iter().map(|l| l.msg).collect()
    }
}

#[tokio::test]
async fn element_trees_are_checked_counted_and_sent() {
    let s = setup();
    s.open(1, SurfaceKind::GamePageSection);
    s.open(2, SurfaceKind::Route);
    s.open(3, SurfaceKind::QuickAccessTab);
    let dropping = |k: &str| tree(json!([{"key": k, "tag": "div", "props": {"srcset": "x", "ping": "y"}}]));
    s.push(1, icon("x", "y"));
    let a = s.delivered(1, 1).await;
    assert_eq!(a[0]["type"], "elements");
    assert!(s.core.lock().slots[&s.pctx.id].instances[&1].shown.checked.is_some());
    // The tree that closes a cycle in Steam's main window draws its error card; the first tree stays.
    s.push(2, icon("y", "x"));
    let b = s.delivered(2, 1).await;
    assert_eq!(b[0]["type"], "panel", "{}", b[0]);
    assert!(s.core.lock().slots[&s.pctx.id].instances[&2].shown.checked.is_none());
    assert!(s.log().iter().any(|l| l.contains("invalid UI tree") && l.contains("cycle")), "{:?}", s.log());
    // The Quick Access menu's document is another: the same tree passes there.
    s.push(3, icon("y", "x"));
    assert_eq!(s.delivered(3, 1).await[0]["type"], "elements");
    // A §6 tree for the route counts no more; the cycle is gone.
    s.push(2, json!({"type": "panel", "children": []}));
    s.delivered(2, 2).await;
    s.push(1, icon("x", "y"));
    s.delivered(1, 2).await;
    // Drops are logged, the first of each kind per run.
    s.push(1, dropping("d1"));
    s.push(3, dropping("d2"));
    s.delivered(1, 3).await;
    s.delivered(3, 2).await;
    let drops: Vec<String> = s.log().into_iter().filter(|l| l.starts_with("dropped")).collect();
    assert_eq!(drops.len(), 1, "{drops:?}");
    assert!(
        drops[0].starts_with("dropped from its element trees or CSS: attribute at /children/0/props/"),
        "{drops:?}"
    );
    // Its host media is served while delivered.
    s.push(1, tree(json!([{"key": "i", "tag": "img", "props": {"src": DATA}}])));
    s.delivered(1, 4).await;
    let r = data_ref(DATA);
    assert!(s.core.delivered_media(&s.pctx.id, &r));
    assert_eq!(s.core.delivered_data_url(&s.pctx.id, r.trim_start_matches("data-sha256:")).as_deref(), Some(DATA));
}

#[tokio::test(start_paused = true)]
async fn a_tree_replaced_while_it_waits_is_not_checked() {
    let s = setup();
    s.open(1, SurfaceKind::Route);
    let checks = s.core.lock().slot(&s.pctx.id).checks.clone();
    checks.lock().await.owed = Duration::from_secs(3);
    s.push(1, tree(json!([{"key": "k", "tag": "p", "props": {"onClick": "nope"}}])));
    tokio::time::sleep(Duration::from_millis(100)).await;
    s.push(1, tree(json!([{"key": "k", "tag": "p"}])));
    let got = s.delivered(1, 1).await;
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(s.rec.trees(1), got, "one tree");
    assert_eq!(got[0]["children"][0]["tag"], "p");
    assert!(!s.log().iter().any(|l| l.contains("invalid UI tree")), "the first tree was never checked: {:?}", s.log());
}

#[tokio::test]
async fn stylesheets_and_refs() {
    let s = setup();
    s.open(1, SurfaceKind::Route);
    let css = |t: &str| vec![t.to_owned()];
    s.core.set_styles(&s.pctx, RunId(1), css("p { color: red }")).await.unwrap();
    let sheets = s.core.styles(&s.pctx.id);
    assert!(sheets[0].starts_with("@scope") && sheets[0].contains("color"), "{sheets:?}");
    let rules = |n: usize| ".b{color:blue}".repeat(n);
    let e = s.core.set_styles(&s.pctx, RunId(1), vec![rules(5000), rules(5000), rules(1)]).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Equota, "10,001 rules");
    assert_eq!(s.core.styles(&s.pctx.id), sheets, "a refused set changes nothing");
    // A tree's style elements count with the set: over 10,000 rules, the tree draws its error card.
    s.core.set_styles(&s.pctx, RunId(1), vec![rules(5000), rules(5000)]).await.unwrap();
    s.push(1, tree(json!([{"key": "st", "tag": "style", "children": [{"key": "c", "text": "p{color:red}"}]}])));
    assert_eq!(s.delivered(1, 1).await[0]["type"], "panel");
    // `ui.ref` names a node a ref holds in the newest delivered tree.
    s.push(
        1,
        tree(json!([{"key": "v", "tag": "video", "ref": true}, {"key": "p", "tag": "p", "ref": true,
            "children": [{"key": "t", "text": "x"}]}, {"key": "q", "tag": "p"}])),
    );
    s.delivered(1, 2).await;
    let at = |key: &str| RefParams {
        surface: crate::types::Surface::Route,
        id: "tab".into(),
        inst: Some(1),
        key: key.into(),
        op: RefOp::Play,
        args: None,
    };
    assert_eq!(s.core.ref_target(&s.pctx.id, &at("v")).unwrap(), (s.conn, false), "delivered muted");
    assert_eq!(s.core.ref_target(&s.pctx.id, &at("p")).unwrap(), (s.conn, false));
    for missing in ["t", "q", "nope"] {
        assert_eq!(s.core.ref_target(&s.pctx.id, &at(missing)).unwrap_err().code, ErrorCode::Einval, "{missing}");
    }
    let other = RefParams { inst: Some(2), ..at("v") };
    assert_eq!(s.core.ref_target(&s.pctx.id, &other).unwrap_err().code, ErrorCode::Einval);
    // The run ends: its stylesheets and logged drops go with it.
    s.core.styles_ended(&s.pctx.id, RunId(1));
    assert!(s.core.styles(&s.pctx.id).is_empty());
    let _ = &s.ctx;
}

/// §5.3: `ui.styles` is for the element look, and a call whose sandbox run ended while it waited is refused and sets
/// nothing, as is a later one from that run. The CSS images of a set are served while it is set, with no tree (§6.4).
#[tokio::test(start_paused = true)]
async fn stylesheets_are_for_the_element_look_and_end_with_their_run() {
    let s = setup();
    let plain = r#"{"manifestVersion":1,"id":"io.example.plain","name":"Plain","version":"1.0.0","description":"d",
        "api":"^1.1","contributes":{"quickAccessTabs":[{"id":"tab","title":"Tab"}]}}"#;
    let p = crate::testing::plugin_ctx(plain, &[]);
    let sheet = format!(".a {{ background: url(\"{DATA}\") }}");
    let e = s.core.set_styles(&p, RunId(1), vec![sheet.clone()]).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Eperm);
    assert!(s.core.styles(&p.id).is_empty());

    let checks = s.core.lock().slot(&s.pctx.id).checks.clone();
    checks.lock().await.owed = Duration::from_secs(3);
    let (core, pctx, waiting) = (s.core.clone(), s.pctx.clone(), sheet.clone());
    let t = tokio::spawn(async move { core.set_styles(&pctx, RunId(1), vec![waiting]).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    s.core.styles_ended(&s.pctx.id, RunId(1));
    assert_eq!(t.await.unwrap().unwrap_err().code, ErrorCode::Eperm);
    let r = data_ref(DATA);
    assert!(s.core.styles(&s.pctx.id).is_empty() && !s.core.delivered_media(&s.pctx.id, &r));
    let e = s.core.set_styles(&s.pctx, RunId(1), vec![sheet.clone()]).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Eperm);

    s.core.set_styles(&s.pctx, RunId(2), vec![sheet]).await.unwrap();
    assert!(s.core.delivered_media(&s.pctx.id, &r));
    assert_eq!(s.core.delivered_data_url(&s.pctx.id, r.trim_start_matches("data-sha256:")).as_deref(), Some(DATA));
    s.core.styles_ended(&s.pctx.id, RunId(2));
    assert!(!s.core.delivered_media(&s.pctx.id, &r));
}

/// §6.8 rule 3: a tree is counted with the trees its document shows, never with one checked but not shown. Instance
/// 1 shows X; a slow tree for it is checked, then replaced by X again while Y for instance 2 waits its turn. Y is
/// counted with X, and refused where X and Y together are (a cycle, or a `use` multiplying a large group).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_trees_shown_together_are_counted_together() {
    let uses: Vec<Value> =
        (0..2000).map(|i| json!({"key": format!("u{i}"), "tag": "use", "props": {"href": "#a"}})).collect();
    let x = tree(json!([{"key": "s", "tag": "svg", "children": [{"key": "g", "tag": "g", "props": {"id": "a"}},
        {"key": "us", "tag": "g", "children": uses}]}]));
    let rects: Vec<Value> =
        (0..9000).map(|i| json!({"key": format!("r{i}"), "tag": "rect", "props": {"width": "1"}})).collect();
    let y = tree(json!([{"key": "s", "tag": "svg", "children": [{"key": "g", "tag": "g", "props": {"id": "a"},
        "children": rects}]}]));
    for (x, y) in [(icon("x", "y"), icon("y", "x")), (x, y)] {
        let (ex, ey) = (run(&x, &[], (0, 0), &[], false).1.unwrap(), run(&y, &[], (0, 0), &[], false).1.unwrap());
        assert!(count_document(&[&ex, &ey]).is_err());
        let s = setup();
        s.open(1, SurfaceKind::GamePageSection);
        s.open(2, SurfaceKind::Route);
        s.push(1, x.clone());
        assert_eq!(s.delivered(1, 1).await[0]["type"], "elements");
        s.push(1, tree(json!([{"key": "slow", "tag": "p"}])));
        tokio::time::sleep(Duration::from_millis(100)).await;
        s.push(2, y);
        s.push(1, x);
        let two = s.delivered(2, 1).await;
        assert_eq!(two[0]["type"], "panel", "Y is refused: {}", two[0]);
        assert_eq!(s.delivered(1, 2).await[1]["type"], "elements", "X again");
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(s.rec.trees(1).len(), 2, "the slow tree is never delivered");
        let st = s.core.lock();
        assert!(st.slots[&s.pctx.id].instances[&2].shown.checked.is_none());
    }
}

/// A check that fails draws the error card, which the plugin's log explains; the instance does not wait for it.
#[tokio::test]
async fn a_failed_check_draws_the_error_card() {
    let s = setup();
    s.open(1, SurfaceKind::Route);
    s.push(1, tree(json!([{"key": "panic", "tag": "p"}])));
    let got = s.delivered(1, 1).await;
    assert_eq!(got[0]["type"], "panel");
    assert!(got[0].to_string().contains("the check failed"), "{}", got[0]);
    assert!(s.log().iter().any(|l| l.contains("the check failed")), "{:?}", s.log());
}

/// §6.8 rule 4: whether a video may sound is decided when its tree comes, not when its turn to be checked does; then
/// it keeps its sound while its key and source stay.
#[tokio::test(start_paused = true)]
async fn a_video_sounds_after_an_activation_fresh_when_its_tree_came() {
    let s = setup();
    s.open(1, SurfaceKind::Route);
    let video = |src: &str| tree(json!([{"key": "v", "tag": "video", "props": {"src": src}}]));
    let checks = s.core.lock().slot(&s.pctx.id).checks.clone();
    checks.lock().await.owed = Duration::from_secs(2);
    let press = UserActivation::UiEvent { node_type: "elements".into(), prop: "press".into() };
    s.ctx.svc().broker.record_activation(&s.pctx.id, press);
    let t0 = Instant::now();
    s.push(1, video(WEBM));
    let got = s.delivered(1, 1).await;
    assert!(t0.elapsed() >= Duration::from_secs(3), "checked after the 2 s: {:?}", t0.elapsed());
    assert!(got[0]["children"][0]["props"].get("muted").is_none(), "{}", got[0]);
    s.push(1, video(WEBM));
    assert!(s.delivered(1, 2).await[1]["children"][0]["props"].get("muted").is_none());
    s.push(1, video("https://video.akamai.steamstatic.com/b.webm"));
    assert_eq!(s.delivered(1, 3).await[2]["children"][0]["props"]["muted"], true);
}

/// §5.2: `layout` carries boxes of the target's nodes only, merged with those held back up to 2,000 (`view` and
/// `layer` the latest's); a §6 tree's target has none.
#[tokio::test]
async fn layouts_are_merged_and_kept_to_the_targets_nodes() {
    let s = setup();
    s.open(1, SurfaceKind::Route);
    let keys: Vec<Value> = (0..1100).map(|i| json!({"key": format!("k{i}"), "tag": "p"})).collect();
    s.push(1, tree(Value::Array(keys)));
    s.delivered(1, 1).await;
    let l = |w: f64, keys: std::ops::Range<usize>, x: f64| LayoutParams {
        surface: Surface::Route,
        id: "tab".into(),
        inst: Some(1),
        view: View { w, h: 800.0 },
        boxes: keys.map(|i| (format!("k{i}"), [x, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0])).collect(),
        layer: Some(format!("k{w}")),
    };
    let held = |s: &Setup| {
        let st = s.core.lock();
        let held = st.slots[&s.pctx.id].instances[&1].shown.layouts.as_ref().unwrap().0.clone();
        let next = held.next.lock().unwrap().clone().unwrap();
        next
    };
    let mut one = l(1.0, 0..2, 1.0);
    one.boxes.insert("nope".into(), [0.0; 8]);
    s.core.layout(s.conn, &s.pctx.id, one).unwrap();
    s.core.layout(s.conn, &s.pctx.id, l(2.0, 1..1000, 2.0)).unwrap();
    let next = held(&s);
    assert_eq!((next.view.w, next.layer.as_deref(), next.boxes.len()), (2.0, Some("k2"), 1000));
    assert_eq!((next.boxes["k0"][0], next.boxes["k1"][0]), (1.0, 2.0), "joined, the latest's box wins");
    assert!(!next.boxes.contains_key("nope"), "a key the tree does not hold");
    s.core.layout(s.conn, &s.pctx.id, l(3.0, 0..1001, 3.0)).unwrap();
    assert_eq!(held(&s).boxes.len(), 1001, "over 2,000 together: the latest alone");

    s.push(1, json!({"type": "panel", "children": []}));
    s.delivered(1, 2).await;
    s.core.lock().slot(&s.pctx.id).instances.get_mut(&1).unwrap().shown.elements = None;
    assert_eq!(s.core.layout(s.conn, &s.pctx.id, l(4.0, 0..1, 4.0)).unwrap_err().code, ErrorCode::Einval);
    let other = ConnId(s.conn.0 + 1);
    assert_eq!(s.core.layout(other, &s.pctx.id, l(4.0, 0..1, 4.0)).unwrap_err().code, ErrorCode::Eperm);
}

/// §6.8 rule 6: a handler id is a press only when every prop that uses it in the tree is a press prop,
/// whichever comes first; an event of it still reaches the plugin.
#[test]
fn a_handler_id_on_a_press_and_another_prop_is_no_press() {
    let t = tree(json!([
        {"key": "f", "tag": "Focusable", "props": {"onGamepadFocus": "h:5", "onOKButton": "h:5"}},
        {"key": "g", "tag": "Focusable", "props": {"onActivate": "h:6", "onGamepadFocus": "h:6"}},
        {"key": "d", "tag": "div", "props": {"onClick": "h:7", "onMouseEnter": "h:7"}},
        {"key": "b", "tag": "Focusable", "props": {"onOKButton": "h:8", "onActivate": "h:8"}},
        {"key": "c", "tag": "div", "props": {"onClick": "h:9"}},
        {"key": "e", "tag": "div", "props": {"onContextMenu": "h:9", "onWheel": "h:10"}},
        {"key": "w", "tag": "div", "props": {"onClick": "h:10"}},
    ]));
    let (d, e) = run(&t, &[], (0, 0), &[], false);
    assert!(e.is_some(), "{:?}", d.error);
    let props = [5, 6, 7, 8, 9, 10].map(|h| d.handlers[&h].prop);
    assert_eq!(props, ["event", "event", "event", "press", "press", "event"]);
}

/// A shim-l3 connection whose writer is held up (Steam busy): while held, a tree for a target that has one queued
/// takes its place (§7.1). It records the targets it was told closed.
#[derive(Debug, Default)]
struct Stalled {
    hold: std::sync::atomic::AtomicBool,
    queued: std::sync::Mutex<HashSet<String>>,
    forgot: std::sync::Mutex<Vec<String>>,
}

impl ClientSink for Stalled {
    fn send(&self, push: &Push) -> bool {
        self.offer(push) != crate::clients::Offer::Gone
    }

    fn offer(&self, push: &Push) -> crate::clients::Offer {
        let mut q = self.queued.lock().unwrap();
        if !self.hold.load(std::sync::atomic::Ordering::SeqCst) {
            q.clear();
            return crate::clients::Offer::Queued;
        }
        match q.insert(format!("{} {}", push.ev, push.p["inst"])) {
            true => crate::clients::Offer::Queued,
            false => crate::clients::Offer::Replaced,
        }
    }

    fn forget(&self, plugin: &PluginId, surface: Surface, id: &str, inst: Option<u64>) {
        self.forgot.lock().unwrap().push(format!("{plugin} {} {id} {inst:?}", surface.as_str()));
    }
}

/// §6.8 rule 6: a tree that took the place of one still queued for shim-l3 leaves the view the tree shim-l3 drew, so a
/// press in it counts while two newer trees wait (the second in the first's place). §7.1: what is queued for an instance
/// or modal goes when it closes.
#[tokio::test]
async fn a_tree_shim_l3_never_got_keeps_no_place_and_a_close_drops_what_is_queued() {
    let s = setup();
    let sink = Arc::new(Stalled::default());
    let conn = s.ctx.clients().register(Endpoint::Shim { injection: 2 }, None, sink.clone());
    let mut shown = Shown::with(conn, ConnMeta { class: Class::Shim, home_or_overlay: false, store_page: false });
    shown.elements = Some(Doc::Main);
    let i = Instance {
        inst: 1,
        kind: SurfaceKind::Route,
        id: "tab".into(),
        appid: None,
        ctx: RenderCtx::Focus(FocusCtx::default()),
        shown,
        opening: None,
        pushed: 0,
    };
    s.core.lock().slot(&s.pctx.id).instances.insert(1, i);
    let newest = |s: &Setup| {
        let st = s.core.lock();
        st.slots[&s.pctx.id].instances[&1].shown.views.get(&conn).and_then(|v| v.newest.as_ref().map(|d| d.rev))
    };
    let deliver = |s: &Setup, n: u32| {
        let t = tree(
            json!([{"key": "b", "tag": "button", "props": {"onClick": "h:1"}}, {"key": "t", "text": format!("{n}")}]),
        );
        s.push(1, t)
    };
    let t0 = Instant::now();
    let drawn = deliver(&s, 0);
    while newest(&s) != Some(drawn) {
        assert!(t0.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    sink.hold.store(true, std::sync::atomic::Ordering::SeqCst);
    for n in 1..=2 {
        let rev = deliver(&s, n);
        while newest(&s) != Some(rev) {
            assert!(t0.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    let press = |rev| {
        let st = s.core.lock();
        st.slots[&s.pctx.id].instances[&1].shown.handler(conn, 1, Some(rev)).map(|(i, ok)| ok && i.prop == "press")
    };
    assert_eq!(press(drawn), Some(true), "a press in the tree shim-l3 drew counts");

    {
        let mut st = s.core.lock();
        let slot = st.slot(&s.pctx.id);
        slot.modal_seq = 1;
        let shown = Shown::with(conn, ConnMeta { class: Class::Shim, home_or_overlay: false, store_page: false });
        let m = crate::supervisor::surfaces::Modal {
            id: "m:1".into(),
            run: RunId(1),
            parent: 1,
            parent_kind: SurfaceKind::Route,
            parent_id: "tab".into(),
            conn,
            shown,
        };
        slot.modal = Some(m);
    }
    s.core.close_modal(&s.pctx.id, "m:1").await.unwrap();
    let close = bathys_proto::api::SurfaceCloseParams {
        plugin: s.pctx.id.clone(),
        surface: Surface::Route,
        id: "tab".into(),
        inst: Some(1),
    };
    s.core.close_surface(conn, &close).await.unwrap();
    let id = &s.pctx.id;
    assert_eq!(*sink.forgot.lock().unwrap(), [format!("{id} route tab Some(1)")], "a modal's close does it itself");
}
