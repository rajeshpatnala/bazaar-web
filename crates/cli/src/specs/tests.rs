#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use bazaar_core::testutil::{FakeClock, fixture_path};
use bazaar_data::instruments::ParseLimits;
use bazaar_store::SqliteStore;
use chrono::TimeZone;
use chrono_tz::Asia::Kolkata;

use super::*;
use crate::commands::{DB_FILE, import_instruments};
use crate::compose::open_store as open_verified; // test-only alias (no running server here); the lock scan skips tests.rs

fn clock(d: u32) -> FakeClock {
    FakeClock::at(Kolkata.with_ymd_and_hms(2026, 1, d, 10, 0, 0).unwrap())
}

/// Temp data dir with the fixture master imported on 2026-01-06, and a temp config dir with the
/// fixture calendar and a watchlist of `symbols`.
async fn setup(symbols: &[&str]) -> (tempfile::TempDir, tempfile::TempDir, SqliteStore) {
    let data = tempfile::tempdir().unwrap();
    import_instruments(
        data.path(),
        &fixture_path("data/instruments_good.csv"),
        &clock(6),
        &ParseLimits::default(),
    )
    .await
    .unwrap();
    let cfg = tempfile::tempdir().unwrap();
    let cal: PathBuf = fixture_path("config/calendar.toml");
    std::fs::copy(cal, cfg.path().join("calendar.toml")).unwrap();
    write_watchlist(&cfg, symbols);
    let store = open_verified(&data.path().join(DB_FILE)).await.unwrap();
    (data, cfg, store)
}

fn write_watchlist(cfg: &tempfile::TempDir, symbols: &[&str]) {
    let list = symbols
        .iter()
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(",");
    std::fs::write(
        cfg.path().join("watchlists.toml"),
        format!(
            "schema_version = 1\nverified_on = \"2026-01-05\"\nsource = \"test\"\n[[watchlist]]\nname = \"w\"\nsymbols = [{list}]\n"
        ),
    )
    .unwrap();
}

#[tokio::test]
async fn nse_equity_maps_from_the_master_with_no_freeze() {
    let (_d, cfg, store) = setup(&["TESTEQ"]).await;
    let (snap, warnings) = InstrumentSnapshot::load(&store, cfg.path(), &clock(6)).await;
    assert!(warnings.is_empty(), "{warnings:?}");
    let s = snap.spec("TESTEQ").unwrap();
    assert_eq!(s.segment, Segment::Equity);
    assert_eq!(s.kind, InstrumentKind::CashNonFno);
    assert_eq!(s.lot_size, 1);
    assert_eq!(s.tick_size, "0.05".parse::<Decimal>().unwrap());
    assert_eq!(s.freeze_qty, None);
    assert_eq!(snap.len(), 1);
}

#[tokio::test]
async fn unknown_derivative_and_non_equity_symbols_have_no_spec() {
    let (_d, cfg, store) = setup(&["TESTEQ", "NOPE", "TESTU25JANFUT", "TESTGB"]).await;
    let (snap, warnings) = InstrumentSnapshot::load(&store, cfg.path(), &clock(6)).await;
    assert_eq!(snap.len(), 1);
    for s in ["NOPE", "TESTU25JANFUT", "TESTGB", "testeq", ""] {
        assert_eq!(snap.spec(s), None, "{s}");
    }
    // AC-505: NOPE and the future have no NSE row, so they are named as dropped, not counted.
    let dropped = "2 watchlist symbol(s) are not in the latest instrument import and will be \
                   refused (NOPE, TESTU25JANFUT; 0 unnamed)";
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(
        warnings[0].starts_with("1 watchlist symbol"),
        "{warnings:?}"
    );
    assert_eq!(warnings[1], dropped);
}

/// AC-97: the stale-master cases.
mod stale;

/// RISK-320-2/3: typed warnings and the freshness date.
mod warnings;

/// RISK-320-1: held symbols off the watchlists.
mod held;

/// CR-372-2: a dropped symbol is counted once.
mod dropped_count;

#[tokio::test]
async fn never_fetched_master_and_missing_calendar_are_empty() {
    let data = tempfile::tempdir().unwrap();
    let store = open_verified(&data.path().join(DB_FILE)).await.unwrap();
    let cfg = tempfile::tempdir().unwrap();
    write_watchlist(&cfg, &["TESTEQ"]);
    let (snap, w) = InstrumentSnapshot::load(&store, cfg.path(), &clock(6)).await;
    assert!(snap.is_empty());
    assert_eq!(
        w,
        ["instrument specs unavailable: master calendar_unreadable"]
    );
    std::fs::copy(
        fixture_path("config/calendar.toml"),
        cfg.path().join("calendar.toml"),
    )
    .unwrap();
    let (snap, w) = InstrumentSnapshot::load(&store, cfg.path(), &clock(6)).await;
    assert!(snap.is_empty());
    assert_eq!(w, ["instrument specs unavailable: master empty"]);
}

#[tokio::test]
async fn unreadable_watchlists_give_an_empty_snapshot() {
    let (_d, cfg, store) = setup(&["TESTEQ"]).await;
    std::fs::remove_file(cfg.path().join("watchlists.toml")).unwrap();
    let (snap, w) = InstrumentSnapshot::load(&store, cfg.path(), &clock(6)).await;
    assert!(snap.is_empty());
    assert_eq!(w, ["instrument specs unavailable: watchlists unreadable"]);
}

#[tokio::test]
async fn over_the_bound_loads_nothing_never_a_partial_set() {
    let (_d, cfg, store) = setup(&["TESTEQ"]).await;
    let many: Vec<String> = (0..=MAX_SPECS).map(|i| format!("S{i}")).collect();
    // Two lists of distinct symbols: each list is within its own cap, the union is over.
    let half = many.len() / 2;
    let list = |s: &[String]| {
        s.iter()
            .map(|x| format!("\"{x}\""))
            .collect::<Vec<_>>()
            .join(",")
    };
    std::fs::write(
        cfg.path().join("watchlists.toml"),
        format!(
            "schema_version = 1\nverified_on = \"2026-01-05\"\nsource = \"t\"\n[[watchlist]]\nname = \"a\"\nsymbols = [{}]\n[[watchlist]]\nname = \"b\"\nsymbols = [{}]\n",
            list(&many[..half]),
            list(&many[half..])
        ),
    )
    .unwrap();
    let (snap, w) = InstrumentSnapshot::load(&store, cfg.path(), &clock(6)).await;
    assert!(snap.is_empty());
    assert_eq!(w.len(), 1);
    assert!(w[0].contains("more than"), "{w:?}");
    // AC-97: nor on a stale master.
    let (snap, w) = InstrumentSnapshot::load(&store, cfg.path(), &clock(20)).await;
    assert!(snap.is_empty());
    assert!(w.iter().any(|w| w.contains("more than")), "{w:?}");
}

fn row() -> Instrument {
    Instrument {
        instrument_token: 1,
        exchange_token: 1,
        tradingsymbol: "X".into(),
        name: "X".into(),
        exchange: Exchange::Nse,
        instrument_type: InstrumentType::Equity,
        segment: "NSE".into(),
        expiry: None,
        strike: None,
        tick_size: "0.05".parse().unwrap(),
        lot_size: 1,
    }
}

#[test]
fn map_row_refuses_zero_tick_zero_lot_and_non_nse_or_derivative_rows() {
    let k = InstrumentKind::CashNonFno;
    // AC-97: the stale mark revives none of these rows.
    let f = SpecFreshness::Stale;
    assert!(map_row(&row(), "X", k, f).is_some());
    let mut r = row();
    r.tick_size = Decimal::ZERO;
    assert_eq!(map_row(&r, "X", k, f), None);
    let mut r = row();
    r.lot_size = 0;
    assert_eq!(map_row(&r, "X", k, f), None);
    let mut r = row();
    r.exchange = Exchange::Bse;
    assert_eq!(map_row(&r, "X", k, f), None);
    let mut r = row();
    r.instrument_type = InstrumentType::Future;
    assert_eq!(map_row(&r, "X", k, f), None);
    let mut r = row();
    r.expiry = chrono::NaiveDate::from_ymd_opt(2026, 1, 29);
    assert_eq!(map_row(&r, "X", k, f), None);
    assert_eq!(map_row(&row(), "Y", k, f), None);
}

#[test]
fn cash_fno_kind_is_carried_from_the_master_not_defaulted() {
    let s = map_row(&row(), "X", InstrumentKind::CashFno, SpecFreshness::Fresh).unwrap();
    assert_eq!(s.kind, InstrumentKind::CashFno);
    assert_eq!(s.freshness, SpecFreshness::Fresh);
}

/// AC-66 tripwire (RISK-373-8/9): remove only in F10 slice 3h, once its read-bound reserve lands.
#[test]
fn mapped_spec_freeze_qty_stays_none_until_f10_slice_3h() {
    use SpecFreshness::{ExitOnly, Fresh, Stale};
    let msg = "a mapped freeze_qty must stay None until F10 slice 3h (AC-67/68) merges";
    for k in [InstrumentKind::CashNonFno, InstrumentKind::CashFno] {
        for f in [Fresh, Stale, ExitOnly] {
            let s = map_row(&row(), "X", k, f).unwrap();
            assert_eq!(s.freeze_qty, None, "{msg}: {k:?} {f:?}");
        }
    }
    // AC-70 (RISK-373-10): any new spec mapper must join this tripwire. A future-shaped and an
    // option-shaped row, for both derivative kinds and every freshness mark.
    let mut future = row();
    future.expiry = chrono::NaiveDate::from_ymd_opt(2026, 1, 29);
    let mut option = future.clone();
    option.strike = Some(100.into());
    for r in [&future, &option] {
        for k in [
            InstrumentKind::Derivative,
            InstrumentKind::DerivativeExpiringIndex,
        ] {
            for f in [Fresh, Stale, ExitOnly] {
                let none = map_row(r, "X", k, f).is_none_or(|s| s.freeze_qty.is_none());
                assert!(none, "{msg}: {k:?} {f:?}");
            }
        }
    }
}

type RepoErr = bazaar_core::ports::RepoError;

/// The real store, except `get` fails for one symbol.
struct FlakyGet<'a>(&'a SqliteStore, &'static str);

impl InstrumentRepo for FlakyGet<'_> {
    async fn upsert_instruments(
        &self,
        rows: &[Instrument],
        on: chrono::NaiveDate,
    ) -> Result<bazaar_core::ports::UpsertSummary, RepoErr> {
        self.0.upsert_instruments(rows, on).await
    }
    async fn get(&self, ex: &Exchange, s: &str) -> Result<Option<Instrument>, RepoErr> {
        if s == self.1 {
            return Err(RepoErr::Unavailable);
        }
        self.0.get(ex, s).await
    }
    async fn get_dated(
        &self,
        ex: &Exchange,
        s: &str,
    ) -> Result<Option<bazaar_core::ports::InstrumentSnapshot>, RepoErr> {
        if s == self.1 {
            return Err(RepoErr::Unavailable);
        }
        self.0.get_dated(ex, s).await
    }
    async fn next_expiry(
        &self,
        ex: &Exchange,
        u: &str,
        k: &InstrumentType,
        d: chrono::NaiveDate,
    ) -> Result<Option<chrono::NaiveDate>, RepoErr> {
        self.0.next_expiry(ex, u, k, d).await
    }
    async fn is_cash_fno(&self, s: &str) -> Result<bool, RepoErr> {
        self.0.is_cash_fno(s).await
    }
    async fn last_fetched_on(&self) -> Result<Option<chrono::NaiveDate>, RepoErr> {
        self.0.last_fetched_on().await
    }
    async fn ping(&self) -> Result<(), RepoErr> {
        self.0.ping().await
    }
}

impl InstrumentHistoryRepo for FlakyGet<'_> {
    async fn snapshots_between(
        &self,
        ex: &Exchange,
        s: &str,
        from: chrono::NaiveDate,
        to: chrono::NaiveDate,
    ) -> Result<Vec<bazaar_core::ports::InstrumentSnapshot>, RepoErr> {
        self.0.snapshots_between(ex, s, from, to).await
    }
}

#[tokio::test]
async fn a_store_read_error_refuses_that_symbol_and_the_warning_names_the_store() {
    let (_d, cfg, store) = setup(&["TESTEQ", "BROKEN"]).await;
    let repo = FlakyGet(&store, "BROKEN");
    let (snap, w) = InstrumentSnapshot::load(&repo, cfg.path(), &clock(6)).await;
    assert!(snap.spec("TESTEQ").is_some());
    assert_eq!(snap.spec("BROKEN"), None);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].starts_with("instrument store read failed for 1"),
        "{w:?}"
    );
}
