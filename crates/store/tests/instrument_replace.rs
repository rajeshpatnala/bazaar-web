//! AC-96: a later import replaces the instrument master in one transaction.
#![allow(clippy::unwrap_used)]

use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::ports::{InstrumentHistoryRepo, InstrumentRepo, RepoError};
use bazaar_store::SqliteStore;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use sqlx::Row;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};
use tempfile::TempDir;

const MASTER: &str = "SELECT quote(exchange)||'|'||quote(tradingsymbol)||'|'||\
    quote(instrument_token)||'|'||quote(exchange_token)||'|'||quote(name)||'|'||\
    quote(instrument_type)||'|'||quote(segment)||'|'||quote(expiry)||'|'||quote(strike)||'|'||\
    quote(tick_size)||'|'||quote(lot_size)||'|'||quote(fetched_on) AS r \
    FROM instruments ORDER BY exchange, tradingsymbol";
const SNAPSHOTS: &str = "SELECT quote(fetched_on)||'|'||quote(exchange)||'|'||\
    quote(tradingsymbol)||'|'||quote(instrument_token)||'|'||quote(exchange_token)||'|'||\
    quote(name)||'|'||quote(instrument_type)||'|'||quote(segment)||'|'||quote(expiry)||'|'||\
    quote(strike)||'|'||quote(tick_size)||'|'||quote(lot_size) AS r \
    FROM instrument_snapshots ORDER BY fetched_on, exchange, tradingsymbol";
const IMPORTS: &str = "SELECT quote(fetched_on)||'|'||quote(row_count) AS r \
    FROM instrument_imports ORDER BY fetched_on";

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2031, 1, d).unwrap()
}

fn equity(exchange: Exchange, symbol: &str, token: u64) -> Instrument {
    Instrument {
        instrument_token: token,
        exchange_token: token,
        tradingsymbol: symbol.to_owned(),
        name: symbol.to_owned(),
        exchange,
        instrument_type: InstrumentType::Equity,
        segment: "NSE".to_owned(),
        expiry: None,
        strike: None,
        tick_size: Decimal::new(5, 2),
        lot_size: 1,
    }
}

fn nse(symbol: &str, token: u64) -> Instrument {
    equity(Exchange::Nse, symbol, token)
}

/// The same instrument with a new lot and tick, so a rewrite of old rows shows.
fn changed(mut i: Instrument) -> Instrument {
    i.lot_size = 25;
    i.tick_size = Decimal::new(10, 2);
    i
}

struct Env {
    store: SqliteStore,
    raw: SqlitePool,
    _dir: TempDir,
}

async fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("r.db");
    let store = SqliteStore::open(&path).await.unwrap();
    let raw = SqlitePool::connect_with(SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    Env {
        store,
        raw,
        _dir: dir,
    }
}

impl Env {
    async fn import(&self, rows: &[Instrument], d: u32) {
        let done = self.store.upsert_instruments(rows, day(d)).await.unwrap();
        assert_eq!(done.written, rows.len() as u64, "day {d}");
    }

    async fn rows(&self, sql: &'static str) -> Vec<String> {
        let rows = sqlx::query(sql).fetch_all(&self.raw).await.unwrap();
        rows.iter().map(|r| r.get("r")).collect()
    }

    /// Every column of every row of the three tables.
    async fn dump(&self) -> [Vec<String>; 3] {
        [
            self.rows(MASTER).await,
            self.rows(SNAPSHOTS).await,
            self.rows(IMPORTS).await,
        ]
    }

    async fn symbols(&self) -> Vec<String> {
        self.rows(
            "SELECT exchange||':'||tradingsymbol AS r FROM instruments \
             ORDER BY exchange, tradingsymbol",
        )
        .await
    }

    /// `date:exchange:symbol` of every snapshot row.
    async fn snapshot_keys(&self) -> Vec<String> {
        self.rows(
            "SELECT fetched_on||':'||exchange||':'||tradingsymbol AS r \
             FROM instrument_snapshots ORDER BY fetched_on, exchange, tradingsymbol",
        )
        .await
    }

    async fn import_log(&self) -> Vec<String> {
        self.rows(
            "SELECT fetched_on||':'||row_count AS r FROM instrument_imports ORDER BY fetched_on",
        )
        .await
    }

    /// The snapshot rows (all columns) dated `d`.
    async fn snapshot_of(&self, d: u32) -> Vec<String> {
        let prefix = format!("'{}'|", day(d));
        let all = self.rows(SNAPSHOTS).await;
        all.into_iter().filter(|r| r.starts_with(&prefix)).collect()
    }
}

#[tokio::test]
async fn a_later_import_replaces_the_master_and_keeps_the_old_snapshot() {
    let e = env().await;
    let gone = nse("GONE", 1);
    let kept = nse("KEPT", 2);
    // The same symbol on another exchange: the key is (exchange, symbol).
    let kept_bse = equity(Exchange::Bse, "KEPT", 3);
    e.import(&[gone.clone(), kept.clone(), kept_bse], 5).await;
    let first_day = e.snapshot_of(5).await;
    assert_eq!(first_day.len(), 3);

    let kept_new = changed(kept.clone());
    let added = nse("ADDED", 4);
    e.import(&[kept_new.clone(), added.clone()], 6).await;

    assert_eq!(e.symbols().await, ["NSE:ADDED", "NSE:KEPT"]);
    assert_eq!(e.store.get(&Exchange::Nse, "GONE").await, Ok(None));
    assert_eq!(e.store.get(&Exchange::Bse, "KEPT").await, Ok(None));
    assert_eq!(
        e.store.get(&Exchange::Nse, "KEPT").await,
        Ok(Some(kept_new))
    );
    assert_eq!(e.store.get(&Exchange::Nse, "ADDED").await, Ok(Some(added)));

    assert_eq!(e.snapshot_of(5).await, first_day, "old snapshot changed");
    assert_eq!(
        e.snapshot_keys().await,
        [
            "2031-01-05:BSE:KEPT",
            "2031-01-05:NSE:GONE",
            "2031-01-05:NSE:KEPT",
            "2031-01-06:NSE:ADDED",
            "2031-01-06:NSE:KEPT",
        ]
    );
    assert_eq!(e.import_log().await, ["2031-01-05:3", "2031-01-06:2"]);
    assert_eq!(e.store.last_fetched_on().await, Ok(Some(day(6))));
    let history = e
        .store
        .snapshots_between(&Exchange::Nse, "GONE", day(5), day(6))
        .await
        .unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].fetched_on, day(5));
    assert_eq!(history[0].instrument, gone);
}

#[tokio::test]
async fn ac96_queries_over_the_master_no_longer_see_a_dropped_contract() {
    let e = env().await;
    let eq = nse("TESTU", 1);
    let mut fut = equity(Exchange::Nfo, "TESTU31JANFUT", 2);
    fut.name = "TESTU".to_owned();
    fut.instrument_type = InstrumentType::Future;
    fut.segment = "NFO-FUT".to_owned();
    fut.expiry = Some(day(30));
    e.import(&[eq.clone(), fut], 5).await;
    assert_eq!(e.store.is_cash_fno("TESTU").await, Ok(true));

    e.import(&[eq], 6).await;

    assert_eq!(e.store.is_cash_fno("TESTU").await, Ok(false));
    let next = e
        .store
        .next_expiry(&Exchange::Nfo, "TESTU", &InstrumentType::Future, day(6))
        .await;
    assert_eq!(next, Ok(None));
}

#[tokio::test]
async fn ac96_same_day_reimport_with_fewer_rows_keeps_master_and_snapshot_agreeing() {
    let e = env().await;
    e.import(&[nse("AAA", 1), nse("BBB", 2), nse("CCC", 3)], 5)
        .await;
    let first_day = e.snapshot_of(5).await;
    e.import(&[nse("AAA", 1), nse("BBB", 2), nse("CCC", 3)], 6)
        .await;

    e.import(&[changed(nse("BBB", 2))], 6).await;

    assert_eq!(e.symbols().await, ["NSE:BBB"]);
    assert_eq!(
        e.snapshot_keys().await,
        [
            "2031-01-05:NSE:AAA",
            "2031-01-05:NSE:BBB",
            "2031-01-05:NSE:CCC",
            "2031-01-06:NSE:BBB",
        ]
    );
    assert_eq!(e.snapshot_of(5).await, first_day, "old snapshot changed");
    assert_eq!(e.import_log().await, ["2031-01-05:3", "2031-01-06:1"]);
    let today = e
        .store
        .snapshots_between(&Exchange::Nse, "BBB", day(6), day(6))
        .await
        .unwrap();
    assert_eq!(today[0].instrument, changed(nse("BBB", 2)));
}

#[tokio::test]
async fn empty_replace_is_refused_and_keeps_the_master() {
    let e = env().await;
    // On an empty store nothing is recorded, so an empty master never reads as fresh.
    let got = e.store.upsert_instruments(&[], day(5)).await;
    assert_eq!(got, Err(RepoError::InvalidArgument("rows")));
    assert_eq!(e.dump().await, <[Vec<String>; 3]>::default());
    assert_eq!(e.store.last_fetched_on().await, Ok(None));

    e.import(&[nse("AAA", 1), nse("BBB", 2)], 5).await;
    let before = e.dump().await;
    for d in [5, 6] {
        let got = e.store.upsert_instruments(&[], day(d)).await;
        assert_eq!(got, Err(RepoError::InvalidArgument("rows")), "day {d}");
        assert_eq!(e.dump().await, before, "day {d}");
    }
}

#[tokio::test]
async fn older_import_is_rejected_and_changes_nothing() {
    let e = env().await;
    e.import(&[nse("AAA", 1), nse("BBB", 2)], 4).await;
    e.import(&[nse("AAA", 1), nse("BBB", 2)], 6).await;
    let before = e.dump().await;
    // A date never imported, and one that already has a snapshot.
    for d in [5, 4] {
        let got = e.store.upsert_instruments(&[nse("NEW", 3)], day(d)).await;
        assert_eq!(
            got,
            Err(RepoError::InvalidArgument("fetched_on")),
            "day {d}"
        );
        assert_eq!(e.dump().await, before, "day {d}");
    }
}

#[tokio::test]
async fn ac94_failed_write_changes_nothing() {
    // Each trigger set fails a different step: a later master row, a later snapshot row, and
    // the import log (the last write).
    let injections: [&[&str]; 3] = [
        &["CREATE TRIGGER boom BEFORE INSERT ON instruments \
           WHEN NEW.tradingsymbol = 'SECOND' BEGIN SELECT RAISE(ABORT, 'injected'); END"],
        &["CREATE TRIGGER boom BEFORE INSERT ON instrument_snapshots \
           WHEN NEW.tradingsymbol = 'SECOND' BEGIN SELECT RAISE(ABORT, 'injected'); END"],
        &[
            "CREATE TRIGGER boom BEFORE INSERT ON instrument_imports \
             BEGIN SELECT RAISE(ABORT, 'injected'); END",
            "CREATE TRIGGER boom_update BEFORE UPDATE ON instrument_imports \
             BEGIN SELECT RAISE(ABORT, 'injected'); END",
        ],
    ];
    for (n, triggers) in injections.into_iter().enumerate() {
        // The same day as the stored import, and a later one.
        for d in [5, 6] {
            let case = format!("injection {n}, day {d}");
            let e = env().await;
            e.import(&[nse("AAA", 1), nse("BBB", 2)], 5).await;
            let before = e.dump().await;
            for sql in triggers {
                sqlx::query(*sql).execute(&e.raw).await.unwrap();
            }
            // SECOND comes after a written row. The same-day batch keeps BBB, whose only
            // snapshot is that day's; the later one drops it.
            let mut batch = vec![changed(nse("AAA", 1)), nse("SECOND", 3)];
            let mut after = vec!["NSE:AAA", "NSE:SECOND"];
            if d == 5 {
                batch.push(nse("BBB", 2));
                after.insert(1, "NSE:BBB");
            }

            let got = e.store.upsert_instruments(&batch, day(d)).await;

            // The trigger's error, not a refusal ahead of the write.
            assert_eq!(got, Err(RepoError::Other), "{case}");
            assert_eq!(e.dump().await, before, "{case}");

            // The trigger was the only cause, and no transaction was left open.
            for sql in ["DROP TRIGGER boom", "DROP TRIGGER IF EXISTS boom_update"] {
                sqlx::query(sql).execute(&e.raw).await.unwrap();
            }
            e.import(&batch, d).await;
            assert_eq!(e.symbols().await, after, "{case}");
        }
    }
}

#[tokio::test]
async fn ac96_bad_row_or_oversize_token_deletes_nothing() {
    let e = env().await;
    e.import(&[nse("AAA", 1), nse("BBB", 2)], 5).await;
    let before = e.dump().await;

    let mut no_lot = nse("BAD", 4);
    no_lot.lot_size = 0;
    let mut no_tick = nse("BAD", 4);
    no_tick.tick_size = Decimal::ZERO;
    // Passes the row rules but cannot be stored: fails after the first row is written.
    let mut huge = nse("BAD", 4);
    huge.instrument_token = u64::MAX;
    for (bad, want) in [
        (no_lot, RepoError::InvalidArgument("lot_size")),
        (no_tick, RepoError::InvalidArgument("tick_size")),
        (huge, RepoError::Other),
    ] {
        for d in [5, 6] {
            // The stored rows stay in the batch, so the same-day case drops nothing.
            let batch = [nse("AAA", 1), nse("BBB", 2), nse("NEW", 3), bad.clone()];
            let got = e.store.upsert_instruments(&batch, day(d)).await;
            assert_eq!(got, Err(want), "day {d}");
            assert_eq!(e.dump().await, before, "{want:?}, day {d}");
        }
    }
}

/// RISK-332-1: the key is (exchange, symbol). The same name on BSE, in the new rows and in an
/// earlier snapshot, does not stand in for the NSE row first listed today.
#[tokio::test]
async fn same_day_reimport_keeping_only_the_other_exchange_is_refused() {
    let e = env().await;
    let bse = equity(Exchange::Bse, "NEWCO", 2);
    e.import(&[nse("AAA", 1), bse.clone()], 4).await;
    e.import(&[nse("AAA", 1), bse.clone(), nse("NEWCO", 3)], 5)
        .await;
    let before = e.dump().await;

    let got = e
        .store
        .upsert_instruments(&[nse("AAA", 1), bse], day(5))
        .await;

    assert_eq!(got, Err(RepoError::InvalidArgument("rows_dropped_today")));
    assert_eq!(e.dump().await, before);
}

/// QUAN-332-3, RISK-332-4: an earlier row with another lot or tick would give a held position
/// the wrong exit spec, so today's row cannot be dropped today.
#[tokio::test]
async fn same_day_drop_with_changed_lot_or_tick_is_refused() {
    let mut lot = nse("BBB", 2);
    lot.lot_size = 25;
    let mut tick = nse("BBB", 2);
    tick.tick_size = Decimal::new(10, 2);
    for (case, today) in [("lot", lot), ("tick", tick)] {
        let e = env().await;
        e.import(&[nse("AAA", 1), nse("BBB", 2)], 4).await;
        e.import(&[nse("AAA", 1), today], 5).await;
        let before = e.dump().await;

        let got = e.store.upsert_instruments(&[nse("AAA", 1)], day(5)).await;

        let want = Err(RepoError::InvalidArgument("rows_dropped_today"));
        assert_eq!(got, want, "{case}");
        assert_eq!(e.dump().await, before, "{case}");
    }
}

/// QUAN-332-3: only the latest earlier row counts, and it must give a spec. Here it has today's
/// lot and tick but is not a readable NSE equity row, while an older one is usable.
#[tokio::test]
async fn same_day_drop_with_only_unusable_earlier_row_is_refused() {
    for unusable in [
        "UPDATE instrument_snapshots SET instrument_type = 'FUT', expiry = '2031-01-30' \
         WHERE fetched_on = '2031-01-04' AND tradingsymbol = 'BBB'",
        "UPDATE instrument_snapshots SET expiry = '2031-01-30' \
         WHERE fetched_on = '2031-01-04' AND tradingsymbol = 'BBB'",
        "UPDATE instrument_snapshots SET strike = '100' \
         WHERE fetched_on = '2031-01-04' AND tradingsymbol = 'BBB'",
        "UPDATE instrument_snapshots SET tick_size = 'x' \
         WHERE fetched_on = '2031-01-04' AND tradingsymbol = 'BBB'",
    ] {
        let e = env().await;
        for d in [3, 4, 5] {
            e.import(&[nse("AAA", 1), nse("BBB", 2)], d).await;
        }
        sqlx::query(unusable).execute(&e.raw).await.unwrap();
        let before = e.dump().await;

        let got = e.store.upsert_instruments(&[nse("AAA", 1)], day(5)).await;

        let want = Err(RepoError::InvalidArgument("rows_dropped_today"));
        assert_eq!(got, want, "{unusable}");
        assert_eq!(e.dump().await, before, "{unusable}");
    }
}

/// The latest earlier row has the same lot and tick (compared as numbers, so 0.050 is 0.05):
/// the drop is accepted, whatever an older row said.
#[tokio::test]
async fn same_day_drop_matching_the_latest_earlier_row_is_accepted() {
    let e = env().await;
    e.import(&[nse("AAA", 1), changed(nse("BBB", 2))], 3).await;
    e.import(&[nse("AAA", 1), nse("BBB", 2)], 4).await;
    let mut rescaled = nse("BBB", 2);
    rescaled.tick_size = Decimal::new(50, 3);
    e.import(&[nse("AAA", 1), rescaled], 5).await;

    e.import(&[nse("AAA", 1)], 5).await;

    assert_eq!(e.symbols().await, ["NSE:AAA"]);
}

// ---- AC-522: `upsert_instruments_new_day` refuses a day already imported, inside the write ----

const SAME_DAY: Result<(), RepoError> = Err(RepoError::InvalidArgument("same_day"));

impl Env {
    async fn new_day(&self, rows: &[Instrument], d: u32) -> Result<(), RepoError> {
        self.store
            .upsert_instruments_new_day(rows, day(d))
            .await
            .map(|_| ())
    }
}

#[tokio::test]
async fn same_day_new_day_import_is_refused_inside_the_write() {
    // The day was taken by either path; the second call has the same rows, then other rows.
    for first_by_manual in [true, false] {
        let e = env().await;
        let rows = [nse("AAA", 1), nse("BBB", 2)];
        if first_by_manual {
            e.import(&rows, 5).await;
        } else {
            e.new_day(&rows, 5).await.unwrap();
        }
        let before = e.dump().await;
        assert!(!before[0].is_empty() && !before[1].is_empty() && !before[2].is_empty());

        let same = e.new_day(&rows, 5).await;
        assert_eq!(same, SAME_DAY, "same rows, manual first {first_by_manual}");
        assert_eq!(e.dump().await, before);

        // Other rows, a new symbol and a changed lot and tick: a partial write would show.
        let other = [changed(nse("AAA", 1)), nse("NEW", 9)];
        let got = e.new_day(&other, 5).await;
        assert_eq!(got, SAME_DAY, "other rows, manual first {first_by_manual}");
        assert_eq!(e.dump().await, before);
    }
}

#[tokio::test]
async fn same_day_refusal_keeps_every_earlier_snapshot() {
    let e = env().await;
    e.import(&[nse("AAA", 1), nse("GONE", 2)], 3).await;
    e.import(&[nse("AAA", 1)], 4).await;
    e.new_day(&[nse("AAA", 1), nse("LATE", 3)], 5)
        .await
        .unwrap();
    let before = e.dump().await;

    assert_eq!(e.new_day(&[nse("ZZZ", 8)], 5).await, SAME_DAY);

    assert_eq!(e.dump().await, before);
    assert_eq!(e.snapshot_of(3).await.len(), 2);
}

#[tokio::test]
async fn new_day_import_on_a_fresh_day_succeeds() {
    let e = env().await;
    e.import(&[nse("GONE", 1), nse("KEPT", 2)], 5).await;
    let day5 = e.snapshot_of(5).await;

    let done = e
        .store
        .upsert_instruments_new_day(&[changed(nse("KEPT", 2)), nse("ADDED", 3)], day(6))
        .await
        .unwrap();

    assert_eq!(done.written, 2);
    assert_eq!(e.symbols().await, ["NSE:ADDED", "NSE:KEPT"]);
    assert_eq!(e.snapshot_of(5).await, day5);
    let (master, snap) = (e.rows(MASTER).await, e.snapshot_of(6).await);
    for lines in [&master, &snap] {
        assert_eq!(lines.len(), 2, "{lines:?}");
        let (added, kept) = (&lines[0], &lines[1]);
        assert!(
            added.contains("'ADDED'") && added.contains("'0.05'|1"),
            "{added}"
        );
        assert!(
            kept.contains("'KEPT'") && kept.contains("'0.10'|25"),
            "{kept}"
        );
    }
    assert_eq!(e.import_log().await, ["2031-01-05:2", "2031-01-06:2"]);
}

#[tokio::test]
async fn new_day_empty_or_older_import_keeps_refusals() {
    let e = env().await;
    e.import(&[nse("AAA", 1)], 5).await;
    let before = e.dump().await;

    let mut no_lot = nse("BAD", 4);
    no_lot.lot_size = 0;
    let mut no_tick = nse("BAD", 4);
    no_tick.tick_size = Decimal::ZERO;
    let cases: [(Vec<Instrument>, u32, &'static str); 4] = [
        (vec![], 6, "rows"),
        (vec![nse("AAA", 1)], 4, "fetched_on"),
        (vec![nse("AAA", 1), no_lot], 6, "lot_size"),
        (vec![nse("AAA", 1), no_tick], 6, "tick_size"),
    ];
    for (rows, d, rule) in cases {
        let got = e.new_day(&rows, d).await;
        assert_eq!(got, Err(RepoError::InvalidArgument(rule)), "{rule}");
        assert_eq!(e.dump().await, before, "{rule}");
    }
}

#[tokio::test]
async fn failed_new_day_write_changes_nothing_and_does_not_burn_the_day() {
    let e = env().await;
    e.import(&[nse("AAA", 1), nse("BBB", 2)], 5).await;
    let before = e.dump().await;
    sqlx::query(
        "CREATE TRIGGER boom BEFORE INSERT ON instruments \
         WHEN NEW.tradingsymbol = 'SECOND' BEGIN SELECT RAISE(ABORT, 'injected'); END",
    )
    .execute(&e.raw)
    .await
    .unwrap();
    let batch = [changed(nse("AAA", 1)), nse("SECOND", 3)];

    assert_eq!(e.new_day(&batch, 6).await, Err(RepoError::Other));
    assert_eq!(e.dump().await, before);

    sqlx::query("DROP TRIGGER boom")
        .execute(&e.raw)
        .await
        .unwrap();
    e.new_day(&batch, 6).await.unwrap();
    assert_eq!(e.symbols().await, ["NSE:AAA", "NSE:SECOND"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_new_day_imports_at_once_one_wins() {
    for round in 0..20u32 {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.db");
        let a = std::sync::Arc::new(SqliteStore::open(&path).await.unwrap());
        let b = std::sync::Arc::new(SqliteStore::open(&path).await.unwrap());
        let raw = SqlitePool::connect_with(SqliteConnectOptions::new().filename(&path))
            .await
            .unwrap();
        let rows_a = vec![nse("AAA", 1), nse("ONLYA", 2)];
        let rows_b = vec![changed(nse("BBB", 3)), nse("ONLYB", 4), nse("MORE", 5)];
        let gate = std::sync::Arc::new(tokio::sync::Barrier::new(2));
        let spawn = |s: std::sync::Arc<SqliteStore>, rows: Vec<Instrument>| {
            let gate = gate.clone();
            tokio::spawn(async move {
                gate.wait().await;
                s.upsert_instruments_new_day(&rows, day(7))
                    .await
                    .map(|_| ())
            })
        };
        let (ra, rb) = (spawn(a, rows_a.clone()), spawn(b, rows_b.clone()));
        let (ra, rb) = (ra.await.unwrap(), rb.await.unwrap());

        let oks = [&ra, &rb].iter().filter(|r| r.is_ok()).count();
        assert_eq!(oks, 1, "round {round}: {ra:?} {rb:?}");
        let loser = if ra.is_ok() { &rb } else { &ra };
        assert_eq!(loser, &SAME_DAY, "round {round}");

        // Master and the day's snapshot equal the winner's rows, column for column.
        let winner = if ra.is_ok() { &rows_a } else { &rows_b };
        let lines = |sql: &'static str| {
            let raw = raw.clone();
            async move {
                let rows = sqlx::query(sql).fetch_all(&raw).await.unwrap();
                rows.iter()
                    .map(|r| r.get::<String, _>("r"))
                    .collect::<Vec<_>>()
            }
        };
        let cols = "exchange||':'||tradingsymbol||':'||instrument_token||':'||name||':'||\
                    lot_size||':'||tick_size";
        let master = lines(Box::leak(
            format!("SELECT {cols} AS r FROM instruments ORDER BY tradingsymbol").into_boxed_str(),
        ))
        .await;
        let snap = lines(Box::leak(
            format!("SELECT {cols} AS r FROM instrument_snapshots ORDER BY tradingsymbol")
                .into_boxed_str(),
        ))
        .await;
        let mut want: Vec<String> = winner
            .iter()
            .map(|i| {
                format!(
                    "NSE:{}:{}:{}:{}:{}",
                    i.tradingsymbol, i.instrument_token, i.name, i.lot_size, i.tick_size
                )
            })
            .collect();
        want.sort();
        assert_eq!(master, want, "round {round}");
        assert_eq!(snap, want, "round {round}");
        let log = lines("SELECT fetched_on||':'||row_count AS r FROM instrument_imports").await;
        assert_eq!(
            log,
            [format!("{}:{}", day(7), winner.len())],
            "round {round}"
        );
    }
}

#[tokio::test]
async fn manual_same_day_reimport_still_allowed() {
    let e = env().await;
    e.import(&[nse("AAA", 1), nse("BBB", 2)], 5).await;
    // Day D (6) is seeded through the new method; a manual re-import must still work.
    e.new_day(&[nse("AAA", 1), nse("BBB", 2)], 6).await.unwrap();
    e.import(&[changed(nse("AAA", 1)), changed(nse("BBB", 2))], 6)
        .await;
    let (master, snap) = (e.rows(MASTER).await, e.snapshot_of(6).await);
    for lines in [&master, &snap] {
        assert_eq!(lines.len(), 2, "{lines:?}");
        for l in lines {
            assert!(l.contains("'0.10'|25"), "{l}");
        }
    }
    assert_eq!(e.import_log().await, ["2031-01-05:2", "2031-01-06:2"]);
    // Its own drop rule is unchanged: still `rows_dropped_today`, not `same_day`.
    let got = e.store.upsert_instruments(&[nse("AAA", 1)], day(6)).await;
    assert_eq!(got, Err(RepoError::InvalidArgument("rows_dropped_today")));
    // The new method after a manual day is the refusal.
    assert_eq!(e.new_day(&[nse("AAA", 1)], 6).await, SAME_DAY);
}

/// A repo that does not override the new method: the trait's default body must refuse.
struct NoOverride(SqliteStore);

impl InstrumentRepo for NoOverride {
    async fn upsert_instruments(
        &self,
        rows: &[Instrument],
        d: NaiveDate,
    ) -> Result<bazaar_core::ports::UpsertSummary, RepoError> {
        self.0.upsert_instruments(rows, d).await
    }
    async fn get(&self, e: &Exchange, s: &str) -> Result<Option<Instrument>, RepoError> {
        self.0.get(e, s).await
    }
    async fn next_expiry(
        &self,
        e: &Exchange,
        u: &str,
        k: &InstrumentType,
        from: NaiveDate,
    ) -> Result<Option<NaiveDate>, RepoError> {
        self.0.next_expiry(e, u, k, from).await
    }
    async fn is_cash_fno(&self, s: &str) -> Result<bool, RepoError> {
        self.0.is_cash_fno(s).await
    }
    async fn last_fetched_on(&self) -> Result<Option<NaiveDate>, RepoError> {
        self.0.last_fetched_on().await
    }
    async fn ping(&self) -> Result<(), RepoError> {
        self.0.ping().await
    }
}

#[tokio::test]
async fn default_body_refuses_same_day_unsupported_and_writes_nothing() {
    let repo = NoOverride(SqliteStore::open_in_memory().await.unwrap());

    // A fresh day too: the default refuses everything, it is not a same-day check.
    for d in [5, 6] {
        let got = repo
            .upsert_instruments_new_day(&[nse("AAA", 1)], day(d))
            .await;
        assert_eq!(
            got.map(|_| ()),
            Err(RepoError::InvalidArgument("same_day_unsupported"))
        );
    }
    assert_eq!(repo.last_fetched_on().await, Ok(None));
    assert_eq!(repo.get(&Exchange::Nse, "AAA").await, Ok(None));
}
