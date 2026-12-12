// SPDX-License-Identifier: MIT
use super::*;
use crate::ui::data_ref;
use std::collections::BTreeMap;

pub(crate) const ID: &str = "io.example.notes";

/// hostd's part, faked: a `data:` URL becomes its `data-sha256:` reference and any other stays as
/// it is; every reference it gives is recorded.
#[derive(Default)]
pub(crate) struct Fake(pub Vec<String>);

impl Host for Fake {
    fn media(&mut self, url: &str) -> Option<String> {
        let r = if url.starts_with("data:") { data_ref(url) } else { url.to_owned() };
        self.0.push(r.clone());
        Some(r)
    }

    fn doc(&mut self, html: &str) -> Result<Value, String> {
        if html == "too big" {
            return Err("the doc is over 512 KiB".into());
        }
        Ok(json!({"v": 1, "blocks": [{"t": "p", "inl": [{"t": "text", "s": html}]}]}))
    }
}

fn p() -> String {
    id_prefix(ID)
}

fn check(children: Value) -> Result<Elements, UiError> {
    check_elements(ID, &json!({"type": "elements", "children": children}), &mut Fake::default())
}

/// What a checked tree shows (rule 3).
fn shows(children: Value) -> usize {
    check(children).unwrap().shows
}

fn out(children: Value) -> Value {
    check(children).unwrap_or_else(|e| panic!("{e}")).tree["children"].clone()
}

/// The error's pointer and code.
fn fails(children: Value) -> (String, &'static str) {
    let e = check(children).expect_err("refused");
    (e.pointer, e.kind.code())
}

/// One element's delivered props.
fn props(tag: &str, props: Value) -> Value {
    out(json!([{"key": "k", "tag": tag, "props": props}]))[0].get("props").cloned().unwrap_or(json!({}))
}

fn one(name: &str, v: Value) -> Value {
    Value::Object(Map::from_iter([(name.to_owned(), v)]))
}

fn texts(n: usize) -> Value {
    json!((0..n).map(|i| json!({"key": i.to_string(), "text": ""})).collect::<Vec<_>>())
}

#[test]
fn void_elements_have_no_children_and_a_textarea_only_texts() {
    let kids = json!([{"key": "e", "tag": "b"}, {"key": "t1", "text": "x"}, {"key": "t2", "text": "y"}]);
    for tag in ["br", "img", "input", "hr", "wbr", "col", "area", "source", "track"] {
        let t = check(json!([{"key": "v", "tag": tag, "children": kids}])).unwrap();
        assert_eq!(t.tree["children"][0].get("children"), None, "{tag}");
        assert_eq!(t.dropped.0.iter().map(|d| d.0).collect::<Vec<_>>(), ["element"], "{tag}");
    }
    // a textarea's texts all stay (a long default text the stand-ins split; shim-l3 joins them)
    let t = out(json!([{"key": "a", "tag": "textarea", "children": kids}]));
    assert_eq!(t[0]["children"], json!([{"key": "t1", "text": "x"}, {"key": "t2", "text": "y"}]));
    let t =
        out(json!([{"key": "a", "tag": "textarea", "children": [{"key": "t", "text": "x"}]}, {"key": "p", "tag": "p", "children": kids}]));
    assert_eq!((t[0]["children"].as_array().unwrap().len(), t[1]["children"].as_array().unwrap().len()), (1, 3));
}

#[test]
fn the_prefix_is_bs_and_16_hex_digits() {
    let p = p();
    assert!(p.starts_with("bs") && p.ends_with('-') && p.len() == 19 && crate::rules::is_lower_hex(&p[2..18], 16), "{p}");
    assert_ne!(p, id_prefix("io.example.other"));
}

#[test]
fn nodes_are_text_elements_and_slots() {
    let t = out(json!([
        {"key": "t", "text": "hi"},
        {"key": "e", "tag": "div", "props": {"class": "a"}, "children": [{"key": "t2", "text": "x"}], "ref": true},
        {"key": "c", "tag": "Field", "props": {"label": "L"}, "children": [{"key": "s", "slot": "description", "children": [{"key": "b", "tag": "b"}]}]},
    ]));
    assert_eq!(
        t,
        json!([
            {"key": "t", "text": "hi"},
            {"key": "e", "tag": "div", "props": {"class": "a"}, "children": [{"key": "t2", "text": "x"}], "ref": true},
            {"key": "c", "tag": "Field", "props": {"label": "L"}, "children": [{"key": "s", "slot": "description", "children": [{"key": "b", "tag": "b"}]}]},
        ])
    );
}

#[test]
fn a_node_of_another_shape_refuses_the_tree() {
    let long = "k".repeat(MAX_KEY_BYTES + 1);
    for (children, pointer, code) in [
        (json!([1]), "/children/0", "invalid-tree"),
        (json!([{"text": "x"}]), "/children/0/key", "invalid-tree"),
        (json!([{"key": "", "text": "x"}]), "/children/0/key", "invalid-tree"),
        (json!([{"key": long, "text": "x"}]), "/children/0/key", "invalid-tree"),
        (json!([{"key": "a", "text": "x"}, {"key": "a", "text": "y"}]), "/children/1/key", "duplicate-key"),
        (json!([{"key": "a", "text": "x", "tag": "b"}]), "/children/0/tag", "invalid-tree"),
        (json!([{"key": "a", "text": 1}]), "/children/0/text", "invalid-tree"),
        (json!([{"key": "a", "tag": "div", "style": {}}]), "/children/0/style", "invalid-tree"),
        (json!([{"key": "a", "tag": "div", "ref": false}]), "/children/0/ref", "invalid-tree"),
        (json!([{"key": "a", "tag": 1}]), "/children/0/tag", "invalid-tree"),
        (json!([{"key": "a"}]), "/children/0/tag", "invalid-tree"),
        (json!([{"key": "a", "tag": "div", "props": []}]), "/children/0/props", "invalid-tree"),
        (json!([{"key": "a", "tag": "div", "children": {}}]), "/children/0/children", "invalid-tree"),
        (json!([{"key": "a", "tag": "div", "html": 1}]), "/children/0/html", "invalid-tree"),
        // A slot is only a component's child.
        (json!([{"key": "a", "slot": "label", "children": []}]), "/children/0", "invalid-tree"),
        (json!([{"key": "a", "tag": "div", "children": [{"key": "s", "slot": "label"}]}]), "/children/0/children/0", "invalid-tree"),
        (
            json!([{"key": "a", "tag": "Field", "children": [{"key": "s", "slot": "label", "children": [{"key": "t", "slot": "label"}]}]}]),
            "/children/0/children/0/children/0",
            "invalid-tree",
        ),
        // A function prop holds a handler id, whether or not it is kept.
        (json!([{"key": "a", "tag": "div", "props": {"onClick": "alert(1)"}}]), "/children/0/props/onClick", "invalid-handler"),
        (json!([{"key": "a", "tag": "div", "props": {"onBeforeInput": "x"}}]), "/children/0/props/onBeforeInput", "invalid-handler"),
        (json!([{"key": "a", "tag": "Button", "props": {"onClick": "h:01"}}]), "/children/0/props/onClick", "invalid-handler"),
    ] {
        assert_eq!(fails(children.clone()), (pointer.to_owned(), code), "{children}");
    }
    for root in [
        json!([]),
        json!({"type": "panel", "children": []}),
        json!({"type": "elements"}),
        json!({"type": "elements", "children": [], "x": 1}),
    ] {
        assert_eq!(check_elements(ID, &root, &mut Fake::default()).unwrap_err().kind.code(), "invalid-tree", "{root}");
    }
}

#[test]
fn limits_refuse_the_tree() {
    let deep = |n: usize| {
        let mut v = json!({"key": "0", "text": "x"});
        for i in 1..n {
            v = json!({"key": i.to_string(), "tag": "div", "children": [v]});
        }
        json!([v])
    };
    assert!(check(deep(MAX_ELEMENT_DEPTH)).is_ok());
    assert_eq!(fails(deep(MAX_ELEMENT_DEPTH + 1)).1, "invalid-tree");
    assert!(check(texts(MAX_ELEMENT_NODES)).is_ok());
    assert_eq!(fails(texts(MAX_ELEMENT_NODES + 1)), (String::new(), "invalid-tree"));
    let refs = |n: usize| json!((0..n).map(|i| json!({"key": i.to_string(), "tag": "i", "ref": true})).collect::<Vec<_>>());
    assert!(check(refs(MAX_REFS)).is_ok());
    assert_eq!(fails(refs(MAX_REFS + 1)), ("/children/100/ref".into(), "invalid-tree"));
    let handlers = |n: usize| {
        json!((0..n).map(|i| json!({"key": i.to_string(), "tag": "b", "props": {"onClick": format!("h:{i}")}})).collect::<Vec<_>>())
    };
    assert!(check(handlers(MAX_ELEMENT_HANDLERS)).is_ok());
    assert_eq!(fails(handlers(MAX_ELEMENT_HANDLERS + 1)).1, "invalid-tree");
    let imgs = |n: usize| {
        json!((0..n)
            .map(|i| json!({"key": i.to_string(), "tag": "img", "props": {"src": format!("https://img.example.com/{i}.png")}}))
            .collect::<Vec<_>>())
    };
    assert!(check(imgs(MAX_REMOTE_IMAGE_URLS)).is_ok());
    assert_eq!(fails(imgs(MAX_REMOTE_IMAGE_URLS + 1)).1, "too-many-remote-images");

    // Strings: 4 KiB, a style element's text and `html` 256 KiB, a data URL 256 KiB in an image
    // attribute or a style value.
    let s4 = "x".repeat(MAX_STRING_BYTES);
    assert!(check(json!([{"key": "a", "text": s4}])).is_ok());
    assert_eq!(fails(json!([{"key": "a", "text": format!("{s4}x")}])), ("/children/0/text".into(), "string-too-long"));
    assert_eq!(fails(json!([{"key": "a", "tag": "div", "props": {"title": format!("{s4}x")}}])).1, "string-too-long");
    assert_eq!(fails(json!([{"key": "a", "tag": "div", "props": {"title": [format!("{s4}x")]}}])).1, "string-too-long");
    assert_eq!(fails(json!([{"key": "a", "tag": "div", "props": one(&format!("{s4}x"), json!(1))}])).1, "string-too-long");
    assert_eq!(fails(json!([{"key": "a", "tag": format!("{s4}x")}])).1, "string-too-long");
    let big = "x".repeat(200 * 1024);
    assert!(check(json!([{"key": "a", "tag": "style", "children": [{"key": "t", "text": format!("/*{big}*/")}]}])).is_ok());
    assert!(check(json!([{"key": "a", "tag": "div", "html": big}])).is_ok());
    assert_eq!(fails(json!([{"key": "a", "tag": "div", "html": "x".repeat(MAX_RICHTEXT_HTML_BYTES + 1)}])).1, "string-too-long");
    let data = format!("data:image/png;base64,{}", "A".repeat(8 * 1024));
    assert!(check(json!([{"key": "a", "tag": "img", "props": {"src": data, "style": {"background": format!("url({data})")}}}])).is_ok());
    assert_eq!(fails(json!([{"key": "a", "tag": "div", "props": {"title": data}}])).1, "string-too-long");
    assert_eq!(fails(json!([{"key": "a", "tag": "Field", "props": {"label": data}}])).1, "string-too-long");

    // The serialised tree, and a prop's nesting.
    let huge: Vec<Value> = (0..300).map(|i| json!({"key": i.to_string(), "tag": "div", "props": {"title": s4}})).collect();
    assert_eq!(fails(json!(huge)).1, "tree-too-large");
    let nest = |n: usize| (0..n).fold(json!(1), |v, _| json!([v]));
    assert!(check(json!([{"key": "a", "tag": "Dropdown", "props": {"selectedOption": nest(MAX_PROP_NESTING)}}])).is_ok());
    assert_eq!(fails(json!([{"key": "a", "tag": "Dropdown", "props": {"selectedOption": nest(MAX_PROP_NESTING + 1)}}])).1, "invalid-tree");
}

#[test]
fn blocked_elements_drop_with_their_subtree_and_other_names_draw_as_spans() {
    for tag in BLOCKED_ELEMENTS {
        assert_eq!(
            out(json!([{"key": "a", "tag": tag, "props": {"id": "x"}, "children": [{"key": "t", "text": "x"}]}])),
            json!([]),
            "{tag}"
        );
    }
    for tag in ["x-widget", "img onerror=alert(1)", "sCRIPT", "path", "foreignObject"] {
        assert_eq!(
            out(json!([{"key": "a", "tag": tag, "children": [{"key": "t", "text": "x"}]}])),
            json!([{"key": "a", "tag": "span", "children": [{"key": "t", "text": "x"}]}]),
            "{tag}"
        );
    }
    // A capital starts a component; one not on the list is a `div` with its children.
    assert_eq!(out(json!([{"key": "a", "tag": "Script", "props": {"src": "x"}}])), json!([{"key": "a", "tag": "div"}]));
}

#[test]
fn svg_keeps_its_elements_and_drops_the_rest() {
    let svg = |kids: Value| out(json!([{"key": "s", "tag": "svg", "props": {"viewBox": "0 0 24 24"}, "children": kids}]))[0].clone();
    let path = json!({"key": "p", "tag": "path", "props": {"d": "M.5.5L10 10z", "stroke-width": 2, "fill": "currentColor"}});
    assert_eq!(
        svg(json!([{"key": "g", "tag": "g", "children": [path]}])),
        json!({"key": "s", "tag": "svg", "props": {"viewBox": "0 0 24 24"}, "children": [{"key": "g", "tag": "g", "children": [path]}]})
    );
    for tag in [
        "animate",
        "set",
        "animateTransform",
        "animateMotion",
        "foreignObject",
        "script",
        "image",
        "a",
        "filter",
        "feTurbulence",
        "style",
        "div",
        "Button",
        "iframe",
        "discard",
        "marker",
    ] {
        assert!(svg(json!([{"key": "x", "tag": tag, "children": [{"key": "t", "text": "x"}]}])).get("children").is_none(), "{tag}");
    }
}

#[test]
fn svg_attributes_pass_the_value_check() {
    let attrs = |props: Value| {
        let t = out(json!([{"key": "s", "tag": "svg", "children": [
            {"key": "d", "tag": "defs", "children": [{"key": "g", "tag": "linearGradient", "props": {"id": "g"}}]},
            {"key": "r", "tag": "rect", "props": props},
            {"key": "x", "tag": "script", "props": {"id": "dropped"}},
        ]}]));
        t[0]["children"][1].get("props").cloned().unwrap_or(json!({}))
    };
    let p = p();
    assert_eq!(attrs(json!({"fill": "url(#g)", "href": "#g"})), json!({"fill": format!("url(\"#{p}g\")"), "href": format!("#{p}g")}));
    assert_eq!(
        attrs(json!({"class": "a", "role": "img", "aria-hidden": "true", "transform": "rotate(45 12 12)"})),
        json!({"class": "a", "role": "img", "aria-hidden": "true", "transform": "rotate(45 12 12)"})
    );
    for props in [
        json!({"cursor": "\\75 rl(https://x)"}),
        json!({"mask": "URL(https://x/m.png)"}),
        json!({"mask": "url(\"javascript:alert(1)\")"}),
        json!({"fill": "url(#nothere)"}),
        json!({"fill": "url(#dropped)"}),
        json!({"href": "#dropped"}),
        json!({"filter": "url(https://x/f.svg#f)"}),
        json!({"clip-path": "url(data:image/svg+xml,<svg/>)"}),
        json!({"xlink:href": "#g"}),
        json!({"href": "https://x/y.svg#g"}),
        json!({"onload": "alert(1)"}),
        json!({"data-x": "1"}),
        json!({"style": "fill:red"}),
        json!({"aria-label": "a <b>"}),
        json!({"values": "0;1"}),
        json!({"marker-mid": "url(#g)"}),
        json!({"marker-start": "none"}),
        json!({"cursor": "url(data:image/png;base64,iVBORw0KGgo=) 1 1, auto"}),
    ] {
        assert_eq!(attrs(props.clone()), json!({}), "{props}");
    }
}

#[test]
fn a_use_shows_only_its_trees_ids_and_counts_what_it_shows() {
    let p = p();
    let t = out(json!([{"key": "s", "tag": "svg", "children": [
        {"key": "y", "tag": "symbol", "props": {"id": "i"}, "children": [{"key": "c", "tag": "circle"}]},
        {"key": "u", "tag": "use", "props": {"href": "#i"}},
        {"key": "v", "tag": "use", "props": {"href": "#gone"}},
        {"key": "w", "tag": "use", "props": {"href": "#dropped"}},
        {"key": "x", "tag": "foreignObject", "props": {"id": "dropped"}},
    ]}]));
    assert_eq!(t[0]["children"][1]["props"], json!({"href": format!("#{p}i")}));
    assert!(t[0]["children"][2].get("props").is_none() && t[0]["children"][3].get("props").is_none());
    // Each level shows the one below ten times: three levels are about 1,400 nodes, four 13,000.
    let levels = |n: usize| {
        let mut kids = vec![
            json!({"key": "l0", "tag": "g", "props": {"id": "l0"}, "children": (0..10).map(|i| json!({"key": format!("l0-{i}"), "tag": "rect"})).collect::<Vec<_>>()}),
        ];
        for l in 1..n {
            let uses: Vec<Value> =
                (0..10).map(|i| json!({"key": format!("l{l}-{i}"), "tag": "use", "props": {"href": format!("#l{}", l - 1)}})).collect();
            kids.push(json!({"key": format!("l{l}"), "tag": "g", "props": {"id": format!("l{l}")}, "children": uses}));
        }
        json!([{"key": "s", "tag": "svg", "children": kids}])
    };
    assert!(check(levels(3)).is_ok());
    assert_eq!(fails(levels(4)), (String::new(), "invalid-tree"));
}

#[test]
fn ids_and_their_references_take_the_plugins_prefix() {
    let p = p();
    let t = out(json!([
        {"key": "l", "tag": "label", "props": {"for": "name", "id": "lab"}},
        {"key": "i", "tag": "input", "props": {"id": "name", "aria-labelledby": "lab  other", "aria-describedby": "d", "aria-label": "Name"}},
        {"key": "d", "tag": "div", "props": {"for": "name", "id": "has space"}},
    ]));
    assert_eq!(t[0]["props"], json!({"for": format!("{p}name"), "id": format!("{p}lab")}));
    assert_eq!(
        t[1]["props"],
        json!({"id": format!("{p}name"), "aria-labelledby": format!("{p}lab {p}other"), "aria-describedby": format!("{p}d"), "aria-label": "Name"})
    );
    assert!(t[2].get("props").is_none());
    // Another plugin's prefix written by this one is prefixed again: it never names that plugin's ids.
    let theirs = format!("{}x", id_prefix("io.example.other"));
    assert_eq!(props("div", json!({"id": theirs, "for": theirs}))["id"], format!("{p}{theirs}"));
    assert_eq!(props("label", json!({"for": theirs}))["for"], format!("{p}{theirs}"));
}

#[test]
fn html_attributes_follow_the_allowlist() {
    let kept = json!({
        "class": "a bs-staticClasses-Title gpfocus", "title": "t", "alt": "a", "role": "button", "hidden": true, "tabindex": 0,
        "width": 10, "height": "10", "colspan": 2, "rowspan": 2, "draggable": "false", "dir": "rtl", "lang": "en",
        "aria-label": "x", "aria-expanded": false, "data-x-y.z_1": "1",
    });
    assert_eq!(props("td", kept.clone()), kept);
    assert_eq!(props("details", json!({"open": true})), json!({"open": true}));
    let form = json!({
        "type": "number", "value": "1", "checked": true, "selected": true, "disabled": false, "readonly": true, "placeholder": "p",
        "min": 0, "max": 9, "step": 1, "maxlength": 3, "multiple": true, "rows": 2, "cols": 2,
    });
    for tag in FORM_CONTROLS {
        assert_eq!(props(tag, form.clone()), form, "{tag}");
    }
    let video = json!({"muted": true, "loop": true, "autoplay": true, "playsinline": true});
    assert_eq!(props("video", video.clone()), video);
    for (tag, name) in [
        ("div", "onclick"),
        ("div", "srcdoc"),
        ("button", "formaction"),
        ("img", "srcset"),
        ("form", "action"),
        ("td", "background"),
        ("a", "ping"),
        ("a", "target"),
        ("div", "data-bs-plugin"),
        ("div", "data-bathysphere-l3-mount"),
        ("div", "data-bathysphere-l3-gamepage"),
        ("div", "data-BS-plugin"),
        ("div", "data-Bs-x"),
        ("div", "data-"),
        ("div", "dataX"),
        ("div", "aria-"),
        ("div", "for"),
        ("dialog", "open"),
        ("div", "value"),
        ("div", "type"),
        ("div", "src"),
        ("audio", "src"),
        ("track", "src"),
        ("source", "src"),
        ("img", "xlink:href"),
        ("div", "href"),
        ("video", "controls"),
        ("blockquote", "cite"),
        ("div", "popover"),
        ("div", "contenteditable"),
        ("div", "className"),
        ("label", "htmlFor"),
        ("div", "nonce"),
        ("div", "slot"),
        ("div", "is"),
        ("source", "type"),
    ] {
        assert_eq!(props(tag, one(name, json!("x"))), json!({}), "{tag} {name}");
    }
    // Only strings, numbers and booleans.
    assert_eq!(props("div", json!({"title": ["x"], "hidden": null, "class": {"a": 1}})), json!({}));
}

#[test]
fn urls_follow_their_rules() {
    let data = "data:image/png;base64,iVBORw0KGgo=";
    assert_eq!(props("img", json!({"src": data})), json!({"src": data_ref(data)}));
    for ok in ["asset:img/a.png", "https://img.example.com/a.png"] {
        assert_eq!(props("img", json!({"src": ok})), json!({"src": ok}));
        assert_eq!(props("video", json!({"poster": ok})), json!({"poster": ok}));
    }
    for bad in [
        "javascript:alert(1)",
        "JAVASCRIPT:alert(1)",
        "data:text/html,<script>alert(1)</script>",
        "data:image/svg+xml;base64,PHN2Zz4=",
        "data:image/png;base64,not base64",
        "http://img.example.com/a.png",
        "https://user@img.example.com/a.png",
        "https://img.example.com:8443/a.png",
        "asset:../a.png",
        "asset:a.svg",
        "/a.png",
        "blob:https://x/1",
        "//img.example.com/a.png",
    ] {
        assert_eq!(props("img", json!({"src": bad})), json!({}), "{bad}");
        assert_eq!(props("video", json!({"poster": bad})), json!({}), "{bad}");
        assert_eq!(props("a", json!({"href": bad})), json!({}), "{bad}");
        assert_eq!(props("video", json!({"src": bad})), json!({}), "{bad}");
    }
    assert_eq!(props("a", json!({"href": "https://example.com/news"})), json!({"href": "https://example.com/news"}));
    assert_eq!(props("a", json!({"href": "https://127.0.0.1/"})), json!({}));
    let t = out(json!([
        {"key": "v", "tag": "video", "props": {"src": "https://video.example.com/a.mp4"}, "children": [
            {"key": "s", "tag": "source", "props": {"src": "https://video.example.com/b.webm"}},
            {"key": "t", "tag": "track", "props": {"src": "https://video.example.com/c.vtt"}},
        ]},
        {"key": "p", "tag": "picture", "children": [{"key": "s2", "tag": "source", "props": {"src": "https://video.example.com/c.webm", "srcset": "x"}}]},
    ]));
    assert_eq!(t[0]["props"]["src"], "https://video.example.com/a.mp4");
    assert_eq!(t[0]["children"][0]["props"]["src"], "https://video.example.com/b.webm");
    assert!(t[0]["children"][1].get("props").is_none() && t[1]["children"][0].get("props").is_none());
    // hostd may drop a URL (`None`); one it gives back that is not host media is dropped too.
    struct Odd;
    impl Host for Odd {
        fn media(&mut self, url: &str) -> Option<String> {
            Some(if url.contains("drop") { "javascript:alert(1)".into() } else { "data-sha256:00".into() })
        }
        fn doc(&mut self, _: &str) -> Result<Value, String> {
            Ok(Value::Null)
        }
    }
    let t = json!({"type": "elements", "children": [{"key": "i", "tag": "img", "props": {"src": "asset:drop.png"}}, {"key": "j", "tag": "img", "props": {"src": "asset:a.png", "style": {"background": "url(asset:a.png)"}}}]});
    let t = check_elements(ID, &t, &mut Odd).unwrap().tree;
    assert!(t["children"][0].get("props").is_none() && t["children"][1].get("props") == Some(&json!({"style": {}})), "{t}");
    // hostd hears only of the URLs that pass image.src's rules: it serves what it is given (§6.4).
    let mut host = Fake::default();
    let refused =
        ["http://img.example.com/a.png", "https://img.example.com:8443/a.png", "asset:a.gif", "data:image/svg+xml;base64,PHN2Zz4="];
    let t = json!({"type": "elements", "children": refused.iter().enumerate().map(|(i, u)| json!({"key": format!("i{i}"), "tag": "img", "props": {"src": u}})).collect::<Vec<_>>()});
    check_elements(ID, &t, &mut host).unwrap();
    assert_eq!(host.0, Vec::<String>::new());
}

#[test]
fn file_and_image_inputs_drop_and_passwords_lose_their_value() {
    assert_eq!(
        out(json!([{"key": "f", "tag": "input", "props": {"type": "file"}}, {"key": "i", "tag": "input", "props": {"type": "IMAGE"}}])),
        json!([])
    );
    assert_eq!(
        props("input", json!({"type": "Password", "value": "hunter2", "placeholder": "p"})),
        json!({"type": "Password", "placeholder": "p"})
    );
    assert_eq!(props("input", json!({"type": "text", "value": "v"})), json!({"type": "text", "value": "v"}));
    assert_eq!(
        props("TextField", json!({"bIsPassword": true, "value": "hunter2", "defaultValue": "x", "label": "L"})),
        json!({"bIsPassword": true, "label": "L"})
    );
    assert_eq!(props("TextField", json!({"bIsPassword": false, "value": "v"})), json!({"bIsPassword": false, "value": "v"}));
}

#[test]
fn handlers_and_the_events_that_are_user_activations() {
    let mut all = Map::new();
    for (i, e) in EVENTS.iter().enumerate() {
        all.insert(format!("on{e}"), format!("h:{i}").into());
    }
    let mut more = all.clone();
    more.extend([("onClickCapture".into(), "h:900".into()), ("onBeforeInput".into(), "h:901".into()), ("onFocusIn".into(), json!(true))]);
    let r = check(json!([
        {"key": "a", "tag": "div", "props": more},
        {"key": "b", "tag": "Focusable", "props": {"onActivate": "h:1000", "onGamepadDirection": "h:1001", "onCancelButton": "h:1002", "onButtonDown": "h:1003", "onMenuButton": "h:1004"}},
        {"key": "c", "tag": "MenuItem", "props": {"onSelected": "h:1005"}},
        {"key": "d", "tag": "ConfirmModal", "props": {"onOK": "h:1006", "onCancel": "h:1007"}},
    ]))
    .unwrap();
    assert_eq!(r.tree["children"][0]["props"], Value::Object(all));
    assert_eq!(r.tree["children"][1]["props"], json!({"onActivate": "h:1000", "onGamepadDirection": "h:1001", "onCancelButton": "h:1002"}));
    // A component's prop the list does not name is dropped, whatever it holds.
    assert_eq!(props("Toggle", json!({"onOKActionDescription": "Select", "onButtonDown": "x", "value": true})), json!({"value": true}));
    let activations: Vec<u64> = r.handlers.iter().filter(|h| h.1).map(|h| h.0 .0).collect();
    let presses = ["Click", "ContextMenu", "Submit"].map(|e| EVENTS.iter().position(|x| *x == e).unwrap() as u64);
    assert_eq!(activations, [presses[0], presses[1], presses[2], 1000, 1005]);
    assert_eq!(r.handlers.len(), EVENTS.len() + 6);
}

#[test]
fn inline_styles_follow_rule_7() {
    let p = p();
    let data = "data:image/png;base64,iVBORw0KGgo=";
    let st = |s: Value| props("div", json!({"style": s}))["style"].clone();
    let kept = json!({"color": "red", "--accent": "#fff", "position": "fixed", "z-index": "2", "-webkit-line-clamp": "2", "content": "attr(data-x, \"-\")"});
    assert_eq!(st(kept.clone()), kept);
    assert_eq!(
        st(json!({"background-image": format!("url({data})")})),
        json!({"background-image": format!("url(\"{}\")", data_ref(data))})
    );
    assert_eq!(
        st(json!({"animation": "spin 1s steps(4, end) infinite", "animation-name": "a, none"})),
        json!({"animation": format!("{p}spin 1s steps(4, end) infinite"), "animation-name": format!("{p}a, none")})
    );
    // Comments inside a function name make another function, not `url()`: kept as written.
    assert_eq!(st(json!({"background": "u/**/rl(https://x)"})), json!({"background": "u/**/rl(https://x)"}));
    for (k, v) in [
        ("will-change", json!("transform")),
        ("-webkit-text-security", json!("disc")),
        ("view-transition-name", json!("x")),
        ("appearance", json!("base-select")),
        ("--a", json!("BASE-SELECT")),
        ("content", json!("attr(data-x type(<url>))")),
        ("width", json!("attr(data-w px)")),
        ("content", json!("attr(data-x string)")),
        ("background", json!("image-set(var(--u) 1x)")),
        ("background", json!("-webkit-image-set(attr(data-u) 1x)")),
        ("background", json!("src(var(--u))")),
        ("background", json!("cross-fade(url(asset:a.png), linear-gradient(red, blue))")),
        ("background", json!("url(https://img.example.com/a.png)")),
        ("background", json!("url(javascript:alert(1))")),
        ("background", json!("url('data:text/html,x')")),
        ("cursor", json!("\\75 rl(https://x)")),
        ("background", json!("u\\72 l(https://x)")),
        ("background", json!("URL(https://x)")),
        ("color", json!("red}a{color:blue")),
        ("animation", json!("var(--a) 1s")),
        ("animation-name", json!("attr(data-n)")),
        ("animationName", json!("x")),
        ("WillChange", json!("x")),
        ("will-change ", json!("x")),
        ("color", json!(1)),
        ("marker-mid", json!("url(#m)")),
        ("cursor", json!("url(data:image/png;base64,iVBORw0KGgo=), auto")),
        ("animation-timeline", json!("scroll(root)")),
        ("container-name", json!("x")),
        ("top", json!("anchor(--a top)")),
    ] {
        assert_eq!(st(one(k, v.clone())), json!({}), "{k}: {v}");
    }
}

#[test]
fn style_elements_are_plugin_css() {
    let r = check(json!([{"key": "s", "tag": "style", "props": {"media": "screen"}, "html": ".x{color:red}", "ref": true, "children": [
        {"key": "t", "text": ".a{color:red}"},
        {"key": "u", "text": "#b{will-change:x}"},
        {"key": "e", "tag": "b", "children": [{"key": "v", "text": ".c{color:red}"}]},
    ]}]))
    .unwrap();
    let css = format!("@scope ([data-bs-plugin=\"{ID}\"]){{:scope .a{{color:red}}}}");
    assert_eq!(r.tree["children"], json!([{"key": "s", "tag": "style", "children": [{"key": "t", "text": css}], "ref": true}]));
    assert_eq!((r.css_bytes, r.css_rules), (css.len(), 1));
    let over = (0..=crate::ui::css::MAX_PLUGIN_CSS_RULES).map(|_| ".a{color:red}").collect::<String>();
    assert_eq!(
        fails(json!([{"key": "s", "tag": "style", "children": [{"key": "t", "text": over}]}])),
        ("/children/0".into(), "invalid-tree")
    );
}

#[test]
fn html_is_the_hosts_rich_text() {
    let t = out(json!([
        {"key": "a", "tag": "div", "html": "<p>x</p>"},
        {"key": "b", "tag": "div", "html": "<p>y</p>", "children": [{"key": "t", "text": "z"}]},
        {"key": "c", "tag": "svg", "html": "<p>w</p>"},
        {"key": "d", "tag": "Field", "html": "v"},
    ]));
    assert_eq!(t[0], json!({"key": "a", "tag": "div", "doc": {"v": 1, "blocks": [{"t": "p", "inl": [{"t": "text", "s": "<p>x</p>"}]}]}}));
    assert!(t[1].get("doc").is_none() && t[2].get("doc").is_none() && t[3].get("doc").is_none());
    // only on an element that holds flow content: blocks in a textarea, a select or a p would break it
    for (tag, kept) in
        [("li", true), ("section", true), ("td", true), ("textarea", false), ("select", false), ("p", false), ("span", false)]
    {
        let t = out(json!([{"key": "a", "tag": tag, "html": "<p>x</p>"}]));
        assert_eq!(t[0].get("doc").is_some(), kept, "{tag}");
    }
    assert_eq!(fails(json!([{"key": "a", "tag": "div", "html": "too big"}])), ("/children/0/html".into(), "invalid-prop"));
}

#[test]
fn components_keep_their_reviewed_props() {
    let nav = json!({
        "title": "T", "page": "a", "onPageRequested": "h:1", "focusOnMount": true, "onButtonDown": "h:2", "disableRouteReporting": true,
        "pages": [{"title": "A", "identifier": "a", "route": "/x", "link": "https://x", "content": "c"}],
    });
    assert_eq!(
        props("SidebarNavigation", nav),
        json!({"title": "T", "page": "a", "onPageRequested": "h:1", "pages": [{"title": "A", "identifier": "a", "content": "c"}]})
    );
    // A prop of another kind is dropped, an array with an item of another kind with it.
    assert_eq!(
        props("SliderField", json!({"value": "5", "min": 0, "notchLabels": [{"notchIndex": 0, "label": "a"}, 3]})),
        json!({"min": 0})
    );
    assert_eq!(
        props(
            "Dropdown",
            json!({"rgOptions": [{"data": {"any": ["json"]}, "label": 1, "x": 2}], "selectedOption": 1, "className": "bs-gamepadDialogClasses-Field x", "style": {"will-change": "x", "color": "red"}})
        ),
        json!({"rgOptions": [{"data": {"any": ["json"]}, "label": 1}], "selectedOption": 1, "className": "bs-gamepadDialogClasses-Field x", "style": {"color": "red"}})
    );
    // A component not on the list draws as a `div` with its children; its slots are dropped.
    assert_eq!(
        out(
            json!([{"key": "a", "tag": "ReorderableList", "props": {"entries": []}, "children": [{"key": "s", "slot": "x", "children": []}, {"key": "t", "text": "y"}]}])
        ),
        json!([{"key": "a", "tag": "div", "children": [{"key": "t", "text": "y"}]}])
    );
}

#[test]
fn numbers_steam_would_loop_over_are_dropped() {
    // the corpus's values (notches up to 10 and labels up to 150, indents up to 2, ranges from -20 to 102,400,
    // steps from 0.01, and 0 for a continuous one; a marquee's speed 10, delay 1 and fade 10) pass
    let ok = json!({"notchCount": 10, "min": -20, "max": 102400, "step": 1.5, "indentLevel": 2, "value": 50, "resetValue": 100,
        "notchLabels": [{"label": "100px", "notchIndex": 150, "value": 100}]});
    assert_eq!(props("SliderField", ok.clone()), ok);
    assert_eq!(props("SliderField", json!({"min": 0, "max": 1, "step": 0})), json!({"min": 0, "max": 1, "step": 0}));
    let marquee = json!({"speed": 10, "delay": 1, "fadeLength": 10});
    assert_eq!(props("Marquee", marquee.clone()), marquee);
    // past their bounds
    let bad = json!({"notchCount": 1e12, "min": -1e300, "max": 1e300, "indentLevel": 50, "value": 1e300, "resetValue": -1e300,
        "minimumDpadGranularity": -1, "notchLabels": [{"label": "x", "notchIndex": 1e9, "value": 1e300}]});
    assert_eq!(props("SliderField", bad), json!({"notchLabels": [{"label": "x"}]}));
    assert_eq!(props("Marquee", json!({"speed": 1e300, "delay": -1e300, "fadeLength": 1e300})), json!({}));
    assert_eq!(props("ToggleField", json!({"indentLevel": -1})), json!({}));
    // a range of more than 100,000 steps or D-pad moves, as Steam reads it: the step or granularity goes, then a
    // range still past it at Steam's step of 1 (a missing min or max is no range)
    assert_eq!(props("SliderField", json!({"min": 0, "max": 10, "step": 1e-300})), json!({"min": 0, "max": 10}));
    let g = json!({"min": 0, "max": 10, "minimumDpadGranularity": 1e-9});
    assert_eq!(props("SliderField", g), json!({"min": 0, "max": 10}));
    assert_eq!(props("SliderField", json!({"min": -1000000, "max": 1000000})), json!({}));
    assert_eq!(props("SliderField", json!({"min": 0, "max": 1000000, "step": 1})), json!({}));
    assert_eq!(props("SliderField", json!({"min": 0, "max": 1000000, "step": 10})), json!({"min": 0, "max": 1000000, "step": 10}));
    assert_eq!(props("SliderField", json!({"step": 0.0001})), json!({"step": 0.0001}));
    assert_eq!(props("SliderField", json!({"min": 1000000, "max": -1000000})), json!({"min": 1000000, "max": -1000000}));
    // a ConfirmModal's button texts are strings (the corpus passes nothing else)
    let m = props("ConfirmModal", json!({"strOKButtonText": "Sign in", "strCancelButtonText": 3}));
    assert_eq!(m, json!({"strOKButtonText": "Sign in"}));
}

#[test]
fn slots_name_node_props_of_their_component() {
    let t = out(json!([{"key": "a", "tag": "SidebarNavigation", "props": {"pages": [{"identifier": "x"}]}, "children": [
        {"key": "s1", "slot": "pages/0/content", "children": [{"key": "d", "tag": "div"}]},
        {"key": "s2", "slot": "title", "children": []},
        {"key": "s3", "slot": "pages/00/content", "children": []},
        {"key": "s4", "slot": "pages/0/identifier", "children": []},
        {"key": "s5", "slot": "page", "children": []},
        {"key": "s6", "slot": "pages/x/content", "children": []},
        {"key": "s7", "slot": "onPageRequested", "children": []},
        {"key": "s8", "slot": "pages", "children": []},
        {"key": "s9", "slot": "pages/0/content/x", "children": []},
    ]}]));
    let kept: Vec<&str> = t[0]["children"].as_array().unwrap().iter().map(|c| c["slot"].as_str().unwrap()).collect();
    assert_eq!(kept, ["pages/0/content", "title"]);
}

#[test]
fn element_components_json_is_well_formed() {
    fn kind_ok(k: &Value) -> bool {
        match k {
            Value::String(s) => {
                s.starts_with('=')
                    || ["string", "number", "boolean", "handler", "node", "json", "class", "style"].contains(&s.as_str())
                    || s.strip_prefix("number:")
                        .and_then(|r| r.split_once(".."))
                        .is_some_and(|(lo, hi)| lo.parse::<f64>().is_ok_and(|lo| hi.parse::<f64>().is_ok_and(|hi| lo <= hi)))
            }
            Value::Array(a) => !a.is_empty() && a.iter().all(kind_ok),
            Value::Object(o) => o.values().all(kind_ok),
            _ => false,
        }
    }
    for (name, spec) in COMPONENTS.iter() {
        assert!(name.starts_with(|c: char| c.is_ascii_uppercase()), "{name}");
        let Value::Object(props) = spec else { panic!("{name}") };
        assert!(props.values().all(kind_ok), "{name}");
        for (p, k) in props {
            assert!(k != "handler" || event(p).is_some(), "{name}.{p}: a function prop is on…");
        }
        // Props that navigate, open a URL, take focus or handle raw buttons stay out (rule 9).
        for p in ["route", "link", "focusOnMount", "autoFocus", "onButtonDown", "onButtonUp", "onMenuButton", "navRef", "bShowCopyAction"] {
            assert!(!props.contains_key(p), "{name}.{p}");
        }
    }
    // Rule 12's mappings for the host layer.
    assert_eq!(
        (&COMPONENTS["Focusable"]["onGamepadDirection"], &COMPONENTS["Focusable"]["onCancelButton"]),
        (&json!("handler"), &json!("handler"))
    );
}

/// §6.8 and §6.9, whitespace collapsed.
fn spec() -> String {
    let spec = include_str!("../../../../../docs/spec/SPEC.md");
    let s = &spec[spec.find("### 6.8 Element trees").unwrap()..spec.find("## 7. L2 contract").unwrap()];
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The backticked names between `from` and `to`.
fn ticks<'a>(s: &'a str, from: &str, to: &str) -> Vec<&'a str> {
    let start = s.find(from).unwrap_or_else(|| panic!("{from}")) + from.len();
    let end = start + s[start..].find(to).unwrap_or_else(|| panic!("{to}"));
    s[start..end].split('`').skip(1).step_by(2).collect()
}

#[test]
fn the_spec_lists_these_names_and_limits() {
    let s = spec();
    assert_eq!(ticks(&s, "Every element of the HTML standard but ", " (dropped with their subtree)"), BLOCKED_ELEMENTS);
    assert_eq!(ticks(&s, "**SVG.** Elements ", "; attributes"), SVG_ELEMENTS);
    assert_eq!(ticks(&s, "A handler prop is `on` and one of ", ", or a component's function prop"), EVENTS);
    let activations = ticks(&s, "`{detail: {button}}`). ", " are user activations");
    assert_eq!(activations, [ACTIVATION_EVENTS, PRESS_PROPS].concat());
    let mut components: Vec<String> = ticks(&s, "where Steam has one: ", " Each is found by")
        .into_iter()
        .chain(ticks(&s, "Decky's own components (", " and the stand-ins' others"))
        .chain(ticks(&s, "and so are ", ". Props: per component"))
        .map(|c| c.strip_prefix('…').map_or(c.to_owned(), |v| format!("DialogButton{v}")))
        .collect();
    components.sort();
    components.dedup();
    assert_eq!(components, COMPONENTS.keys().cloned().collect::<Vec<_>>());
    assert_eq!(ticks(&s, "Any property but ", ", no `appearance"), crate::ui::css::DROPPED_PROPERTIES);
    let attrs: Vec<&str> = ticks(&s, "- Attributes: ", "; `for` on")
        .into_iter()
        .filter(|a| !["style", "id", "aria-*", "data-*", "data-bs-*", "data-bathysphere-*"].contains(a))
        .collect();
    assert_eq!(attrs, HTML_ATTRIBUTES);
    assert_eq!(ticks(&s, "on form controls (", ")"), FORM_CONTROLS);
    assert_eq!(ticks(&s, "`textarea`): ", "; on `video` "), FORM_ATTRIBUTES);
    assert_eq!(ticks(&s, "; on `video` ", " and `poster`"), VIDEO_ATTRIBUTES);
    let svg: Vec<&str> =
        ticks(&s, "presentation and geometry attributes (", ")").into_iter().chain(["viewBox", "preserveAspectRatio"]).collect();
    assert_eq!(svg, SVG_ATTRIBUTES);
    let fns = |from: &str, to: &str| -> Vec<String> {
        let mut f: Vec<String> = ticks(&s, from, to).into_iter().map(|f| f.trim_end_matches("()").to_owned()).collect();
        f.sort();
        f
    };
    let mut images: Vec<String> = crate::ui::css::IMAGE_FUNCTIONS.iter().chain(&["src"]).map(|f| f.to_string()).collect();
    images.sort();
    assert_eq!(fns("(`media.get`). Inside ", " every image"), images);
    let sorted = |l: &[&str]| -> Vec<String> {
        let mut v: Vec<String> = l.iter().map(|f| f.to_string()).collect();
        v.sort();
        v
    };
    assert_eq!(fns("a function there but ", " in `animation`"), sorted(crate::ui::css::TIMING_FUNCTIONS));
    assert_eq!(fns("no `attr()` with a type, no ", ", no `url()`, `var()`"), sorted(crate::ui::css::DROPPED_FUNCTIONS));
    assert!(s.contains(&format!("`key` (1–{MAX_KEY_BYTES} bytes")));
    let at_rules: Vec<String> = crate::ui::css::AT_RULES.iter().map(|a| format!("@{a}")).collect();
    let mut spec_at_rules = ticks(&s, "only what it understood: style rules, ", ". It drops");
    spec_at_rules.sort();
    let mut sorted = at_rules.clone();
    sorted.sort();
    assert_eq!(spec_at_rules, sorted);
    for (n, text) in [
        (MAX_ELEMENT_NODES, "At most 10,000 nodes"),
        (MAX_REFS, "At most 100 nodes have `ref`"),
        (MAX_DOCUMENT_TREES, "at most 8 of a plugin's trees in one document"),
        (MAX_ELEMENT_DEPTH, "depth ≤ 56"),
        (MAX_ELEMENT_TREE_BYTES / 1024, "≤ 960 KiB serialised"),
        (MAX_ELEMENT_HANDLERS, "at most 5,000 handler props"),
        (MAX_PROP_NESTING, "nested at most 8 levels"),
        (crate::ui::css::MAX_SHEET_BYTES / 1024, "A stylesheet ≤ 256 KiB"),
        (crate::ui::css::MAX_PLUGIN_CSS_BYTES / 1024, "≤ 512 KiB and ≤ 10,000 rules"),
        (crate::ui::css::MAX_PLUGIN_CSS_RULES, "≤ 512 KiB and ≤ 10,000 rules"),
        (crate::ui::css::MAX_COMPOUNDS, "more than 32 compound selectors"),
        (crate::ui::css::MAX_PSEUDO_NESTING, "more than 4 deep"),
        (crate::ui::css::MAX_BLOCK_NESTING, "nested more than 32 deep"),
    ] {
        let digits: String = n.to_string();
        let grouped = if n >= 1000 { format!("{},{}", &digits[..digits.len() - 3], &digits[digits.len() - 3..]) } else { digits };
        assert!(s.contains(text) && text.contains(&grouped), "{text}: {n}");
    }
}

/// Adversarial review, hole 2: the 9-node tree of nested markers is delivered without them.
#[test]
fn markers_are_not_drawn() {
    let line = |k: &str| json!({"key": k, "tag": "polyline", "props": {"points": "0 0 9 0", "marker-mid": "url(#m)", "style": {"marker": "url(#m)"}}});
    let t = out(json!([{"key": "s", "tag": "svg", "children": [
        {"key": "m", "tag": "marker", "props": {"id": "m", "markerWidth": 10, "orient": "auto"}, "children": [line("l1")]},
        line("l0"),
    ]}]));
    assert_eq!(t[0]["children"], json!([{"key": "l0", "tag": "polyline", "props": {"points": "0 0 9 0", "style": {}}}]));
}

/// Adversarial review, hole 3, and third pass, hole 4: the check reports each id's references and
/// what its element shows, for hostd to count them across the plugin's trees; a repeated id is
/// kept, and its references count against its largest element.
#[test]
fn references_count_against_the_largest_element_with_their_id() {
    let p = p();
    // The probe: a Figma export (fixed ids) drawn twice in one tree.
    let icon = |k: &str| {
        json!({"key": format!("{k}s"), "tag": "svg", "props": {"viewBox": "0 0 24 24"}, "children": [
            {"key": format!("{k}g"), "tag": "g", "props": {"clip-path": "url(#clip0_1_2)"}, "children": [
                {"key": format!("{k}p"), "tag": "path", "props": {"d": "M0 0h24v24H0z", "fill": "url(#paint0_linear_1_2)"}}]},
            {"key": format!("{k}d"), "tag": "defs", "children": [
                {"key": format!("{k}lg"), "tag": "linearGradient", "props": {"id": "paint0_linear_1_2"}, "children": [{"key": format!("{k}st"), "tag": "stop"}]},
                {"key": format!("{k}cp"), "tag": "clipPath", "props": {"id": "clip0_1_2"}, "children": [{"key": format!("{k}r"), "tag": "rect", "props": {"width": "24", "height": "24"}}]}]}]})
    };
    let r = check(json!([icon("a"), icon("b")])).unwrap();
    assert_eq!(r.tree["children"][1]["children"][0]["props"], json!({"clip-path": format!("url(\"#{p}clip0_1_2\")")}));
    // Each icon: svg, the group and its clip (2), the path and its gradient (2), defs and both.
    assert_eq!(r.shows, 2 * 12);
    assert!(r.dropped.0.is_empty());
    // A small element first with the id does not hide a large one.
    let rects: Vec<Value> = (0..4000).map(|i| json!({"key": format!("r{i}"), "tag": "rect"})).collect();
    let mut kids = vec![
        json!({"key": "a", "tag": "g", "props": {"id": "x"}}),
        json!({"key": "b", "tag": "g", "props": {"id": "x"}, "children": rects}),
    ];
    kids.extend((0..2000).map(|i| json!({"key": format!("u{i}"), "tag": "use", "props": {"href": "#x"}})));
    assert_eq!(fails(json!([{"key": "s", "tag": "svg", "children": kids.clone()}])), (String::new(), "invalid-tree"));
    // Nor when a reference inside the large one is a cycle, which is dropped.
    kids[1]["children"][0]["props"] = json!({"fill": "url(#x)"});
    assert_eq!(fails(json!([{"key": "s", "tag": "svg", "children": kids}])), (String::new(), "invalid-tree"));
    // `x` shows 3; each `use` 1 and those 3; `y` 1 and its `use`.
    let t = json!([{"key": "s", "tag": "svg", "children": [
        {"key": "g", "tag": "g", "props": {"id": "x"}, "children": [{"key": "r1", "tag": "rect"}, {"key": "r2", "tag": "rect"}]},
        {"key": "u1", "tag": "use", "props": {"href": "#x"}},
        {"key": "u2", "tag": "use", "props": {"href": "#x"}},
        {"key": "h", "tag": "g", "props": {"id": "y"}, "children": [{"key": "u3", "tag": "use", "props": {"href": "#x"}}]},
    ]}]);
    assert_eq!(shows(t), 1 + 3 + 4 + 4 + 5);
}

/// Adversarial review, hole 6, and the first review's component gaps and finding 5.
#[test]
fn component_props_from_the_reviews() {
    let options = json!({"focusable": false, "rgOptions": [{"label": "G", "options": [{"data": 1, "label": "a", "x": {"y": 2}}]}]});
    assert_eq!(
        props("Dropdown", options),
        json!({"focusable": false, "rgOptions": [{"label": "G", "options": [{"data": 1, "label": "a"}]}]})
    );
    assert_eq!(props("MenuItem", json!({"onClick": "h:1", "selected": true})), json!({"onClick": "h:1", "selected": true}));
    assert_eq!(props("ModalRoot", json!({"onOK": "h:2"})), json!({"onOK": "h:2"}));
    assert_eq!(
        props("PanelSectionRow", json!({"className": "a", "style": {"color": "red"}})),
        json!({"className": "a", "style": {"color": "red"}})
    );
    let r = check(json!([{"key": "m", "tag": "MenuItem", "props": {"onClick": "h:7"}}])).unwrap();
    assert_eq!(r.handlers, [(HandlerId(7), true)]);
    // `SidebarNavigation`'s pages may be `'separator'`; another string drops them.
    let pages = json!({"pages": [{"identifier": "a"}, "separator", {"identifier": "b"}]});
    assert_eq!(props("SidebarNavigation", pages.clone()), pages);
    assert_eq!(props("SidebarNavigation", json!({"pages": ["other"]})), json!({}));
    let t = out(
        json!([{"key": "n", "tag": "SidebarNavigation", "props": pages, "children": [{"key": "s", "slot": "pages/2/content", "children": []}]}]),
    );
    assert_eq!(t[0]["children"][0]["slot"], "pages/2/content");
}

/// First review, finding 6.
#[test]
fn what_is_dropped_is_reported() {
    let r = check(json!([
        {"key": "a", "tag": "script"},
        {"key": "b", "tag": "div", "props": {"onclick": "x", "onFoo": "h:1", "style": {"will-change": "x"}}, "html": "<p>", "children": [{"key": "t", "text": "x"}]},
        {"key": "c", "tag": "Toggle", "props": {"route": "/x"}},
        {"key": "s", "tag": "style", "children": [{"key": "u", "text": "@import 'x';"}]},
    ]))
    .unwrap();
    let d: BTreeMap<&str, &str> = r.dropped.0.iter().map(|(k, w)| (*k, w.as_str())).collect();
    assert_eq!(
        d,
        BTreeMap::from([
            ("element", "/children/0"),
            ("handler", "/children/1/props/onFoo"),
            ("attribute", "/children/1/props/onclick"),
            ("declaration", "/children/1/props/style/will-change"),
            ("prop", "/children/1/html"),
            ("rule", "/children/3: @import"),
        ])
    );
}

/// First review's nits: a data URL's 256 KiB only for a real one, `aria-*` from WAI-ARIA 1.2 only,
/// and no `doc` on a void element.
#[test]
fn nits_from_the_first_review() {
    let fake = format!("url(data:image/png;base64,{})", "!".repeat(5000));
    assert_eq!(fails(json!([{"key": "a", "tag": "div", "props": {"style": {"background": fake}}}])).1, "string-too-long");
    let both = format!("{} url(data:image/png;base64,iVBORw0KGgo=)", "x".repeat(5000));
    assert_eq!(fails(json!([{"key": "a", "tag": "div", "props": {"style": {"background": both}}}])).1, "string-too-long");
    assert_eq!(props("div", json!({"aria-foo": "x", "aria-actions": "a", "aria-label": "L"})), json!({"aria-label": "L"}));
    assert!(out(json!([{"key": "i", "tag": "img", "html": "<p>x</p>"}]))[0].get("doc").is_none());
}

/// Re-check, hole 1: nested `clip-path`s multiply painting as markers did, so each `url(#id)` in
/// an attribute or inline style counts what it paints, as a `use` does.
#[test]
fn paint_references_count_what_they_paint() {
    // The probe: three `clipPath`s of 160 rects, each rect clipped by the next, and 160 more.
    let rects = |p: &str, to: Option<&str>| -> Vec<Value> {
        (0..160)
            .map(|i| {
                let mut props = json!({"width": "5", "height": "5"});
                if let Some(to) = to {
                    props["clip-path"] = json!(format!("url(#{to})"));
                }
                json!({"key": format!("{p}{i}"), "tag": "rect", "props": props})
            })
            .collect()
    };
    let def = |id: &str, to: Option<&str>| json!({"key": id, "tag": "clipPath", "props": {"id": id}, "children": rects(id, to)});
    let mut kids = vec![def("m3", None), def("m2", Some("m3")), def("m1", Some("m2"))];
    kids.extend(rects("top", Some("m1")));
    assert_eq!(fails(json!([{"key": "s", "tag": "svg", "children": kids}])), (String::new(), "invalid-tree"));
    // A pattern without children paints those of the pattern its `href` names.
    let mut kids = vec![
        json!({"key": "big", "tag": "pattern", "props": {"id": "big"}, "children": rects("b", None)}),
        json!({"key": "a", "tag": "pattern", "props": {"id": "a", "href": "#big"}}),
    ];
    kids.extend((0..100).map(|i| json!({"key": format!("r{i}"), "tag": "rect", "props": {"fill": "url(#a)"}})));
    assert_eq!(fails(json!([{"key": "s", "tag": "svg", "children": kids}])), (String::new(), "invalid-tree"));
    // Inline styles count too: the rect shows the gradient (3 nodes) for each of its references.
    let t = json!([{"key": "s", "tag": "svg", "children": [
        {"key": "g", "tag": "linearGradient", "props": {"id": "g"}, "children": [{"key": "a", "tag": "stop"}, {"key": "b", "tag": "stop"}]},
        {"key": "r", "tag": "rect", "props": {"fill": "url(#g)", "style": {"stroke": "url(#g)", "mask": "url(#g)"}}},
    ]}]);
    assert_eq!(shows(t), 1 + 3 + (1 + 3 * 3));
}

/// Re-check, hole 2: an id that a URL's fragment would decode or strip is no id, so `%78` cannot
/// stand in for `x`.
#[test]
fn ids_a_url_would_decode_or_strip_are_dropped() {
    for leaf in ["%78", "x\u{1}", " x", "x\u{7f}"] {
        let rects: Vec<Value> = (0..4000).map(|i| json!({"key": format!("r{i}"), "tag": "rect"})).collect();
        let mut kids = vec![
            json!({"key": "big", "tag": "g", "props": {"id": "x"}, "children": rects}),
            json!({"key": "leaf", "tag": "g", "props": {"id": leaf}}),
        ];
        kids.extend((0..2000).map(|i| json!({"key": format!("u{i}"), "tag": "use", "props": {"href": format!("#{leaf}")}})));
        let r = check(json!([{"key": "s", "tag": "svg", "children": kids}])).unwrap();
        assert!(r.shows == 6003 && r.tree["children"][0]["children"][1].get("props").is_none(), "{leaf:?}");
    }
    assert_eq!(props("label", json!({"id": "a%62", "for": "b\u{0}", "aria-labelledby": "a b\u{7f}"})), json!({}));
}

/// Re-check, holes 3 and 4: no `var()` in `cursor`, and drop entries that forge no log line.
#[test]
fn cursor_and_drop_entries() {
    let data = "url(data:image/png;base64,iVBORw0KGgo=)";
    assert_eq!(
        props("div", json!({"style": {"--c": data, "cursor": "var(--c), auto"}}))["style"],
        json!({"--c": format!("url(\"{}\")", data_ref("data:image/png;base64,iVBORw0KGgo="))})
    );
    let svg = out(json!([{"key": "s", "tag": "svg", "children": [{"key": "r", "tag": "rect", "props": {"cursor": "var(--c), auto"}}]}]));
    assert!(svg[0]["children"][0].get("props").is_none());
    let r = check(json!([{"key": "d", "tag": "div", "props": {format!("x\nERROR forged \u{1b}[31m{}", "y".repeat(3000)): "1"}}])).unwrap();
    let (_, at) = &r.dropped.0[0];
    assert!(at.len() <= 80 && at.bytes().all(|b| b == b' ' || b.is_ascii_graphic()) && at.contains("\\u{a}"), "{at}");
}

/// Third pass, hole 1: in a `clipPath` or `mask`, the element itself included, nothing clips or
/// masks, however it is spelt; and hole 2: a custom property names no id. The probe: three levels
/// of 100 rects, each clipped by the next through `var()` (20 s a frame in Chrome).
#[test]
fn clip_and_mask_contents_clip_and_mask_nothing() {
    let rects = |p: &str, style: Value| -> Vec<Value> {
        (0..100).map(|i| json!({"key": format!("{p}{i}"), "tag": "rect", "props": {"width": "5", "style": style}})).collect()
    };
    let level = |id: &str, next: &str| json!({"key": id, "tag": "clipPath", "props": {"id": id}, "children": rects(id, json!({"clip-path": format!("var(--{next})")}))});
    let mut kids = vec![level("m3", "none"), level("m2", "m3"), level("m1", "m2")];
    kids.extend(rects("t", json!({"clip-path": "var(--m1)"})));
    let vars = json!({"--m1": "url(#m1)", "--m2": "url(#m2)", "--m3": "url(#m3)", "--fine": "\"#1\""});
    let r = check(json!([{"key": "s", "tag": "svg", "props": {"style": vars}, "children": kids}])).unwrap();
    let svg = &r.tree["children"][0];
    assert_eq!(svg["props"]["style"], json!({"--fine": "\"#1\""}));
    assert_eq!(svg["children"][1]["children"][0]["props"], json!({"width": "5", "style": {}}));
    assert_eq!(svg["children"][3]["props"]["style"], json!({"clip-path": "var(--m1)"}));
    // The probe's other spellings: a `clipPath` clipped itself, its rects inheriting or set
    // through `all`; `mask` attributes and properties; `mask-type` stays.
    let t = out(json!([{"key": "s", "tag": "svg", "children": [
        {"key": "g", "tag": "rect", "props": {"id": "g"}},
        {"key": "c", "tag": "clipPath", "props": {"id": "c", "clip-path": "url(#g)", "mask": "url(#g)", "style": {"-webkit-mask-image": "url(#g)"}}, "children": [
            {"key": "r", "tag": "rect", "props": {"clip-path": "inherit", "style": {"clip-path": "inherit", "all": "inherit", "fill": "red"}}}]},
        {"key": "m", "tag": "mask", "props": {"id": "m", "mask-type": "alpha", "style": {"mask-type": "alpha", "mask": "var(--x)"}}},
        {"key": "o", "tag": "rect", "props": {"clip-path": "url(#c)", "style": {"mask": "url(#m)", "clip-path": "inherit"}}},
    ]}]));
    assert_eq!(t[0]["children"][1]["props"], json!({"id": format!("{}c", p()), "style": {}}));
    assert_eq!(t[0]["children"][1]["children"][0]["props"], json!({"style": {"fill": "red"}}));
    assert_eq!(t[0]["children"][2]["props"]["mask-type"], "alpha");
    assert_eq!(t[0]["children"][2]["props"]["style"], json!({"mask-type": "alpha"}));
    assert_eq!(t[0]["children"][3]["props"]["style"]["clip-path"], "inherit");
}

/// Third pass, hole 3, and fourth pass, hole 3: a clip or mask is drawn for its element and each
/// descendant that inherits it, so it counts once for each. The probes: 200 rects inheriting a
/// clip of 200 rects (refused), and a plot of 5,000 circles under a one-rect clip (0.37 s, kept).
#[test]
fn a_clip_counts_once_per_node_that_inherits_it() {
    let rects = |p: &str, style: Value| -> Vec<Value> {
        (0..200).map(|i| json!({"key": format!("{p}{i}"), "tag": "rect", "props": {"style": style}})).collect()
    };
    let tree = |inherit: Value| {
        json!([{"key": "s", "tag": "svg", "children": [
            {"key": "m", "tag": "clipPath", "props": {"id": "m"}, "children": rects("m", json!({}))},
            {"key": "g", "tag": "g", "props": {"clip-path": "url(#m)"}, "children": rects("t", inherit)},
        ]}])
    };
    assert_eq!(fails(tree(json!({"clip-path": "inherit"}))), (String::new(), "invalid-tree"));
    assert_eq!(fails(tree(json!({"all": "inherit"}))), (String::new(), "invalid-tree"));
    assert_eq!(fails(tree(json!({"-webkit-clip-path": "var(--c)"}))), (String::new(), "invalid-tree"));
    // Without `inherit`, the clip (201 nodes) counts once.
    assert_eq!(shows(tree(json!({}))), 1 + 201 + 201 + 201);
    // The plot: once.
    let dots: Vec<Value> = (0..5000).map(|i| json!({"key": format!("p{i}"), "tag": "circle", "props": {"r": "1"}})).collect();
    let t = json!([{"key": "s", "tag": "svg", "children": [
        {"key": "c", "tag": "clipPath", "props": {"id": "plot"}, "children": [{"key": "cr", "tag": "rect", "props": {"width": "100"}}]},
        {"key": "g", "tag": "g", "props": {"clip-path": "url(#plot)"}, "children": dots},
    ]}]);
    assert_eq!(shows(t), 1 + 2 + 5001 + 2);
    // A `use` that inherits brings in what inherits in its target.
    let t = json!([{"key": "s", "tag": "svg", "children": [
        {"key": "c", "tag": "clipPath", "props": {"id": "c"}, "children": [{"key": "cr", "tag": "rect"}]},
        {"key": "t", "tag": "g", "props": {"id": "t", "clip-path": "inherit"}, "children": rects("x", json!({"clip-path": "inherit"}))},
        {"key": "t2", "tag": "g", "props": {"id": "t2"}, "children": rects("y", json!({"clip-path": "inherit"}))},
        {"key": "g", "tag": "g", "props": {"clip-path": "url(#c)"}, "children": [
            {"key": "u", "tag": "use", "props": {"href": "#t", "style": {"clip-path": "inherit"}}},
            {"key": "u2", "tag": "use", "props": {"href": "#t2", "style": {"clip-path": "inherit"}}},
        ]},
    ]}]);
    // The clip (2 nodes) counts for the group, `u` and what inherits in `t` (202), and `u2`,
    // whose target does not inherit.
    assert_eq!(shows(t), 1 + 2 + 201 + 201 + (1 + 202 + 202) + (1 + 202 + 1) * 2);
}

/// Third pass, hole 5: a reference in a cycle is dropped, as browsers ignore it, and the tree drawn.
#[test]
fn references_in_cycles_are_dropped() {
    let r = check(json!([{"key": "s", "tag": "svg", "children": [
        {"key": "g", "tag": "g", "props": {"id": "layer1"}, "children": [{"key": "t", "tag": "textPath", "props": {"href": "#layer1"}}]},
        {"key": "a", "tag": "g", "props": {"id": "a", "clip-path": "url(#b)"}, "children": [{"key": "u", "tag": "use", "props": {"href": "#a", "x": "1"}}]},
        {"key": "b", "tag": "clipPath", "props": {"id": "b"}, "children": [{"key": "v", "tag": "use", "props": {"href": "#a"}}]},
        {"key": "c", "tag": "rect", "props": {"id": "c", "style": {"fill": "url(#c)", "stroke": "red"}}},
        {"key": "w", "tag": "use", "props": {"href": "#a"}},
    ]}]))
    .unwrap();
    let svg = &r.tree["children"][0]["children"];
    assert_eq!(svg[0]["children"][0]["props"], json!({}));
    assert_eq!(svg[1]["props"], json!({"id": format!("{}a", p())}));
    assert_eq!(svg[1]["children"][0]["props"], json!({"x": "1"}));
    assert_eq!(svg[2]["children"][0]["props"], json!({}));
    assert_eq!(svg[3]["props"]["style"], json!({"stroke": "red"}));
    assert_eq!(svg[4]["props"], json!({"href": format!("#{}a", p())}));
    assert_eq!(r.dropped.0, [("reference", "t: href".to_owned())]);
}

/// Fourth pass, hole 1: a `fill` or `stroke` naming a `pattern` paints it once for each node its
/// element shows, set on the element or inherited; a gradient once. The probe: a group filled
/// with a pattern of 1,900 circles around 6,000 rects (107 s a paint in Chrome).
#[test]
fn pattern_fills_count_once_per_node_that_paints_them() {
    let shapes = |p: &str, tag: &str, n: usize| -> Vec<Value> { (0..n).map(|i| json!({"key": format!("{p}{i}"), "tag": tag})).collect() };
    let tree = |pat: usize, rects: usize, fill: Value| {
        json!([{"key": "s", "tag": "svg", "children": [
            {"key": "p", "tag": "pattern", "props": {"id": "p"}, "children": shapes("c", "circle", pat)},
            {"key": "lg", "tag": "linearGradient", "props": {"id": "lg"}, "children": shapes("st", "stop", 2)},
            {"key": "g", "tag": "g", "props": fill, "children": shapes("r", "rect", rects)},
        ]}])
    };
    assert_eq!(fails(tree(1900, 6000, json!({"fill": "url(#p)"}))), (String::new(), "invalid-tree"));
    assert_eq!(fails(tree(60, 160, json!({"style": {"stroke": "url(#p)"}}))), (String::new(), "invalid-tree"));
    // The pattern (21 nodes) once for each of the group's 161 nodes.
    assert_eq!(shows(tree(20, 160, json!({"fill": "url(#p)"}))), 1 + 21 + 3 + 161 + 161 * 21);
    // A gradient paints once: SDH-CssLoader's inline gradient fill.
    assert_eq!(shows(tree(1, 9000, json!({"style": {"fill": "url(#lg)"}}))), 1 + 2 + 3 + 9001 + 3);
    // Pattern and mask contents inherit from where they are, and are painted wherever they are
    // used: an element that holds one names nothing with `fill` or `stroke` (a gradient here may be
    // a pattern in another tree), and in a pattern nothing clips or masks.
    let t = out(json!([{"key": "s", "tag": "svg", "props": {"fill": "url(#q)", "stroke": "url(#lg)"}, "children": [
        {"key": "q", "tag": "pattern", "props": {"id": "q", "clip-path": "url(#q)", "style": {"mask": "inherit"}}, "children": shapes("c", "circle", 2)},
        {"key": "lg", "tag": "linearGradient", "props": {"id": "lg"}},
        {"key": "m", "tag": "g", "props": {"style": {"fill": "url(#q)"}}, "children": [{"key": "mk", "tag": "mask", "props": {"id": "mk"}}]},
    ]}]));
    assert_eq!(t[0]["props"], json!({}));
    assert_eq!(t[0]["children"][0]["props"], json!({"id": format!("{}q", p()), "style": {}}));
    assert_eq!(t[0]["children"][2]["props"], json!({"style": {}}));
    // `url(#id)` names an element only as a `fill`, `stroke`, clip or mask, not in a function.
    let t = out(json!([{"key": "d", "tag": "div", "props": {"style": {
        "background-image": "url(#p)", "filter": "url(#p)", "mask-image": "image-set(\"#p\" 1x)", "mask": "url(#p)"}}, "children": [
        {"key": "s", "tag": "svg", "children": [{"key": "p", "tag": "mask", "props": {"id": "p", "filter": "url(#p)"}}]}]}]));
    assert_eq!(t[0]["props"]["style"], json!({"mask": format!("url(\"#{}p\")", p())}));
    assert!(t[0]["children"][0]["children"][0]["props"].get("filter").is_none());
}

/// Fourth pass, hole 2: a text counts one node per 64 bytes. The probe: a 4 KiB text shown by
/// 3,300 `use`s (1.97 s a paint).
#[test]
fn text_counts_by_its_length() {
    let text = |n: usize| {
        let mut kids =
            vec![json!({"key": "t", "tag": "text", "props": {"id": "t"}, "children": [{"key": "tt", "text": "MW ".repeat(1365)}]})];
        kids.extend((0..n).map(|i| json!({"key": format!("u{i}"), "tag": "use", "props": {"href": "#t"}})));
        json!([{"key": "s", "tag": "svg", "children": kids}])
    };
    assert_eq!(fails(text(3300)), (String::new(), "invalid-tree"));
    // Drawn once, the text counts one; each `use` shows it again, 65.
    assert_eq!(shows(text(100)), 1 + 2 + 100 * (1 + 65));
    // A stylesheet's text has its own limits: 200 KB of it and 7,000 rects pass.
    let css = format!("a{{{}}}", (0..50).map(|i| format!("--v{i}:\"{}\"", "x".repeat(4000))).collect::<Vec<_>>().join(";"));
    let rects: Vec<Value> = (0..7000).map(|i| json!({"key": format!("r{i}"), "tag": "rect"})).collect();
    let r = check(
        json!([{"key": "st", "tag": "style", "children": [{"key": "c", "text": css}]}, {"key": "s", "tag": "svg", "children": rects}]),
    )
    .unwrap();
    assert!(r.css_bytes > 200_000);
}

/// Fifth pass, finding 1 (a): no `pathLength`, which sets a dashed stroke's dash count apart from
/// its size. The probe: 50 paths of a million dashes each (33 s a paint).
#[test]
fn path_length_is_dropped() {
    let t = out(json!([{"key": "s", "tag": "svg", "children": [{"key": "p", "tag": "path", "props": {
        "d": "M0 0C400 0 800 800 1280 0", "pathLength": "1", "stroke-dasharray": "3 3", "style": {"pathLength": "1"}}}]}]));
    assert_eq!(t[0]["children"][0]["props"], json!({"d": "M0 0C400 0 800 800 1280 0", "stroke-dasharray": "3 3", "style": {}}));
}

/// Fifth pass, finding 2, and its sequel: a plugin's trees in one document share its ids, so
/// they are counted as one tree, where a reference names the largest element with its id in any
/// of them, however often it is reached, against what each shows alone and 10,000 more.
#[test]
fn a_documents_trees_are_counted_as_one() {
    let shapes = |k: &str, tag: &str, n: usize| -> Vec<Value> { (0..n).map(|i| json!({"key": format!("{k}{i}"), "tag": tag})).collect() };
    let svg = |kids: Vec<Value>| check(json!([{"key": "s", "tag": "svg", "children": kids}])).unwrap();
    let pattern = |n: usize| svg(vec![json!({"key": "x", "tag": "pattern", "props": {"id": "x"}, "children": shapes("c", "circle", n)})]);
    // `xtree`: a gradient `x` filling 6,000 rects, and a pattern `x` of 1,900 circles (100 s).
    let fill = svg(vec![
        json!({"key": "lg", "tag": "linearGradient", "props": {"id": "x"}}),
        json!({"key": "g", "tag": "g", "props": {"fill": "url(#x)"}, "children": shapes("t", "rect", 6000)}),
    ]);
    let pat = pattern(1900);
    assert_eq!((count_document(&[&fill]).unwrap(), count_document(&[&pat]).unwrap()), (6004, 1902));
    assert_eq!(count_document(&[&pat, &fill]).unwrap_err().kind.code(), "invalid-tree");
    assert_eq!(count_document(&[&fill, &pat]).unwrap_err().kind.code(), "invalid-tree");
    // `xreach`: 30 `use`s of a symbol filling 31 nodes with `x`, a pattern of 250 circles in the
    // other tree: 232,500 circles painted, which per-id sums put at 8,348.
    let mut kids = vec![
        json!({"key": "lg", "tag": "linearGradient", "props": {"id": "x"}}),
        json!({"key": "sym", "tag": "symbol", "props": {"id": "s"}, "children": [{"key": "g", "tag": "g", "props": {"fill": "url(#x)"}, "children": shapes("r", "rect", 30)}]}),
    ];
    kids.extend((0..30).map(|i| json!({"key": format!("u{i}"), "tag": "use", "props": {"href": "#s"}})));
    let reach = svg(kids);
    assert_eq!(count_document(&[&reach]).unwrap(), 1 + 1 + 33 + 30 * 34);
    assert_eq!(count_document(&[&reach, &pattern(250)]).unwrap_err().kind.code(), "invalid-tree");
    // Two of about 9,000 nodes that name nothing in each other pass together, as each shows what it
    // shows alone (a game-page section, a Quick Access panel and a dialog can share Steam's window).
    let (a, b) = (svg(shapes("a", "rect", 9000)), svg(shapes("b", "circle", 9000)));
    assert_eq!(count_document(&[&a, &b]).unwrap(), 2 * 9001);
    assert_eq!(count_document(&[&a, &b, &svg(shapes("c", "rect", 9000))]).unwrap(), 3 * 9001);
    // What multiplies across them is still caught, by trees passed as well.
    assert!(count_document(&[&a, &b, &reach, &pattern(250)]).is_err());
}

/// Sixth pass, finding 2: an id names one element in Chrome, so a cycle through several trees is
/// one that Chrome may not see, and that the delivered trees keep: the document is refused, not
/// cut. The probe: 4,900 `use`s of a `g` of 5,000 rects (24.5 million nodes in Chrome).
#[test]
fn a_cycle_through_several_trees_is_refused() {
    let shapes = |k: &str, tag: &str, n: usize| -> Vec<Value> { (0..n).map(|i| json!({"key": format!("{k}{i}"), "tag": tag})).collect() };
    let uses = |k: &str, to: &str, n: usize| -> Vec<Value> {
        (0..n).map(|i| json!({"key": format!("{k}{i}"), "tag": "use", "props": {"href": to}})).collect()
    };
    let mut ax = shapes("r", "rect", 5000);
    ax.extend(uses("v", "#y", 1));
    let a = check(json!([{"key": "s", "tag": "svg", "children": [
        {"key": "ax", "tag": "g", "props": {"id": "x"}, "children": ax}, {"key": "ay", "tag": "g", "props": {"id": "y"}}]}]))
    .unwrap();
    let b = check(json!([{"key": "s", "tag": "svg", "children": [
        {"key": "by", "tag": "g", "props": {"id": "y"}, "children": uses("u", "#x", 4900)}, {"key": "bx", "tag": "g", "props": {"id": "x"}}]}]))
    .unwrap();
    assert!(a.dropped.0.is_empty() && b.dropped.0.is_empty());
    assert_eq!((count_document(&[&a]).unwrap(), count_document(&[&b]).unwrap()), (a.shows, b.shows));
    assert_eq!(count_document(&[&a, &b]).unwrap_err().kind.code(), "invalid-tree");
}

/// Sixth pass, finding 3: a document may show what its trees show alone and 10,000 more, so empty
/// trees add nothing. The probe: a pattern and its fill in two trees, with 120 empty trees.
#[test]
fn empty_trees_add_nothing_to_a_document() {
    let shapes = |k: &str, tag: &str, n: usize| -> Vec<Value> { (0..n).map(|i| json!({"key": format!("{k}{i}"), "tag": tag})).collect() };
    let a = check(json!([{"key": "s", "tag": "svg", "children": [
        {"key": "x", "tag": "pattern", "props": {"id": "x"}, "children": shapes("c", "circle", 1900)}]}]))
    .unwrap();
    let b = check(json!([{"key": "s", "tag": "svg", "children": [
        {"key": "lg", "tag": "linearGradient", "props": {"id": "x"}},
        {"key": "g", "tag": "g", "props": {"fill": "url(#x)"}, "children": shapes("t", "rect", 600)}]}]))
    .unwrap();
    let empty = check(json!([])).unwrap();
    let mut trees = vec![&a, &b];
    trees.extend(std::iter::repeat_n(&empty, 6));
    assert_eq!(count_document(&trees).unwrap_err().kind.code(), "invalid-tree");
    assert_eq!(count_document(&[&empty, &empty]).unwrap(), 0);
    // Seventh pass: at most 8 trees in one document, however small.
    assert_eq!(count_document(&[&empty; 8]).unwrap(), 0);
    assert_eq!(count_document(&[&empty; 9]).unwrap_err().kind.code(), "invalid-tree");
}

/// Sixth pass, finding 4: text drawn once counts one node, however long (deckfaqs' long `<pre>`
/// guides); the tree's size limit bounds it.
#[test]
fn text_drawn_once_counts_one() {
    let line = "The quick brown fox jumps over the lazy dog, then reads a guide. ".repeat(64);
    let kids: Vec<Value> = (0..230).map(|i| json!({"key": format!("t{i}"), "text": &line[..4096]})).collect();
    assert_eq!(shows(json!([{"key": "pre", "tag": "pre", "children": kids}])), 1 + 230);
}

/// Sixth pass, the Critical hole, in a tree's `style` element.
#[test]
fn a_style_elements_rules_stay_in_scope() {
    let t = out(
        json!([{"key": "st", "tag": "style", "children": [{"key": "c", "text": "@layer b\\ {.a{c:d}}*{visibility:hidden !important}"}]}]),
    );
    assert_eq!(
        t[0]["children"][0]["text"],
        format!("@scope ([data-bs-plugin=\"{ID}\"]){{@layer {}b\\ {{:scope .a{{c:d}}}}:scope *{{visibility:hidden!important}}}}", p())
    );
}
