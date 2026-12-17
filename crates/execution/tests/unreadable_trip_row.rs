//! F10 slice 10 / 4b acceptance (tests first), AC-30 and RISK-179-1: a `breaker_tripped` row the
//! breaker cannot read latches until the trading day after the row's own time; it never clears
//! the same day, needs no manual clear, and is never repaired or deleted.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unused_async_trait_impl
)]

use std::path::Path;
use std::sync::{Arc, Mutex};

use bazaar_core::calendar::MarketCalendar;
use bazaar_core::config::{CalendarConfig, load};
use bazaar_core::ports::{AuditDraft, AuditRepo, AuditRow, ChainFn, RepoError, SourceError};
use bazaar_execution::breaker::{DailyLossBreaker, DayPnl, PnlSource, Refusal, restore_latch};
use chrono::{DateTime, NaiveDate, TimeZone};
use chrono_tz::{Asia::Kolkata, Tz};
use rust_decimal::Decimal;

fn cal() -> MarketCalendar {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/config");
    MarketCalendar::from_config(&load::<CalendarConfig>(&dir).unwrap())
}

fn date(m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, m, d).unwrap()
}

fn at(m: u32, d: u32, h: u32) -> DateTime<Tz> {
    Kolkata.with_ymd_and_hms(2026, m, d, h, 0, 0).unwrap()
}

fn row(seq: u64, ts: DateTime<Tz>, kind: &str, payload: &str) -> AuditRow {
    AuditRow {
        seq,
        draft: AuditDraft {
            ts_ist_rfc3339: ts.to_rfc3339(),
            actor: "breaker".into(),
            kind: kind.into(),
            payload: payload.into(),
        },
        prev_hash: [0; 32],
        hash: [0; 32],
    }
}

/// A trip row whose payload parses to nothing the breaker can use.
const UNREADABLE: [&str; 7] = [
    "{not json",
    "",
    "[]",
    "null",
    r#"{"day":"2026-12-01"}"#,
    r#"{"until":5}"#,
    r#"{"until":"garbage"}"#,
];

#[test]
fn unreadable_trip_row_latches_until_next_trading_day() {
    for payload in UNREADABLE {
        // Tuesday 1 Dec 10:00 -> clear on Wednesday 2 Dec, never the same day.
        let rows = [row(1, at(12, 1, 10), "breaker_tripped", payload)];
        for (today, until) in [
            (date(12, 1), Some(date(12, 2))),
            (date(12, 2), None),
            (date(12, 3), None),
        ] {
            assert_eq!(
                restore_latch(&rows, &cal(), today).until,
                until,
                "{payload:?} on {today}"
            );
        }
        // Friday row -> through the weekend, clear on Monday.
        let fri = [row(1, at(11, 27, 15), "breaker_tripped", payload)];
        for (today, until) in [
            (date(11, 27), Some(date(11, 30))),
            (date(11, 28), Some(date(11, 30))),
            (date(11, 29), Some(date(11, 30))),
            (date(11, 30), None),
        ] {
            assert_eq!(
                restore_latch(&fri, &cal(), today).until,
                until,
                "{payload:?}"
            );
        }
    }
}

fn raw_row(ts: &str) -> AuditRow {
    let mut r = row(1, at(12, 1, 10), "breaker_tripped", "{not json");
    r.draft.ts_ist_rfc3339 = ts.into();
    r
}

/// RG-Q2: an unreadable row time latches until the trading day after today; a row time later
/// than now counts as now (the same, never for days).
#[test]
fn unreadable_trip_row_time_and_future_time_count_as_now() {
    for ts in ["garbage", "", "2026-12-01", "2026-13-45T10:00:00+05:30"] {
        let rows = [raw_row(ts)];
        assert_eq!(
            restore_latch(&rows, &cal(), date(12, 1)).until,
            Some(date(12, 2)),
            "{ts:?}"
        );
        assert_eq!(
            restore_latch(&rows, &cal(), date(12, 2)).until,
            Some(date(12, 3)),
            "{ts:?}"
        );
    }
    let future = [raw_row(&at(12, 4, 10).to_rfc3339())];
    assert_eq!(
        restore_latch(&future, &cal(), date(12, 1)).until,
        Some(date(12, 2))
    );
    assert_eq!(
        restore_latch(&future, &cal(), date(12, 2)).until,
        Some(date(12, 3))
    );
}

/// Every row counts, and an old unreadable row does not latch a later day.
#[test]
fn unreadable_trip_row_latch_is_per_row_and_not_forever() {
    let rows = [
        row(1, at(11, 30, 10), "breaker_tripped", "{not json"),
        row(
            2,
            at(12, 1, 10),
            "breaker_tripped",
            r#"{"until":"2026-12-04"}"#,
        ),
        row(3, at(12, 1, 11), "other_kind", "{not json"),
    ];
    // Wednesday: the Monday unreadable row is spent, the readable Friday-bound row holds, and a
    // row of another kind never latches.
    assert_eq!(
        restore_latch(&rows, &cal(), date(12, 2)).until,
        Some(date(12, 4))
    );
    assert_eq!(restore_latch(&rows, &cal(), date(12, 4)).until, None);
    let only_other = [row(1, at(12, 1, 10), "other_kind", "{not json")];
    assert_eq!(restore_latch(&only_other, &cal(), date(12, 1)).until, None);
    // Tuesday: an unreadable row of today beats a readable older one (the later date wins).
    let mixed = [
        row(
            1,
            at(11, 30, 10),
            "breaker_tripped",
            r#"{"until":"2026-12-01"}"#,
        ),
        row(2, at(12, 1, 10), "breaker_tripped", "{not json"),
    ];
    assert_eq!(
        restore_latch(&mixed, &cal(), date(12, 1)).until,
        Some(date(12, 2))
    );
}

#[derive(Default)]
struct Mem(Mutex<Vec<AuditRow>>);
impl AuditRepo for Mem {
    async fn append(&self, draft: AuditDraft, chain: ChainFn) -> Result<AuditRow, RepoError> {
        let mut g = self.0.lock().unwrap();
        let seq = g.len() as u64 + 1;
        let prev = g.last().map_or([0; 32], |r| r.hash);
        let hash = chain(&prev, seq, &draft);
        let r = AuditRow {
            seq,
            draft,
            prev_hash: prev,
            hash,
        };
        g.push(r.clone());
        Ok(r)
    }
    async fn read_all(&self) -> Result<Vec<AuditRow>, RepoError> {
        Ok(self.0.lock().unwrap().clone())
    }
}

/// Source that always fails, so any check that reaches it trips freshly (`Some(true)`); a latched
/// breaker answers `Some(false)` without asking it.
struct Down;
impl PnlSource for Down {
    async fn day_pnl(&self) -> Result<DayPnl, SourceError> {
        Err(SourceError::Unavailable)
    }
}

#[tokio::test]
async fn unreadable_trip_row_keeps_breaker_latched_the_same_day_only() {
    let repo = Arc::new(Mem::default());
    repo.0
        .lock()
        .unwrap()
        .push(row(1, at(12, 1, 10), "breaker_tripped", "{not json"));
    let before = repo.read_all().await.unwrap();
    let new = |now| {
        DailyLossBreaker::new(
            Down,
            repo.clone(),
            cal(),
            Decimal::from(2),
            Decimal::from(3),
            now,
        )
    };
    let same_day = new(at(12, 1, 14)).await.unwrap();
    assert_eq!(
        same_day.check(at(12, 1, 14)).await,
        Some(Refusal::Tripped { newly: false }),
        "latched, not re-tripped"
    );
    assert_eq!(
        repo.read_all().await.unwrap(),
        before,
        "row kept, nothing written"
    );
    let next = new(at(12, 2, 10)).await.unwrap();
    assert_eq!(
        next.check(at(12, 2, 10)).await,
        Some(Refusal::Tripped { newly: true }),
        "no longer latched: evaluated"
    );
}

#[derive(Clone, Default)]
struct LogBuf(Arc<Mutex<Vec<u8>>>);
impl std::io::Write for LogBuf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogBuf {
    type Writer = LogBuf;
    fn make_writer(&'a self) -> LogBuf {
        self.clone()
    }
}

/// Security: a malformed trip row's text (a fixed marker) reaches no log line, no debug output
/// and no row the breaker writes; only a count is allowed.
#[tokio::test]
async fn unreadable_trip_row_no_leak() {
    const MARK: &str = "LEAK-MARKER-7f3a";
    let buf = LogBuf::default();
    let sub = tracing_subscriber::fmt()
        .with_writer(buf.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .finish();
    let _g = tracing::subscriber::set_default(sub);
    let payload = format!("{{{MARK} not json");
    let rows = [row(1, at(12, 1, 10), "breaker_tripped", &payload)];
    let latch = restore_latch(&rows, &cal(), date(12, 1));
    assert_eq!(latch.until, Some(date(12, 2)));
    assert!(
        !format!("{latch:?}").contains(MARK),
        "restored latch output"
    );

    let repo = Arc::new(Mem::default());
    repo.0.lock().unwrap().extend(rows);
    let now = at(12, 1, 14);
    let b = DailyLossBreaker::new(
        Down,
        repo.clone(),
        cal(),
        Decimal::from(2),
        Decimal::from(3),
        now,
    )
    .await
    .unwrap();
    assert_eq!(b.check(now).await, Some(Refusal::Tripped { newly: false }));
    assert!(!format!("{b:?}").contains(MARK), "breaker debug");
    let log = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    assert!(!log.contains(MARK), "startup log: {log}");
    let written = repo.read_all().await.unwrap();
    assert!(
        written
            .iter()
            .skip(1)
            .all(|r| !r.draft.payload.contains(MARK)),
        "rows the breaker wrote"
    );
}
