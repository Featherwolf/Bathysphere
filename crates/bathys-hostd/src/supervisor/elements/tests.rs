// SPDX-License-Identifier: GPL-2.0-or-later
use super::*;
use crate::clients::ClientSink;
use crate::supervisor::surfaces::{Class, ConnMeta, Instance, Pending};
use crate::supervisor::SupervisorConfig;
use crate::types::{Endpoint, FocusCtx, RenderCtx};
use bathys_proto::rpc::broker::RefOp;
use bathys_proto::ui::elements::id_prefix;
use serde_json::json;

const M: &str = r#"{"manifestVersion":1,"id":"io.example.elements.t","name":"Elements","version":"1.0.0","description":"d",
    "api":"^1.2","look":"elements","media":{"images":["img.example.com"]},"permissions":["network"],
    "contributes":{"quickAccessTabs":[{"id":"tab","title":"Tab"}],"gamePageSections":[{"id":"s","title":"S"}],
    "routes":[{"id":"page","title":"Page","path":"/page"}]}}"#;
const DATA: &str = "data:image/png;base64,iVBORw0KGgo=";

fn plugin() -> Arc<PluginCtx> {
    crate::testing::plugin_ctx(M, &[])
}

fn tree(children: Value) -> Value {
    json!({"type": "elements", "children": children})
}

fn run(
    t: &Value,
    others: &[Arc<Elements>],
    css: CssUse,
    allowed: &[&str],
    activated: bool,
) -> (Delivered, Option<Arc<Elements>>) {
    let allowed = allowed.iter().map(|s| s.to_string()).collect();
    check(&plugin(), &MediaGroups::builtin(), t, others, css, &allowed, activated)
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
        {"key": "v", "tag": "video", "props": {"src": "https://video.akamai.steamstatic.com/a.webm", "onLoadedData": "h:2"}},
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

    // A video sounds after a user activation, and stays so while the plugin leaves `muted` out.
    let (d, _) = run(&t, &[], (0, 0), &[], true);
    assert!(d.tree["children"][5]["props"].get("muted").is_none());
    let (d, _) = run(&t, &[], (0, 0), &["v"], false);
    assert!(d.tree["children"][5]["props"].get("muted").is_none());
    assert_eq!(unmuted(&d.tree), ["v".to_owned()].into_iter().collect());
    let quiet = tree(json!([{"key": "v", "tag": "video", "props": {"muted": true}}, {"key": "w", "tag": "video"}]));
    let (d, _) = run(&quiet, &[], (0, 0), &["v"], false);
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
        let mut shown = Shown::with(self.conn, ConnMeta { class: Class::Shim, home_or_overlay: false });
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

    fn push(&self, inst: u64, t: Value) -> u64 {
        let pending = Arc::new(Pending::plugin(self.core.next_tree_seq(), t, self.pctx.clone(), "en".into()));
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
    s.core.set_styles(&s.pctx, css("p { color: red }")).await.unwrap();
    let sheets = s.core.styles(&s.pctx.id);
    assert!(sheets[0].starts_with("@scope") && sheets[0].contains("color"), "{sheets:?}");
    let rules = |n: usize| ".b{color:blue}".repeat(n);
    let e = s.core.set_styles(&s.pctx, vec![rules(5000), rules(5000), rules(1)]).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Equota, "10,001 rules");
    assert_eq!(s.core.styles(&s.pctx.id), sheets, "a refused set changes nothing");
    // A tree's style elements count with the set: over 10,000 rules, the tree draws its error card.
    s.core.set_styles(&s.pctx, vec![rules(5000), rules(5000)]).await.unwrap();
    s.push(1, tree(json!([{"key": "st", "tag": "style", "children": [{"key": "c", "text": "p{color:red}"}]}])));
    assert_eq!(s.delivered(1, 1).await[0]["type"], "panel");
    // `ui.ref` names a node of the newest delivered tree.
    s.push(
        1,
        tree(json!([{"key": "v", "tag": "video"}, {"key": "p", "tag": "p", "children": [{"key": "t", "text": "x"}]}])),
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
    for missing in ["t", "nope"] {
        assert_eq!(s.core.ref_target(&s.pctx.id, &at(missing)).unwrap_err().code, ErrorCode::Einval, "{missing}");
    }
    let other = RefParams { inst: Some(2), ..at("v") };
    assert_eq!(s.core.ref_target(&s.pctx.id, &other).unwrap_err().code, ErrorCode::Einval);
    // The run ends: its stylesheets and logged drops go with it.
    s.core.styles_ended(&s.pctx.id);
    assert!(s.core.styles(&s.pctx.id).is_empty());
    let _ = &s.ctx;
}
