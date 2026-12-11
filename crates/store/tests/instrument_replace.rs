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
