// SPDX-License-Identifier: MIT
//! Rust side of the `URL` and `URLSearchParams` globals: parsing and the WHATWG setters come from
//! the `url` crate (which implements the WHATWG URL Standard, including the `quirks` module
//! that mirrors the JavaScript API); the JavaScript classes in `prelude.js` hold the state.
//!
//! Memory: the `url` crate allocates infallibly. The natives copy their inputs fallibly, check
//! [`ensure_url_headroom`] before calling into it, hand the components to QuickJS borrowed (only
//! `origin` is a new string) and build serializations in buffers reserved up front, so a URL too
//! big for the memory left ends in the runtime's out-of-memory exit rather than an abort.

use std::borrow::Cow;

use url::{quirks, Url};

use crate::alloc::{ensure_headroom, try_string, OutOfMemory};

/// Free memory checked per input byte before the `url` crate runs: percent-encoding writes at
/// most three bytes per input byte, so this covers the longest serialization it can build.
pub const URL_HEADROOM_PER_BYTE: usize = 3;
/// Free memory checked on top, for the crate's small fixed allocations.
pub const URL_HEADROOM_SLACK: usize = 64 * 1024;

/// [`ensure_headroom`] for `url` crate work over `input_bytes` bytes of input.
pub fn ensure_url_headroom(input_bytes: usize) -> Result<(), OutOfMemory> {
    ensure_headroom(input_bytes.saturating_mul(URL_HEADROOM_PER_BYTE).saturating_add(URL_HEADROOM_SLACK))
}

/// Components handed to JavaScript, in this order.
pub const COMPONENTS: [&str; 11] =
    ["href", "origin", "protocol", "username", "password", "host", "hostname", "port", "pathname", "search", "hash"];

/// The components of a parsed URL, in [`COMPONENTS`] order, borrowed from it (`origin` is built).
pub fn components(url: &Url) -> [Cow<'_, str>; 11] {
    [
        Cow::Borrowed(quirks::href(url)),
        Cow::Owned(quirks::origin(url)),
        Cow::Borrowed(quirks::protocol(url)),
        Cow::Borrowed(quirks::username(url)),
        Cow::Borrowed(quirks::password(url)),
        Cow::Borrowed(quirks::host(url)),
        Cow::Borrowed(quirks::hostname(url)),
        Cow::Borrowed(quirks::port(url)),
        Cow::Borrowed(quirks::pathname(url)),
        Cow::Borrowed(quirks::search(url)),
        Cow::Borrowed(quirks::hash(url)),
    ]
}

/// `new URL(input, base)`; `None` is a parse failure (JavaScript throws `TypeError`).
pub fn parse(input: &str, base: Option<&str>) -> Option<Url> {
    match base {
        None => Url::parse(input).ok(),
        Some(base) => Url::parse(base).ok()?.join(input).ok(),
    }
}

/// Apply the setter `name` (one of [`COMPONENTS`] except `origin`) with `value` to the URL
/// `href` and return the URL afterwards. WHATWG setters other than `href` never fail: an
/// unusable value leaves the URL as it was (the `quirks` functions report that as `Err`, which is
/// ignored, exactly as the `url` crate's own WPT harness does). `Err` is an invalid `href`
/// value (JavaScript throws `TypeError`) or an unknown setter name.
pub fn set(href: &str, name: &str, value: &str) -> Result<Url, String> {
    let mut url = Url::parse(href).map_err(|e| format!("internal: stored href does not parse: {e}"))?;
    match name {
        "href" => quirks::set_href(&mut url, value).map_err(|e| format!("Invalid URL: {e}"))?,
        "protocol" => quirks::set_protocol(&mut url, value).unwrap_or(()),
        "username" => quirks::set_username(&mut url, value).unwrap_or(()),
        "password" => quirks::set_password(&mut url, value).unwrap_or(()),
        "host" => quirks::set_host(&mut url, value).unwrap_or(()),
        "hostname" => quirks::set_hostname(&mut url, value).unwrap_or(()),
        "port" => quirks::set_port(&mut url, value).unwrap_or(()),
        "pathname" => quirks::set_pathname(&mut url, value),
        "search" => quirks::set_search(&mut url, value),
        "hash" => quirks::set_hash(&mut url, value),
        other => return Err(format!("internal: unknown URL setter {other:?}")),
    }
    Ok(url)
}

/// `application/x-www-form-urlencoded` parsing (URLSearchParams constructor, `search` setter).
/// A name or value is copied only when it has escapes to decode (never longer than the input).
pub fn form_parse(input: &str) -> impl Iterator<Item = (Cow<'_, str>, Cow<'_, str>)> {
    let input = input.strip_prefix('?').unwrap_or(input);
    url::form_urlencoded::parse(input.as_bytes())
}

/// `application/x-www-form-urlencoded` serialization (URLSearchParams `toString`). Every byte
/// becomes at most three (`%XX`), plus `=` and `&` per pair: the result is built in a buffer of
/// that size, reserved fallibly, which the serializer never grows.
pub fn form_serialize<'a, I>(pairs: I) -> Result<String, OutOfMemory>
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
    I::IntoIter: Clone,
{
    let pairs = pairs.into_iter();
    let bound = pairs.clone().fold(0usize, |n, (k, v)| {
        n.saturating_add(k.len().saturating_add(v.len()).saturating_mul(3)).saturating_add(2)
    });
    let mut s = url::form_urlencoded::Serializer::new(try_string(bound)?);
    for (k, v) in pairs {
        s.append_pair(k, v);
    }
    Ok(s.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comp(input: &str, base: Option<&str>) -> Option<[String; 11]> {
        parse(input, base).map(|u| components(&u).map(Cow::into_owned))
    }

    /// A selection of cases from WPT `url/resources/urltestdata.json`.
    #[test]
    fn wpt_urltestdata_selection() {
        // (input, base, href, origin, protocol, host, pathname, search, hash)
        type Case<'a> = (&'a str, Option<&'a str>, &'a str, &'a str, &'a str, &'a str, &'a str, &'a str, &'a str);
        let cases: &[Case] = &[
            (
                "http://example\t.\norg",
                Some("http://example.org/foo/bar"),
                "http://example.org/",
                "http://example.org",
                "http:",
                "example.org",
                "/",
                "",
                "",
            ),
            (
                "http://user:pass@foo:21/bar;par?b#c",
                Some("http://example.org/foo/bar"),
                "http://user:pass@foo:21/bar;par?b#c",
                "http://foo:21",
                "http:",
                "foo:21",
                "/bar;par",
                "?b",
                "#c",
            ),
            ("https://test:@test", None, "https://test@test/", "https://test", "https:", "test", "/", "", ""),
            (
                "http://f:00000000000000/c",
                Some("http://example.org/foo/bar"),
                "http://f:0/c",
                "http://f:0",
                "http:",
                "f:0",
                "/c",
                "",
                "",
            ),
            (
                "  :foo.com   \n",
                Some("http://example.org/foo/bar"),
                "http://example.org/foo/:foo.com",
                "http://example.org",
                "http:",
                "example.org",
                "/foo/:foo.com",
                "",
                "",
            ),
            (
                "/a/b/c",
                Some("http://example.org/foo/bar"),
                "http://example.org/a/b/c",
                "http://example.org",
                "http:",
                "example.org",
                "/a/b/c",
                "",
                "",
            ),
            (
                "../i",
                Some("http://example.org/foo/bar"),
                "http://example.org/i",
                "http://example.org",
                "http:",
                "example.org",
                "/i",
                "",
                "",
            ),
            (
                "http://[1:0::]",
                Some("http://example.net/"),
                "http://[1::]/",
                "http://[1::]",
                "http:",
                "[1::]",
                "/",
                "",
                "",
            ),
            (
                "http://example.com/foo/%2e%2",
                None,
                "http://example.com/foo/%2e%2",
                "http://example.com",
                "http:",
                "example.com",
                "/foo/%2e%2",
                "",
                "",
            ),
            (
                "http://example.com/foo/%2e./%2e%2e/.%2e/%2e.bar",
                None,
                "http://example.com/%2e.bar",
                "http://example.com",
                "http:",
                "example.com",
                "/%2e.bar",
                "",
                "",
            ),
            (
                "http://www.google.com/foo?bar=baz# »",
                None,
                "http://www.google.com/foo?bar=baz#%20%C2%BB",
                "http://www.google.com",
                "http:",
                "www.google.com",
                "/foo",
                "?bar=baz",
                "#%20%C2%BB",
            ),
            (
                "http://GOOgoo.com",
                Some("http://other.com/"),
                "http://googoo.com/",
                "http://googoo.com",
                "http:",
                "googoo.com",
                "/",
                "",
                "",
            ),
            (
                "http://www/foo%2Ehtml",
                None,
                "http://www/foo%2Ehtml",
                "http://www",
                "http:",
                "www",
                "/foo%2Ehtml",
                "",
                "",
            ),
            (
                "http://192.0x00A80001",
                None,
                "http://192.168.0.1/",
                "http://192.168.0.1",
                "http:",
                "192.168.0.1",
                "/",
                "",
                "",
            ),
            (
                "https://faß.ExAmPlE/",
                None,
                "https://xn--fa-hia.example/",
                "https://xn--fa-hia.example",
                "https:",
                "xn--fa-hia.example",
                "/",
                "",
                "",
            ),
            ("sc://ñ", None, "sc://%C3%B1", "null", "sc:", "%C3%B1", "", "", ""),
            (
                "data:text/html,test#test",
                Some("http://example.org/foo/bar"),
                "data:text/html,test#test",
                "null",
                "data:",
                "",
                "text/html,test",
                "",
                "#test",
            ),
            ("file:///C:/a/b", None, "file:///C:/a/b", "null", "file:", "", "/C:/a/b", "", ""),
            (
                "blob:https://example.com:443/",
                None,
                "blob:https://example.com:443/",
                "https://example.com",
                "blob:",
                "",
                "https://example.com:443/",
                "",
                "",
            ),
            (
                "https://example.com:443/",
                None,
                "https://example.com/",
                "https://example.com",
                "https:",
                "example.com",
                "/",
                "",
                "",
            ),
            ("http://a:b@c\\", None, "http://a:b@c/", "http://c", "http:", "c", "/", "", ""),
            (
                "?x",
                Some("http://example.org/foo/bar?y#z"),
                "http://example.org/foo/bar?x",
                "http://example.org",
                "http:",
                "example.org",
                "/foo/bar",
                "?x",
                "",
            ),
            (
                "#x",
                Some("http://example.org/foo/bar?y#z"),
                "http://example.org/foo/bar?y#x",
                "http://example.org",
                "http:",
                "example.org",
                "/foo/bar",
                "?y",
                "#x",
            ),
        ];
        for &(input, base, href, origin, protocol, host, pathname, search, hash) in cases {
            let c = comp(input, base).unwrap_or_else(|| panic!("{input:?} should parse"));
            assert_eq!(
                [&c[0], &c[1], &c[2], &c[5], &c[8], &c[9], &c[10]],
                [href, origin, protocol, host, pathname, search, hash],
                "{input:?} against {base:?}"
            );
        }
        // Failures from the same file.
        for (input, base) in [
            ("http://user@/www.example.com", None),
            ("http:/:@/www.example.com", None),
            ("http://[1:2:3:4:5:6:7:8:9]", None),
            ("http://a b/", None),
            ("https://x x:12", None),
            ("http://example.com:65536", None),
            ("//x", None),
            ("test", Some("about:blank")),
            ("http://[www.google.com]/", None),
            ("http://0x100000000", None),
            ("non-special://[:80/", None),
            ("", None),
        ] {
            assert!(comp(input, base).is_none(), "{input:?} against {base:?} must fail");
        }
    }

    /// Cases from WPT `url/resources/setters_tests.json`.
    #[test]
    fn wpt_setters_selection() {
        let check = |href: &str, name: &str, value: &str, want: &str| {
            let got = set(href, name, value).unwrap().to_string();
            assert_eq!(got, want, "{href} .{name} = {value:?}");
        };
        check("a://example.net", "protocol", "b", "b://example.net");
        // Special to non-special is refused (unchanged).
        check("http://example.net", "protocol", "b", "http://example.net/");
        check("https://example.net:1234", "protocol", "file", "https://example.net:1234/");
        check("http://example.net:8080", "protocol", "https", "https://example.net:8080/");
        // The port becomes the new scheme's default and is dropped.
        check("http://example.net:443", "protocol", "https", "https://example.net/");
        check("http://example.net", "username", "me", "http://me@example.net/");
        check("http://:secret@example.net", "username", "me", "http://me:secret@example.net/");
        check("http://example.net", "password", "secret", "http://:secret@example.net/");
        check("http://example.net", "host", "example.com:8080", "http://example.com:8080/");
        check("http://example.net:8080", "host", "example.com:", "http://example.com:8080/");
        check("http://example.net/path", "host", "example.com/stuff", "http://example.com/path");
        // A ":" invalidates the whole hostname value.
        check("http://example.net/path", "hostname", "example.com:8080", "http://example.net/path");
        check("http://example.net:8080", "port", "80", "http://example.net/");
        check("http://example.net:8080", "port", "", "http://example.net/");
        check("http://example.net:8080/path", "port", "8080stuff2", "http://example.net:8080/path");
        check("http://example.net/path", "port", "65536", "http://example.net/path");
        check(
            "http://example.net/home?lang=fr#nav",
            "pathname",
            "\\a\\%2E\\b\\%2e.\\c",
            "http://example.net/a/c?lang=fr#nav",
        );
        check("http://example.net/home?lang=fr#nav", "pathname", "", "http://example.net/?lang=fr#nav");
        check("https://example.net#nav", "search", "lang=fr", "https://example.net/?lang=fr#nav");
        check("https://example.net?lang=en-US#nav", "search", "", "https://example.net/#nav");
        check("https://example.net?lang=en-US#nav", "search", "?", "https://example.net/?#nav");
        check("https://example.net", "hash", "main", "https://example.net/#main");
        check("https://example.net#nav", "hash", "", "https://example.net/");
        check("http://example.net", "hash", "a\u{0}b", "http://example.net/#a%00b");
        assert!(set("http://example.net", "href", "not a url").is_err());
        check("http://example.net", "href", "https://other.example/x", "https://other.example/x");
        assert!(set("http://example.net", "origin", "x").is_err());
    }

    #[test]
    fn form_urlencoded() {
        let form_parse = |s: &str| form_parse(s).map(|(k, v)| (k.into_owned(), v.into_owned())).collect::<Vec<_>>();
        assert_eq!(
            form_parse("?a=b&c=d%20e&&f&=g&h=i+j&%zz=1"),
            vec![
                ("a".into(), "b".into()),
                ("c".into(), "d e".into()),
                ("f".into(), String::new()),
                (String::new(), "g".into()),
                ("h".into(), "i j".into()),
                ("%zz".into(), "1".into())
            ]
        );
        assert_eq!(
            form_serialize([("a b", "c&d"), ("é", "=+"), ("~*-._", "!")]).unwrap(),
            "a+b=c%26d&%C3%A9=%3D%2B&%7E*-._=%21"
        );
        // The reservation is an upper bound the serializer stays within.
        let worst = form_serialize([("\u{1}é", "&=")]).unwrap();
        assert_eq!(worst, "%01%C3%A9=%26%3D");
        assert!(worst.capacity() >= worst.len() && worst.capacity() == 3 * 5 + 2);
        assert_eq!(form_serialize([]).unwrap(), "");
        assert_eq!(
            form_parse("x=%F0%9F%98%80&y=%FF"),
            vec![("x".into(), "😀".into()), ("y".into(), "\u{FFFD}".into())]
        );
    }
}
