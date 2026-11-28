// SPDX-License-Identifier: MIT
//! Strict decoding helpers (SPEC Conventions: objects are strict; `null` never stands in for an
//! absent field).
//!
//! * `object_only!` (crate-internal): serde's derives accept a JSON *array* wherever a struct is expected
//!   (fields by position), so `["timer.clear", 3]` could decode as a struct. Types listed here
//!   deserialize only from JSON objects.
//! * `params_object` (crate-internal): params are an object; absent means `{}`, but `null`, arrays and scalars
//!   are refused.
//! * [`check_nulls`]: `null` is refused everywhere except where a shape writes `null` or `|null`
//!   ([`NullRule`]), and inside UI trees, which the UI validator checks (`progress.value`).
//! * [`safe_int`]: integers in `0..=2^53−1` (message ids, `inst`, handler numbers) so that
//!   JavaScript numbers hold them exactly.

use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

/// Largest integer JavaScript numbers hold exactly (`Number.MAX_SAFE_INTEGER`).
pub const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// Implement `Serialize`/`Deserialize` for `#[serde(remote = "Self")]` types so that they
/// deserialize only from JSON objects. The derived decoder reads the object's members directly
/// (no `Map` in between), so it still refuses a member named twice.
macro_rules! object_only {
    ($($t:ty),* $(,)?) => {$(
        impl ::serde::Serialize for $t {
            fn serialize<S: ::serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                <$t>::serialize(self, s)
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $t {
            fn deserialize<D: ::serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct Object;
                impl<'de> ::serde::de::Visitor<'de> for Object {
                    type Value = $t;
                    fn expecting(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                        f.write_str("a JSON object")
                    }
                    fn visit_map<A: ::serde::de::MapAccess<'de>>(self, map: A) -> Result<$t, A::Error> {
                        <$t>::deserialize(::serde::de::value::MapAccessDeserializer::new(map))
                    }
                }
                d.deserialize_map(Object)
            }
        }
    )*};
}
pub(crate) use object_only;

/// Decode a `T` from a JSON object only (serde's derives also take an array, fields by
/// position). `T`'s derived decoder reads the members directly, so `deny_unknown_fields` and its
/// refusal of a member named twice still apply; going through a `serde_json::Map` first would keep
/// the last copy silently.
pub(crate) fn deserialize_object<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    struct Object<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Object<T> {
        type Value = T;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a JSON object")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(serde::de::value::MapAccessDeserializer::new(map))
        }
    }
    d.deserialize_map(Object(std::marker::PhantomData))
}

/// Params of a call/op/invoke: an object. An absent `p` is decoded as `{}` by the envelope; a
/// `p` that is `null`, an array or a scalar is refused (`EINVAL`).
pub(crate) fn params_object(p: &Value) -> Result<&Map<String, Value>, &'static str> {
    match p {
        Value::Object(m) => Ok(m),
        _ => Err("params must be a JSON object"),
    }
}

/// Where `null` is allowed inside a params or result value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NullRule {
    /// At this member and anywhere below it (any JSON: `storage.set` `value`, `steam.call` results).
    Below(&'static str),
    /// As the direct values of this object member (`steam.apps.launchOptions.set` `vars`).
    Children(&'static str),
    /// The whole value may be `null` (results such as `value|null`), nothing inside it.
    Root,
    /// Any object member with this name, at any depth (`launchOptions` of every ConsentRequest).
    Field(&'static str),
    /// At this member and anywhere below it, because the member is a UI tree (§6): the tree
    /// validator decides where `null` may stand (only `progress.value`), so the envelope check
    /// leaves the subtree to it (`ui.modal.open` `tree`, the `surface.open` result, the
    /// `surface.tree` and `modal.open` pushes).
    Tree(&'static str),
    /// Anywhere (any JSON).
    Anywhere,
}

/// Find a `null` that no rule allows; returns its JSON pointer.
pub fn check_nulls(v: &Value, rules: &[NullRule]) -> Result<(), String> {
    fn walk(v: &Value, ptr: &mut String, rules: &[NullRule]) -> Result<(), String> {
        match v {
            Value::Null => {
                let ok = rules.iter().any(|r| match r {
                    NullRule::Anywhere => true,
                    NullRule::Root => ptr.is_empty(),
                    NullRule::Field(f) => ptr.rsplit('/').next().is_some_and(|last| !ptr.is_empty() && last == escape(f)),
                    NullRule::Below(p) | NullRule::Tree(p) => ptr == p || ptr.starts_with(&format!("{p}/")),
                    NullRule::Children(p) => ptr.strip_prefix(p).and_then(|r| r.strip_prefix('/')).is_some_and(|r| !r.contains('/')),
                });
                if ok {
                    Ok(())
                } else {
                    Err(if ptr.is_empty() {
                        "null is not allowed here".into()
                    } else {
                        format!("`{ptr}` must not be null (omit the field instead)")
                    })
                }
            }
            Value::Array(a) => {
                for (i, x) in a.iter().enumerate() {
                    let len = ptr.len();
                    ptr.push('/');
                    ptr.push_str(&i.to_string());
                    walk(x, ptr, rules)?;
                    ptr.truncate(len);
                }
                Ok(())
            }
            Value::Object(m) => {
                for (k, x) in m {
                    let len = ptr.len();
                    ptr.push('/');
                    ptr.push_str(&escape(k));
                    walk(x, ptr, rules)?;
                    ptr.truncate(len);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
    if rules.contains(&NullRule::Anywhere) {
        return Ok(());
    }
    walk(v, &mut String::new(), rules)
}

/// Byte length of `v` as compact JSON, written the way JavaScript's `JSON.stringify` writes it,
/// which is what plugin runtimes send (UI trees, §6.3 "serialized tree (compact JSON)").
///
/// Strings are escaped as serde_json and `JSON.stringify` both escape well-formed strings (`"`,
/// `\`, the short escapes `\b \f \n \r \t`, `\u00XX` for other C0 controls, everything else raw).
/// Numbers are measured as ECMAScript `Number::toString` writes them. serde_json writes a parsed
/// float differently (`1e21` for `1e+21`, `1e-6` for `0.000001`, `1.8446744073709552e19` for
/// `18446744073709552000`), so measuring serde_json's re-serialisation would refuse a tree the
/// plugin's own `JSON.stringify` measured as within the limit, or accept one above it.
pub fn js_json_len(v: &Value) -> usize {
    match v {
        Value::Null => 4,
        Value::Bool(true) => 4,
        Value::Bool(false) => 5,
        Value::Number(n) => match (n.as_u64(), n.as_i64()) {
            (Some(u), _) => decimal_len(u),
            (None, Some(i)) => 1 + decimal_len(i.unsigned_abs()),
            _ => n.as_f64().map_or(4, js_number_len),
        },
        Value::String(s) => js_string_len(s),
        Value::Array(a) => 2 + a.iter().map(js_json_len).sum::<usize>() + a.len().saturating_sub(1),
        Value::Object(m) => 2 + m.iter().map(|(k, x)| js_string_len(k) + 1 + js_json_len(x)).sum::<usize>() + m.len().saturating_sub(1),
    }
}

fn decimal_len(mut n: u64) -> usize {
    let mut len = 1;
    while n >= 10 {
        n /= 10;
        len += 1;
    }
    len
}

/// `JSON.stringify(s)` in UTF-8 bytes, quotes included.
fn js_string_len(s: &str) -> usize {
    2 + s
        .bytes()
        .map(|b| match b {
            b'"' | b'\\' | 0x08 | 0x0c | b'\n' | b'\r' | b'\t' => 2,
            0..=0x1f => 6,
            _ => 1,
        })
        .sum::<usize>()
}

/// Length of ECMAScript `Number::toString(x)` (ECMA-262 Number::toString, radix 10) for a finite
/// `x`: the shortest round-trip digits (`{:e}` gives them), placed by the exponent rules; `-0`
/// is `0`.
fn js_number_len(x: f64) -> usize {
    if x == 0.0 {
        return 1;
    }
    if !x.is_finite() {
        // JSON.stringify writes NaN and the infinities as null; a parsed Value never holds them.
        return 4;
    }
    let sign = usize::from(x < 0.0);
    let e = format!("{:e}", x.abs());
    let (mantissa, exp) = e.split_once('e').unwrap_or((&e, "0"));
    // k digits, and |x| = digits × 10^(n − k).
    let k = (mantissa.len() - usize::from(mantissa.contains('.'))) as i64;
    let n = exp.parse::<i64>().unwrap_or(0) + 1;
    let body = if k <= n && n <= 21 {
        n
    } else if 0 < n && n <= 21 {
        k + 1
    } else if -6 < n && n <= 0 {
        2 - n + k
    } else {
        // d[.ddd]e±x
        let exp_len = 2 + decimal_len((n - 1).unsigned_abs()) as i64;
        if k == 1 {
            1 + exp_len
        } else {
            k + 1 + exp_len
        }
    };
    sign + body as usize
}

/// A member name repeated in one object ([`find_duplicate_key`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateKey {
    /// RFC 6901 pointer of the repeated member (`/contributes/panels/0/id`).
    pub pointer: String,
    /// The same location as segments.
    pub segments: Vec<crate::manifest::PathSeg>,
}

/// The first object member name that appears twice in the same object of JSON `text`.
/// `Ok(None)` when every object's names are unique; `Err` when `text` is not JSON.
///
/// serde_json (like `JSON.parse`) keeps the last of repeated names wherever it decodes into a map
/// or a `Value`, so a strict file (manifest.json, catalog.json, revocations.json, submissions; SPEC
/// Conventions) is checked with this first ([`crate::manifest::Manifest::parse`],
/// [`crate::store::Catalog::parse`], [`crate::store::Revocations::parse`]): readers that kept
/// different copies would see different documents. (serde's derived struct decoders refuse a
/// repeated field of their own; this also covers maps, `Value`s and unknown members.)
pub fn find_duplicate_key(text: &str) -> Result<Option<DuplicateKey>, serde_json::Error> {
    use crate::manifest::PathSeg;
    use serde::de::{DeserializeSeed, MapAccess, SeqAccess, Visitor};
    use std::cell::RefCell;

    struct Scan<'a> {
        path: Vec<PathSeg>,
        found: &'a RefCell<Option<Vec<PathSeg>>>,
    }

    impl Scan<'_> {
        fn child(&self, seg: PathSeg) -> Scan<'_> {
            let mut path = self.path.clone();
            path.push(seg);
            Scan { path, found: self.found }
        }
    }

    impl<'de> DeserializeSeed<'de> for Scan<'_> {
        type Value = ();
        fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
            d.deserialize_any(self)
        }
    }

    impl<'de> Visitor<'de> for Scan<'_> {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("JSON")
        }
        fn visit_bool<E>(self, _: bool) -> Result<(), E> {
            Ok(())
        }
        fn visit_i64<E>(self, _: i64) -> Result<(), E> {
            Ok(())
        }
        fn visit_u64<E>(self, _: u64) -> Result<(), E> {
            Ok(())
        }
        fn visit_f64<E>(self, _: f64) -> Result<(), E> {
            Ok(())
        }
        fn visit_str<E>(self, _: &str) -> Result<(), E> {
            Ok(())
        }
        fn visit_unit<E>(self) -> Result<(), E> {
            Ok(())
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
            let mut i = 0usize;
            while seq.next_element_seed(self.child(PathSeg::Index(i)))?.is_some() {
                i += 1;
            }
            Ok(())
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            let mut seen = std::collections::HashSet::new();
            while let Some(k) = map.next_key::<String>()? {
                let child = self.child(PathSeg::Key(k.clone()));
                if !seen.insert(k) && self.found.borrow().is_none() {
                    *self.found.borrow_mut() = Some(child.path.clone());
                }
                map.next_value_seed(child)?;
            }
            Ok(())
        }
    }

    let found = RefCell::new(None);
    let mut de = serde_json::Deserializer::from_str(text);
    Scan { path: Vec::new(), found: &found }.deserialize(&mut de)?;
    de.end()?;
    Ok(found.into_inner().map(|segments| {
        let pointer = segments
            .iter()
            .map(|s| match s {
                PathSeg::Key(k) => format!("/{}", escape(k)),
                PathSeg::Index(i) => format!("/{i}"),
            })
            .collect();
        DuplicateKey { pointer, segments }
    }))
}

/// RFC 6901 escaping of one pointer segment.
pub(crate) fn escape(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

/// `deserialize_with` for integers in `0..=2^53−1`.
pub fn safe_int<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    let n = u64::deserialize(d)?;
    if n > MAX_SAFE_INTEGER {
        return Err(serde::de::Error::custom(format!("{n} is above 2^53 - 1")));
    }
    Ok(n)
}

/// `deserialize_with` for optional integers in `0..=2^53−1` (field absent → `None`; `null` is
/// refused).
pub fn opt_safe_int<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    safe_int(d).map(Some)
}

/// `deserialize_with` for optional fields that must not be `null`: deserializes `T` and wraps
/// it, so `null` fails unless `T` itself accepts it. Pair with `#[serde(default)]`.
pub fn some<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// `serialize_with` for `f64` fields: an integral value within the safe range is written as an
/// integer (`25`, not `25.0`), so a value a client sent as an integer round-trips unchanged.
pub fn ser_f64<S: serde::Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
    if v.fract() == 0.0 && v.abs() <= MAX_SAFE_INTEGER as f64 {
        s.serialize_i64(*v as i64)
    } else {
        s.serialize_f64(*v)
    }
}

/// [`ser_f64`] for optional fields (pair with `skip_serializing_if = "Option::is_none"`).
pub fn ser_opt_f64<S: serde::Serializer>(v: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
    match v {
        Some(x) => ser_f64(x, s),
        None => s.serialize_none(),
    }
}

/// `deserialize_with` for fields that are required but may be `null` (`dialog.answer.value`):
/// unlike a plain `Option`, a missing field is an error.
pub fn nullable<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    Option::<T>::deserialize(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn null_rules() {
        assert!(check_nulls(&json!({"a": 1, "b": [1, {"c": "x"}]}), &[]).is_ok());
        assert_eq!(check_nulls(&json!({"a": null}), &[]).unwrap_err(), "`/a` must not be null (omit the field instead)");
        assert!(check_nulls(&json!({"b": [1, null]}), &[]).unwrap_err().contains("/b/1"));
        assert!(check_nulls(&json!({"value": null}), &[NullRule::Below("/value")]).is_ok());
        assert!(check_nulls(&json!({"value": {"x": [null]}}), &[NullRule::Below("/value")]).is_ok());
        assert!(check_nulls(&json!({"key": null, "value": 1}), &[NullRule::Below("/value")]).is_err());
        assert!(check_nulls(&json!({"vars": {"A": null, "B": "1"}}), &[NullRule::Children("/vars")]).is_ok());
        assert!(check_nulls(&json!({"vars": null}), &[NullRule::Children("/vars")]).is_err());
        assert!(check_nulls(&json!({"vars": {"A": {"x": null}}}), &[NullRule::Children("/vars")]).is_err());
        assert!(check_nulls(&json!(null), &[NullRule::Root]).is_ok());
        assert!(check_nulls(&json!({"a": null}), &[NullRule::Root]).is_err());
        assert!(check_nulls(&json!([null, {"a": null}]), &[NullRule::Anywhere]).is_ok());
        assert!(check_nulls(&json!({"a~/b": null}), &[NullRule::Below("/a~0~1b")]).is_ok());
        assert!(check_nulls(&json!([{"x": null}, {"y": {"x": null}}]), &[NullRule::Field("x")]).is_ok());
        assert!(check_nulls(&json!([{"x": {"z": null}}]), &[NullRule::Field("x")]).is_err());
        // A tree member: anything below it is the UI validator's; nothing beside it.
        let tree = json!({"type": "panel", "children": [{"type": "progress", "value": null}]});
        assert!(check_nulls(&json!({"id": "main", "tree": tree}), &[NullRule::Tree("/tree")]).is_ok());
        assert!(check_nulls(&json!({"id": null, "tree": tree}), &[NullRule::Tree("/tree")]).is_err());
        assert!(check_nulls(&json!({"tree": tree}), &[]).is_err());
        assert!(check_nulls(&json!({"tree2": {"x": null}}), &[NullRule::Tree("/tree")]).is_err());
    }

    #[test]
    fn duplicate_keys() {
        assert_eq!(find_duplicate_key(r#"{"a": 1, "b": {"c": [1, {"d": 2}]}}"#).unwrap(), None);
        let ptr = |t: &str| find_duplicate_key(t).unwrap().map(|d| d.pointer);
        assert_eq!(ptr(r#"{"a": 1, "a": 2}"#).as_deref(), Some("/a"));
        assert_eq!(ptr(r#"{"x": [{"y": 1}, {"y": 1, "z": 0, "y": 2}]}"#).as_deref(), Some("/x/1/y"));
        assert_eq!(ptr(r#"{"0": {"1": 1, "1": 2}}"#).as_deref(), Some("/0/1"));
        assert_eq!(find_duplicate_key(r#"{"a/b": 1, "a/b": 1}"#).unwrap().map(|d| d.pointer).as_deref(), Some("/a~1b"));
        // Escapes that spell the same name are the same name.
        assert_eq!(ptr(r#"{"id": 1, "\u0069d": 2}"#).as_deref(), Some("/id"));
        // The same name in different objects is fine.
        assert_eq!(find_duplicate_key(r#"[{"a": 1}, {"a": 1}]"#).unwrap(), None);
        assert!(find_duplicate_key("{").is_err());
        assert!(find_duplicate_key("{} {}").is_err());
        assert_eq!(find_duplicate_key("3").unwrap(), None);
    }

    #[test]
    fn js_json_len_matches_json_stringify() {
        // (value, JSON.stringify(value).length) from Node 22.
        let numbers: &[(f64, usize)] = &[
            (0.0, 1),
            (-0.0, 1),
            (1.0, 1),
            (-1.0, 2),
            (1.5, 3),
            (-1.5, 4),
            (0.1, 3),
            (0.000001, 8),
            (1e-7, 4),
            (1.234e-7, 8),
            (123.456, 7),
            (1e21, 5),
            (1e20, 21),
            (18446744073709552000.0, 20),
            (9223372036854776000.0, 19),
            (-9223372036854776000.0, 20),
            (2e19, 20),
            (999999999999999900000.0, 21),
            (5e-324, 6),
            (f64::MAX, 23),
            (-f64::MAX, 24),
            (0.30000000000000004, 19),
            (1e300, 6),
            (1e-300, 6),
            (123456789012345680000.0, 21),
            (1.5e-10, 7),
            (12345678.9, 10),
        ];
        for &(x, len) in numbers {
            assert_eq!(js_number_len(x), len, "{x:e}");
            // The same number as serde_json parses it from serde_json's own text.
            let text = serde_json::to_string(&x).unwrap();
            let parsed: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(js_json_len(&parsed), len, "{text}");
        }
        // Integers that fit u64/i64 parse as integers and keep their digits.
        for (text, len) in [("100", 3), ("10000000000000000", 17), ("18446744073709551615", 20), ("-9223372036854775808", 20)] {
            assert_eq!(js_json_len(&serde_json::from_str(text).unwrap()), len, "{text}");
        }
        // Text above u64::MAX parses as a float and is measured as JavaScript wrote it.
        assert_eq!(js_json_len(&serde_json::from_str("18446744073709552000").unwrap()), 20);
        assert_eq!(js_json_len(&serde_json::from_str("1e+21").unwrap()), 5);
        // Strings and containers: what JSON.stringify writes (it leaves U+007F and U+2028 raw).
        let v = json!({"a\"b": ["x\u{1}\n\t\\", true, false, null, 1.5, "é😀\u{7f}\u{2028}"], "": {}});
        let js = "{\"a\\\"b\":[\"x\\u0001\\n\\t\\\\\",true,false,null,1.5,\"é😀\u{7f}\u{2028}\"],\"\":{}}";
        assert_eq!(js_json_len(&v), js.len());
        assert_eq!(js_json_len(&json!({"type": "panel", "children": []})), r#"{"type":"panel","children":[]}"#.len());
        assert_eq!(js_json_len(&json!([])), 2);
        assert_eq!(js_json_len(&json!({})), 2);
    }

    #[test]
    fn safe_ints() {
        #[derive(Deserialize, Debug)]
        struct X {
            #[serde(deserialize_with = "safe_int")]
            id: u64,
        }
        assert_eq!(serde_json::from_value::<X>(json!({"id": MAX_SAFE_INTEGER})).unwrap().id, MAX_SAFE_INTEGER);
        assert!(serde_json::from_value::<X>(json!({"id": MAX_SAFE_INTEGER + 1})).is_err());
        assert!(serde_json::from_value::<X>(json!({"id": -1})).is_err());
        assert!(serde_json::from_value::<X>(json!({"id": 1.5})).is_err());
        assert!(params_object(&json!(null)).is_err());
        assert!(params_object(&json!([])).is_err());
        assert!(params_object(&json!({})).is_ok());
    }
}
