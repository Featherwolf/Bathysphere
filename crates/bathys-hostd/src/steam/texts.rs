// SPDX-License-Identifier: GPL-2.0-or-later
//! `steam.texts.get` (SPEC §5.3): Steam's own UI texts, from its files
//! `steamui/localization/{shared,steamui}_<language>-json.js`, in Steam's language, English where it has none.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

const MAX_FILE: u64 = 8 * 1024 * 1024;

/// The files of a language, the later winning.
const FILES: [&str; 2] = ["shared", "steamui"];

type Texts = Arc<HashMap<String, String>>;
/// The last texts read, with the files and their times: every call of one language reads them only once.
static CACHE: Mutex<Option<(Stamp, Texts)>> = Mutex::new(None);
type Stamp = Vec<(PathBuf, Option<SystemTime>)>;

/// Steam's texts in `language`, English where it has none, from the cache while the files are unchanged.
pub fn texts(dir: &Path, language: &str) -> Texts {
    let paths: Vec<PathBuf> = ["english", language]
        .iter()
        .flat_map(|l| FILES.iter().map(move |f| dir.join(format!("{f}_{l}-json.js"))))
        .collect();
    let stamp: Vec<_> =
        paths.iter().map(|p| (p.clone(), std::fs::metadata(p).and_then(|m| m.modified()).ok())).collect();
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, t)) = cache.as_ref().filter(|(s, _)| *s == stamp) {
        return t.clone();
    }
    let t: Texts = Arc::new(paths.iter().filter_map(|p| read(p)).flatten().collect());
    *cache = Some((stamp, t.clone()));
    t
}

/// One file's texts: the `JSON.parse('…')` string of Steam's file, read as a JSON object of strings.
fn read(path: &Path) -> Option<HashMap<String, String>> {
    let bytes = crate::util::fs::read_limited(path, MAX_FILE).ok()?;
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

/// The texts of `keys` that Steam has.
pub fn pick(keys: &[String], texts: &HashMap<String, String>) -> BTreeMap<String, String> {
    keys.iter().filter_map(|k| Some((k.clone(), texts.get(k)?.clone()))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steams_files_are_read_with_their_escapes_and_english_fills_in() {
        let d = tempfile::tempdir().unwrap();
        let file = |name: &str, json: &str| {
            let body = format!(
                r#"(self.webpackChunksteamui=self.webpackChunksteamui||[]).push([[1],{{1:e=>{{e.exports=JSON.parse('{json}')}}}}]);"#
            );
            std::fs::write(d.path().join(format!("{name}-json.js")), body).unwrap();
        };
        // as Steam writes them: JSON escapes doubled, a quote and non-ASCII escaped for JavaScript
        file("steamui_english", r#"{"A":"Devices","B":"It\'s \\"on\\"\\n","C":"\u00e9t\xe9","D":"\ud83d\ude00"}"#);
        file("shared_english", r#"{"Button_Close":"Close","A":"shared"}"#);
        file("steamui_german", r#"{"A":"Geräte"}"#);
        file("shared_german", r#"{"Button_Close":"Schließen"}"#);
        let en = texts(d.path(), "english");
        assert_eq!(en["B"], "It's \"on\"\n");
        assert_eq!(
            (en["C"].as_str(), en["D"].as_str(), en["A"].as_str()),
            ("été", "😀", "Devices"),
            "steamui wins over shared"
        );
        let keys = ["A", "C", "Button_Close", "Z"].map(String::from);
        let de = texts(d.path(), "german");
        let want = [("A", "Geräte"), ("C", "été"), ("Button_Close", "Schließen")];
        assert_eq!(pick(&keys, &de), want.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect());
        assert!(Arc::ptr_eq(&de, &texts(d.path(), "german")), "read once while the files are unchanged");
        assert_eq!(texts(d.path(), "french")["A"], "Devices");
    }
}
