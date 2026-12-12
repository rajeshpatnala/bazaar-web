//! `calendar.toml` data types and validation. `MarketCalendar` (slice core-calendar) is built
//! from [`CalendarConfig`]; no session time, holiday or weekday literal lives in Rust.

use std::collections::HashSet;

use chrono::{Datelike, NaiveDate, NaiveTime};
use serde::Deserialize;
use serde::de::{Deserializer, Error as _, IntoDeserializer};

use super::{ConfigError, ConfigFile, impl_header};
use crate::calendar::is_weekend;
use crate::segment::{InstrumentKind, Segment};

/// Which instrument kinds a session window covers. `all` is a loader wildcard, not an
/// [`InstrumentKind`] variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppliesTo {
    All,
    Kind(InstrumentKind),
}

impl AppliesTo {
    /// Does this window cover `kind`?
    #[must_use]
    pub fn covers(self, kind: InstrumentKind) -> bool {
        match self {
            Self::All => true,
            Self::Kind(k) => k == kind,
        }
    }

    fn overlaps(self, other: Self) -> bool {
        match (self, other) {
            (Self::All, _) | (_, Self::All) => true,
            (Self::Kind(a), Self::Kind(b)) => a == b,
        }
    }
}

impl<'de> Deserialize<'de> for AppliesTo {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        if s == "all" {
            return Ok(Self::All);
        }
        let de: serde::de::value::StrDeserializer<'_, serde::de::value::Error> =
            s.as_str().into_deserializer();
        InstrumentKind::deserialize(de)
            .map(Self::Kind)
            .map_err(D::Error::custom)
    }
}

/// Session phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    PreOpen,
    Normal,
    ClosingAuction,
    PostClose,
}

/// Holiday kind; clearing holidays do not close trading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HolidayKind {
    Trading,
    Clearing,
}

/// Special-session kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpecialKind {
    Muhurat,
    Budget,
    Other,
    Mock,
}

/// `"HH:MM"` (IST) as a `NaiveTime`.
mod hhmm {
    use chrono::NaiveTime;
    use serde::Deserialize;
    use serde::de::{Deserializer, Error};

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<NaiveTime, D::Error> {
        let s = String::deserialize(d)?;
        match NaiveTime::parse_from_str(&s, "%H:%M") {
            Ok(t) if s.len() == 5 => return Ok(t),
            _ => {}
        }
        Err(D::Error::custom(format!("expected \"HH:MM\", got {s:?}")))
    }

    pub(super) fn optional<'de, D: Deserializer<'de>>(d: D) -> Result<Option<NaiveTime>, D::Error> {
        deserialize(d).map(Some)
    }
}

/// One `[[session]]` window, effective-dated.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionRow {
    pub segment: Segment,
    pub applies_to: AppliesTo,
    pub phase: Phase,
    #[serde(deserialize_with = "hhmm::deserialize")]
    pub start: NaiveTime,
    #[serde(deserialize_with = "hhmm::deserialize")]
    pub end: NaiveTime,
    pub effective_from: NaiveDate,
    /// Inclusive; omitted means open-ended.
    #[serde(default)]
    pub effective_to: Option<NaiveDate>,
    pub source: String,
}

/// One `[[holiday]]` row.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HolidayRow {
    pub date: NaiveDate,
    pub segments: Vec<Segment>,
    pub kind: HolidayKind,
    pub name: String,
}

/// One `[[special_session]]` row.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpecialSessionRow {
    pub date: NaiveDate,
    pub segments: Vec<Segment>,
    pub kind: SpecialKind,
    /// `start` and `end` come together; both omitted means the hours are not announced.
    #[serde(default, deserialize_with = "hhmm::optional")]
    pub start: Option<NaiveTime>,
    #[serde(default, deserialize_with = "hhmm::optional")]
    pub end: Option<NaiveTime>,
    /// `false` only for `kind = "mock"` (never feeds analytics); a DR drill is a mock.
    pub live_data: bool,
    pub source: String,
    /// When the row was checked against `source`. A row without it refuses the load.
    #[serde(default)]
    pub verified_on: Option<NaiveDate>,
}

/// `calendar.toml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CalendarConfig {
    pub schema_version: u32,
    #[serde(default)]
    pub placeholder: bool,
    #[serde(default)]
    pub verified_on: Option<NaiveDate>,
    pub source: String,
    /// A date outside these years is `OutOfRange` in `MarketCalendar`.
    pub covered_years: Vec<i32>,
    #[serde(default)]
    pub session: Vec<SessionRow>,
    #[serde(default)]
    pub holiday: Vec<HolidayRow>,
    #[serde(default)]
    pub special_session: Vec<SpecialSessionRow>,
}

fn bad(key: String, reason: &str) -> ConfigError {
    ConfigError::invalid(CalendarConfig::FILE, key, reason)
}

fn dates_overlap(a: &SessionRow, b: &SessionRow) -> bool {
    let a_ends_before_b = a.effective_to.is_some_and(|t| t < b.effective_from);
    let b_ends_before_a = b.effective_to.is_some_and(|t| t < a.effective_from);
    !(a_ends_before_b || b_ends_before_a)
}

impl CalendarConfig {
    fn validate_sessions(&self) -> Result<(), ConfigError> {
        for (i, s) in self.session.iter().enumerate() {
            if s.start >= s.end {
                return Err(bad(format!("session[{i}].start"), "must be before end"));
            }
            if s.effective_to.is_some_and(|t| t < s.effective_from) {
                return Err(bad(
                    format!("session[{i}].effective_to"),
                    "must not be before effective_from",
                ));
            }
            if s.source.trim().is_empty() {
                return Err(bad(format!("session[{i}].source"), "must not be empty"));
            }
            for (j, o) in self.session[..i].iter().enumerate() {
                if s.segment == o.segment
                    && s.applies_to.overlaps(o.applies_to)
                    && dates_overlap(s, o)
                    && s.start < o.end
                    && o.start < s.end
                {
                    return Err(bad(
                        format!("session[{i}]"),
                        &format!("overlaps session[{j}]"),
                    ));
                }
            }
        }
        Ok(())
    }

    /// A special window (mock too) must not cover regular hours of its own day: `session_at`
    /// would report it in place of the regular phase.
    fn validate_special_hours(&self) -> Result<(), ConfigError> {
        for (i, s) in self.special_session.iter().enumerate() {
            let Some((start, end)) = s.start.zip(s.end) else {
                continue;
            };
            let overlaps = s.segments.iter().any(|seg| {
                let holiday = self.holiday.iter().any(|h| {
                    h.kind == HolidayKind::Trading && h.date == s.date && h.segments.contains(seg)
                });
                !is_weekend(s.date)
                    && !holiday
                    && self.session.iter().any(|r| {
                        r.segment == *seg
                            && r.phase != Phase::PostClose
                            && r.effective_from <= s.date
                            && r.effective_to.is_none_or(|t| s.date <= t)
                            && start < r.end
                            && r.start < end
                    })
            });
            if overlaps {
                return Err(bad(
                    format!("special_session[{i}].start"),
                    &format!("overlaps the regular hours (session of {})", s.date),
                ));
            }
        }
        Ok(())
    }

    fn validate_days(&self) -> Result<(), ConfigError> {
        let mut seen = HashSet::new();
        for (i, h) in self.holiday.iter().enumerate() {
            if h.segments.is_empty() {
                return Err(bad(format!("holiday[{i}].segments"), "must not be empty"));
            }
            if !self.covered_years.contains(&h.date.year()) {
                return Err(bad(
                    format!("holiday[{i}].date"),
                    "year is not in covered_years",
                ));
            }
            for seg in &h.segments {
                if !seen.insert((h.date, *seg)) {
                    return Err(bad(
                        format!("holiday[{i}].date"),
                        "duplicate date for a segment",
                    ));
                }
            }
        }
        let mut special_days = HashSet::new();
        for (i, s) in self.special_session.iter().enumerate() {
            if s.segments.is_empty() {
                return Err(bad(
                    format!("special_session[{i}].segments"),
                    "must not be empty",
                ));
            }
            // The calendar holds one session per date and segment: a second would replace it.
            for seg in &s.segments {
                if !special_days.insert((s.date, *seg)) {
                    return Err(bad(
                        format!("special_session[{i}].date"),
                        &format!("duplicate date for a segment (session of {})", s.date),
                    ));
                }
            }
            let wrong = match (s.start, s.end) {
                (Some(start), Some(end)) if start >= end => Some(("start", "must be before end")),
                (Some(_), None) => Some(("end", "is required with start")),
                (None, Some(_)) => Some(("start", "is required with end")),
                _ => None,
            };
            if let Some((key, reason)) = wrong {
                let reason = format!("{reason} (session of {})", s.date);
                return Err(bad(format!("special_session[{i}].{key}"), &reason));
            }
            // Only `kind` is read when fetching, so `live_data` has to agree with it.
            let mock = s.kind == SpecialKind::Mock;
            if s.live_data == mock {
                let reason = if mock {
                    "a mock session must not carry live data"
                } else {
                    "only a mock session may be without live data"
                };
                return Err(bad(
                    format!("special_session[{i}].live_data"),
                    &format!("{reason} (session of {})", s.date),
                ));
            }
            if s.source.trim().is_empty() {
                return Err(bad(
                    format!("special_session[{i}].source"),
                    "must not be empty",
                ));
            }
            if s.verified_on.is_none() {
                return Err(bad(
                    format!("special_session[{i}].verified_on"),
                    &format!("is required (session of {})", s.date),
                ));
            }
            if !self.covered_years.contains(&s.date.year()) {
                return Err(bad(
                    format!("special_session[{i}].date"),
                    "year is not in covered_years",
                ));
            }
        }
        Ok(())
    }
}

impl ConfigFile for CalendarConfig {
    const FILE: &'static str = "calendar.toml";
    impl_header!();

    fn validate(&self) -> Result<(), ConfigError> {
        self.validate_sessions()?;
        self.validate_days()?;
        self.validate_special_hours()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{load, parse_str};
    use std::path::Path;

    const HEAD: &str = "schema_version = 1\nverified_on = \"2026-01-01\"\nsource = \"x\"\ncovered_years = [2026]\n";

    fn session(kind: &str, phase: &str, start: &str, end: &str, extra: &str) -> String {
        format!(
            "[[session]]\nsegment = \"equity\"\napplies_to = \"{kind}\"\nphase = \"{phase}\"\n\
             start = \"{start}\"\nend = \"{end}\"\neffective_from = \"2020-01-01\"\n{extra}source = \"s\"\n"
        )
    }

    fn err_of(body: &str) -> String {
        parse_str::<CalendarConfig>(&format!("{HEAD}{body}"))
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn fixture_calendar_parses_with_every_shape() {
        let cfg: CalendarConfig = load(Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/config"
        )))
        .unwrap();
        assert_eq!(cfg.session.len(), 8);
        assert_eq!(cfg.holiday.len(), 3);
        assert_eq!(cfg.special_session.len(), 2);
        assert!(cfg.session.iter().any(|s| s.applies_to == AppliesTo::All));
        assert!(cfg.session.iter().any(|s| s.effective_to.is_some()));
        assert!(cfg.holiday.iter().any(|h| h.kind == HolidayKind::Clearing));
        assert!(
            cfg.special_session
                .iter()
                .any(|s| s.kind == SpecialKind::Mock && !s.live_data)
        );
    }

    #[test]
    fn applies_to_wildcard_and_kinds() {
        assert!(AppliesTo::All.covers(InstrumentKind::Derivative));
        assert!(AppliesTo::Kind(InstrumentKind::CashFno).covers(InstrumentKind::CashFno));
        assert!(!AppliesTo::Kind(InstrumentKind::CashFno).covers(InstrumentKind::CashNonFno));
        let cfg = parse_str::<CalendarConfig>(&format!(
            "{HEAD}{}",
            session("all", "normal", "10:00", "11:00", "")
        ))
        .unwrap();
        assert_eq!(cfg.session[0].applies_to, AppliesTo::All);
        assert!(
            err_of(&session("everything", "normal", "10:00", "11:00", ""))
                .contains("calendar.toml")
        );
    }

    #[test]
    fn rejects_bad_times() {
        assert!(
            err_of(&session("all", "normal", "11:00", "10:00", "")).contains("session[0].start")
        );
        assert!(err_of(&session("all", "normal", "10:00", "10:00", "")).contains("before end"));
        assert!(err_of(&session("all", "normal", "25:00", "26:00", "")).contains("HH:MM"));
        assert!(err_of(&session("all", "normal", "9:00", "10:00", "")).contains("HH:MM"));
        assert!(err_of(&session("all", "normal", "10:00:00", "11:00", "")).contains("HH:MM"));
    }

    #[test]
    fn rejects_overlaps_but_allows_adjacent_and_disjoint_dates() {
        let two = |a: &str, b: &str| format!("{a}{b}");
        let overlap = two(
            &session("cash_fno", "normal", "10:00", "11:00", ""),
            &session("all", "closing_auction", "10:30", "11:30", ""),
        );
        assert!(err_of(&overlap).contains("session[1]: overlaps session[0]"));
        let adjacent = two(
            &session("cash_fno", "normal", "10:00", "11:00", ""),
            &session("cash_fno", "closing_auction", "11:00", "11:20", ""),
        );
        assert!(parse_str::<CalendarConfig>(&format!("{HEAD}{adjacent}")).is_ok());
        let other_kind = two(
            &session("cash_fno", "normal", "10:00", "11:00", ""),
            &session("cash_non_fno", "normal", "10:00", "11:00", ""),
        );
        assert!(parse_str::<CalendarConfig>(&format!("{HEAD}{other_kind}")).is_ok());
        let regime = two(
            &session(
                "cash_fno",
                "normal",
                "10:00",
                "11:00",
                "effective_to = \"2021-12-31\"\n",
            ),
            &session("cash_fno", "normal", "10:00", "11:30", "")
                .replace("2020-01-01", "2022-01-01"),
        );
        assert!(parse_str::<CalendarConfig>(&format!("{HEAD}{regime}")).is_ok());
    }

    #[test]
    fn rejects_bad_effective_range_and_blank_source() {
        let bad_range = session(
            "all",
            "normal",
            "10:00",
            "11:00",
            "effective_to = \"2019-01-01\"\n",
        );
        assert!(err_of(&bad_range).contains("effective_to"));
        let blank = session("all", "normal", "10:00", "11:00", "")
            .replace("source = \"s\"", "source = \" \"");
        assert!(err_of(&blank).contains("session[0].source"));
    }

    #[test]
    fn holiday_rules() {
        let h = |date: &str, segs: &str| {
            format!(
                "[[holiday]]\ndate = \"{date}\"\nsegments = [{segs}]\nkind = \"trading\"\nname = \"n\"\n"
            )
        };
        assert!(
            parse_str::<CalendarConfig>(&format!(
                "{HEAD}{}",
                h("2026-03-12", "\"equity\", \"currency\"")
            ))
            .is_ok()
        );
        let dup = format!(
            "{}{}",
            h("2026-03-12", "\"equity\""),
            h("2026-03-12", "\"equity\"")
        );
        assert!(err_of(&dup).contains("holiday[1].date"));
        // same date for a different segment is fine
        let two_segs = format!(
            "{}{}",
            h("2026-03-12", "\"equity\""),
            h("2026-03-12", "\"currency\"")
        );
        assert!(parse_str::<CalendarConfig>(&format!("{HEAD}{two_segs}")).is_ok());
        assert!(err_of(&h("2027-03-12", "\"equity\"")).contains("covered_years"));
        assert!(err_of(&h("2026-03-12", "")).contains("segments"));
        assert!(err_of(&h("2026-03-12", "\"slb\"")).contains("calendar.toml"));
    }

    #[test]
    fn special_session_rules() {
        let s = |kind: &str, live: bool, start: &str, end: &str| {
            format!(
                "[[special_session]]\ndate = \"2026-11-07\"\nsegments = [\"equity\"]\nkind = \"{kind}\"\n\
                 start = \"{start}\"\nend = \"{end}\"\nlive_data = {live}\nsource = \"s\"\n\
                 verified_on = \"2026-01-01\"\n"
            )
        };
        assert!(
            parse_str::<CalendarConfig>(&format!("{HEAD}{}", s("muhurat", true, "18:00", "19:00")))
                .is_ok()
        );
        assert!(
            parse_str::<CalendarConfig>(&format!("{HEAD}{}", s("mock", false, "18:00", "19:00")))
                .is_ok()
        );
        assert!(err_of(&s("mock", true, "18:00", "19:00")).contains("live_data"));
        assert!(err_of(&s("muhurat", true, "19:00", "18:00")).contains("special_session[0].start"));
        assert!(
            err_of(&s("muhurat", true, "18:00", "19:00").replace("2026-11-07", "2028-11-07"))
                .contains("covered_years")
        );
    }

    /// SEC-333-1: regular hours here are 10:00-11:00; 5 January 2026 is a Monday.
    #[test]
    fn special_session_overlapping_regular_hours_refused_at_load() {
        let regular = session("all", "normal", "10:00", "11:00", "");
        let special = |date: &str, kind: &str, start: &str, end: &str| {
            format!(
                "{regular}[[special_session]]\ndate = \"{date}\"\nsegments = [\"equity\"]\n\
                 kind = \"{kind}\"\nstart = \"{start}\"\nend = \"{end}\"\nlive_data = {}\n\
                 source = \"s\"\nverified_on = \"2026-01-01\"\n",
                kind != "mock"
            )
        };
        for kind in ["other", "mock"] {
            for (start, end) in [("10:30", "10:45"), ("09:00", "10:01"), ("10:59", "12:00")] {
                let error = err_of(&special("2026-01-05", kind, start, end));
                assert!(error.contains("special_session[0].start"), "{error}");
                assert!(error.contains("overlaps the regular hours"), "{error}");
                assert!(error.contains("2026-01-05"), "{error}");
            }
        }
        let loads = |body: String| parse_str::<CalendarConfig>(&format!("{HEAD}{body}")).is_ok();
        // Touching either end is not an overlap.
        assert!(loads(special("2026-01-05", "other", "09:00", "10:00")));
        assert!(loads(special("2026-01-05", "other", "11:00", "12:00")));
        // No regular hours to overlap: a Saturday, and a weekday trading holiday.
        assert!(loads(special("2026-01-10", "other", "10:00", "11:00")));
        let holiday = "[[holiday]]\ndate = \"2026-01-05\"\nsegments = [\"equity\"]\n\
                       kind = \"trading\"\nname = \"n\"\n";
        let body = special("2026-01-05", "other", "10:00", "11:00");
        assert!(loads(format!("{body}{holiday}")));
        // A clearing holiday closes nothing.
        let clearing = holiday.replace("trading", "clearing");
        assert!(!loads(format!("{body}{clearing}")));
    }

    /// SEC-333-1: the shipped calendar passes the special-hours check.
    #[test]
    fn shipped_calendar_loads_with_special_hours_check() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config");
        assert!(load::<CalendarConfig>(&dir).is_ok());
    }

    #[test]
    fn covered_years_is_required_and_unknown_keys_fail() {
        let no_years = "schema_version = 1\nverified_on = \"2026-01-01\"\nsource = \"x\"\n";
        assert!(parse_str::<CalendarConfig>(no_years).is_err());
        assert!(err_of("weekend = \"sat\"\n").contains("calendar.toml"));
    }
}
