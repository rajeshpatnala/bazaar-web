//! AC-119 (slice 9a1h, RISK-320-1): at start, specs load for every held paper symbol as well as
//! the watchlist. A held symbol off every watchlist, or gone from the current master, serves
//! exits only. Temp SQLite files and a fixture calendar; nothing real is read.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fmt::Write as _;

use bazaar_cli::compose::open_store;
use bazaar_cli::specs::{
    HELD_NAMES_PER_LINE, HeldSymbols, InstrumentSnapshot, MAX_HELD, MAX_SPECS, SpecWarning,
};
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::ports::{
    InstrumentHistoryRepo, InstrumentRepo, InstrumentSnapshot as DatedRow, RepoError, UpsertSummary,
};
use bazaar_core::testutil::{FakeClock, fixture_path};
use bazaar_paper::executor::SpecSource;
use bazaar_paper::fill::{InstrumentSpec, SpecFreshness};
use bazaar_store::SqliteStore;
use chrono::{NaiveDate, TimeZone};
use chrono_tz::Asia::Kolkata;
use rust_decimal::Decimal;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{ConnectOptions, Connection, Row};

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 1, d).unwrap()
}

fn clock_at(d: u32, hour: u32, minute: u32) -> FakeClock {
    FakeClock::at(
        Kolkata
            .with_ymd_and_hms(2026, 1, d, hour, minute, 0)
            .unwrap(),
    )
}

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// An NSE equity row.
fn eq(symbol: &str, lot: u32, tick: &str) -> Instrument {
    let token = symbol
        .bytes()
        .fold(1, |a, b| a * 31 % 1_000_003 + u32::from(b));
    Instrument {
        instrument_token: token.into(),
        exchange_token: token.into(),
        tradingsymbol: symbol.into(),
        name: symbol.into(),
        exchange: Exchange::Nse,
        instrument_type: InstrumentType::Equity,
        segment: "NSE".into(),
        expiry: None,
        strike: None,
        tick_size: dec(tick),
        lot_size: lot,
    }
}

fn read(held: &[&str]) -> HeldSymbols {
    HeldSymbols::Read(held.iter().map(|s| (*s).to_owned()).collect())
}

struct Env {
    dir: tempfile::TempDir,
    store: SqliteStore,
}

impl Env {
    /// A temp config dir (fixture calendar, one watchlist) and a temp store holding `imports`,
    /// oldest first.
    async fn new(watch: &[&str], imports: &[(u32, Vec<Instrument>)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::copy(
            fixture_path("config/calendar.toml"),
            dir.path().join("calendar.toml"),
        )
        .unwrap();
        let store = open_store(&dir.path().join("t.db")).await.unwrap();
        for (d, rows) in imports {
            store.upsert_instruments(rows, day(*d)).await.unwrap();
        }
        let env = Self { dir, store };
        env.watchlists(&[watch]);
        env
    }

    fn watchlists(&self, lists: &[&[&str]]) {
        let mut text =
            "schema_version = 1\nverified_on = \"2026-01-05\"\nsource = \"test\"\n".to_owned();
        for (i, list) in lists.iter().enumerate() {
            let symbols: Vec<_> = list.iter().map(|s| format!("\"{s}\"")).collect();
            write!(
                text,
                "[[watchlist]]\nname = \"w{i}\"\nsymbols = [{}]\n",
                symbols.join(",")
            )
            .unwrap();
        }
        std::fs::write(self.dir.path().join("watchlists.toml"), text).unwrap();
    }

    /// 10:00 IST on January `today`.
    async fn load(&self, today: u32, held: &[&str]) -> (InstrumentSnapshot, Vec<SpecWarning>) {
        self.load_with(today, read(held)).await
    }

    async fn load_with(
        &self,
        today: u32,
        held: HeldSymbols,
    ) -> (InstrumentSnapshot, Vec<SpecWarning>) {
        InstrumentSnapshot::load_held(&self.store, self.dir.path(), &clock_at(today, 10, 0), held)
            .await
    }

    /// Every stored master row, snapshot row and import log line, with lot and tick.
    async fn tables(&self) -> Vec<String> {
        let mut c = SqliteConnectOptions::new()
            .filename(self.dir.path().join("t.db"))
            .connect()
            .await
            .unwrap();
        let rows = sqlx::query(
            "SELECT 'master '||fetched_on||' '||tradingsymbol||' '||lot_size||' '||tick_size \
                 AS r FROM instruments \
             UNION ALL SELECT 'snapshot '||fetched_on||' '||tradingsymbol||' '||lot_size||' '\
                 ||tick_size FROM instrument_snapshots \
             UNION ALL SELECT 'import '||fetched_on||' '||row_count FROM instrument_imports \
             ORDER BY r",
        )
        .fetch_all(&mut c)
        .await
        .unwrap();
        c.close().await.unwrap();
        rows.iter().map(|r| r.get("r")).collect()
    }

    /// Damages stored rows: `UPDATE instrument_snapshots SET <set>` for DROPPED on day 5.
    async fn damage_dropped(&self, set: &'static str) {
        let mut c = SqliteConnectOptions::new()
            .filename(self.dir.path().join("t.db"))
            .connect()
            .await
            .unwrap();
        let done = sqlx::query(set).execute(&mut c).await.unwrap();
        assert!(done.rows_affected() > 0, "setup: {set} changed nothing");
        c.close().await.unwrap();
    }
}

fn figures(s: &InstrumentSpec) -> (u32, Decimal, SpecFreshness) {
    (s.lot_size, s.tick_size, s.freshness)
}

fn freshness(snap: &InstrumentSnapshot, symbol: &str) -> Option<SpecFreshness> {
    snap.spec(symbol).map(|s| s.freshness)
}

/// The symbols of every `HeldNoSpec` and `WatchedNoSpec` warning, sorted.
fn named(w: &[SpecWarning]) -> Vec<String> {
    let mut names = Vec::new();
    for w in w.iter().filter(|w| {
        matches!(
            w,
            SpecWarning::HeldNoSpec(..) | SpecWarning::WatchedNoSpec(..)
        )
    }) {
        let symbols = w.log_fields().symbols.clone();
        names.extend(
            symbols
                .split(',')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty()),
        );
    }
    names.sort();
    names
}

/// Today's master (day 6) with a watched symbol and one on no watchlist.
fn today_master() -> Vec<(u32, Vec<Instrument>)> {
    vec![(6, vec![eq("WATCHED", 1, "0.05"), eq("OFFLIST", 5, "0.10")])]
}

/// DROPPED was in the master on day 2 (lot 1) and day 5 (lot 2, tick 0.10); day 6 lacks it, so
/// `get` no longer has it.
fn dropped_master() -> Vec<(u32, Vec<Instrument>)> {
    vec![
        (2, vec![eq("WATCHED", 1, "0.05"), eq("DROPPED", 1, "0.05")]),
        (5, vec![eq("WATCHED", 1, "0.05"), eq("DROPPED", 2, "0.10")]),
        (6, vec![eq("WATCHED", 1, "0.05"), eq("OFFLIST", 5, "0.10")]),
    ]
}

/// AC-119: a held symbol on no watchlist gets the spec its master row gives, marked exit-only
/// although the master is fresh, today and on the next date; the watched one stays normal. A
/// symbol not held and not watched has no spec.
#[tokio::test]
async fn held_symbol_off_watchlist_loads_exit_only() {
    let env = Env::new(&["WATCHED"], &today_master()).await;

    let (snap, w) = env.load(6, &[]).await;
    assert_eq!(snap.spec("OFFLIST"), None, "control: not held, not watched");
    assert_eq!(snap.len(), 1);
    assert!(w.is_empty(), "{w:?}");

    let (snap, w) = env.load(6, &["OFFLIST"]).await;
    let watched = snap.spec("WATCHED").unwrap();
    assert_eq!(figures(&watched), (1, dec("0.05"), SpecFreshness::Fresh));
    let held = InstrumentSpec {
        lot_size: 5,
        tick_size: dec("0.10"),
        freshness: SpecFreshness::ExitOnly,
        ..watched
    };
    assert_eq!(snap.spec("OFFLIST"), Some(held.clone()));
    for on in [day(6), day(7)] {
        assert_eq!(snap.spec_on("OFFLIST", on), Some(held.clone()), "{on}");
    }
    assert_eq!(snap.len(), 2);
    assert!(w.is_empty(), "{w:?}");
}

/// AC-119: `ExitOnly` wins over `Stale` and never widens, for a symbol off the watchlist and for
/// a dropped one.
#[tokio::test]
async fn ac119_exit_only_stays_exit_only_on_a_later_date_and_a_stale_master() {
    let env = Env::new(&["WATCHED"], &dropped_master()).await;
    let (snap, _) = env.load(20, &["OFFLIST", "DROPPED"]).await;
    for symbol in ["OFFLIST", "DROPPED"] {
        for on in [day(20), day(21)] {
            assert_eq!(
                snap.spec_on(symbol, on).map(|s| s.freshness),
                Some(SpecFreshness::ExitOnly),
                "{symbol} {on}"
            );
        }
    }
    assert_eq!(freshness(&snap, "WATCHED"), Some(SpecFreshness::Stale));
}

/// AC-119, every held symbol: two off the watchlist both load, not only the first.
#[tokio::test]
async fn ac119_every_held_symbol_gets_a_spec() {
    let rows = vec![
        eq("WATCHED", 1, "0.05"),
        eq("OFFLIST", 5, "0.10"),
        eq("OFFTWO", 2, "0.05"),
    ];
    let env = Env::new(&["WATCHED"], &[(6, rows)]).await;
    let (snap, _) = env.load(6, &["OFFLIST", "OFFTWO"]).await;
    for s in ["OFFLIST", "OFFTWO"] {
        assert_eq!(freshness(&snap, s), Some(SpecFreshness::ExitOnly), "{s}");
    }
    assert_eq!(snap.len(), 3);
}

/// AC-119: the symbol left the master. Its spec comes from the LATEST snapshot that has it
/// (lot 2, tick 0.10 of day 5, not day 2's), exit-only.
#[tokio::test]
async fn held_symbol_dropped_from_master_loads_exit_only_from_last_snapshot() {
    let env = Env::new(&["WATCHED"], &dropped_master()).await;
    let (snap, w) = env.load(6, &["DROPPED"]).await;
    let spec = snap.spec("DROPPED").expect("loaded from the snapshot");
    assert_eq!(figures(&spec), (2, dec("0.10"), SpecFreshness::ExitOnly));
    assert_eq!(freshness(&snap, "WATCHED"), Some(SpecFreshness::Fresh));
    assert_eq!(snap.len(), 2);
    assert!(named(&w).is_empty(), "{w:?}");
}

/// AC-119: the lookup date is the IST date. At 00:30 IST on day 7 (still day 6 in UTC) the
/// day-6 snapshot is the latest one that has the symbol.
#[tokio::test]
async fn ac119_snapshot_date_is_the_ist_date() {
    let env = Env::new(
        &["WATCHED"],
        &[
            (5, vec![eq("WATCHED", 1, "0.05"), eq("DROPPED", 1, "0.05")]),
            (6, vec![eq("WATCHED", 1, "0.05"), eq("DROPPED", 2, "0.10")]),
            (7, vec![eq("WATCHED", 1, "0.05")]),
        ],
    )
    .await;
    let (snap, _) = InstrumentSnapshot::load_held(
        &env.store,
        env.dir.path(),
        &clock_at(7, 0, 30),
        read(&["DROPPED"]),
    )
    .await;
    assert_eq!(
        snap.spec("DROPPED").as_ref().map(figures),
        Some((2, dec("0.10"), SpecFreshness::ExitOnly))
    );
}

/// AC-119: dropped wins over watchlisted. One spec, exit-only.
#[tokio::test]
async fn ac119_held_watchlist_symbol_dropped_from_master_is_exit_only() {
    let env = Env::new(&["WATCHED", "DROPPED"], &dropped_master()).await;
    let (snap, _) = env.load(6, &["DROPPED"]).await;
    let spec = snap.spec("DROPPED").expect("loaded from the snapshot");
    assert_eq!(figures(&spec), (2, dec("0.10"), SpecFreshness::ExitOnly));
    assert_eq!(snap.len(), 2);
}

/// AC-119: a symbol in no snapshot gets no spec and `HeldNoSpec` names exactly it (never the
/// ones that loaded).
#[tokio::test]
async fn ac119_held_symbol_in_no_snapshot_has_no_spec_and_is_named() {
    let env = Env::new(&["WATCHED"], &today_master()).await;

    let (snap, w) = env.load(6, &["GHOST", "OFFLIST"]).await;
    assert_eq!(snap.spec("GHOST"), None);
    assert_eq!(named(&w), ["GHOST"], "{w:?}");
    assert!(snap.spec("OFFLIST").is_some());
    assert!(snap.spec("WATCHED").is_some());
    assert_eq!(snap.len(), 2);

    let (_, w) = env.load(6, &["PHANTOM", "OFFLIST", "GHOST"]).await;
    assert_eq!(named(&w), ["GHOST", "PHANTOM"], "{w:?}");
}

/// AC-119: the latest snapshot decides and passes the same `map_row` checks. Lot 0, tick 0, a
/// non-equity type, an expiry or a strike: no spec, named, and the older good row is not used.
#[tokio::test]
async fn ac119_dropped_symbol_whose_last_snapshot_fails_map_row_is_named() {
    for damage in [
        "UPDATE instrument_snapshots SET lot_size = 0 \
         WHERE tradingsymbol = 'DROPPED' AND fetched_on = '2026-01-05'",
        "UPDATE instrument_snapshots SET tick_size = '0' \
         WHERE tradingsymbol = 'DROPPED' AND fetched_on = '2026-01-05'",
        "UPDATE instrument_snapshots SET instrument_type = 'FUT' \
         WHERE tradingsymbol = 'DROPPED' AND fetched_on = '2026-01-05'",
        "UPDATE instrument_snapshots SET expiry = '2026-01-29' \
         WHERE tradingsymbol = 'DROPPED' AND fetched_on = '2026-01-05'",
        "UPDATE instrument_snapshots SET strike = '100' \
         WHERE tradingsymbol = 'DROPPED' AND fetched_on = '2026-01-05'",
    ] {
        let env = Env::new(&["WATCHED"], &dropped_master()).await;
        env.damage_dropped(damage).await;
        let (snap, w) = env.load(6, &["DROPPED", "OFFLIST"]).await;
        assert_eq!(snap.spec("DROPPED"), None, "{damage}");
        assert_eq!(named(&w), ["DROPPED"], "{damage}: {w:?}");
        assert_eq!(freshness(&snap, "OFFLIST"), Some(SpecFreshness::ExitOnly));
        assert!(snap.spec("WATCHED").is_some(), "{damage}");
    }
}

/// AC-119: a held symbol whose CURRENT master row fails `map_row` gets no spec and is named; an
/// older good snapshot is not used instead.
#[tokio::test]
async fn ac119_held_symbol_whose_current_row_fails_map_row_is_named() {
    let mut future = eq("OFFLIST", 5, "0.10");
    future.instrument_type = InstrumentType::Future;
    future.expiry = Some(day(29));
    let env = Env::new(
        &["WATCHED"],
        &[
            (5, vec![eq("WATCHED", 1, "0.05"), eq("OFFLIST", 5, "0.10")]),
            (6, vec![eq("WATCHED", 1, "0.05"), future]),
        ],
    )
    .await;
    let (snap, w) = env.load(6, &["OFFLIST"]).await;
    assert_eq!(snap.spec("OFFLIST"), None);
    assert_eq!(named(&w), ["OFFLIST"], "{w:?}");
    assert!(snap.spec("WATCHED").is_some());
}

/// AC-119: an unreadable snapshot row names its symbol, leaks no stored text and stops nothing
/// else.
#[tokio::test]
async fn ac119_unreadable_snapshot_names_the_symbol_and_the_rest_still_load() {
    let env = Env::new(&["WATCHED"], &dropped_master()).await;
    env.damage_dropped(
        "UPDATE instrument_snapshots SET tick_size = 'junk' \
         WHERE tradingsymbol = 'DROPPED' AND fetched_on = '2026-01-05'",
    )
    .await;
    let (snap, w) = env.load(6, &["DROPPED", "OFFLIST"]).await;
    assert_eq!(snap.spec("DROPPED"), None);
    assert_eq!(named(&w), ["DROPPED"], "{w:?}");
    assert!(w.iter().all(|w| !w.to_string().contains("junk")), "{w:?}");
    assert!(snap.spec("OFFLIST").is_some());
    assert!(snap.spec("WATCHED").is_some());
}

/// The real store, except that reading `get` or the history of one symbol fails.
struct Flaky<'a> {
    inner: &'a SqliteStore,
    get_fails: &'static str,
    history_fails: &'static str,
}

impl InstrumentRepo for Flaky<'_> {
    async fn upsert_instruments(
        &self,
        rows: &[Instrument],
        on: NaiveDate,
    ) -> Result<UpsertSummary, RepoError> {
        self.inner.upsert_instruments(rows, on).await
    }
    async fn get(&self, e: &Exchange, s: &str) -> Result<Option<Instrument>, RepoError> {
        if s == self.get_fails {
            return Err(RepoError::Other);
        }
        self.inner.get(e, s).await
    }
    async fn get_dated(&self, e: &Exchange, s: &str) -> Result<Option<DatedRow>, RepoError> {
        if s == self.get_fails {
            return Err(RepoError::Other);
        }
        self.inner.get_dated(e, s).await
    }
    async fn next_expiry(
        &self,
        e: &Exchange,
        u: &str,
        k: &InstrumentType,
        on: NaiveDate,
    ) -> Result<Option<NaiveDate>, RepoError> {
        self.inner.next_expiry(e, u, k, on).await
    }
    async fn is_cash_fno(&self, s: &str) -> Result<bool, RepoError> {
        self.inner.is_cash_fno(s).await
    }
    async fn last_fetched_on(&self) -> Result<Option<NaiveDate>, RepoError> {
        self.inner.last_fetched_on().await
    }
    async fn ping(&self) -> Result<(), RepoError> {
        self.inner.ping().await
    }
}

impl InstrumentHistoryRepo for Flaky<'_> {
    async fn snapshots_between(
        &self,
        e: &Exchange,
        s: &str,
        from: NaiveDate,
        to: NaiveDate,
    ) -> Result<Vec<DatedRow>, RepoError> {
        if s == self.history_fails {
            return Err(RepoError::Other);
        }
        self.inner.snapshots_between(e, s, from, to).await
    }
}

/// AC-119: a store read error for one held symbol never leaves it with a normal spec (here it
/// is dropped but still on a watchlist, with its old row readable through `get`); it is named,
/// and the other held symbol loads.
#[tokio::test]
async fn ac119_held_symbol_read_error_is_named_and_never_a_normal_spec() {
    let env = Env::new(&["WATCHED", "DROPPED"], &dropped_master()).await;
    for (get_fails, history_fails) in [("DROPPED", "DROPPED"), ("", "DROPPED")] {
        let repo = Flaky {
            inner: &env.store,
            get_fails,
            history_fails,
        };
        let (snap, w) = InstrumentSnapshot::load_held(
            &repo,
            env.dir.path(),
            &clock_at(6, 10, 0),
            read(&["DROPPED", "OFFLIST"]),
        )
        .await;
        assert_eq!(snap.spec("DROPPED"), None, "get fails: {get_fails:?}");
        assert!(named(&w).contains(&"DROPPED".to_owned()), "{w:?}");
        assert_eq!(freshness(&snap, "OFFLIST"), Some(SpecFreshness::ExitOnly));
        assert_eq!(freshness(&snap, "WATCHED"), Some(SpecFreshness::Fresh));
    }
}

/// AC-119: positions that cannot be read are said so at start, and the watchlist specs still
/// load, exit-only (RISK-327-1, tech lead 2026-12-11). An empty list of positions is not that
/// case and warns nothing.
#[tokio::test]
async fn held_symbols_unreadable_named_at_start() {
    let env = Env::new(&["WATCHED"], &today_master()).await;

    let (snap, w) = env.load_with(6, HeldSymbols::Unreadable).await;
    assert_eq!(
        snap.spec("WATCHED").as_ref().map(figures),
        Some((1, dec("0.05"), SpecFreshness::ExitOnly))
    );
    assert_eq!(snap.len(), 1);
    assert_eq!(w, [SpecWarning::HeldPositionsUnreadable]);

    let (snap, w) = env.load(6, &[]).await;
    assert_eq!(snap.len(), 1);
    assert!(w.is_empty(), "{w:?}");
}

/// RISK-327-1, AC-511: with the held positions unknown, every loaded spec is exit-only on every
/// date: a fresh watched one, and a watched one gone from the master, which gets its latest
/// snapshot's lot and tick although the normal load has no spec for it.
#[tokio::test]
async fn unreadable_held_loads_every_spec_exit_only() {
    let env = Env::new(&["WATCHED", "DROPPED"], &dropped_master()).await;
    let (normal, _) = env.load(6, &[]).await;
    assert_eq!(
        freshness(&normal, "WATCHED"),
        Some(SpecFreshness::Fresh),
        "setup"
    );
    assert_eq!(normal.spec("DROPPED"), None, "setup");

    let (snap, w) = env.load_with(6, HeldSymbols::Unreadable).await;
    let want = normal.spec("WATCHED").map(|spec| InstrumentSpec {
        freshness: SpecFreshness::ExitOnly,
        ..spec
    });
    assert_eq!(snap.spec("WATCHED"), want);
    for on in [day(6), day(7)] {
        assert_eq!(snap.spec_on("WATCHED", on), want, "{on}");
    }
    // The day-5 snapshot's figures, not day 2's (lot 1, tick 0.05).
    let dropped = Some((2, dec("0.10"), SpecFreshness::ExitOnly));
    assert_eq!(snap.spec("DROPPED").as_ref().map(figures), dropped);
    for on in [day(6), day(7)] {
        let got = snap.spec_on("DROPPED", on);
        assert_eq!(got.as_ref().map(figures), dropped, "{on}");
    }
    assert_eq!(snap.len(), 2);
    assert!(w.contains(&SpecWarning::HeldPositionsUnreadable), "{w:?}");
}

/// AC-119: held and watched is one normal spec, even on two watchlists and held twice (two
/// products). On a stale master it is stale, as any watched symbol.
#[tokio::test]
async fn ac119_held_symbol_on_a_watchlist_gets_one_normal_spec() {
    let env = Env::new(&["WATCHED"], &today_master()).await;
    env.watchlists(&[&["WATCHED"], &["WATCHED"]]);
    let (snap, w) = env.load(6, &["WATCHED", "WATCHED"]).await;
    assert_eq!(
        snap.spec("WATCHED").as_ref().map(figures),
        Some((1, dec("0.05"), SpecFreshness::Fresh))
    );
    assert_eq!(snap.len(), 1);
    assert!(w.is_empty(), "{w:?}");

    let (snap, _) = env.load(20, &["WATCHED"]).await;
    assert_eq!(freshness(&snap, "WATCHED"), Some(SpecFreshness::Stale));
    assert_eq!(snap.len(), 1);
}

/// AC-119: an unreadable watchlist file never takes a held symbol's exit away.
#[tokio::test]
async fn ac119_held_symbols_load_exit_only_when_watchlists_are_unreadable() {
    let env = Env::new(&["WATCHED"], &dropped_master()).await;
    std::fs::remove_file(env.dir.path().join("watchlists.toml")).unwrap();
    let (snap, w) = env.load(6, &["OFFLIST", "DROPPED"]).await;
    for s in ["OFFLIST", "DROPPED"] {
        assert_eq!(freshness(&snap, s), Some(SpecFreshness::ExitOnly), "{s}");
    }
    assert_eq!(snap.spec("WATCHED"), None);
    assert!(w.contains(&SpecWarning::WatchlistsUnreadable), "{w:?}");
}

fn watch_of(n: usize) -> Vec<String> {
    let mut watch = vec!["WATCHED".to_owned()];
    watch.extend((1..n).map(|i| format!("S{i}")));
    watch
}

/// AC-119: more than `MAX_SPECS` watchlist symbols: the warning stays and held symbols still
/// load exit-only.
#[tokio::test]
async fn ac119_held_symbols_load_exit_only_when_watchlists_are_over_the_cap() {
    let watch = watch_of(MAX_SPECS + 1);
    let watch: Vec<&str> = watch.iter().map(String::as_str).collect();
    let env = Env::new(&[], &dropped_master()).await;
    // Two lists: one list over `MAX_SYMBOLS_PER_WATCHLIST` (= MAX_SPECS) is an unreadable file.
    let (a, b) = watch.split_at(watch.len() / 2);
    env.watchlists(&[a, b]);
    let (snap, w) = env.load(6, &["OFFLIST", "DROPPED"]).await;
    assert!(w.contains(&SpecWarning::TooManyWatchlistSymbols), "{w:?}");
    for s in ["OFFLIST", "DROPPED"] {
        assert_eq!(freshness(&snap, s), Some(SpecFreshness::ExitOnly), "{s}");
    }
    assert_eq!(snap.spec("WATCHED"), None);
}

/// AC-119: the watchlist cap never drops a held symbol: exactly `MAX_SPECS` watched plus one
/// held off the list load both.
#[tokio::test]
async fn ac119_held_symbol_does_not_count_against_the_watchlist_cap() {
    let watch = watch_of(MAX_SPECS);
    let watch: Vec<&str> = watch.iter().map(String::as_str).collect();
    let env = Env::new(&watch, &today_master()).await;
    let (snap, w) = env.load(6, &["OFFLIST"]).await;
    assert!(!w.contains(&SpecWarning::TooManyWatchlistSymbols), "{w:?}");
    assert_eq!(freshness(&snap, "WATCHED"), Some(SpecFreshness::Fresh));
    assert_eq!(freshness(&snap, "OFFLIST"), Some(SpecFreshness::ExitOnly));
}

/// AC-119: past `MAX_HELD` the first `MAX_HELD` in symbol order load and the rest are named,
/// never all dropped. The list is handed over in reverse order. SEC-327-1: the names come in
/// several log lines of at most `HELD_NAMES_PER_LINE` each, so no line grows without limit.
#[tokio::test]
async fn ac119_held_symbols_past_the_bound_are_named_and_the_first_load() {
    let n = MAX_HELD + HELD_NAMES_PER_LINE + 1;
    let symbols: Vec<String> = (0..n).map(|i| format!("H{i:06}")).collect();
    let mut rows: Vec<Instrument> = symbols.iter().map(|s| eq(s, 1, "0.05")).collect();
    rows.push(eq("WATCHED", 1, "0.05"));
    let env = Env::new(&["WATCHED"], &[(6, rows)]).await;
    let held = HeldSymbols::Read(symbols.iter().rev().cloned().collect());
    let (snap, w) = env.load_with(6, held).await;
    let (first, rest) = symbols.split_at(MAX_HELD);
    for s in first {
        assert_eq!(freshness(&snap, s), Some(SpecFreshness::ExitOnly), "{s}");
    }
    for s in rest {
        assert_eq!(snap.spec(s), None, "{s}");
    }
    assert_eq!(named(&w), rest, "{w:?}");
    assert_eq!(freshness(&snap, "WATCHED"), Some(SpecFreshness::Fresh));
    let lines: Vec<_> = (w.iter())
        .filter(|w| matches!(w, SpecWarning::HeldNoSpec(..)))
        .map(SpecWarning::log_fields)
        .collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    for f in &lines {
        assert!(f.symbols.split(',').count() <= HELD_NAMES_PER_LINE, "{f:?}");
    }
}

/// AC-119: a never-fetched master, or no calendar, still gives no specs at all (no snapshot
/// fallback), and every held symbol is named.
#[tokio::test]
async fn ac119_unavailable_master_gives_no_specs_and_names_every_held_symbol() {
    let never_fetched = Env::new(&["WATCHED"], &[]).await;
    let no_calendar = Env::new(&["WATCHED"], &dropped_master()).await;
    std::fs::remove_file(no_calendar.dir.path().join("calendar.toml")).unwrap();

    for env in [never_fetched, no_calendar] {
        let (snap, w) = env.load(6, &["OFFLIST", "DROPPED"]).await;
        assert!(snap.is_empty());
        assert!(
            w.iter()
                .any(|w| matches!(w, SpecWarning::MasterUnavailable(..))),
            "{w:?}"
        );
        assert_eq!(named(&w), ["DROPPED", "OFFLIST"], "{w:?}");
    }
}

/// AC-119 (C5, L4): held names are stored text. One outside the ledger symbol charset or length
/// gets no spec and is counted, never echoed; a valid name beside it is still named.
#[tokio::test]
async fn ac119_held_symbol_names_in_warnings_are_checked_before_they_are_shown() {
    let env = Env::new(&["WATCHED"], &today_master()).await;
    let long = "Q".repeat(500);
    let bad = [
        "BAD\nFORGEDLINE",
        "BAD\u{1b}[31mRED",
        "BAD,SPLITNAME",
        long.as_str(),
    ];

    let (snap, w) = env.load(6, &bad).await;
    assert_eq!(snap.len(), 1);
    let warning = w
        .iter()
        .find(|w| matches!(w, SpecWarning::HeldNoSpec(..)))
        .expect("counted, not silent");
    assert_eq!(warning.log_fields().count, bad.len());

    let mut held = bad.to_vec();
    held.push("M&M-X");
    let (_, w) = env.load(6, &held).await;
    assert_eq!(named(&w), ["M&M-X"], "{w:?}");
    for w in &w {
        let f = w.log_fields();
        let shown = format!("{w} {} {} {}", f.message, f.reason, f.symbols);
        for raw in ["BAD", "FORGEDLINE", "SPLITNAME", "QQQQ", "\u{1b}", "\n"] {
            assert!(!shown.contains(raw), "{raw:?} echoed: {shown:?}");
        }
    }
}

/// AC-119 (pre-pr): the IST and UTC dates pick different rows. At 00:30 IST on day 7 the IST
/// row (day 7, lot 2) is used; the UTC date (day 6) would give lot 1.
#[tokio::test]
async fn ac119_snapshot_date_is_the_ist_date_not_the_utc_date() {
    let env = Env::new(
        &["WATCHED"],
        &[
            (6, vec![eq("WATCHED", 1, "0.05"), eq("DROPPED", 1, "0.05")]),
            (7, vec![eq("WATCHED", 1, "0.05"), eq("DROPPED", 2, "0.10")]),
        ],
    )
    .await;
    let clock = clock_at(7, 0, 30);
    let (snap, _) =
        InstrumentSnapshot::load_held(&env.store, env.dir.path(), &clock, read(&["DROPPED"])).await;
    assert_eq!(
        snap.spec("DROPPED").as_ref().map(figures),
        Some((2, dec("0.10"), SpecFreshness::ExitOnly))
    );
}

/// AC-119 (pre-pr): a held name failing the ledger rule (65 bytes; the rule allows 64) loses even
/// the spec its watchlist gave, and is counted, not named.
#[tokio::test]
async fn ac119_bad_held_name_on_a_watchlist_gets_no_spec() {
    let long = "L".repeat(65);
    let rows = vec![eq("WATCHED", 1, "0.05"), eq(&long, 1, "0.05")];
    let env = Env::new(&["WATCHED", &long], &[(6, rows)]).await;
    let (snap, _) = env.load(6, &[]).await;
    assert!(
        snap.spec(&long).is_some(),
        "setup: watched and in the master"
    );

    let (snap, w) = env.load(6, &[&long]).await;
    assert_eq!(snap.spec(&long), None);
    assert!(w.contains(&SpecWarning::HeldNoSpec(vec![], 1)), "{w:?}");
}

/// `load_held` with unreadable positions through `Flaky`, at 10:00 IST on day 6.
async fn unreadable_flaky(
    env: &Env,
    get_fails: &'static str,
    history_fails: &'static str,
) -> (InstrumentSnapshot, Vec<SpecWarning>) {
    let repo = Flaky {
        inner: &env.store,
        get_fails,
        history_fails,
    };
    let clock = clock_at(6, 10, 0);
    InstrumentSnapshot::load_held(&repo, env.dir.path(), &clock, HeldSymbols::Unreadable).await
}

/// WATCHED is still exit-only, the unreadable positions are still said, and no watched name is
/// called held (CR-332-1).
fn assert_unreadable(snap: &InstrumentSnapshot, w: &[SpecWarning]) {
    assert_eq!(freshness(snap, "WATCHED"), Some(SpecFreshness::ExitOnly));
    assert!(w.contains(&SpecWarning::HeldPositionsUnreadable), "{w:?}");
    assert!(
        !w.iter().any(|w| matches!(w, SpecWarning::HeldNoSpec(..))),
        "{w:?}"
    );
}

/// AC-511: a dropped watched symbol whose latest snapshot is unusable or unreadable gets no spec
/// (never the good day-2 row) and is named, as is one that was never in the master.
#[tokio::test]
async fn unreadable_held_dropped_symbol_without_a_usable_snapshot_is_named() {
    for (damage, history_fails) in [
        (
            Some(
                "UPDATE instrument_snapshots SET lot_size = 0 \
                 WHERE tradingsymbol = 'DROPPED' AND fetched_on = '2026-01-05'",
            ),
            "",
        ),
        (
            Some(
                "UPDATE instrument_snapshots SET tick_size = '0' \
                 WHERE tradingsymbol = 'DROPPED' AND fetched_on = '2026-01-05'",
            ),
            "",
        ),
        (None, "DROPPED"),
    ] {
        let env = Env::new(&["WATCHED", "DROPPED", "NEVER"], &dropped_master()).await;
        if let Some(sql) = damage {
            env.damage_dropped(sql).await;
        }
        let (snap, w) = unreadable_flaky(&env, "", history_fails).await;
        assert_eq!(snap.spec("DROPPED"), None, "{damage:?}");
        assert_eq!(snap.spec("NEVER"), None);
        assert_eq!(named(&w), ["DROPPED", "NEVER"], "{damage:?}: {w:?}");
        assert_eq!(snap.len(), 1);
        assert_unreadable(&snap, &w);
    }
}

/// Days 2 and 5 hold GOOD and BADNEW beside WATCHED (day 5 adds OFFLIST); day 6 holds WATCHED
/// only.
fn three_dropped() -> Vec<(u32, Vec<Instrument>)> {
    let watched = || eq("WATCHED", 1, "0.05");
    let old = vec![watched(), eq("GOOD", 1, "0.05"), eq("BADNEW", 1, "0.05")];
    let latest = vec![
        watched(),
        eq("GOOD", 3, "0.20"),
        eq("BADNEW", 2, "0.10"),
        eq("OFFLIST", 5, "0.10"),
    ];
    vec![(2, old), (5, latest), (6, vec![watched()])]
}

/// AC-511: every dropped watched symbol with a good snapshot loads with its own figures, not only
/// the first; a dropped symbol on no watchlist gets nothing.
#[tokio::test]
async fn ac511_unreadable_loads_every_dropped_watched_symbol_and_no_other() {
    let env = Env::new(&["WATCHED", "GOOD", "BADNEW"], &three_dropped()).await;
    let (snap, w) = env.load_with(6, HeldSymbols::Unreadable).await;
    for (symbol, lot, tick) in [("GOOD", 3, "0.20"), ("BADNEW", 2, "0.10")] {
        let want = Some((lot, dec(tick), SpecFreshness::ExitOnly));
        assert_eq!(snap.spec(symbol).as_ref().map(figures), want, "{symbol}");
    }
    assert_eq!(snap.spec("OFFLIST"), None);
    assert_eq!(snap.len(), 3);
    assert!(named(&w).is_empty(), "{w:?}");
    // CR-332-1: both were counted before they got their exit-only spec, so the text may only
    // say that entries are refused.
    let unusable = SpecWarning::NoUsableSpec(2);
    assert!(w.contains(&unusable), "{w:?}");
    let message = unusable.log_fields().message;
    assert!(message.contains("refused for entry"), "{message}");
    assert_unreadable(&snap, &w);
}

/// AC-511: no usable latest row (damaged, or never listed) is no spec, never the older row; so is
/// a failed history read. Each is named and the good ones still load.
#[tokio::test]
async fn ac511_unreadable_dropped_symbol_without_a_usable_latest_row_gets_no_spec() {
    let env = Env::new(&["WATCHED", "GOOD", "BADNEW", "NEVER"], &three_dropped()).await;
    env.damage_dropped(
        "UPDATE instrument_snapshots SET lot_size = 0 \
         WHERE tradingsymbol = 'BADNEW' AND fetched_on = '2026-01-05'",
    )
    .await;

    let (snap, w) = env.load_with(6, HeldSymbols::Unreadable).await;
    assert_eq!(
        snap.spec("GOOD").as_ref().map(figures),
        Some((3, dec("0.20"), SpecFreshness::ExitOnly))
    );
    assert_eq!(snap.len(), 2);
    assert_eq!(named(&w), ["BADNEW", "NEVER"], "{w:?}");
    assert_unreadable(&snap, &w);

    let (snap, w) = unreadable_flaky(&env, "", "GOOD").await;
    assert_eq!(snap.spec("GOOD"), None);
    assert_eq!(named(&w), ["BADNEW", "GOOD", "NEVER"], "{w:?}");
    assert_unreadable(&snap, &w);
}

/// AC-511: a failed master read is not "missing from the master": no spec from the snapshot,
/// although the history is readable, and the symbol is named.
#[tokio::test]
async fn ac511_unreadable_master_row_read_error_gets_no_snapshot_spec() {
    let env = Env::new(&["WATCHED", "DROPPED"], &dropped_master()).await;
    let (snap, w) = unreadable_flaky(&env, "DROPPED", "").await;
    assert_eq!(snap.spec("DROPPED"), None);
    assert_eq!(named(&w), ["DROPPED"], "{w:?}");
    let failed = SpecWarning::StoreReadFailed(vec!["DROPPED".to_owned()]);
    assert!(w.contains(&failed), "{w:?}");
    assert_unreadable(&snap, &w);
}

/// AC-511 (SEC-327-1): the missing names come at most `HELD_NAMES_PER_LINE` per warning, and a
/// watchlist name failing the ledger rule is counted, never shown.
#[tokio::test]
async fn ac511_unreadable_missing_names_are_checked_and_bounded() {
    let missing: Vec<String> = (0..=HELD_NAMES_PER_LINE)
        .map(|i| format!("N{i:03}"))
        .collect();
    let mut watch: Vec<&str> = missing.iter().map(String::as_str).collect();
    watch.extend(["WATCHED", "BAD,SPLITNAME"]);
    let env = Env::new(&watch, &today_master()).await;

    let (snap, w) = env.load_with(6, HeldSymbols::Unreadable).await;
    assert_eq!(snap.len(), 1);
    assert_eq!(named(&w), missing, "{w:?}");
    let lines: Vec<(usize, usize)> = (w.iter())
        .filter_map(|w| match w {
            SpecWarning::WatchedNoSpec(names, others) => {
                let f = w.log_fields();
                assert_eq!(f.category, "watched_no_spec");
                assert!(f.message.contains("refused for entry"), "{}", f.message);
                Some((names.len(), *others))
            }
            _ => None,
        })
        .collect();
    assert_eq!(lines, [(HELD_NAMES_PER_LINE, 1), (1, 0)]);
    for w in &w {
        let f = w.log_fields();
        let shown = format!("{w} {} {} {}", f.message, f.reason, f.symbols);
        assert!(!shown.contains("SPLITNAME"), "echoed: {shown:?}");
    }
    assert_unreadable(&snap, &w);
}

/// AC-511: nothing comes from the snapshots when the master is unavailable (never fetched, or no
/// calendar) or the watchlists are over `MAX_SPECS`.
#[tokio::test]
async fn ac511_unreadable_with_unavailable_master_loads_nothing() {
    let never_fetched = Env::new(&["WATCHED", "DROPPED"], &[]).await;
    let no_calendar = Env::new(&["WATCHED", "DROPPED"], &dropped_master()).await;
    std::fs::remove_file(no_calendar.dir.path().join("calendar.toml")).unwrap();
    for env in [never_fetched, no_calendar] {
        let (snap, w) = env.load_with(6, HeldSymbols::Unreadable).await;
        assert!(snap.is_empty());
        assert!(
            w.iter()
                .any(|w| matches!(w, SpecWarning::MasterUnavailable(..))),
            "{w:?}"
        );
        assert!(w.contains(&SpecWarning::HeldPositionsUnreadable), "{w:?}");
    }

    let env = Env::new(&[], &dropped_master()).await;
    let mut watch = watch_of(MAX_SPECS);
    watch.push("DROPPED".to_owned());
    let watch: Vec<&str> = watch.iter().map(String::as_str).collect();
    let (a, b) = watch.split_at(watch.len() / 2);
    env.watchlists(&[a, b]);
    let (snap, w) = env.load_with(6, HeldSymbols::Unreadable).await;
    assert!(snap.is_empty());
    assert!(w.contains(&SpecWarning::TooManyWatchlistSymbols), "{w:?}");
    assert!(w.contains(&SpecWarning::HeldPositionsUnreadable), "{w:?}");
}

/// RISK-332-1, SEC-332-2: a same-day re-import that would erase a symbol's only snapshot (NEWCO,
/// first listed today) is refused and changes nothing. One that drops only OLDCO is accepted,
/// since day 2 has it with the same lot and tick, so both can still be sold.
#[tokio::test]
async fn same_day_reimport_dropping_symbol_keeps_held_exit_spec() {
    let watched = || eq("WATCHED", 1, "0.05");
    let newco = || eq("NEWCO", 5, "0.20");
    let env = Env::new(
        &["WATCHED"],
        &[
            (2, vec![watched(), eq("OLDCO", 2, "0.10")]),
            (5, vec![watched(), eq("OLDCO", 2, "0.10"), newco()]),
        ],
    )
    .await;
    let before = env.tables().await;

    let got = env.store.upsert_instruments(&[watched()], day(5)).await;

    assert_eq!(got, Err(RepoError::InvalidArgument("rows_dropped_today")));
    assert_eq!(env.tables().await, before);

    let done = env
        .store
        .upsert_instruments(&[watched(), newco()], day(5))
        .await
        .unwrap();
    assert_eq!(done.written, 2);
    assert_eq!(env.store.get(&Exchange::Nse, "OLDCO").await, Ok(None));
    let (snap, w) = env.load(5, &["OLDCO", "NEWCO"]).await;
    for (symbol, lot, tick) in [("OLDCO", 2, "0.10"), ("NEWCO", 5, "0.20")] {
        let want = Some((lot, dec(tick), SpecFreshness::ExitOnly));
        assert_eq!(snap.spec(symbol).as_ref().map(figures), want, "{symbol}");
    }
    assert!(named(&w).is_empty(), "{w:?}");
}
