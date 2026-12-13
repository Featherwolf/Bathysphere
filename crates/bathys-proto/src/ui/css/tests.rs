// SPDX-License-Identifier: MIT
use super::*;
use crate::ui::data_ref;
use crate::ui::elements::tests::{Fake, ID};

const DATA: &str = "data:image/png;base64,iVBORw0KGgo=";

fn p() -> String {
    id_prefix(ID)
}

fn sheet(css: &str) -> String {
    check_css(ID, css, &mut Fake::default()).expect("within the limits").text
}

/// What the stylesheet keeps inside its `@scope` wrapper.
fn scoped(css: &str) -> String {
    let t = sheet(css);
    let head = format!("@scope ([data-bs-plugin=\"{ID}\"]){{");
    match t.strip_prefix(&head).and_then(|s| s.strip_suffix('}')) {
        Some(inner) => inner.to_owned(),
        None if t.is_empty() => t,
        None => panic!("not one wrapped sheet: {t}"),
    }
}

/// One inline value, in a tree whose only id is `g`.
fn value(prop: &str, raw: &str) -> Option<String> {
    let ids: HashSet<String> = ["g".to_owned()].into();
    Values { prefix: &p(), host: &mut Fake::default(), ids: Some(&ids) }.inline(prop, raw)
}

fn written(cvs: &[Cv]) -> String {
    let mut s = String::new();
    write(&mut s, cvs);
    s
}

#[test]
fn a_quote_or_backslash_in_an_ident_is_hex_escaped_so_no_rewrite_takes_it_for_a_string() {
    // The adversarial review's attack: `\"` written in a class made shim-l3's rewrite read a string up to the next
    // quote, take it for a media reference, and leave a `}` that closed the `@scope` (§6.9 rule 5).
    let css = r#".a\"asset:hover { color: red } .b::before { content: "x" } .c\\d\'e { color: blue }"#;
    let t = scoped(css);
    assert!(!t.contains("\\\"") && !t.contains("\\'") && !t.contains("\\\\"), "{t}");
    assert!(t.contains(".a\\22 asset:hover") && t.contains(".c\\5c d\\27 e"), "{t}");
}

#[test]
fn the_tokenizer_decodes_escapes_as_browsers_do() {
    use T::*;
    let s = |v: &str| v.to_owned();
    assert_eq!(tokenize("\\75 rl(https://x)"), [Url(s("https://x"))]);
    assert_eq!(tokenize("u\\72 l(x)"), [Url(s("x"))]);
    assert_eq!(tokenize("URL( \"x\" )"), [Func(s("URL")), Ws, Str(s("x")), Ws, Close(')')]);
    assert_eq!(tokenize("u/**/rl(x)"), [Ident(s("u")), Func(s("rl")), Ident(s("x")), Close(')')]);
    assert_eq!(tokenize("url(a b) url(a\"b) url(a(b)"), [Bad, Ws, Bad, Ws, Bad]);
    assert_eq!(tokenize("\"a\nb\""), [Bad, Ws, Ident(s("b")), Str(s(""))]);
    assert_eq!(
        tokenize("1\\65 5 1e5 1e-5 2n+1"),
        [Dim(s("1"), s("e5")), Ws, Num(s("1e5")), Ws, Num(s("1e-5")), Ws, Dim(s("2"), s("n")), Num(s("+1"))]
    );
    assert_eq!(tokenize("#1a #a1 #-1"), [Hash(s("1a"), false), Ws, Hash(s("a1"), true), Ws, Hash(s("-1"), false)]);
    assert_eq!(tokenize("--> <!-- @\\69mport \\"), [Cdx, Ws, Cdx, Ws, At(s("import")), Ws, Ident(s("\u{FFFD}"))]);
    // An escape takes one whitespace after it.
    assert_eq!(tokenize("\\0 \\110000 \\d800 a\0"), [Ident(s("\u{FFFD}\u{FFFD}\u{FFFD}a\u{FFFD}"))]);
}

#[test]
fn the_writer_keeps_tokens_apart() {
    for (css, out) in [
        ("a/**/b", "a/**/b"),
        ("a/**/(", "a/**/()"),
        ("#\\2d", "#\\-"),
        ("1\\65 5", "1\\65 5"),
        ("1\\65-5", "1\\65 -5"),
        ("-/**/1", "-/**/1"),
        ("#/**/a", "#/**/a"),
        ("@/**/a", "@/**/a"),
        ("+/**/1", "+/**/1"),
        ("//**/*", "//**/*"),
        ("</**/!--", "</**/!--"),
        ("--/**/>", "--/**/>"),
        ("1/**/%", "1/**/%"),
        ("\\31 a", "\\31 a"),
        ("\"a\\\"\\\\\"", "\"a\\\"\\\\\""),
        ("'\u{1}'", "\"\\1 \""),
        // `u+a…` would be a unicode-range to a tokenizer that has them, and `url(` would follow.
        ("u/**/+aurl(\"x\")", "u/**/+aurl(\"x\")"),
    ] {
        assert_eq!(written(&parse(css)), out, "{css}");
        assert_eq!(parse(out), parse(css), "{css}");
    }
}

/// xorshift64*.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        (x.wrapping_mul(0x2545_F491_4F6C_DD1D) % n as u64) as usize
    }

    fn text(&mut self, parts: &[&str], max: usize) -> String {
        (0..self.below(max) + 1).map(|_| parts[self.below(parts.len())]).collect()
    }
}

fn understood(cvs: &[Cv]) -> bool {
    cvs.iter().all(|c| match c {
        Cv::T(t) => !matches!(t, T::Bad | T::Cdx | T::Url(_) | T::Delim('\\')),
        Cv::Block(_, b) | Cv::Func(_, b) => understood(b),
    })
}

#[test]
fn written_tokens_read_back_the_same() {
    let parts = [
        "a", "-", "--", "1", ".", "+", "e", "E", "5", "%", "#", "@", "/", "*", "\\", "\\65 ", "\\2d ", "(", ")", "[", "]", "{", "}", " ",
        "\"", "'", ",", ":", ";", "!", "<", ">", "u", "url(", "\n", "é", "\u{1}", "x", "_", "0", "n", "&", "|", "=", "~", "^", "$", "/**/",
        "/**/", "/**/", "/**/",
    ];
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut checked = 0;
    for _ in 0..40_000 {
        let s = rng.text(&parts, 14);
        let a = parse(&s);
        if understood(&a) {
            let out = written(&a);
            assert_eq!(parse(&out), a, "{s:?} was written {out:?}");
            checked += 1;
        }
    }
    assert!(checked > 10_000, "{checked}");
}

#[test]
fn values_rewrite_only_host_media_and_the_trees_ids() {
    let p = p();
    assert_eq!(value("color", "red"), Some("red".into()));
    assert_eq!(value("background", &format!("url({DATA}) no-repeat")), Some(format!("url(\"{}\") no-repeat", data_ref(DATA))));
    assert_eq!(value("background", "url( 'asset:img/a.png' )"), Some("url(\"asset:img/a.png\")".into()));
    assert_eq!(value("fill", "url(#g)"), Some(format!("url(\"#{p}g\")")));
    assert_eq!(
        value("mask", &format!("image-set(\"{DATA}\" 1x, url(asset:a.png) 2x)")),
        Some(format!("image-set(\"{}\" 1x, url(\"asset:a.png\") 2x)", data_ref(DATA)))
    );
    assert_eq!(value("background", "src(\"asset:a.png\")"), Some("src(\"asset:a.png\")".into()));
    for (prop, raw) in [
        ("background", "url(https://img.example.com/a.png)"),
        ("background", "url(javascript:alert(1))"),
        ("background", "url(\"javascript:alert(1)\")"),
        ("background", "url(\"data:text/html,<b>\")"),
        ("background", "url(\"data:text/html;base64,PGI+\")"),
        ("background", "url(data:image/svg+xml;base64,PHN2Zz4=)"),
        ("background", "url(asset:../a.png)"),
        ("background", "url(a.png)"),
        ("background", "url(#nothere)"),
        ("background", "url(#)"),
        ("background", "url(\"x\" y)"),
        ("background", "image-set(var(--u) 1x)"),
        ("background", "image-set(\"https://x/a.png\" 1x)"),
        ("background", "image-set(url(asset:a.png) type(\"image/png\"))"),
        ("background", "-webkit-image-set(attr(data-u) 1x)"),
        ("background", "src(var(--u))"),
        ("background", "src(\"asset:a.png\" modifier)"),
        ("background", "cross-fade(url(asset:a.png), linear-gradient(red, blue))"),
        ("background", "-webkit-cross-fade(url(asset:a.png), image-set(url(asset:b.png) 1x), 50%)"),
        ("background", "image(\"https://x/a.png\")"),
        ("background", "URL(https://x)"),
        ("background", "\\75 rl(https://x)"),
        ("background", "u\\72 l(https://x)"),
        ("content", "attr(data-x type(<url>))"),
        ("content", "attr(data-x url)"),
        ("width", "attr(data-w px)"),
        ("content", "attr(data-x string, \"\")"),
        ("content", "attr()"),
        ("will-change", "transform"),
        ("-webkit-text-security", "disc"),
        ("view-transition-name", "a"),
        ("appearance", "base-select"),
        ("--x", "Base-Select"),
        ("animation", "var(--a) 1s"),
        ("animation-name", "env(x)"),
        ("animation", "attr(data-a)"),
        ("color", "red}x{color:blue"),
        ("color", "@import"),
        ("color", "red;x:y"),
    ] {
        assert_eq!(value(prop, raw), None, "{prop}: {raw}");
    }
    // Comments in a function's name make another function: not a URL, so kept as written.
    assert_eq!(value("background", "u/**/rl(https://x)"), Some("u/**/rl(https://x)".into()));
    assert_eq!(value("content", "attr(data-x, \"-\")"), Some("attr(data-x, \"-\")".into()));
    assert_eq!(
        value("animation", "\"a b\" 1s cubic-bezier(0, 1, 1, 0) infinite"),
        Some(format!("\"{p}a b\" 1s cubic-bezier(0, 1, 1, 0) infinite"))
    );
    // Adversarial review, hole 8: a `u+` kept as written would read as a unicode-range and `url(`.
    assert_eq!(value("--x", "u+aurl(x)"), Some("u/**/+aurl(x)".into()));
    assert_eq!(value("fill", "U+aurl(x)"), Some("U/**/+aurl(x)".into()));
}

#[test]
fn an_easing_whose_outputs_leave_0_to_1_is_clamped() {
    // Adversarial review, round 2: `linear(0, 0 80%, 300 90%, 0)` took a 2px blur to 291px between the budget's measures;
    // the last review: dropping it lost a whole spring `transition`, its other properties' too. Clamped into 0..1.
    let p = p();
    for (prop, raw, out) in [
        ("animation", "k 1s cubic-bezier(0, 2, 1, 1)", format!("{p}k 1s cubic-bezier(0, 1, 1, 1)")),
        ("animation-timing-function", "cubic-bezier(.2, -1, .2, 1)", "cubic-bezier(.2, 0, .2, 1)".into()),
        ("transition", "filter 1s linear(0, 0 80%, 300 90%, 0)", "filter 1s linear(0, 0 80%, 1 90%, 0)".into()),
        (
            "transition",
            "transform .3s cubic-bezier(.34, 1.56, .64, 1), opacity .2s ease",
            "transform .3s cubic-bezier(.34, 1, .64, 1), opacity .2s ease".into(),
        ),
        ("--e", "cubic-bezier(0, 1.01, 1, 1)", "cubic-bezier(0, 1, 1, 1)".into()),
    ] {
        assert_eq!(value(prop, raw), Some(out), "{prop}: {raw}");
    }
    // an output that is not a plain number cannot be clamped: dropped
    for (prop, raw) in
        [("transition-timing-function", "cubic-bezier(0, calc(2), 1, 1)"), ("transition-timing-function", "linear(0, var(--x), 1)")]
    {
        assert_eq!(value(prop, raw), None, "{prop}: {raw}");
    }
    for (prop, raw) in [
        ("transition", "filter 1s cubic-bezier(.2, .8, .2, 1)"),
        ("transition-timing-function", "linear(0, 0.25 75%, 1)"),
        ("animation-timing-function", "steps(4, end)"),
    ] {
        assert_eq!(value(prop, raw).as_deref(), Some(raw), "{prop}: {raw}");
    }
    assert_eq!(
        scoped(".a{transition:filter 1s cubic-bezier(0,9,1,1);color:red}"),
        ":scope .a{transition:filter 1s cubic-bezier(0,1,1,1);color:red}"
    );
    // Adversarial review, round 3: `accumulate` added an animation's blur to the one under it.
    assert_eq!(scoped(".a{animation-composition:accumulate;color:red}"), ":scope .a{color:red}");
    // Round 4: a value differing from element to element, which the budget cannot read from a rule, in what it counts
    // or a custom property (`calc(sibling-index() * 1px)` read as 1px blurred the 200th sibling 200px).
    assert_eq!(
        scoped(".a{filter:blur(calc(sibling-index() * 1px));--r:calc(sibling-count() * 1px);box-shadow:0 0 if(media(x):1px;else:2px) red;color:rgb(0 0 calc(sibling-index() * 1))}"),
        ":scope .a{color:rgb(0 0 calc(sibling-index() * 1))}"
    );
    // Round 7: a font size or line height a math function makes shrink as the parent's grows (a font term subtracted
    // or negative); ones that grow with it stay (the last review)
    assert_eq!(
        scoped(".a{font-size:calc(5000px - 49em);line-height:calc(20px - (1em));font-size:calc(-1 * 1em + 900px);font-size:calc(1em + 2px);line-height:max(1em, 20px);font-size:calc(100% - 2px);font-size:1.2em;line-height:calc(1rem + 2px);font-size:120%}"),
        ":scope .a{font-size:calc(1em + 2px);line-height:max(1em, 20px);font-size:calc(100% - 2px);font-size:1.2em;line-height:calc(1rem + 2px);font-size:120%}"
    );
    // Round 6: a custom property taking its value from the parent or another layer, and a container larger than the
    // window (`initial`, the guaranteed-invalid value, stays: the budget reads the fallback it makes a var() take)
    assert_eq!(
        scoped(".a{--f:initial;--g:INHERIT;--h:revert-layer;--k:none;container-type:size;color:red}"),
        ":scope .a{--f:initial;--k:none;color:red}"
    );
    // nor in the sizes an `em` or `lh` is of (review round 5)
    assert_eq!(
        scoped(".a{font-size:calc(sibling-index() * 10px);line-height:random(1px, 300px);font:if(media(x):1px;else:2px) x;color:red}"),
        ":scope .a{color:red}"
    );
}

#[test]
fn on_a_pseudo_element_the_paint_budget_does_not_measure_what_it_would_count_is_dropped() {
    // Adversarial review, round 2: these carried blurs, shadows and gradients the budget never saw.
    assert_eq!(
        scoped("::-webkit-scrollbar-thumb{background:#444;background-color:red;border-radius:4px;box-shadow:inset 0 0 9px red;-webkit-filter:blur(9px);background:linear-gradient(red,blue)}"),
        ":scope ::-webkit-scrollbar-thumb{background:#444;background-color:red;border-radius:4px}"
    );
    assert_eq!(scoped("li::marker{text-shadow:0 0 9px red;color:red}"), ":scope li::marker{color:red}");
    // nor an animation, whose keyframes would bring them (review round 3)
    assert_eq!(scoped("li::marker{animation:k 1s infinite;-webkit-animation-name:k;color:red}"), ":scope li::marker{color:red}");
    // a `background` of colours and var()s is kept as its colour (the last review: themed scrollbars and selections)
    assert_eq!(
        scoped(".a,::selection{background:var(--c);color:red}"),
        ":scope .a,:scope ::selection{background-color:var(--c);color:red}"
    );
    assert_eq!(
        scoped("::-webkit-scrollbar-thumb{background:var(--thumb, #555)}::-webkit-scrollbar-track{background:url(x) var(--t)}"),
        ":scope ::-webkit-scrollbar-thumb{background-color:var(--thumb, #555)}"
    );
    // the ones it measures keep them
    assert_eq!(
        scoped(".a::before,.b:first-line{box-shadow:0 0 1px red}"),
        ":scope .a::before,:scope .b:first-line{box-shadow:0 0 1px red}"
    );
}

#[test]
fn every_other_at_rule_is_dropped() {
    for css in [
        "@import url(x);",
        "@import \"x\";",
        "@IMPORT 'x';",
        "@\\69mport 'x';",
        "@font-face{font-family:x;src:url(asset:a.png)}",
        "@namespace svg url(http://www.w3.org/2000/svg);",
        "@property --x{syntax:'*';inherits:false}",
        "@container (min-width: 1px){.a{color:red}}",
        "@counter-style x{system:cyclic}",
        "@page{margin:0}",
        "@scope (.a){.b{color:red}}",
        "@charset \"utf-8\";",
        "@-webkit-keyframes x{from{color:red}}",
        "@starting-style{.a{color:red}}",
        "@font-feature-values x{@swash{a:1}}",
        "@media (min-width: url(x)){.a{color:red}}",
        "@supports (background: url(x)){.a{color:red}}",
        "@media (x){}",
        "@layer a,b{.a{color:red}}",
        "@keyframes{from{color:red}}",
    ] {
        assert_eq!(sheet(css), "", "{css}");
        assert_eq!(scoped(&format!("{css}.k{{color:red}}")), ":scope .k{color:red}", "{css}");
    }
}

#[test]
fn media_supports_layer_and_keyframes_are_kept() {
    let p = p();
    assert_eq!(
        scoped("@media (min-width: 640px) and (max-width:1px){.a{color:red}}"),
        "@media (min-width: 640px) and (max-width:1px){:scope .a{color:red}}"
    );
    assert_eq!(
        scoped("@supports (display: grid) and selector(:has(a)){.a{color:red}}"),
        "@supports (display: grid) and selector(:has(a)){:scope .a{color:red}}"
    );
    assert_eq!(
        scoped("@layer base, x.y;@layer base{.a{color:red}}@layer{.b{color:red}}"),
        format!("@layer {p}base,{p}x.y;@layer {p}base{{:scope .a{{color:red}}}}@layer{{:scope .b{{color:red}}}}")
    );
    // Keyframes take the prefix, as do animation names, and go outside `@scope`, with the group rules around them.
    let css = "@keyframes spin{from{transform:rotate(0)}50%,to{transform:rotate(1turn)}}@media (x){@keyframes \"fade in\"{0%{opacity:0}}.b{animation:\"fade in\" 1s}}.a{animation:spin 1s linear infinite;animation-name:spin,none}";
    assert_eq!(
        sheet(css),
        format!(
            "@keyframes {p}spin{{from{{transform:rotate(0)}}50%,to{{transform:rotate(1turn)}}}}@media (x){{@keyframes {p}fade\\ in{{0%{{opacity:0}}}}}}@scope ([data-bs-plugin=\"{ID}\"]){{@media (x){{:scope .b{{animation:\"{p}fade in\" 1s}}}}:scope .a{{animation:{p}spin 1s linear infinite;animation-name:{p}spin,none}}}}"
        )
    );
}

#[test]
fn declarations_follow_rule_7_and_keep_important() {
    assert_eq!(
        scoped(&format!(".a{{color:red!important;background:url({DATA});will-change:transform;-WEBKIT-text-security:disc;WILL\\-CHANGE:x;--Var:1px;x;:y;{{z}}}}")),
        format!(":scope .a{{color:red!important;background:url(\"{}\");--Var:1px}}", data_ref(DATA))
    );
    assert_eq!(scoped("select{appearance:base-select;color:red}select::picker(select){color:red}"), ":scope select{color:red}");
    assert_eq!(scoped(".a{color:red ! IMPORTANT}"), ":scope .a{color:red!important}");
}

#[test]
fn every_selector_is_anchored_inside_the_mount() {
    let p = p();
    for (css, out) in [
        (".a .b,div>p{x:y}", ":scope .a .b,:scope div>p{x:y}"),
        ("#x.y{x:y}", &format!(":scope #{p}x.y{{x:y}}")),
        ("::before,:hover{x:y}", ":scope ::before,:scope :hover{x:y}"),
        ("[data-x=\"1\" i],[a],[b^=c]{x:y}", ":scope [data-x=\"1\" i],:scope [a],:scope [b^=\"c\"]{x:y}"),
        (":is(.a .b) .c{x:y}", ":scope :is(:scope .a .b) .c{x:y}"),
        (":where(.a):not(.b, .c){x:y}", ":scope :where(:scope .a):not(:scope .b,:scope .c){x:y}"),
        ("li:nth-child(2n+1 of .a .b){x:y}", ":scope li:nth-child(2n + 1 of :scope .a .b){x:y}"),
        (
            "li:nth-last-child( -n + 3 ):nth-of-type(odd):nth-last-of-type(even):nth-child(5){x:y}",
            ":scope li:nth-last-child(-1n + 3):nth-of-type(2n + 1):nth-last-of-type(2n):nth-child(5){x:y}",
        ),
        (".a:has(> b:not(.SteamX *)){x:y}", ":scope .a:has(>b:not(:scope .SteamX *)){x:y}"),
        (".a:has(.b :is(.c)){x:y}", ":scope .a:has(.b :is(:scope .c)){x:y}"),
        ("::-webkit-scrollbar-thumb:hover{x:y}", ":scope ::-webkit-scrollbar-thumb:hover{x:y}"),
    ] {
        assert_eq!(scoped(css), out, "{css}");
    }
}

#[test]
fn selectors_naming_scope_or_nest_and_others_not_understood_are_dropped() {
    for css in [
        ":scope .a{x:y}",
        ".a :scope{x:y}",
        ":is(:scope){x:y}",
        "* :has(img[src*=\"/avatars/3f\"]) :scope .p{x:y}",
        ".a:not(:SCOPE){x:y}",
        "&{x:y}",
        "& .a{x:y}",
        ".a &{x:y}",
        ":is(&){x:y}",
        "> .a{x:y}",
        ".a >{x:y}",
        ".a > > .b{x:y}",
        "select::picker(select){x:y}",
        "::part(x),::slotted(x),::backdrop,::cue{x:y}",
        ":host,:host(.a),:root,:lang(en),:dir(rtl),:visited,:target{x:y}",
        ":is(){x:y}",
        ":nth-child(2n5),:nth-child(1.5),:nth-child(n of){x:y}",
        "svg|a,[ns|a]{x:y}",
        "#1a{x:y}",
        ".a[x=]{x:y}",
    ] {
        assert_eq!(sheet(css), "", "{css}");
    }
    assert_eq!(scoped(".ok,:scope .no{x:y}"), ":scope .ok{x:y}");
    assert_eq!(scoped("[a]div{x:y}.b{x:y}"), ":scope .b{x:y}");
}

#[test]
fn nesting_is_flattened_in_order() {
    assert_eq!(
        scoped(".a{color:red;&:hover{color:blue}.b{x:y}> .c{x:y}color:green;@media (x){color:pink;.d{x:y}}}"),
        ":scope .a{color:red}:scope :is(:scope .a):hover{color:blue}:scope :is(:scope .a) .b{x:y}:scope :is(:scope .a)>.c{x:y}:scope .a{color:green}@media (x){:scope .a{color:pink}:scope :is(:scope .a) .d{x:y}}"
    );
    assert_eq!(scoped(".a,.b{.c &{x:y}}"), ":scope .c :is(:scope .a,:scope .b){x:y}");
    // A nested rule that is dropped does not split its parent's declarations.
    assert_eq!(scoped(".a{color:red;:scope{x:y}color:blue}"), ":scope .a{color:red;color:blue}");
    // @keyframes and @layer statements only outside style rules.
    assert_eq!(scoped(".a{@keyframes k{from{x:y}}@layer l;color:red}"), ":scope .a{color:red}");
}

#[test]
fn compounds_and_pseudo_class_nesting_have_caps() {
    let compounds = |n: usize| format!("{}{{x:y}}", vec![".a"; n].join(" "));
    assert_ne!(sheet(&compounds(MAX_COMPOUNDS)), "");
    assert_eq!(sheet(&compounds(MAX_COMPOUNDS + 1)), "");
    // Compounds inside functional pseudo-classes count too.
    assert_eq!(sheet(&format!(":is({}){{x:y}}", vec![".a"; MAX_COMPOUNDS].join(" "))), "");
    let nested = |n: usize| format!("{}.a{}{{x:y}}", ":is(".repeat(n), ")".repeat(n));
    assert_ne!(sheet(&nested(MAX_PSEUDO_NESTING)), "");
    assert_eq!(sheet(&nested(MAX_PSEUDO_NESTING + 1)), "");
    // A nested rule counts its parents' compounds, and `&` becomes `:is()`: five levels of
    // nesting are kept, six are not.
    let levels = |n: usize| format!("{}x:y{}", ".a{".repeat(n), "}".repeat(n));
    assert!(sheet(&levels(5)).contains(":scope :is(:scope :is(:scope :is(:scope :is(:scope .a) .a) .a) .a) .a{x:y}"));
    assert!(!sheet(&levels(6)).contains(":is(:is(:is(:is(:is("));
    // `& & & &` counts four times its parent's compounds: the third level is dropped before it
    // is written.
    let fan = ".a{& & & &{x:y;& & & &{x:y;& & & &{x:y}}}}";
    let out = scoped(fan);
    assert_eq!(out.matches("{x:y}").count(), 2, "{out}");
    assert!(out.len() < 1000, "{out}");
}

#[test]
fn the_limits_are_kept() {
    let fill = |n: usize| format!("/*{}*/", "x".repeat(n - 4));
    assert!(check_css(ID, &fill(MAX_SHEET_BYTES), &mut Fake::default()).is_some());
    assert!(check_css(ID, &fill(MAX_SHEET_BYTES + 1), &mut Fake::default()).is_none());
    let rules = |n: usize| ".a{x:y}".repeat(n);
    assert_eq!(check_css(ID, &rules(MAX_PLUGIN_CSS_RULES), &mut Fake::default()).map(|s| s.rules), Some(MAX_PLUGIN_CSS_RULES));
    assert!(check_css(ID, &rules(MAX_PLUGIN_CSS_RULES + 1), &mut Fake::default()).is_none());
    // A long selector list repeated by every split of its declarations goes over 512 KiB.
    let list = (0..2000).map(|i| format!(".a{i}")).collect::<Vec<_>>().join(",");
    let body = "x:y;@media (x){z:w}".repeat(100);
    assert!(check_css(ID, &format!("{list}{{{body}}}"), &mut Fake::default()).is_none());
    // Blocks nested deeper than 32 are not understood.
    let deep = |n: usize| format!(".a{{x:{}y{}}}", "f(".repeat(n), ")".repeat(n));
    assert_ne!(sheet(&deep(MAX_BLOCK_NESTING - 2)), "");
    assert_eq!(sheet(&deep(MAX_BLOCK_NESTING)), "");
}

/// Every `url(` and `src(` the output holds is one hostd's rewriter gave or an id of the plugin.
fn urls_ok(cvs: &[Cv], given: &[String], prefix: &str) -> bool {
    cvs.iter().all(|c| match c {
        Cv::T(T::Url(_) | T::Bad) => false,
        Cv::T(_) => true,
        Cv::Func(n, args) if n.eq_ignore_ascii_case("url") || n.eq_ignore_ascii_case("src") => match args.as_slice() {
            [Cv::T(T::Str(u))] => given.contains(u) || u.strip_prefix('#').is_some_and(|i| i.starts_with(prefix)),
            _ => false,
        },
        Cv::Block(_, b) | Cv::Func(_, b) => urls_ok(b, given, prefix),
    })
}

#[test]
fn checked_sheets_read_back_the_same_and_hold_only_rewritten_urls() {
    let parts = [
        ".a",
        "#b",
        "div",
        "&",
        ":scope",
        ":is(",
        ":has(",
        ":not(",
        ":nth-child(2n of ",
        ")",
        ">",
        " ",
        ",",
        "{",
        "}",
        ";",
        "color:red",
        "background:",
        "url(",
        DATA,
        "asset:a.png",
        "https://x/a.png",
        "#g",
        "\\75 rl(",
        "u\\72 l(",
        "U/**/RL(",
        "image-set(",
        "\"",
        "'",
        "src(",
        "var(--u)",
        "attr(x url)",
        "@media (x)",
        "@import ",
        "@keyframes k",
        "@layer l",
        "@font-face",
        "animation:k 1s",
        "from",
        "50%",
        "!important",
        "/*",
        "*/",
        "\\",
        "\n",
        "::before",
        "[x=",
        "]",
        "--v:",
        "will-change:x",
        "<",
        "-->",
        "e",
        "1",
    ];
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let prefix = p();
    for _ in 0..4_000 {
        let css = rng.text(&parts, 40);
        let mut host = Fake::default();
        // The writer never needs the self-check.
        if let Some(w) = write_css(ID, &css, &mut Fake::default()) {
            assert!(shaped(&w.text, ID), "{css:?} → {}", w.text);
        }
        let Some(s) = check_css(ID, &css, &mut host) else { continue };
        let cvs = parse(&s.text);
        assert_eq!(written(&cvs), s.text, "{css:?}");
        assert!(urls_ok(&cvs, &host.0, &prefix), "{css:?} → {}", s.text);
    }
}

/// Adversarial review, hole 1: each `&` copies its parent's selector. Under a long parent, the
/// copies stop at a plugin's CSS limit and the rest of the `&` rules are dropped.
#[test]
fn nested_ampersands_copy_their_parent_within_a_budget() {
    let parent: String = (0..20).map(|i| format!(".c{i}{}", "a".repeat(4000))).collect();
    let s = check_css(ID, &format!("{parent}{{x:y;{}}}", "&{}".repeat(50)), &mut Fake::default()).expect("within the limits");
    assert!(s.text.contains("{x:y}") && s.dropped.0.iter().any(|(k, _)| *k == "selector"), "{:?}", s.dropped);
}

/// First review, finding 2, and adversarial review, hole 4.
#[test]
fn animation_names_and_their_webkit_forms_take_the_prefix() {
    let p = p();
    assert_eq!(
        value("animation-name", "linear, ease, running, none, inherit"),
        Some(format!("{p}linear, {p}ease, {p}running, none, inherit"))
    );
    assert_eq!(value("-webkit-animation", "spin 1s linear"), Some(format!("{p}spin 1s linear")));
    assert_eq!(value("-webkit-animation-name", "spin"), Some(format!("{p}spin")));
    assert_eq!(value("animation-name", "steps(2)"), None);
}

/// Adversarial review, holes 2, 5 and 7.
#[test]
fn global_names_cursor_images_and_markers_are_dropped() {
    for prop in DROPPED_PROPERTIES {
        assert_eq!(value(prop, "x"), None, "{prop}");
    }
    for (prop, raw) in [
        ("top", "anchor(--a top)".to_owned()),
        ("width", "anchor-size(--a width)".into()),
        ("cursor", format!("url({DATA}) 1 1, auto")),
        ("cursor", format!("image-set(\"{DATA}\" 1x), auto")),
        ("cursor", "-webkit-image-set(url(asset:a.png) 1x), auto".into()),
    ] {
        assert_eq!(value(prop, &raw), None, "{prop}: {raw}");
    }
    assert_eq!(value("cursor", "pointer"), Some("pointer".into()));
    assert_eq!(scoped(&format!(".a{{cursor:url({DATA}),auto;marker:url(#m);anchor-name:--a;color:red}}")), ":scope .a{color:red}");
}

/// First review, finding 3: rule lists read as CSS Syntax reads them.
#[test]
fn rules_are_read_as_browsers_read_them() {
    assert_eq!(scoped("<!-- .a{x:y} --> .b{x:y}"), ":scope .a{x:y}:scope .b{x:y}");
    assert_eq!(scoped(".a{x:y};.b{x:y}.c{x:y}"), ":scope .a{x:y}:scope .c{x:y}");
    assert_eq!(scoped("@media (x){.a{x:y};.b{x:y}<!--.c{x:y}}.d{x:y}"), "@media (x){:scope .a{x:y}}:scope .d{x:y}");
    assert_eq!(scoped("@import 'x';.a{x:y}"), ":scope .a{x:y}");
    assert_eq!(scoped(".a{;x:y;;z:w;}"), ":scope .a{x:y;z:w}");
    // `@` outside a string has no use in a value or a condition.
    assert_eq!(scoped(".a{x:y @1;content:\"@\"}@media @1{.b{x:y}}"), ":scope .a{content:\"@\"}");
}

/// First review, finding 4: keyframes hoisted in their layers keep the layers' order.
#[test]
fn hoisted_keyframes_keep_the_layers_order() {
    let p = p();
    let kf = format!("@layer {p}a{{@layer {p}b{{@keyframes {p}k{{from{{x:y}}}}}}}}");
    let scope = format!("@scope ([data-bs-plugin=\"{ID}\"]){{@layer {p}a{{@layer {p}c{{:scope .x{{x:y}}}}}}}}");
    assert_eq!(
        sheet("@layer a{@layer c{.x{x:y}}@layer b{@keyframes k{from{x:y}}}}"),
        format!("@layer {p}a,{p}a.{p}c,{p}a.{p}b;{kf}{scope}")
    );
}

/// First review's nits: `> &` is `& > &`, and `An+B` takes whitespace only around B's sign.
#[test]
fn nested_combinators_and_an_b_follow_the_grammar() {
    assert_eq!(scoped(".a{> &{x:y}}"), ":scope :is(:scope .a)>:is(:scope .a){x:y}");
    assert_eq!(scoped("li:nth-child(2n+ 1),li:nth-child(2n - 1){x:y}"), ":scope li:nth-child(2n + 1),:scope li:nth-child(2n - 1){x:y}");
    for sel in [":nth-child(2 n)", ":nth-child(+ n)", ":nth-child(+ 5)", ":nth-child(- n+1)"] {
        assert_eq!(sheet(&format!("{sel}{{x:y}}")), "", "{sel}");
    }
}

/// First review, finding 6.
#[test]
fn what_is_dropped_is_reported() {
    let s = check_css(ID, "@import 'x';.a{will-change:x;color:red}:root{x:y}.b,:host{x:y}", &mut Fake::default()).unwrap();
    let d: Vec<(&str, &str)> = s.dropped.0.iter().map(|(k, w)| (*k, w.as_str())).collect();
    assert_eq!(d, [("rule", "@import"), ("declaration", "will-change:x"), ("selector", ":root")]);
}

/// Re-check, hole 1, and fourth pass, hole 1: a stylesheet names no element with `url(#id)`, in
/// clips, masks, `fill` and `stroke` alike (nested clips, masks and patterns multiply painting, and
/// a rule cannot be counted per element).
#[test]
fn stylesheets_clip_and_mask_by_no_id() {
    let p = p();
    assert_eq!(
        sheet(
            ".a{clip-path:url(#c);mask:url(#m);-webkit-mask-image:url(#m);mask-image:image-set(\"#m\" 1x);fill:url(#g);stroke:url(#g) red}"
        ),
        ""
    );
    // The probe: `rect.f{fill:url(#p)}` over 4,900 rects, `p` holding 4,900 circles (over 150 s).
    assert_eq!(sheet("rect.f{fill:url(#p)}"), "");
    assert_eq!(scoped("a{fill:red;stroke:var(--c)}"), ":scope a{fill:red;stroke:var(--c)}");
    assert_eq!(value("clip-path", "url(#g)"), Some(format!("url(\"#{p}g\")")), "in a tree, the reference is counted instead");
}

/// Re-check, hole 2: an id with `%`, a space or a control names another id once a URL's fragment
/// is decoded or stripped.
#[test]
fn ids_with_percent_spaces_or_controls_are_no_ids() {
    assert_eq!(sheet("#\\25 78{x:y}#a\\1 {x:y}#b\\20 {x:y}"), "");
    for raw in ["url(#%78)", "url(\"#g \")", "url(\"#g\\1 \")"] {
        assert_eq!(value("fill", raw), None, "{raw}");
    }
}

/// Re-check, hole 3: `cursor` takes keywords only, so no `var()` brings an image in.
#[test]
fn cursor_takes_keywords_only() {
    assert_eq!(value("cursor", "var(--c), auto"), None);
    assert_eq!(value("cursor", "pointer"), Some("pointer".into()));
    assert_eq!(scoped(&format!("a{{--c:url({DATA});cursor:var(--c),auto}}")), format!(":scope a{{--c:url(\"{}\")}}", data_ref(DATA)));
}

/// Re-check, hole 4: what the drop report holds cannot forge a log line and stays short.
#[test]
fn drop_entries_are_escaped_and_short() {
    let s = check_css(ID, "@\\a INJECTED\\1b [31m line{}a{b:c}", &mut Fake::default()).unwrap();
    assert_eq!(s.dropped.0, [("rule", "@\\u{a}injected\\u{1b}".to_owned())]);
    for css in [
        format!("@{}{{}}", "x".repeat(200_000)),
        format!("@{}\\1b {{}}", "x".repeat(77)),
        format!("a{{cursor:url(\u{202e}{})}}", "y".repeat(500)),
        format!("\u{2028}{}{{x:y}}", ":x".repeat(300)),
    ] {
        let s = check_css(ID, &css, &mut Fake::default()).unwrap();
        assert!(
            !s.dropped.0.is_empty()
                && s.dropped.0.iter().all(|(_, w)| w.len() <= 80 && w.bytes().all(|b| b == b' ' || b.is_ascii_graphic())),
            "{:?}",
            s.dropped
        );
    }
}

/// Third pass, holes 1 and 2: stylesheet rules cannot be told apart by subtree, so no clip or mask
/// gets a reference passed on (`var()`, `inherit`, `unset`, `revert`, `all`), and no custom
/// property names an id. The probe's stylesheet clips three levels through `var()` (20 s a frame).
#[test]
fn stylesheets_pass_clips_and_masks_no_reference() {
    assert_eq!(sheet("svg{--m1:url(#m1);--m2:url(#m2)}#m1>rect{clip-path:var(--m2)}.top>rect{clip-path:var(--m1)}"), "");
    for d in [
        "clip-path:inherit",
        "clip-path:UNSET",
        "-webkit-clip-path:revert",
        "mask:revert-layer",
        "mask-image:var(--g)",
        "mask:linear-gradient(red,var(--c))",
        "all:inherit",
        "all:unset",
        "--i:image-set(\"#m\" 1x)",
        "--u:url(#m)",
    ] {
        assert_eq!(sheet(&format!("a{{{d}}}")), "", "{d}");
    }
    let kept = "a{clip-path:circle(5px);mask-image:linear-gradient(red,blue);mask-type:alpha;--s:\"#1\";clip-path:initial}";
    assert_eq!(scoped(kept), format!(":scope {kept}"));
    assert_eq!(value("--u", "url(#g)"), None, "in a tree too");
    assert_eq!(value("mask", "linear-gradient(red,var(--c))").as_deref(), Some("linear-gradient(red,var(--c))"), "a tree counts its own");
}

/// Sixth pass, the Critical hole: a block `@layer` whose name ends in an escaped space lost that
/// space (the writer trimmed its head), so the `{` after it was escaped and the next rule landed
/// outside `@scope`, at the top level. The writer trims nothing now.
#[test]
fn no_rule_leaves_scope() {
    let p = p();
    // The probe at the top level, as `ui.styles` and a tree's `style` element send it, and in a
    // style rule.
    for (css, out) in [
        (
            "@layer b\\ {.a{c:d}}*{visibility:hidden !important}",
            format!("@layer {p}b\\ {{:scope .a{{c:d}}}}:scope *{{visibility:hidden!important}}"),
        ),
        (".x{@layer b\\ {.a{c:d}}*{x:y}}", format!("@layer {p}b\\ {{:scope :is(:scope .x) .a{{c:d}}}}:scope :is(:scope .x) *{{x:y}}")),
        ("@layer {.a{c:d}}*{x:y}", "@layer{:scope .a{c:d}}:scope *{x:y}".into()),
    ] {
        assert_eq!(scoped(css), out, "{css}");
    }
}

/// Sixth pass, the Critical hole: `check_css` reads its sheet back and refuses it unless its top
/// level is `@layer` statements, prefixed `@keyframes` in their group rules, then one `@scope`
/// that ends it, whatever the writer did.
#[test]
fn the_self_check_refuses_rules_outside_scope() {
    let p = p();
    let scope = format!("@scope ([data-bs-plugin=\"{ID}\"])");
    for bad in [
        // What the old writer wrote for the probe: the `@scope` block closes early.
        format!("{scope}{{@layer {p}b\\{{:scope .a{{c:d}}}}:scope *{{visibility:hidden!important}}}}"),
        format!("*{{x:y}}{scope}{{a{{b:c}}}}"),
        format!("{scope}{{a{{b:c}}}}*{{x:y}}"),
        format!("{scope}{{a{{b:c}}}}{scope}{{a{{b:c}}}}"),
        format!("@media (x){{a{{b:c}}}}{scope}{{}}"),
        "@keyframes k{from{x:y}}".into(),
        "@scope ([data-bs-plugin=\"other\"]){a{b:c}}".into(),
        format!("@layer {p}a{{a{{b:c}}}}"),
    ] {
        assert!(!shaped(&bad, ID), "{bad}");
    }
    for good in [
        String::new(),
        format!("@layer {p}a,{p}b;@keyframes {p}k{{from{{x:y}}}}@media (x){{@layer {p}a{{@keyframes {p}j{{}}}}}}{scope}{{a{{b:c}}}}"),
    ] {
        assert!(shaped(&good, ID), "{good}");
    }
}

/// With a writer fault, what it writes.
fn faulty<R>(fault: (bool, bool), f: impl FnOnce() -> R) -> R {
    FAULT.set(fault);
    let r = f();
    FAULT.set((false, false));
    r
}

/// Sixth pass, the Critical hole: with the old trimmed `@layer` head brought back, `check_css`
/// refuses the probe's sheet rather than deliver a rule outside `@scope`.
#[test]
fn the_self_check_refuses_a_faulty_writers_sheet() {
    let css = "@layer b\\ {.a{c:d}}*{visibility:hidden !important}";
    // The faulty writer lets the `*` rule out of `@scope`; the self-check refuses it.
    assert!(faulty((true, false), || write_css(ID, css, &mut Fake::default())).is_some_and(|s| !shaped(&s.text, ID)));
    assert!(faulty((true, false), || check_css(ID, css, &mut Fake::default())).is_none());
    assert!(check_css(ID, css, &mut Fake::default()).is_some());
}

/// A written inline value, or a stylesheet's declaration, that does not read back as itself is
/// dropped: here a faulty writer ends each with a `}`.
#[test]
fn values_that_do_not_read_back_are_dropped() {
    assert_eq!(value("animation-name", "spin"), Some(format!("{}spin", p())));
    assert_eq!(faulty((false, true), || value("animation-name", "spin")), None);
    let s =
        faulty((false, true), || check_css(ID, "a{animation-name:spin;color:red}", &mut Fake::default())).expect("the sheet, without them");
    assert_eq!((s.text.as_str(), s.dropped.0[0].0), ("", "declaration"));
}
