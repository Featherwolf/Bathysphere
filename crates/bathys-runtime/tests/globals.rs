// SPDX-License-Identifier: MIT
//! The web globals of §5.2 inside the real runtime: console formatting, TextEncoder/TextDecoder,
//! atob/btoa, structuredClone, queueMicrotask, URL and URLSearchParams (checked against
//! examples from the WHATWG standards and WPT).

mod common;

use common::*;
use serde_json::{json, Value};

fn harness(body: &str) -> Host {
    Host::ready(&format!("const t = {{}};\n{body}\n__bathys.onInvoke((m, p) => t[m](p));\n"))
}

#[test]
fn text_encoder_and_decoder() {
    let mut h = harness(
        r#"
        const enc = new TextEncoder(), dec = new TextDecoder();
        const bytes = (u8) => Array.from(u8);
        t.go = () => ({
          encoding: [enc.encoding, dec.encoding, dec.fatal, dec.ignoreBOM, String(enc), String(dec)],
          encode: bytes(enc.encode("a\u00e9\u20ac\ud83d\ude00")),
          lone: bytes(enc.encode("x" + String.fromCharCode(0xd800) + "y")),
          empty: [bytes(enc.encode()), bytes(enc.encode(""))],
          encodeInto: (() => { const d = new Uint8Array(5); const r = enc.encodeInto("a\u20acb\ud83d\ude00", d); return [r.read, r.written, bytes(d)]; })(),
          decode: dec.decode(new Uint8Array([0x61, 0xc3, 0xa9, 0xff, 0xf0, 0x9f, 0x98, 0x80])),
          views: [dec.decode(new Uint8Array([0x41, 0x42, 0x43, 0x44]).subarray(1, 3)), dec.decode(new Uint16Array([0x6968]).buffer), dec.decode(new DataView(new Uint8Array([0x7a]).buffer))],
          bom: [dec.decode(new Uint8Array([0xef, 0xbb, 0xbf, 0x41])), new TextDecoder("utf-8", { ignoreBOM: true }).decode(new Uint8Array([0xef, 0xbb, 0xbf, 0x41])).length],
          stream: (() => { const d = new TextDecoder(); const e = new Uint8Array([0xe2, 0x82, 0xac, 0xf0, 0x9f, 0x98, 0x80]); let s = ""; for (const b of e) s += d.decode(new Uint8Array([b]), { stream: true }); s += d.decode(); return s; })(),
          streamTail: (() => { const d = new TextDecoder(); return d.decode(new Uint8Array([0xe2, 0x82]), { stream: true }) + "|" + d.decode(); })(),
          fatal: (() => { try { new TextDecoder("utf-8", { fatal: true }).decode(new Uint8Array([0xff])); return "no"; } catch (e) { return e.name; } })(),
          labels: ["UTF8", " unicode-1-1-utf-8 ", "utf-8"].map((l) => new TextDecoder(l).encoding),
          badLabel: (() => { try { new TextDecoder("latin1"); return "no"; } catch (e) { return e.name; } })(),
          badInput: (() => { try { dec.decode("string"); return "no"; } catch (e) { return e.name; } })(),
        });
        "#,
    );
    let v = h.invoke_ok("go", json!({}));
    assert_eq!(v["encoding"], json!(["utf-8", "utf-8", false, false, "[object TextEncoder]", "[object TextDecoder]"]));
    assert_eq!(v["encode"], json!([0x61, 0xc3, 0xa9, 0xe2, 0x82, 0xac, 0xf0, 0x9f, 0x98, 0x80]));
    assert_eq!(v["lone"], json!([0x78, 0xef, 0xbf, 0xbd, 0x79]));
    assert_eq!(v["empty"], json!([[], []]));
    // "a€b😀" into 5 bytes: a (1) + € (3) + b (1) fit, the emoji does not; read counts UTF-16 units.
    assert_eq!(v["encodeInto"], json!([3, 5, [0x61, 0xe2, 0x82, 0xac, 0x62]]));
    assert_eq!(v["decode"], json!("a\u{e9}\u{FFFD}\u{1F600}"));
    assert_eq!(v["views"], json!(["BC", "hi", "z"]));
    assert_eq!(v["bom"], json!(["A", 2]));
    assert_eq!(v["stream"], json!("\u{20ac}\u{1F600}"));
    assert_eq!(v["streamTail"], json!("|\u{FFFD}"));
    assert_eq!(v["fatal"], json!("TypeError"));
    assert_eq!(v["labels"], json!(["utf-8", "utf-8", "utf-8"]));
    assert_eq!(v["badLabel"], json!("RangeError"));
    assert_eq!(v["badInput"], json!("TypeError"));
    h.shutdown();
}

#[test]
fn atob_btoa_follow_html() {
    let mut h = harness(
        r#"
        const err = (f) => { try { return f(); } catch (e) { return e.name; } };
        t.go = () => ({
          btoa: [btoa(""), btoa("f"), btoa("fo"), btoa("foo"), btoa("\u00ff\u00fe"), btoa(String.fromCharCode(0, 1, 2)), btoa(123)],
          atob: [atob("Zm9v"), atob(" Zm 9v\n"), atob("Zm8"), atob("Zg=="), atob(""), atob("/w==").charCodeAt(0)],
          errors: [err(() => btoa("\u0100")), err(() => btoa("\ud83d\ude00")), err(() => atob("Zm9vY")), err(() => atob("Zm9v=")), err(() => atob("@@@@")), err(() => atob("Zm-9")), err(() => atob())],
          roundTrip: (() => { let s = ""; for (let i = 0; i < 256; i++) s += String.fromCharCode(i); return atob(btoa(s)) === s; })(),
        });
        "#,
    );
    let v = h.invoke_ok("go", json!({}));
    assert_eq!(v["btoa"], json!(["", "Zg==", "Zm8=", "Zm9v", "//4=", "AAEC", "MTIz"]));
    assert_eq!(v["atob"], json!(["foo", "foo", "fo", "f", "", 255]));
    assert_eq!(
        v["errors"],
        json!([
            "InvalidCharacterError",
            "InvalidCharacterError",
            "InvalidCharacterError",
            "InvalidCharacterError",
            "InvalidCharacterError",
            "InvalidCharacterError",
            "TypeError"
        ])
    );
    assert_eq!(v["roundTrip"], json!(true));
    h.shutdown();
}

#[test]
fn structured_clone_and_queue_microtask() {
    let mut h = harness(
        r#"
        const err = (f) => { try { f(); return "no"; } catch (e) { return e.name; } };
        t.go = async () => {
          const src = { n: 1, s: "x", b: true, z: null, u: undefined, nan: NaN, neg: -0, arr: [1, [2, { c: 3 }]], d: new Date(86400000),
                        re: /a+/gi, map: new Map([["k", { v: 1 }]]), set: new Set([1, "two"]), bytes: new Uint8Array([1, 2, 3]), big: 10n,
                        err: Object.assign(new TypeError("bad"), { cause: "why" }) };
          src.self = src;
          const c = structuredClone(src);
          const order = [];
          queueMicrotask(() => order.push("micro"));
          order.push("sync");
          await null;
          return {
            json: JSON.stringify({ ...c, self: undefined }, (k, v) => (typeof v === "bigint" ? v + "n" : v)),
            distinct: c !== src && c.arr !== src.arr && c.arr[1][1] !== src.arr[1][1],
            cycle: c.self === c,
            types: [c.d instanceof Date, c.d.getTime(), c.re instanceof RegExp, c.re.flags, c.map.get("k").v, c.map.get("k") !== src.map.get("k"),
                    c.set.has("two"), c.bytes instanceof Uint8Array, Array.from(c.bytes), c.bytes.buffer !== src.bytes.buffer,
                    c.err instanceof TypeError, c.err.message, c.err.cause, "u" in c, c.u === undefined, Number.isNaN(c.nan), Object.is(c.neg, -0)],
            classInstance: (() => { class P { constructor() { this.x = 1; } } const r = structuredClone(new P()); return [r.x, r instanceof P]; })(),
            primitives: [structuredClone(5), structuredClone("s"), structuredClone(undefined), structuredClone(null)],
            errors: [err(() => structuredClone(() => 1)), err(() => structuredClone({ f() {} })), err(() => structuredClone(Symbol("s"))),
                     err(() => structuredClone(new WeakMap())), err(() => structuredClone(Promise.resolve())), err(() => structuredClone())],
            order,
          };
        };
        "#,
    );
    let v = h.invoke_ok("go", json!({}));
    let json: Value = serde_json::from_str(v["json"].as_str().unwrap()).unwrap();
    assert_eq!(json["arr"], json!([1, [2, { "c": 3 }]]));
    assert_eq!(json["d"], json!("1970-01-02T00:00:00.000Z"));
    assert_eq!(json["big"], json!("10n"));
    assert_eq!(v["distinct"], json!(true));
    assert_eq!(v["cycle"], json!(true));
    assert_eq!(
        v["types"],
        json!([
            true,
            86400000,
            true,
            "gi",
            1,
            true,
            true,
            true,
            [1, 2, 3],
            true,
            true,
            "bad",
            "why",
            true,
            true,
            true,
            true
        ])
    );
    assert_eq!(v["classInstance"], json!([1, false]));
    assert_eq!(v["primitives"], json!([5, "s", null, null]));
    assert_eq!(
        v["errors"],
        json!(["DataCloneError", "DataCloneError", "DataCloneError", "DataCloneError", "DataCloneError", "TypeError"])
    );
    assert_eq!(v["order"], json!(["sync", "micro"]));
    h.shutdown();
}

#[test]
fn console_formats_values_like_node() {
    let mut h = harness(
        r#"
        t.go = () => {
          class Point { constructor() { this.x = 1; this.y = 2; } }
          const cyc = { name: "c" }; cyc.me = cyc;
          console.log("str", 42, -0, 10n, true, null, undefined, Symbol("s"));
          console.log({ a: "q", "b-c": [1, { d: { e: { f: 1 } } }] });
          console.log(new Point(), [], {}, cyc);
          console.log(new Map([[1, "a"]]), new Set(["x"]), new Uint8Array([1, 2]), new ArrayBuffer(4));
          console.log(function named() {}, () => {}, class K {}, new Date(0), /re/g);
          console.log("%s|%d|%i|%f|%j|%%|%c|%x", "s", "7.5", 7.9, "2.5", { j: 1 }, "css", "extra");
          console.log(Array.from({ length: 105 }, (_, i) => i));
          console.log({ get g() { return 1; } }, Object.create(null));
          console.dir({ x: "y" });
          return 1;
        };
        "#,
    );
    h.invoke_ok("go", json!({}));
    let lines: Vec<String> = h.logs.iter().map(|(_, m)| m.clone()).filter(|m| !m.starts_with("runtime:")).collect();
    assert_eq!(lines[0], "str 42 -0 10n true null undefined Symbol(s)");
    // Depth 2, as Node's default.
    assert_eq!(lines[1], "{ a: \"q\", \"b-c\": [ 1, { d: [Object] } ] }");
    assert_eq!(lines[2], "Point { x: 1, y: 2 } [] {} { name: \"c\", me: [Circular] }");
    assert_eq!(lines[3], "Map(1) { 1 => \"a\" } Set(1) { \"x\" } Uint8Array(2) [ 1, 2 ] ArrayBuffer { byteLength: 4 }");
    assert_eq!(lines[4], "[Function: named] [Function: (anonymous)] [class K] 1970-01-01T00:00:00.000Z /re/g");
    assert_eq!(lines[5], "s|7.5|7|2.5|{\"j\":1}|%||%x extra");
    assert!(lines[6].starts_with("[ 0, 1, 2,") && lines[6].ends_with("99, ... 5 more items ]"), "{}", lines[6]);
    assert_eq!(lines[7], "{ g: [Getter] } [Object: null prototype] {}");
    assert_eq!(lines[8], "{ x: \"y\" }");
    h.shutdown();
}

#[test]
fn url_parsing_matches_whatwg() {
    let mut h = harness(
        r#"
        const parts = (u) => [u.href, u.origin, u.protocol, u.username, u.password, u.host, u.hostname, u.port, u.pathname, u.search, u.hash];
        t.parse = ({ input, base }) => { try { return parts(base === undefined ? new URL(input) : new URL(input, base)); } catch (e) { return e.name; } };
        t.statics = () => [URL.canParse("https://a"), URL.canParse("nope"), URL.canParse("/x", "https://a"), URL.parse("nope"), URL.parse("/p", "https://h/q").href];
        t.misc = () => {
          const u = new URL("https://example.com/p?q=1");
          return [String(u), JSON.stringify({ u }), u instanceof URL, Object.prototype.toString.call(u), (() => { try { new URL(); } catch (e) { return e.name; } })()];
        };
        "#,
    );
    // From WPT url/resources/urltestdata.json (input, base, href, origin, protocol, username,
    // password, host, hostname, port, pathname, search, hash).
    let cases: &[(&str, Option<&str>, [&str; 11])] = &[
        (
            "http://example\t.\norg",
            Some("http://example.org/foo/bar"),
            [
                "http://example.org/",
                "http://example.org",
                "http:",
                "",
                "",
                "example.org",
                "example.org",
                "",
                "/",
                "",
                "",
            ],
        ),
        (
            "http://user:pass@foo:21/bar;par?b#c",
            Some("http://example.org/foo/bar"),
            [
                "http://user:pass@foo:21/bar;par?b#c",
                "http://foo:21",
                "http:",
                "user",
                "pass",
                "foo:21",
                "foo",
                "21",
                "/bar;par",
                "?b",
                "#c",
            ],
        ),
        (
            "https://test:@test",
            None,
            ["https://test@test/", "https://test", "https:", "test", "", "test", "test", "", "/", "", ""],
        ),
        (
            "../i",
            Some("http://example.org/foo/bar"),
            [
                "http://example.org/i",
                "http://example.org",
                "http:",
                "",
                "",
                "example.org",
                "example.org",
                "",
                "/i",
                "",
                "",
            ],
        ),
        (
            "http://[1:0::]",
            Some("http://example.net/"),
            ["http://[1::]/", "http://[1::]", "http:", "", "", "[1::]", "[1::]", "", "/", "", ""],
        ),
        (
            "http://example.com/foo/%2e./%2e%2e/.%2e/%2e.bar",
            None,
            [
                "http://example.com/%2e.bar",
                "http://example.com",
                "http:",
                "",
                "",
                "example.com",
                "example.com",
                "",
                "/%2e.bar",
                "",
                "",
            ],
        ),
        (
            "http://192.0x00A80001",
            None,
            [
                "http://192.168.0.1/",
                "http://192.168.0.1",
                "http:",
                "",
                "",
                "192.168.0.1",
                "192.168.0.1",
                "",
                "/",
                "",
                "",
            ],
        ),
        (
            "https://fa\u{df}.ExAmPlE/",
            None,
            [
                "https://xn--fa-hia.example/",
                "https://xn--fa-hia.example",
                "https:",
                "",
                "",
                "xn--fa-hia.example",
                "xn--fa-hia.example",
                "",
                "/",
                "",
                "",
            ],
        ),
        ("sc://\u{f1}", None, ["sc://%C3%B1", "null", "sc:", "", "", "%C3%B1", "%C3%B1", "", "", "", ""]),
        (
            "https://example.com:443/a b?c d#e f",
            None,
            [
                "https://example.com/a%20b?c%20d#e%20f",
                "https://example.com",
                "https:",
                "",
                "",
                "example.com",
                "example.com",
                "",
                "/a%20b",
                "?c%20d",
                "#e%20f",
            ],
        ),
        ("file:///C:/a/b", None, ["file:///C:/a/b", "null", "file:", "", "", "", "", "", "/C:/a/b", "", ""]),
        (
            "?x",
            Some("http://example.org/foo/bar?y#z"),
            [
                "http://example.org/foo/bar?x",
                "http://example.org",
                "http:",
                "",
                "",
                "example.org",
                "example.org",
                "",
                "/foo/bar",
                "?x",
                "",
            ],
        ),
    ];
    for (input, base, want) in cases {
        let p = match base {
            Some(b) => json!({ "input": input, "base": b }),
            None => json!({ "input": input }),
        };
        assert_eq!(h.invoke_ok("parse", p), json!(want), "{input:?} against {base:?}");
    }
    for (input, base) in [
        ("http://user@/www.example.com", None),
        ("http://[1:2:3:4:5:6:7:8:9]", None),
        ("http://a b/", None),
        ("//x", None),
        ("test", Some("about:blank")),
        ("http://example.com:65536", None),
        ("", None),
    ] {
        let p = match base {
            Some(b) => json!({ "input": input, "base": b }),
            None => json!({ "input": input }),
        };
        assert_eq!(h.invoke_ok("parse", p), json!("TypeError"), "{input:?} must fail");
    }
    assert_eq!(h.invoke_ok("statics", json!({})), json!([true, false, true, null, "https://h/p"]));
    assert_eq!(
        h.invoke_ok("misc", json!({})),
        json!([
            "https://example.com/p?q=1",
            "{\"u\":\"https://example.com/p?q=1\"}",
            true,
            "[object URL]",
            "TypeError"
        ])
    );
    h.shutdown();
}

#[test]
fn url_setters_match_whatwg() {
    let mut h = harness(
        r#"
        t.set = ({ href, name, value }) => { const u = new URL(href); u[name] = value; return u.href; };
        t.badHref = () => { const u = new URL("https://a/"); try { u.href = "nope"; return "no"; } catch (e) { return [e.name, u.href]; } };
        t.origin = () => { const u = new URL("https://a/"); try { u.origin = "https://b"; } catch (e) { return e.name; } return u.href; };
        "#,
    );
    // From WPT url/resources/setters_tests.json.
    let cases = [
        ("a://example.net", "protocol", "b", "b://example.net"),
        ("http://example.net", "protocol", "b", "http://example.net/"),
        ("https://example.net:1234", "protocol", "file", "https://example.net:1234/"),
        ("http://example.net:8080", "protocol", "https:", "https://example.net:8080/"),
        ("http://example.net", "username", "me", "http://me@example.net/"),
        ("http://example.net", "password", "secret", "http://:secret@example.net/"),
        ("http://example.net", "host", "example.com:8080", "http://example.com:8080/"),
        ("http://example.net/path", "hostname", "example.com:8080", "http://example.net/path"),
        ("http://example.net:8080", "port", "80", "http://example.net/"),
        ("http://example.net:8080/path", "port", "8080stuff2", "http://example.net:8080/path"),
        (
            "http://example.net/home?lang=fr#nav",
            "pathname",
            "\\a\\%2E\\b\\%2e.\\c",
            "http://example.net/a/c?lang=fr#nav",
        ),
        ("https://example.net#nav", "search", "lang=fr", "https://example.net/?lang=fr#nav"),
        ("https://example.net?lang=en-US#nav", "search", "", "https://example.net/#nav"),
        ("https://example.net", "hash", "#main", "https://example.net/#main"),
        ("https://example.net#nav", "hash", "", "https://example.net/"),
    ];
    for (href, name, value, want) in cases {
        assert_eq!(
            h.invoke_ok("set", json!({ "href": href, "name": name, "value": value })),
            json!(want),
            "{href} .{name} = {value:?}"
        );
    }
    assert_eq!(h.invoke_ok("badHref", json!({})), json!(["TypeError", "https://a/"]));
    // `origin` is read-only: assignment throws in strict mode (main.js is a module).
    assert_eq!(h.invoke_ok("origin", json!({})), json!("TypeError"));
    h.shutdown();
}

/// Every WPT `urltestdata.json` and `setters_tests.json` case (tests/fixtures/wpt/url-cases.json)
/// through the JavaScript `URL` class.
#[test]
fn url_passes_the_wpt_data() {
    let path = fixtures_dir().join("wpt").join("url-cases.json");
    let cases: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let mut h = harness(
        r#"
        const KEYS = ["href", "origin", "protocol", "username", "password", "host", "hostname", "port", "pathname", "search", "hash"];
        t.parse = ({ cases }) => {
          const bad = [];
          for (const [input, base, expect] of cases) {
            let u = null, err = null;
            try { u = base === null ? new URL(input) : new URL(input, base); } catch (e) { err = e; }
            const can = base === null ? URL.canParse(input) : URL.canParse(input, base);
            if (expect === null) {
              if (u !== null || !(err instanceof TypeError) || can) bad.push([input, base, "should fail", u && u.href]);
              continue;
            }
            if (u === null || !can) { bad.push([input, base, "threw", String(err)]); continue; }
            for (const k of KEYS) if (k in expect && u[k] !== expect[k]) bad.push([input, base, k, u[k], expect[k]]);
            if (u.searchParams.toString() !== new URLSearchParams(u.search).toString()) bad.push([input, base, "searchParams"]);
          }
          return bad;
        };
        t.set = ({ cases }) => {
          const bad = [];
          for (const [kind, href, value, expect] of cases) {
            const u = new URL(href);
            try { u[kind] = value; } catch (e) { if (kind !== "href") bad.push([kind, href, value, "threw", String(e)]); }
            for (const k of Object.keys(expect)) if (u[k] !== expect[k]) bad.push([kind, href, value, k, u[k], expect[k]]);
          }
          return bad;
        };
        "#,
    );
    let parse = cases["parse"].as_array().unwrap();
    let setters = cases["setters"].as_array().unwrap();
    assert!(parse.len() > 800 && setters.len() > 250, "{} parse, {} setter cases", parse.len(), setters.len());
    assert_eq!(h.invoke_ok("parse", json!({ "cases": parse })), json!([]));
    assert_eq!(h.invoke_ok("set", json!({ "cases": setters })), json!([]));
    h.shutdown();
}

#[test]
fn url_search_params_match_whatwg() {
    let mut h = harness(
        r#"
        t.go = () => {
          const out = {};
          const p = new URLSearchParams("?a=1&b=2&a=3&c=%20d+e&&=x&f");
          out.parsed = [...p];
          out.get = [p.get("a"), p.get("missing"), p.getAll("a"), p.has("b"), p.has("a", "3"), p.has("a", "9"), p.size];
          p.append("a b", "c&d=é");
          p.set("a", "only");
          p.delete("b");
          p.delete("c", "nope");
          out.afterEdit = p.toString();
          p.sort();
          out.sorted = [...p.keys()];
          out.fromRecord = new URLSearchParams({ x: "1", y: 2 }).toString();
          out.fromPairs = new URLSearchParams([["k", "v"], ["k", "w"]]).toString();
          out.copy = new URLSearchParams(new URLSearchParams("q=1")).toString();
          out.badPair = (() => { try { new URLSearchParams([["only-one"]]); } catch (e) { return e.name; } })();
          out.forEach = (() => { const r = []; new URLSearchParams("a=1&b=2").forEach((v, k, self) => r.push(k + v + (self instanceof URLSearchParams))); return r; })();
          out.special = new URLSearchParams([["~*-._!'()", "\u00a0+/?"]]).toString();
          // Linked to a URL: edits update the URL, and the URL's search updates the params.
          const u = new URL("https://example.com/p?x=1#h");
          u.searchParams.append("y", "2 3");
          out.linked1 = u.href;
          u.search = "?z=9";
          out.linked2 = [u.searchParams.get("z"), u.searchParams.has("x")];
          u.searchParams.delete("z");
          out.linked3 = u.href;
          u.href = "https://other.example/?k=v";
          out.linked4 = u.searchParams.get("k");
          out.sameObject = u.searchParams === u.searchParams;
          return out;
        };
        "#,
    );
    let v = h.invoke_ok("go", json!({}));
    assert_eq!(v["parsed"], json!([["a", "1"], ["b", "2"], ["a", "3"], ["c", " d e"], ["", "x"], ["f", ""]]));
    assert_eq!(v["get"], json!(["1", null, ["1", "3"], true, true, false, 6]));
    assert_eq!(v["afterEdit"], json!("a=only&c=+d+e&=x&f=&a+b=c%26d%3D%C3%A9"));
    assert_eq!(v["sorted"], json!(["", "a", "a b", "c", "f"]));
    assert_eq!(v["fromRecord"], json!("x=1&y=2"));
    assert_eq!(v["fromPairs"], json!("k=v&k=w"));
    assert_eq!(v["copy"], json!("q=1"));
    assert_eq!(v["badPair"], json!("TypeError"));
    assert_eq!(v["forEach"], json!(["a1true", "b2true"]));
    assert_eq!(v["special"], json!("%7E*-._%21%27%28%29=%C2%A0%2B%2F%3F"));
    assert_eq!(v["linked1"], json!("https://example.com/p?x=1&y=2+3#h"));
    assert_eq!(v["linked2"], json!(["9", false]));
    assert_eq!(v["linked3"], json!("https://example.com/p#h"));
    assert_eq!(v["linked4"], json!("v"));
    assert_eq!(v["sameObject"], json!(true));
    h.shutdown();
}
