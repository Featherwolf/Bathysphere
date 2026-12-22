// SPDX-License-Identifier: GPL-2.0-or-later
//! Plugin trees → delivered trees (§6, §6.2, §6.3, §6.4, §7.1).
//!
//! Every tree a plugin renders or pushes is validated with
//! [`bathys_proto::ui::validate_tree_with`] (against the manifest's settings and instructions),
//! then converted:
//!
//! - `text`, `listItem` and `field` `date`/`number` are formatted in the `init` locale and the
//!   device time zone ([`super::format`]) into `text` / `description` / `value` (the single `{}`
//!   is replaced, or the formatted value becomes the prop);
//! - every `data:` image URL (`image.src`/`srcFull`, `video.poster`, gallery `thumb`/`full`/
//!   `poster`) becomes `data-sha256:<hex>`, and the data URL is kept for `/media/`;
//! - every `richText` becomes `{type, key?, chunk, clamp?, doc}` with the sanitised `doc`
//!   ([`super::richtext`]; `chunk` default 1,100);
//! - a collapsible `section`'s `defaultOpen` applies only the first time its key is seen: hostd
//!   keeps the open state per (instance, key) and writes it back into later trees;
//! - every `setting` becomes the control a renderer draws, from the installed manifest and the
//!   setting's current value ([`ui::DeliveredSetting`]); a `when` toggle carries `homeOnly`.
//!   Setting values are manifest settings, never `secrets`;
//! - the shim-l3 form has every `textField {secret: true}` `value` replaced by `""`.
//!
//! The result is checked with [`bathys_proto::ui::validate_delivered`] (2 MiB, one doc ≤
//! 512 KiB). Any failure delivers the error card instead (the plugin name and the first error's
//! JSON pointer, §6.3); an invalid tree is never an error to the requester.
//!
//! A [`Delivered`] also records what later checks need: the handler ids with their node type and
//! prop (`ui.event`, user activations), the `setting` keys (`ui.setting`, re-delivery when a
//! setting changes), the `doc` links
//! (`link.open`) and every image reference (§6.4 media serving).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{json, Map, Value};

use bathys_proto::manifest::{Manifest, MediaGroups};
use bathys_proto::ui::{
    self, data_ref, error_card, fill_placeholder, node_type_of, richtext, DeliveredSetting, HandlerId, NodeType,
    PluginContext, UiError, UiErrorKind, DEFAULT_RICHTEXT_CHUNK, HANDLER_PROPS,
};

use super::format::{DateStyle, Formatter};
use super::richtext::{sanitize, Format, MediaRules};

/// What a handler id stands for in a delivered tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandlerInfo {
    /// Node type that carries it; `None` in an element tree (§6.8).
    pub node_type: Option<NodeType>,
    /// Handler prop (`onClick`, `onChange`, `onSubmit`, `onToggle`, `onIndexChange`), or
    /// `actions` for an action handler; in an element tree `press` for a user activation and `event` for any
    /// other event (§6.8 rule 6).
    pub prop: &'static str,
    /// For a collapsible section's `onToggle`: the section's key.
    pub section_key: Option<String>,
}

/// One delivered tree and what was found in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Delivered {
    /// The tree for Home, the overlay and web clients.
    pub tree: Value,
    /// The shim-l3 form, when it differs (secret `textField` values removed).
    shim: Option<Value>,
    /// Handler ids → what they belong to.
    pub handlers: HashMap<u64, HandlerInfo>,
    /// `setting` node keys.
    pub settings: HashSet<String>,
    /// Links of every `doc`.
    pub links: HashSet<String>,
    /// Image references: `asset:` paths, remote URLs, `data-sha256:` references.
    pub media: HashSet<String>,
    /// `data-sha256` hex → the data URL it replaced.
    pub data_urls: HashMap<String, Arc<str>>,
    /// This is the error card of an invalid tree.
    pub error: Option<UiError>,
    /// An element tree that passed the checks and the counts, and the document it is counted in (§6.8 rule 3).
    pub elements: Option<(super::elements::Doc, Arc<bathys_proto::ui::elements::Elements>)>,
    /// The node keys of that element tree (what `layout` boxes may name, §5.2).
    pub keys: HashSet<String>,
    /// Its revision: the seq of the tree it was delivered from, which an element target's `ui.event` names (§6.8
    /// rule 6).
    pub rev: u64,
}

impl Delivered {
    /// The tree for a renderer (`elements`: one that draws element trees, shim-l3 or a store page).
    pub fn tree_for(&self, elements: bool) -> &Value {
        match (&self.shim, elements) {
            (Some(s), true) => s,
            _ => &self.tree,
        }
    }

    /// A host-written tree (error card, status card): nothing in it is interactive.
    pub fn host(tree: Value) -> Delivered {
        Delivered {
            tree,
            shim: None,
            handlers: HashMap::new(),
            settings: HashSet::new(),
            links: HashSet::new(),
            media: HashSet::new(),
            data_urls: HashMap::new(),
            error: None,
            elements: None,
            keys: HashSet::new(),
            rev: 0,
        }
    }

    /// The reference delivered for an image URL, recorded for media serving (§6.4): a `data:` URL becomes its
    /// `data-sha256:` reference, and the data URL is kept for `/media/` and `media.get`.
    pub fn media_ref(&mut self, url: &str) -> String {
        let r = if url.starts_with("data:") { data_ref(url) } else { url.to_owned() };
        if let Some(hex) = r.strip_prefix("data-sha256:") {
            self.data_urls.insert(hex.to_owned(), Arc::from(url));
        }
        self.media.insert(r.clone());
        r
    }

    /// The sanitised `doc` of `html` in `format` (§6.4), its links and images recorded.
    pub fn doc(&mut self, html: &str, format: Format, rules: &MediaRules<'_>) -> Result<Value, String> {
        let s = sanitize(html, format, rules);
        let (_, links) = richtext::validate_doc_links(&s.doc).map_err(|e| e.to_string())?;
        self.links.extend(links);
        self.media.extend(s.images);
        Ok(s.doc)
    }
}

/// What converting a plugin's tree needs.
pub struct DeliverCtx<'a> {
    /// The plugin's display name (error cards).
    pub plugin_name: &'a str,
    /// Its installed manifest (media rules, setting definitions).
    pub manifest: &'a Manifest,
    /// Its current settings (`setting` nodes show these values).
    pub settings: &'a Map<String, Value>,
    /// Its settings and instructions (tree validation).
    pub tree_ctx: &'a PluginContext,
    /// The `init` locale's formatters.
    pub formatter: &'a Formatter,
    /// Host media groups.
    pub groups: &'a MediaGroups,
}

/// Convert `tree` (a plugin tree) for delivery; `sections` is the open state of collapsible
/// sections of this instance (updated with keys seen for the first time). Never fails: an
/// invalid tree delivers the error card.
pub fn deliver(tree: &Value, cx: &DeliverCtx<'_>, sections: &mut HashMap<String, bool>) -> Delivered {
    match try_deliver(tree, cx, sections) {
        Ok(d) => d,
        Err(e) => error_delivered(cx.plugin_name, e),
    }
}

/// The error card for `error`.
pub fn error_delivered(plugin_name: &str, error: UiError) -> Delivered {
    let mut d = Delivered::host(error_card(plugin_name, &error));
    d.error = Some(error);
    d
}

fn try_deliver(tree: &Value, cx: &DeliverCtx<'_>, sections: &mut HashMap<String, bool>) -> Result<Delivered, UiError> {
    ui::validate_tree_with(tree, cx.tree_ctx)?;
    let mut out = tree.clone();
    let mut conv = Conv { cx, sections, new_sections: Vec::new(), d: Delivered::host(Value::Null), secret: false };
    conv.node(&mut out, String::new())?;
    let Conv { mut d, secret, new_sections, .. } = conv;
    ui::validate_delivered(&out, false)?;
    if secret {
        let mut s = out.clone();
        strip_secrets(&mut s);
        ui::validate_delivered(&s, true)?;
        d.shim = Some(s);
    }
    for (k, v) in new_sections {
        sections.entry(k).or_insert(v);
    }
    d.tree = out;
    Ok(d)
}

fn uerr(pointer: &str, prop: &str, reason: impl Into<String>) -> UiError {
    UiError {
        pointer: pointer.to_owned(),
        kind: UiErrorKind::InvalidProp { prop: prop.to_owned(), reason: reason.into() },
    }
}

struct Conv<'a, 'b> {
    cx: &'a DeliverCtx<'a>,
    sections: &'b HashMap<String, bool>,
    new_sections: Vec<(String, bool)>,
    d: Delivered,
    secret: bool,
}

impl Conv<'_, '_> {
    fn node(&mut self, v: &mut Value, pointer: String) -> Result<(), UiError> {
        let ty = node_type_of(v);
        let Some(obj) = v.as_object_mut() else { return Ok(()) };
        let Some(ty) = ty else { return Ok(()) };
        let key = obj.get("key").and_then(Value::as_str).map(str::to_owned);
        for prop in HANDLER_PROPS {
            if let Some(h) = obj.get(*prop).and_then(Value::as_str).and_then(|s| s.parse::<HandlerId>().ok()) {
                let section_key = (ty == NodeType::Section && *prop == "onToggle").then(|| key.clone()).flatten();
                self.d.handlers.insert(h.0, HandlerInfo { node_type: Some(ty), prop, section_key });
            }
        }
        if let Some(actions) = obj.get("actions").and_then(Value::as_object) {
            for a in actions.values() {
                if let Some(h) = a.get("handler").and_then(Value::as_str).and_then(|s| s.parse::<HandlerId>().ok()) {
                    self.d
                        .handlers
                        .insert(h.0, HandlerInfo { node_type: Some(ty), prop: "actions", section_key: None });
                }
            }
        }
        if matches!(ty, NodeType::Button | NodeType::ListItem | NodeType::Badge | NodeType::Text) {
            if let Some(icon) = obj.get("icon").and_then(Value::as_str).filter(|s| s.starts_with("asset:")) {
                self.d.media.insert(icon.to_owned());
            }
        }
        match ty {
            NodeType::Text => self.formatted(obj, "text", &pointer)?,
            NodeType::ListItem => self.formatted(obj, "description", &pointer)?,
            NodeType::Field => self.formatted(obj, "value", &pointer)?,
            NodeType::Image => {
                for p in ["src", "srcFull"] {
                    self.image(obj, p);
                }
            }
            NodeType::Video => self.image(obj, "poster"),
            NodeType::MediaGallery => {
                if let Some(Value::Array(items)) = obj.get_mut("items") {
                    for item in items.iter_mut().filter_map(Value::as_object_mut) {
                        for p in ["thumb", "full", "poster"] {
                            self.image(item, p);
                        }
                    }
                }
            }
            NodeType::RichText => self.rich_text(obj, &pointer)?,
            NodeType::Section => {
                if obj.get("collapsible") == Some(&Value::Bool(true)) {
                    if let Some(k) = &key {
                        match self.sections.get(k) {
                            Some(open) => {
                                obj.insert("defaultOpen".into(), Value::Bool(*open));
                            }
                            None => {
                                let open = obj.get("defaultOpen").and_then(Value::as_bool).unwrap_or(true);
                                self.new_sections.push((k.clone(), open));
                            }
                        }
                    }
                }
            }
            NodeType::TextField => {
                if obj.get("secret") == Some(&Value::Bool(true)) {
                    self.secret = true;
                }
            }
            NodeType::Setting => {
                let key = obj.get("key").and_then(Value::as_str).unwrap_or_default().to_owned();
                // The plugin tree was validated against the manifest: the key is one of its settings.
                let Some(def) = self.cx.manifest.setting(&key) else {
                    return Err(uerr(&pointer, "key", format!("`{key}` is not one of the plugin's settings")));
                };
                let home_only = self.cx.manifest.is_when_toggle(&key);
                let s = DeliveredSetting::from_def(def, self.cx.settings.get(&key), home_only);
                *v = s.to_value();
                self.d.settings.insert(key);
                return Ok(());
            }
            _ => {}
        }
        if let Some(Value::Array(children)) = obj.get_mut("children") {
            for (i, c) in children.iter_mut().enumerate() {
                self.node(c, format!("{pointer}/children/{i}"))?;
            }
        }
        Ok(())
    }

    /// `date`/`number` → `target` (§6.2).
    fn formatted(&mut self, obj: &mut Map<String, Value>, target: &str, pointer: &str) -> Result<(), UiError> {
        let date = obj.remove("date");
        let style = obj.remove("dateStyle");
        let number = obj.remove("number");
        let formatted = match (date, number) {
            (Some(d), _) => {
                let secs = d
                    .as_i64()
                    .or_else(|| d.as_f64().map(|f| f as i64))
                    .ok_or_else(|| uerr(pointer, "date", "must be an integer"))?;
                let style = DateStyle::from_prop(style.as_ref().and_then(Value::as_str));
                self.cx.formatter.date(secs, style).map_err(|e| uerr(pointer, "date", e))?
            }
            (None, Some(n)) => {
                let n = n.as_f64().ok_or_else(|| uerr(pointer, "number", "must be a number"))?;
                self.cx.formatter.number(n).map_err(|e| uerr(pointer, "number", e))?
            }
            (None, None) => return Ok(()),
        };
        let template = obj.get(target).and_then(Value::as_str);
        let text = fill_placeholder(template, &formatted);
        obj.insert(target.to_owned(), Value::String(text));
        Ok(())
    }

    /// An image-rule prop: `data:` → `data-sha256:`, every reference recorded.
    fn image(&mut self, obj: &mut Map<String, Value>, prop: &str) {
        if let Some(Value::String(s)) = obj.get(prop) {
            let r = self.d.media_ref(&s.clone());
            obj.insert(prop.to_owned(), Value::String(r));
        }
    }

    fn rich_text(&mut self, obj: &mut Map<String, Value>, pointer: &str) -> Result<(), UiError> {
        let html = obj.get("html").and_then(Value::as_str).unwrap_or_default();
        let format = Format::from_prop(obj.get("format").and_then(Value::as_str));
        let rules = MediaRules { media: &self.cx.manifest.media, groups: self.cx.groups };
        let doc = self.d.doc(html, format, &rules).map_err(|reason| UiError {
            pointer: format!("{pointer}/html"),
            kind: UiErrorKind::InvalidProp { prop: "html".into(), reason },
        })?;
        let mut out = Map::new();
        out.insert("type".into(), json!("richText"));
        if let Some(k) = obj.get("key") {
            out.insert("key".into(), k.clone());
        }
        let chunk = obj.get("chunk").cloned().unwrap_or_else(|| json!(DEFAULT_RICHTEXT_CHUNK));
        out.insert("chunk".into(), chunk);
        if let Some(c) = obj.get("clamp") {
            out.insert("clamp".into(), c.clone());
        }
        out.insert("doc".into(), doc);
        *obj = out;
        Ok(())
    }
}

/// Replace every `textField {secret: true}` value by `""` (the shim-l3 form, §7.1).
fn strip_secrets(v: &mut Value) {
    let mut stack = vec![v];
    while let Some(n) = stack.pop() {
        let Some(obj) = n.as_object_mut() else { continue };
        if obj.get("type").and_then(Value::as_str) == Some("textField") && obj.get("secret") == Some(&Value::Bool(true))
        {
            obj.insert("value".into(), Value::String(String::new()));
        }
        if let Some(Value::Array(children)) = obj.get_mut("children") {
            stack.extend(children.iter_mut());
        }
    }
}

/// A host status card for an instance whose plugin is not running (crash, suspension, stop).
pub fn status_card(plugin_name: &str, tone: &str, text: &str) -> Delivered {
    let title: String = plugin_name.chars().take(256).collect();
    let tree = ui::node_object(
        NodeType::Panel,
        &[("title", Value::String(super::logs::cut(&title, ui::MAX_STRING_BYTES).to_owned()))],
        vec![ui::node_object(
            NodeType::Callout,
            &[("text", Value::String(super::logs::cut(text, ui::MAX_STRING_BYTES).to_owned())), ("tone", tone.into())],
            vec![],
        )],
    );
    Delivered::host(tree)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::tz::TimeZone;

    fn manifest() -> Manifest {
        Manifest::parse(
            r#"{"manifestVersion":1,"id":"io.example.deliver.t","name":"Deliver","version":"1.0.0","description":"d",
                "api":"^1.1","media":{"images":["img.example.com"]},"permissions":["network"],
                "settings":[{"key":"on","type":"toggle","label":"On","default":false}]}"#,
        )
        .unwrap()
    }

    fn run(tree: Value, sections: &mut HashMap<String, bool>) -> Delivered {
        run_with(&manifest(), &Map::new(), tree, sections)
    }

    fn run_with(
        m: &Manifest,
        settings: &Map<String, Value>,
        tree: Value,
        sections: &mut HashMap<String, bool>,
    ) -> Delivered {
        let tc = m.tree_context();
        let f = Formatter::new("en", TimeZone::UTC);
        let g = MediaGroups::builtin();
        let cx = DeliverCtx { plugin_name: "Deliver", manifest: m, settings, tree_ctx: &tc, formatter: &f, groups: &g };
        deliver(&tree, &cx, sections)
    }

    #[test]
    fn formats_references_and_handlers() {
        let data = "data:image/png;base64,iVBORw0KGgo=";
        let tree = json!({"type": "panel", "children": [
            {"type": "text", "text": "Played {}", "date": 1_795_780_800, "dateStyle": "long"},
            {"type": "text", "number": 1234.567},
            {"type": "listItem", "label": "x", "number": 2.0, "onClick": "h:3", "actions": {"secondary": {"label": "S", "handler": "h:4"}}},
            {"type": "field", "label": "Size", "value": "{} MB", "number": 10.5},
            {"type": "image", "src": data, "alt": "", "srcFull": "https://img.example.com/a.png"},
            {"type": "slider", "label": "s", "min": 0, "max": 1, "step": 0.1, "value": 0.5, "onChange": "h:5"},
            {"type": "setting", "key": "on"},
            {"type": "richText", "html": "<p><a href=\"https://a.example.com/x\">l</a></p>"},
        ]});
        let d = run(tree, &mut HashMap::new());
        assert!(d.error.is_none(), "{:?}", d.error);
        let c = &d.tree["children"];
        assert_eq!(c[0], json!({"type": "text", "text": "Played November 27, 2026"}));
        assert_eq!(c[1], json!({"type": "text", "text": "1,234.57"}));
        assert_eq!(c[2]["description"], json!("2"));
        assert!(c[2].get("number").is_none());
        assert_eq!(c[3]["value"], json!("10.5 MB"));
        let r = data_ref(data);
        assert_eq!(c[4]["src"], json!(r));
        assert_eq!(c[7]["chunk"], json!(1100));
        assert!(c[7].get("html").is_none());
        assert_eq!(
            d.handlers[&3],
            HandlerInfo { node_type: Some(NodeType::ListItem), prop: "onClick", section_key: None }
        );
        assert_eq!(d.handlers[&4].prop, "actions");
        assert_eq!(d.handlers[&5].node_type, Some(NodeType::Slider));
        assert!(d.settings.contains("on"));
        assert!(d.links.contains("https://a.example.com/x"));
        assert!(d.media.contains(&r) && d.media.contains("https://img.example.com/a.png"));
        assert_eq!(&*d.data_urls[r.trim_start_matches("data-sha256:")], data);
        assert_eq!(d.tree_for(true), &d.tree, "no secrets: one form");
    }

    #[test]
    fn invalid_trees_draw_the_error_card() {
        let d = run(json!({"type": "panel", "children": [{"type": "panel"}]}), &mut HashMap::new());
        let e = d.error.clone().unwrap();
        assert_eq!(e.pointer, "/children/0");
        assert_eq!(d.tree["title"], json!("Deliver"));
        assert_eq!(d.tree["children"][0]["type"], json!("badge"));
        assert!(d.handlers.is_empty());
        let unknown_setting =
            run(json!({"type": "panel", "children": [{"type": "setting", "key": "nope"}]}), &mut HashMap::new());
        assert!(unknown_setting.error.is_some());
        // The sanitiser keeps 50 images a doc (60 given: no error); five docs of 50 hold more remote images than a tree
        // may (200): an error card.
        let imgs = |k: usize| {
            (0..60).map(|i| format!("<img src=\"https://img.example.com/{k}/{i}.png\" alt=\"\">")).collect::<String>()
        };
        let d = run(json!({"type": "panel", "children": [{"type": "richText", "html": imgs(0)}]}), &mut HashMap::new());
        assert!(d.error.is_none(), "{:?}", d.error);
        let five: Vec<Value> = (0..5).map(|k| json!({"type": "richText", "html": imgs(k)})).collect();
        let d = run(json!({"type": "panel", "children": five}), &mut HashMap::new());
        assert!(d.error.is_some());
    }

    #[test]
    fn secrets_and_sections() {
        let tree = json!({"type": "panel", "children": [
            {"type": "textField", "label": "Token", "value": "s3cret", "secret": true, "onChange": "h:1"},
            {"type": "section", "key": "adv", "title": "Advanced", "collapsible": true, "defaultOpen": false, "onToggle": "h:2"},
        ]});
        let mut sections = HashMap::new();
        let d = run(tree.clone(), &mut sections);
        assert_eq!(d.tree["children"][0]["value"], json!("s3cret"));
        assert_eq!(d.tree_for(true)["children"][0]["value"], json!(""));
        assert_eq!(sections.get("adv"), Some(&false));
        assert_eq!(d.handlers[&2].section_key.as_deref(), Some("adv"));
        // The user opened it; the next tree keeps it open whatever defaultOpen says.
        sections.insert("adv".into(), true);
        let d2 = run(tree, &mut sections);
        assert_eq!(d2.tree["children"][1]["defaultOpen"], json!(true));
    }

    #[test]
    fn settings_are_delivered_as_their_controls_with_current_values() {
        let m = Manifest::parse(
            r#"{"manifestVersion":1,"id":"io.example.deliver.s","name":"Deliver","version":"1.0.0","description":"d",
                "api":"^1.1","permissions":["network"],"network":[{"host":"api.example.com","when":"sync"}],
                "settings":[
                  {"key":"sync","type":"toggle","label":"Sync online","default":false},
                  {"key":"show","type":"toggle","label":"Show playtime","default":true},
                  {"key":"size","type":"slider","label":"Font size","min":10,"max":24,"step":1,"default":14},
                  {"key":"mode","type":"select","label":"Mode","options":[{"value":"a","label":"A"},{"value":"b","label":"B"}],"default":"a"},
                  {"key":"name","type":"text","label":"Name","default":""}]}"#,
        )
        .unwrap();
        let mut settings = m.default_settings();
        settings.insert("size".into(), json!(18));
        settings.insert("mode".into(), json!("b"));
        settings.insert("name".into(), json!("Deck"));
        let tree = json!({"type": "panel", "children": [
            {"type": "setting", "key": "sync"},
            {"type": "row", "children": [{"type": "setting", "key": "show"}, {"type": "setting", "key": "size", "children": []}]},
            {"type": "setting", "key": "mode"},
            {"type": "setting", "key": "name"},
            {"type": "textField", "label": "Token", "value": "s3cret", "secret": true, "onChange": "h:1"},
        ]});
        let d = run_with(&m, &settings, tree, &mut HashMap::new());
        assert!(d.error.is_none(), "{:?}", d.error);
        let c = &d.tree["children"];
        assert_eq!(
            c[0],
            json!({"type": "setting", "key": "sync", "label": "Sync online", "control": "toggle", "value": false, "homeOnly": true})
        );
        assert_eq!(
            c[1]["children"][0],
            json!({"type": "setting", "key": "show", "label": "Show playtime", "control": "toggle", "value": true})
        );
        assert_eq!(
            c[1]["children"][1],
            json!({"type": "setting", "key": "size", "label": "Font size", "control": "slider", "value": 18, "min": 10, "max": 24, "step": 1})
        );
        assert_eq!(c[2]["options"], json!([{"value": "a", "label": "A"}, {"value": "b", "label": "B"}]));
        assert_eq!(c[2]["value"], json!("b"));
        assert_eq!(c[3]["value"], json!("Deck"));
        assert_eq!(d.settings, ["sync", "show", "size", "mode", "name"].into_iter().map(String::from).collect());
        // The shim form shows the same settings and no secret value.
        let shim = d.tree_for(true);
        assert_eq!(shim["children"][0], c[0]);
        assert_eq!(shim["children"][4]["value"], json!(""));
        assert!(!shim.to_string().contains("s3cret"));
        ui::validate_delivered(shim, true).unwrap();
        // A newer value is delivered with the next conversion.
        settings.insert("sync".into(), json!(true));
        let tree = json!({"type": "panel", "children": [{"type": "setting", "key": "sync"}]});
        let d = run_with(&m, &settings, tree, &mut HashMap::new());
        assert_eq!(d.tree["children"][0]["value"], json!(true));
    }

    #[test]
    fn status_card_is_a_valid_delivered_tree() {
        let c = status_card("Name", "warn", "Restarting");
        ui::validate_delivered(&c.tree, false).unwrap();
    }
}
