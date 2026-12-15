//! AC-505 (slice 9a3): a watchlist symbol dropped from the instrument master (no `instruments`
//! row, or a row not dated the latest import day) gets no spec and is named, unless it is held
//! (then exit-only, AC-119) or may be held (positions unreadable, AC-511). Temp SQLite files and a
//! fixture calendar; nothing real is read. The buy refusal is in
//! `server/src/runtime/tests/dropped_master.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

use bazaar_cli::compose::open_store;
use bazaar_cli::specs::{HELD_NAMES_PER_LINE, HeldSymbols, InstrumentSnapshot, SpecWarning};
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::ports::{
    InstrumentHistoryRepo, InstrumentRepo, InstrumentSnapshot as DatedRow, RepoError, UpsertSummary,
};
use bazaar_core::testutil::{FakeClock, fixture_path};
use bazaar_paper::executor::SpecSource;
use bazaar_paper::fill::SpecFreshness::{self, ExitOnly, Fresh, Stale};
use bazaar_store::SqliteStore;
use chrono::{NaiveDate, TimeZone};
use chrono_tz::Asia::Kolkata;
use rust_decimal::Decimal;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{ConnectOptions, Connection};

/// November 2026: 17, 18 and 19 are the three import days.
fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 11, d).unwrap()
}

fn clock_on(d: u32) -> FakeClock {
    FakeClock::at(Kolkata.with_ymd_and_hms(2026, 11, d, 11, 0, 0).unwrap())
}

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
        tick_size: tick.parse().unwrap(),
        lot_size: lot,
    }
}

fn listed() -> Instrument {
    eq("LISTED", 1, "0.05")
}

fn read(held: &[&str]) -> HeldSymbols {
    HeldSymbols::Read(held.iter().map(|s| (*s).to_owned()).collect())
}

struct Env {
    dir: tempfile::TempDir,
    store: SqliteStore,
}

impl Env {
    /// A temp config dir (fixture calendar, one watchlist) and a store holding `imports`, oldest
    /// first. `watch` entries are written into TOML strings as they are.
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

    async fn sql(&self, statement: &str) -> u64 {
        let mut c = SqliteConnectOptions::new()
            .filename(self.dir.path().join("t.db"))
            .connect()
            .await
            .unwrap();
        let done = sqlx::query(sqlx::AssertSqlSafe(statement.to_owned()))
            .execute(&mut c)
            .await
            .unwrap();
        c.close().await.unwrap();
        done.rows_affected()
    }

    /// Dropped shape 1: no `instruments` row. (A replacing import may have removed it already.)
    async fn without_row(&self, symbol: &str) {
        self.sql(&format!(
            "DELETE FROM instruments WHERE tradingsymbol = '{symbol}'"
        ))
        .await;
        assert_eq!(self.store.get(&Exchange::Nse, symbol).await, Ok(None));
    }

    /// Dropped shape 2: the `instruments` row of day `d` is still there, older
    /// than the latest import. Written by SQL so it holds whether or not an import deletes rows.
    async fn leftover_row(&self, symbol: &str, d: u32) {
        let cols = "exchange, tradingsymbol, instrument_token, exchange_token, name, \
                    instrument_type, segment, expiry, strike, tick_size, lot_size, fetched_on";
        let on = day(d);
        let n = self
            .sql(&format!(
                "INSERT OR REPLACE INTO instruments ({cols}) SELECT {cols} FROM \
                 instrument_snapshots WHERE tradingsymbol = '{symbol}' AND fetched_on = '{on}'"
            ))
            .await;
        assert_eq!(n, 1, "setup: {symbol} leftover row");
    }

    async fn load(&self, today: u32, held: HeldSymbols) -> (InstrumentSnapshot, Vec<SpecWarning>) {
        InstrumentSnapshot::load_held(&self.store, self.dir.path(), &clock_on(today), held).await
    }
}

/// Imports of the 17th, 18th and 19th. `NOROW` and `LEFTOVER` are in the first two only, with
/// figures that differ between the two days. `NOROW` ends with no row. `LEFTOVER` ends with a row
/// dated the 18th whose lot and tick (9, 0.25) match no snapshot, so using the old row shows.
async fn dropped_env(watch: &[&str]) -> Env {
    let env = Env::new(
        watch,
        &[
            (
                17,
                vec![listed(), eq("NOROW", 1, "0.05"), eq("LEFTOVER", 1, "0.05")],
            ),
            (
                18,
                vec![listed(), eq("NOROW", 2, "0.10"), eq("LEFTOVER", 3, "0.15")],
            ),
            (19, vec![listed()]),
        ],
    )
    .await;
    env.without_row("NOROW").await;
    env.leftover_row("LEFTOVER", 18).await;
    let n = env
        .sql(
            "UPDATE instruments SET lot_size = 9, tick_size = '0.25' \
             WHERE tradingsymbol = 'LEFTOVER'",
        )
        .await;
    assert_eq!(n, 1, "setup: leftover figures");
    env
}

fn figures(snap: &InstrumentSnapshot, symbol: &str) -> Option<(u32, Decimal, SpecFreshness)> {
    snap.spec(symbol)
        .map(|s| (s.lot_size, s.tick_size, s.freshness))
}

fn want(lot: u32, tick: &str, f: SpecFreshness) -> (u32, Decimal, SpecFreshness) {
    (lot, tick.parse().unwrap(), f)
}

/// No spec today and none on the next date.
fn assert_no_spec(snap: &InstrumentSnapshot, symbol: &str) {
    assert_eq!(snap.spec(symbol), None, "{symbol}");
    assert_eq!(snap.spec_on(symbol, day(20)), None, "{symbol}");
}

fn not_in_master(w: &[SpecWarning]) -> Vec<&SpecWarning> {
    w.iter()
        .filter(|w| matches!(w, SpecWarning::NotInMaster(..)))
        .collect()
}

fn names_in<'a>(w: impl IntoIterator<Item = &'a SpecWarning>) -> Vec<String> {
    let mut names: Vec<String> = w
        .into_iter()
        .flat_map(|w| {
            let symbols = w.log_fields().symbols;
            symbols
                .split(',')
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect();
    names.sort();
    names
}

/// The names in every `NotInMaster` warning, sorted (a repeat stays visible).
fn dropped(w: &[SpecWarning]) -> Vec<String> {
    names_in(not_in_master(w))
}

fn held_no_spec(w: &[SpecWarning]) -> Vec<String> {
    names_in(
        w.iter()
            .filter(|w| matches!(w, SpecWarning::HeldNoSpec(..))),
    )
}

fn unavailable(w: &[SpecWarning]) -> bool {
    w.iter()
        .any(|w| matches!(w, SpecWarning::MasterUnavailable(..)))
}

/// AC-505: both shapes of "dropped", and a symbol never imported, get no spec and are named once
/// each; the listed one is Fresh. A symbol that IS in the latest import but is not an equity is
/// not "dropped": it stays in the old count, and the dropped ones are not counted there too.
#[tokio::test]
async fn watchlist_symbol_dropped_from_master_gets_no_spec() {
    let env = dropped_env(&[]).await;
    let mut future = eq("NOTEQ", 5, "0.10");
    future.instrument_type = InstrumentType::Future;
    future.expiry = Some(day(26));
    // Same day again with NOTEQ added; the two shapes are rebuilt after it.
    env.store
        .upsert_instruments(&[listed(), future], day(19))
        .await
        .unwrap();
    env.without_row("NOROW").await;
    env.leftover_row("LEFTOVER", 18).await;
    env.watchlists(&[
        &["LISTED", "NOROW", "LEFTOVER", "NEVER", "NOTEQ"],
        &["LEFTOVER"],
    ]);

    let (snap, w) = env.load(19, read(&[])).await;

    assert_eq!(figures(&snap, "LISTED"), Some(want(1, "0.05", Fresh)));
    for s in ["NOROW", "LEFTOVER", "NEVER", "NOTEQ"] {
        assert_no_spec(&snap, s);
    }
    assert_eq!(snap.len(), 1);
    assert_eq!(dropped(&w), ["LEFTOVER", "NEVER", "NOROW"], "{w:?}");
    let count: usize = not_in_master(&w).iter().map(|w| w.log_fields().count).sum();
    assert_eq!(count, 3, "{w:?}");
    assert!(w.contains(&SpecWarning::NoUsableSpec(1)), "{w:?}");
    assert!(held_no_spec(&w).is_empty(), "{w:?}");
}

/// AC-505 (L7): "dropped" compares the row with the import log, never with today. A week later the
/// master is stale: the listed symbol is Stale (not dropped), the leftover row still gets nothing.
#[tokio::test]
async fn ac505_dropped_is_judged_against_the_latest_import_not_the_clock() {
    let env = dropped_env(&["LISTED", "NOROW", "LEFTOVER"]).await;
    let (snap, w) = env.load(27, read(&[])).await;
    assert!(w.contains(&SpecWarning::MasterStale), "setup: {w:?}");
    assert_eq!(figures(&snap, "LISTED"), Some(want(1, "0.05", Stale)));
    assert_no_spec(&snap, "LEFTOVER");
    assert_no_spec(&snap, "NOROW");
    assert_eq!(dropped(&w), ["LEFTOVER", "NOROW"], "{w:?}");

    // 00:30 IST on the import day, still the day before in UTC.
    let early = FakeClock::at(Kolkata.with_ymd_and_hms(2026, 11, 19, 0, 30, 0).unwrap());
    let (snap, w) =
        InstrumentSnapshot::load_held(&env.store, env.dir.path(), &early, read(&[])).await;
    assert_eq!(figures(&snap, "LISTED"), Some(want(1, "0.05", Fresh)));
    assert_no_spec(&snap, "LEFTOVER");
    assert_eq!(dropped(&w), ["LEFTOVER", "NOROW"], "{w:?}");
}

/// AC-505, KP 4: a master row whose date cannot be parsed gives no spec and is reported as a
/// store read failure: never "newer, so listed" (`zzzz` sorts after every date), never just
/// "older, so dropped" (`2026-11-18x` sorts before the latest import).
#[tokio::test]
async fn ac505_unreadable_row_date_gives_no_spec() {
    for bad in ["zzzz", "2026-11-18x"] {
        let rows = || vec![listed(), eq("DAMAGED", 1, "0.05")];
        let env = Env::new(&["LISTED", "DAMAGED"], &[(18, rows()), (19, rows())]).await;
        let n = env
            .sql(&format!(
                "UPDATE instruments SET fetched_on = '{bad}' WHERE tradingsymbol = 'DAMAGED'"
            ))
            .await;
        assert_eq!(n, 1, "setup: {bad}");
        let (snap, w) = env.load(19, read(&[])).await;
        assert_no_spec(&snap, "DAMAGED");
        assert_eq!(
            figures(&snap, "LISTED"),
            Some(want(1, "0.05", Fresh)),
            "{bad}"
        );
        let failed = SpecWarning::StoreReadFailed(vec!["DAMAGED".to_owned()]);
        assert!(w.contains(&failed), "{bad}: {w:?}");
        assert!(not_in_master(&w).is_empty(), "{bad}: {w:?}");
    }
}

/// AC-505 (tech lead 2026-12-11): present means dated EXACTLY the latest import day. A row dated
/// later (the import log lost a line) is dropped too: no spec unless held, then exit-only.
#[tokio::test]
async fn ac505_row_newer_than_the_latest_import_is_dropped() {
    let rows = || vec![listed(), eq("AHEAD", 2, "0.10")];
    let env = Env::new(&["LISTED", "AHEAD"], &[(18, rows()), (19, rows())]).await;
    for table in ["instruments", "instrument_snapshots"] {
        let n = env
            .sql(&format!(
                "UPDATE {table} SET fetched_on = '2026-11-20' \
                 WHERE tradingsymbol = 'AHEAD' AND fetched_on = '2026-11-19'"
            ))
            .await;
        assert_eq!(n, 1, "setup: {table}");
    }

    let (snap, w) = env.load(19, read(&[])).await;
    assert_no_spec(&snap, "AHEAD");
    assert_eq!(figures(&snap, "LISTED"), Some(want(1, "0.05", Fresh)));
    assert_eq!(dropped(&w), ["AHEAD"], "{w:?}");

    let (snap, w) = env.load(19, read(&["AHEAD"])).await;
    assert_eq!(figures(&snap, "AHEAD"), Some(want(2, "0.10", ExitOnly)));
    assert!(not_in_master(&w).is_empty(), "{w:?}");
}

/// AC-505: the plain `load` and `load_typed` apply the same rule, so no builder keeps the old one.
#[tokio::test]
async fn ac505_every_spec_loader_drops_the_dropped_symbol() {
    let env = dropped_env(&["LISTED", "NOROW", "LEFTOVER"]).await;
    let dir = env.dir.path();
    let plain = InstrumentSnapshot::load(&env.store, dir, &clock_on(19))
        .await
        .0;
    let typed = InstrumentSnapshot::load_typed(&env.store, dir, &clock_on(19))
        .await
        .0;
    let held = env.load(19, read(&[])).await.0;
    for (loader, snap) in [("load", plain), ("load_typed", typed), ("load_held", held)] {
        assert_eq!(snap.spec("LEFTOVER"), None, "{loader}");
        assert_eq!(snap.spec("NOROW"), None, "{loader}");
        assert_eq!(
            figures(&snap, "LISTED"),
            Some(want(1, "0.05", Fresh)),
            "{loader}"
        );
    }
}

/// AC-505 with AC-119: the held one of two dropped symbols is exit-only with its LAST snapshot's
/// figures and is not named as dropped; the other has no spec and is. Each shape takes each role.
#[tokio::test]
async fn dropped_and_held_symbol_stays_exit_only() {
    let env = dropped_env(&["LISTED", "NOROW", "LEFTOVER", "NEVER"]).await;
    let norow = want(2, "0.10", ExitOnly);
    let leftover = want(3, "0.15", ExitOnly);
    for (held, kept, other) in [
        ("NOROW", norow, "LEFTOVER"),
        ("LEFTOVER", leftover, "NOROW"),
    ] {
        let (snap, w) = env.load(19, read(&[held])).await;
        assert_eq!(figures(&snap, held), Some(kept), "{held}");
        let next = snap.spec_on(held, day(20)).map(|s| s.freshness);
        assert_eq!(next, Some(ExitOnly), "{held}");
        assert_no_spec(&snap, other);
        assert_eq!(figures(&snap, "LISTED"), Some(want(1, "0.05", Fresh)));
        let mut named = [other, "NEVER"];
        named.sort_unstable();
        assert_eq!(dropped(&w), named, "held {held}: {w:?}");
        assert!(held_no_spec(&w).is_empty(), "{w:?}");
    }

    // Held with no snapshot at all: HeldNoSpec only. With every dropped symbol held, no
    // NotInMaster warning is left.
    let (snap, w) = env.load(19, read(&["NOROW", "LEFTOVER", "NEVER"])).await;
    assert_eq!(figures(&snap, "NOROW"), Some(norow));
    assert_eq!(figures(&snap, "LEFTOVER"), Some(leftover));
    assert_no_spec(&snap, "NEVER");
    assert_eq!(held_no_spec(&w), ["NEVER"], "{w:?}");
    assert!(not_in_master(&w).is_empty(), "{w:?}");
}

/// AC-511 stays true under the new check: with positions unreadable, a dropped symbol may be held,
/// so it keeps an exit-only spec in both shapes.
#[tokio::test]
async fn ac505_unreadable_positions_keep_dropped_symbols_exit_only() {
    let env = dropped_env(&["LISTED", "NOROW", "LEFTOVER"]).await;
    let (snap, w) = env.load(19, HeldSymbols::Unreadable).await;
    assert_eq!(figures(&snap, "LISTED"), Some(want(1, "0.05", ExitOnly)));
    assert_eq!(figures(&snap, "NOROW"), Some(want(2, "0.10", ExitOnly)));
    assert_eq!(figures(&snap, "LEFTOVER"), Some(want(3, "0.15", ExitOnly)));
    assert_eq!(snap.len(), 3);
    assert!(w.contains(&SpecWarning::HeldPositionsUnreadable), "{w:?}");
    assert!(not_in_master(&w).is_empty(), "{w:?}");
}

/// AC-505: dropped by one import, listed again by a later one: Fresh with the new figures.
#[tokio::test]
async fn dropped_symbol_back_in_master_loads_fresh() {
    for leftover in [false, true] {
        let env = Env::new(
            &["LISTED", "BACK"],
            &[
                (17, vec![listed(), eq("BACK", 1, "0.05")]),
                (18, vec![listed()]),
            ],
        )
        .await;
        if leftover {
            env.leftover_row("BACK", 17).await;
        } else {
            env.without_row("BACK").await;
        }
        let (snap, w) = env.load(18, read(&[])).await;
        assert_no_spec(&snap, "BACK");
        assert_eq!(dropped(&w), ["BACK"], "leftover {leftover}: {w:?}");

        env.store
            .upsert_instruments(&[listed(), eq("BACK", 7, "0.20")], day(19))
            .await
            .unwrap();
        let (snap, w) = env.load(19, read(&[])).await;
        assert_eq!(figures(&snap, "BACK"), Some(want(7, "0.20", Fresh)));
        assert!(not_in_master(&w).is_empty(), "leftover {leftover}: {w:?}");
    }
}

/// AC-505: an unreadable imports log is an unavailable master: no spec at all, the held symbol
/// named, and nothing claimed about what was dropped.
#[tokio::test]
async fn imports_log_unreadable_loads_no_watchlist_spec() {
    for damage in [
        "UPDATE instrument_imports SET fetched_on = 'zzzz' WHERE fetched_on = '2026-11-19'",
        "DROP TABLE instrument_imports",
    ] {
        let env = dropped_env(&["LISTED", "LEFTOVER"]).await;
        env.sql(damage).await;
        let (snap, w) = env.load(19, read(&["NOROW"])).await;
        assert!(snap.is_empty(), "{damage}");
        assert!(unavailable(&w), "{damage}: {w:?}");
        assert_eq!(held_no_spec(&w), ["NOROW"], "{damage}: {w:?}");
        assert!(not_in_master(&w).is_empty(), "{damage}: {w:?}");
    }
}

/// The real store with the later reads of the imports log failing.
struct Flaky<'a> {
    inner: &'a SqliteStore,
    /// `last_fetched_on` answers truly this many times, then `later`.
    good_reads: usize,
    later: Result<Option<NaiveDate>, RepoError>,
    reads: AtomicUsize,
    gave_later: AtomicBool,
}

impl<'a> Flaky<'a> {
    fn new(inner: &'a SqliteStore) -> Self {
        Self {
            inner,
            good_reads: usize::MAX,
            later: Err(RepoError::Other),
            reads: AtomicUsize::new(0),
            gave_later: AtomicBool::new(false),
        }
    }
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
        self.inner.get(e, s).await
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
        if self.reads.fetch_add(1, SeqCst) < self.good_reads {
            return self.inner.last_fetched_on().await;
        }
        self.gave_later.store(true, SeqCst);
        self.later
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
        self.inner.snapshots_between(e, s, from, to).await
    }
}

/// AC-505: the imports log reads once (the freshness check) and then fails or comes back empty.
/// That is never "nothing was dropped". RISK-372-1: every case must reach the failing read, so
/// no branch of the check is skipped.
#[tokio::test]
async fn ac505_later_imports_log_read_failure_never_loads_a_dropped_symbol() {
    let env = dropped_env(&["LISTED", "LEFTOVER"]).await;
    for later in [Err(RepoError::Other), Ok(None)] {
        for good_reads in [0, 1] {
            let repo = Flaky {
                good_reads,
                later,
                ..Flaky::new(&env.store)
            };
            let (snap, w) = InstrumentSnapshot::load_held(
                &repo,
                env.dir.path(),
                &clock_on(19),
                read(&["NOROW", "LISTED"]),
            )
            .await;
            let case = format!("{later:?} after {good_reads}");
            assert_eq!(snap.spec("LEFTOVER"), None, "{case}");
            let reads = repo.reads.load(SeqCst);
            assert!(repo.gave_later.load(SeqCst), "{case}: {reads} reads");
            assert!(snap.is_empty(), "{case}");
            assert!(unavailable(&w), "{case}: {w:?}");
            assert_eq!(held_no_spec(&w), ["LISTED", "NOROW"], "{case}: {w:?}");
        }
    }
}

/// AC-505 (C5, L4): a name outside the ledger symbol rule is counted, never shown.
#[tokio::test]
async fn ac505_not_in_master_names_are_checked_before_they_are_shown() {
    let long = "Q".repeat(65);
    // The first two are TOML escapes: a real newline and a real escape byte after parsing.
    let watch = [
        "LISTED",
        "M&M-X",
        "BAD\\nFORGEDLINE",
        "BAD\\u001B[31mRED",
        "BAD,SPLITNAME",
        long.as_str(),
    ];
    let env = Env::new(&watch, &[(19, vec![listed()])]).await;
    let (snap, w) = env.load(19, read(&[])).await;
    assert!(
        !w.contains(&SpecWarning::WatchlistsUnreadable),
        "setup: {w:?}"
    );
    assert_eq!(snap.len(), 1);
    assert_eq!(dropped(&w), ["M&M-X"], "{w:?}");
    let count: usize = not_in_master(&w).iter().map(|w| w.log_fields().count).sum();
    assert_eq!(count, 5, "{w:?}");
    let others: usize = w
        .iter()
        .filter_map(|w| match w {
            SpecWarning::NotInMaster(_, others) => Some(*others),
            _ => None,
        })
        .sum();
    assert_eq!(others, 4, "{w:?}");
    for w in &w {
        let f = w.log_fields();
        let shown = format!("{w} {} {} {}", f.message, f.reason, f.symbols);
        for raw in ["BAD", "FORGEDLINE", "SPLITNAME", "QQQQ", "\u{1b}", "\n"] {
            assert!(!shown.contains(raw), "{raw:?} echoed: {shown:?}");
        }
    }
}

/// AC-505, SEC-327-1: a long list is split into bounded lines, every name once, with a fixed
/// category and message.
#[tokio::test]
async fn ac505_not_in_master_names_are_split_into_bounded_lines() {
    let gone: Vec<String> = (0..HELD_NAMES_PER_LINE * 2 + 5)
        .map(|i| format!("GONE{i:03}"))
        .collect();
    let watch: Vec<&str> = std::iter::once("LISTED")
        .chain(gone.iter().map(String::as_str))
        .collect();
    let env = Env::new(&watch, &[(19, vec![listed()])]).await;
    let (_, w) = env.load(19, read(&[])).await;

    assert_eq!(dropped(&w), gone, "{w:?}");
    let lines: Vec<_> = not_in_master(&w).iter().map(|w| w.log_fields()).collect();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(lines.iter().map(|f| f.count).sum::<usize>(), gone.len());
    for f in &lines {
        assert!(f.symbols.split(',').count() <= HELD_NAMES_PER_LINE, "{f:?}");
        assert_eq!(f.category, "not_in_master");
        assert_eq!(f.message, lines[0].message);
        assert!(
            !f.message.is_empty() && !f.message.contains("GONE"),
            "{f:?}"
        );
    }
}
