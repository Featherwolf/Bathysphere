// SPDX-License-Identifier: GPL-2.0-or-later
//! `steam.texts.get` (SPEC §5.3): Steam's own UI texts, from its files
//! `steamui/localization/steamui_<language>-json.js`, in Steam's language, English where it has none.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

const MAX_FILE: u64 = 8 * 1024 * 1024;

/// One language's texts: the `JSON.parse('…')` string of Steam's file, read as a JSON object of strings.
pub fn read(dir: &Path, language: &str) -> Option<HashMap<String, String>> {
    let bytes = crate::util::fs::read_limited(&dir.join(format!("steamui_{language}-json.js")), MAX_FILE).ok()?;
    let s = std::str::from_utf8(&bytes).ok()?;
    let body = &s[s.find("JSON.parse('")? + 12..s.rfind("')")?];
    serde_json::from_str(&unescape(body)?).ok()
}

/// A JavaScript single-quoted string's text (here, JSON).
fn unescape(s: &str) -> Option<String> {
    let mut units: Vec<u16> = Vec::with_capacity(s.len());
    let mut it = s.chars();
    let hex = |it: &mut std::str::Chars, n| u16::from_str_radix(&it.by_ref().take(n).collect::<String>(), 16).ok();
    while let Some(c) = it.next() {
        let c = match c {
            '\\' => match it.next()? {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                'b' => '\u{8}',
                'f' => '\u{c}',
                'v' => '\u{b}',
                '0' => '\0',
                'x' => {
                    units.push(hex(&mut it, 2)?);
                    continue;
                }
                'u' => {
                    units.push(hex(&mut it, 4)?);
                    continue;
                }
                c => c,
            },
            c => c,
        };
        units.extend(c.encode_utf16(&mut [0; 2]).iter());
    }
    String::from_utf16(&units).ok()
}

/// The texts of `keys` that `lang` (then English) has.
pub fn pick(
    keys: &[String],
    lang: &HashMap<String, String>,
    english: &HashMap<String, String>,
) -> BTreeMap<String, String> {
    keys.iter().filter_map(|k| Some((k.clone(), lang.get(k).or_else(|| english.get(k))?.clone()))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steams_file_is_read_with_its_escapes_and_english_fills_in() {
        let d = tempfile::tempdir().unwrap();
        let file = |lang: &str, json: &str| {
            let body = format!(
                r#"(self.webpackChunksteamui=self.webpackChunksteamui||[]).push([[1],{{1:e=>{{e.exports=JSON.parse('{json}')}}}}]);"#
            );
            std::fs::write(d.path().join(format!("steamui_{lang}-json.js")), body).unwrap();
        };
        // as Steam writes them: JSON escapes doubled, a quote and non-ASCII escaped for JavaScript
        file("english", r#"{"A":"Devices","B":"It\'s \\"on\\"\\n","C":"\u00e9t\xe9","D":"\ud83d\ude00"}"#);
        file("german", r#"{"A":"Geräte"}"#);
        let (en, de) = (read(d.path(), "english").unwrap(), read(d.path(), "german").unwrap());
        assert_eq!(en["B"], "It's \"on\"\n");
        assert_eq!(en["C"], "été");
        assert_eq!(en["D"], "😀");
        let keys = ["A", "C", "Z"].map(String::from);
        assert_eq!(pick(&keys, &de, &en), BTreeMap::from([("A".into(), "Geräte".into()), ("C".into(), "été".into())]));
        assert!(read(d.path(), "french").is_none());
    }
}
