// SPDX-License-Identifier: GPL-2.0-or-later
//! `date` and `number` formatting for delivered trees (§6.2 Phase A/B).
//!
//! - `date`: Unix seconds, shown in the device time zone as a date only, in the `init` locale
//!   with ICU4X's built-in CLDR data: `dateStyle` `short` (`11/27/26`), `medium` (default,
//!   `Nov 27, 2026`) or `long` (`November 27, 2026`) for `en`.
//! - `number`: rounded half away from zero to at most 2 fraction digits (on the shortest
//!   decimal form of the value, so `1.005` rounds to `1.01`), trailing zeros dropped, then
//!   written with the locale's grouping and decimal separator.
//!
//! Formatters are built once per locale ([`Formatters`]) and shared by every run that uses it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use icu_datetime::fieldsets::YMD;
use icu_datetime::input::Date;
use icu_datetime::DateTimeFormatter;
use icu_decimal::input::Decimal;
use icu_decimal::DecimalFormatter;
use icu_locale_core::Locale;
use jiff::tz::TimeZone;

/// `dateStyle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateStyle {
    /// `11/27/26`.
    Short,
    /// `Nov 27, 2026` (default).
    Medium,
    /// `November 27, 2026`.
    Long,
}

impl DateStyle {
    /// From the prop value (`None`: medium).
    pub fn from_prop(v: Option<&str>) -> DateStyle {
        match v {
            Some("short") => DateStyle::Short,
            Some("long") => DateStyle::Long,
            _ => DateStyle::Medium,
        }
    }
}

/// The formatters of one locale.
pub struct Formatter {
    locale: String,
    short: Option<DateTimeFormatter<YMD>>,
    medium: Option<DateTimeFormatter<YMD>>,
    long: Option<DateTimeFormatter<YMD>>,
    decimal: Option<DecimalFormatter>,
    tz: TimeZone,
}

impl std::fmt::Debug for Formatter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Formatter").field("locale", &self.locale).finish_non_exhaustive()
    }
}

impl Formatter {
    /// Formatters for the BCP 47 tag `bcp47` (an unparsable tag falls back to `en`; ICU4X falls
    /// back along the locale chain for data it lacks) in time zone `tz`.
    pub fn new(bcp47: &str, tz: TimeZone) -> Formatter {
        let locale: Locale = bcp47.parse().unwrap_or(icu_locale_core::locale!("en"));
        let dt = |fs: YMD| DateTimeFormatter::try_new((&locale).into(), fs).ok();
        Formatter {
            locale: bcp47.to_owned(),
            short: dt(YMD::short()),
            medium: dt(YMD::medium()),
            long: dt(YMD::long()),
            decimal: DecimalFormatter::try_new((&locale).into(), Default::default()).ok(),
            tz,
        }
    }

    /// The locale tag.
    pub fn locale(&self) -> &str {
        &self.locale
    }

    /// Format a `date` (Unix seconds, validated to 0..=253,402,300,799).
    pub fn date(&self, secs: i64, style: DateStyle) -> Result<String, String> {
        let (y, m, d) = self.local_date(secs);
        let f = match style {
            DateStyle::Short => &self.short,
            DateStyle::Medium => &self.medium,
            DateStyle::Long => &self.long,
        };
        let date = Date::try_new_iso(y, m, d).map_err(|e| format!("{e:?}"))?;
        match f {
            Some(f) => Ok(f.format(&date).to_string()),
            // No CLDR data at all (cannot happen with compiled data): ISO form.
            None => Ok(format!("{y:04}-{m:02}-{d:02}")),
        }
    }

    /// The civil date of Unix second `secs` in the time zone. jiff's timestamps stop a day
    /// before the end of year 9999, so the zone's offset is taken at the nearest instant jiff
    /// represents and the date is computed here; it never goes past 9999-12-31.
    fn local_date(&self, secs: i64) -> (i32, u8, u8) {
        let max = jiff::Timestamp::MAX.as_second();
        let min = jiff::Timestamp::MIN.as_second();
        let at = jiff::Timestamp::from_second(secs.clamp(min, max)).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
        let offset = i64::from(self.tz.to_offset(at).seconds());
        let days = (secs + offset).div_euclid(86_400);
        let (y, m, d) = civil_from_days(days);
        if y > 9999 {
            (9999, 12, 31)
        } else {
            (y, m, d)
        }
    }

    /// Format a `number` (finite).
    pub fn number(&self, n: f64) -> Result<String, String> {
        if !n.is_finite() {
            return Err("number must be finite".into());
        }
        let plain = round_half_away_2(n);
        match &self.decimal {
            Some(f) => {
                let d = Decimal::try_from_str(&plain).map_err(|e| format!("{e:?}"))?;
                Ok(f.format(&d).to_string())
            }
            None => Ok(plain),
        }
    }
}

/// Days since 1970-01-01 → (year, month, day) in the proleptic Gregorian calendar
/// (H. Hinnant's `civil_from_days`).
fn civil_from_days(z: i64) -> (i32, u8, u8) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y as i32, m as u8, d as u8)
}

/// `n` rounded half away from zero to at most 2 fraction digits, trailing zeros dropped, as a
/// plain decimal string (`-0` is `0`).
pub fn round_half_away_2(n: f64) -> String {
    let neg = n.is_sign_negative();
    // Rust writes the shortest round-trip form without an exponent.
    let s = format!("{}", n.abs());
    let (int, frac) = s.split_once('.').unwrap_or((s.as_str(), ""));
    let mut digits: Vec<u8> = int.bytes().map(|b| b - b'0').collect();
    let mut f: Vec<u8> = frac.bytes().map(|b| b - b'0').collect();
    let round_up = f.get(2).is_some_and(|&d| d >= 5);
    f.truncate(2);
    while f.len() < 2 {
        f.push(0);
    }
    digits.extend_from_slice(&f);
    if round_up {
        let mut i = digits.len();
        loop {
            if i == 0 {
                digits.insert(0, 1);
                break;
            }
            i -= 1;
            if digits[i] == 9 {
                digits[i] = 0;
            } else {
                digits[i] += 1;
                break;
            }
        }
    }
    let split = digits.len() - 2;
    let int: String = digits[..split].iter().map(|d| char::from(b'0' + d)).collect();
    let int = int.trim_start_matches('0');
    let int = if int.is_empty() { "0" } else { int };
    let frac: String = digits[split..].iter().map(|d| char::from(b'0' + d)).collect();
    let frac = frac.trim_end_matches('0');
    let zero = int == "0" && frac.is_empty();
    let mut out = String::new();
    if neg && !zero {
        out.push('-');
    }
    out.push_str(int);
    if !frac.is_empty() {
        out.push('.');
        out.push_str(frac);
    }
    out
}

/// A cache of formatters per locale.
#[derive(Debug)]
pub struct Formatters {
    tz: TimeZone,
    by_locale: Mutex<HashMap<String, Arc<Formatter>>>,
}

impl Formatters {
    /// Formatters in time zone `tz` (`None`: the device's).
    pub fn new(tz: Option<TimeZone>) -> Formatters {
        Formatters { tz: tz.unwrap_or_else(TimeZone::system), by_locale: Mutex::new(HashMap::new()) }
    }

    /// The formatter for `bcp47`.
    pub fn get(&self, bcp47: &str) -> Arc<Formatter> {
        let mut m = self.by_locale.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(f) = m.get(bcp47) {
            return f.clone();
        }
        let f = Arc::new(Formatter::new(bcp47, self.tz.clone()));
        // Locales come from Steam's language list; the cache stays small.
        if m.len() < 64 {
            m.insert(bcp47.to_owned(), f.clone());
        }
        f
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding() {
        for (n, s) in [
            (0.0, "0"),
            (-0.0, "0"),
            (-0.001, "0"),
            (1.005, "1.01"),
            (1.004, "1"),
            (2.5, "2.5"),
            (0.125, "0.13"),
            (-0.125, "-0.13"),
            (9.995, "10"),
            (99.999, "100"),
            (1234567.891, "1234567.89"),
            (1e21, "1000000000000000000000"),
            (3.0, "3"),
            (0.1, "0.1"),
        ] {
            assert_eq!(round_half_away_2(n), s, "{n}");
        }
    }

    #[test]
    fn civil_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_784), (2026, 11, 27));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
        assert_eq!(civil_from_days(2_932_896), (9999, 12, 31));
    }

    #[test]
    fn english_dates_and_numbers() {
        let f = Formatter::new("en", TimeZone::UTC);
        // 2026-11-27T12:00:00Z
        let t = 1_795_780_800;
        assert_eq!(f.date(t, DateStyle::Medium).unwrap(), "Nov 27, 2026");
        assert_eq!(f.date(t, DateStyle::Short).unwrap(), "11/27/26");
        assert_eq!(f.date(t, DateStyle::Long).unwrap(), "November 27, 2026");
        assert_eq!(f.number(1234567.891).unwrap(), "1,234,567.89");
        assert_eq!(f.number(-0.5).unwrap(), "-0.5");
        assert!(f.number(f64::NAN).is_err());
        assert_eq!(f.date(0, DateStyle::Medium).unwrap(), "Jan 1, 1970");
        // Short dates write far-away years in full (CLDR).
        assert_eq!(f.date(253_402_300_799, DateStyle::Short).unwrap(), "12/31/9999");
    }

    #[test]
    fn other_locales_and_zones() {
        let de = Formatter::new("de", TimeZone::UTC);
        assert_eq!(de.number(1234.5).unwrap(), "1.234,5");
        assert_eq!(de.date(1_795_780_800, DateStyle::Long).unwrap(), "27. November 2026");
        let pt = Formatter::new("pt-BR", TimeZone::UTC);
        assert!(pt.date(1_795_780_800, DateStyle::Long).unwrap().contains("novembro"));
        // 2026-11-27T23:30:00Z is already Nov 28 in Tokyo.
        let tokyo = Formatter::new("en", TimeZone::get("Asia/Tokyo").unwrap());
        assert_eq!(tokyo.date(1_795_822_200, DateStyle::Medium).unwrap(), "Nov 28, 2026");
        // A bad tag falls back to English.
        assert_eq!(Formatter::new("!!", TimeZone::UTC).number(1000.0).unwrap(), "1,000");
    }
}
