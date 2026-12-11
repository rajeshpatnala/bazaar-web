//! AC-119 (slice 9a1h): `runtime::held_symbols` reads the net open paper symbols, and the
//! production start hands them to the spec loader. `runtime::start` only builds the runtime:
//! nothing binds and no broker or feed is wired.
//!
//! A restart with an open lot is still refused (until F10 slice 10 / 3a), so what is checked is
//! the start-up warning, logged while the specs load. The test ignores whether that start succeeds.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::Path;
use std::sync::{Arc, Mutex};

use bazaar_cli::compose::open_store;
use bazaar_cli::specs::{HeldSymbols, SpecWarning};
use bazaar_core::calendar::MarketCalendar;
use bazaar_core::config::{CalendarConfig, load};
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::ports::{InstrumentRepo, LedgerEntry, LedgerFill, PaperLedgerRepo};
use bazaar_core::testutil::FakeClock;
use bazaar_server::runtime::{Runtime, StartError, held_symbols, start};
use bazaar_store::SqliteStore;
use chrono::TimeZone;
use rust_decimal::Decimal;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{ConnectOptions, Connection};

const RISK: &str = include_str!("../../../fixtures/config/risk.toml");

async fn boot(db: &Path) -> Result<Runtime, StartError> {
    let config = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config");
    let calendar = MarketCalendar::from_config(&load::<CalendarConfig>(&config).unwrap());
    let now = chrono_tz::Asia::Kolkata.with_ymd_and_hms(2026, 11, 19, 11, 0, 0);
    let clock = Arc::new(FakeClock::at(now.unwrap()));
    start(db, RISK, &config, clock, calendar).await
}

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);

impl Buf {
    /// Everything logged since the last call.
    fn take(&self) -> String {
        String::from_utf8(std::mem::take(&mut *self.0.lock().unwrap())).unwrap()
    }
}

impl std::io::Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Buf {
    type Writer = Buf;
    fn make_writer(&'a self) -> Self {
        self.clone()
    }
}

/// Captures this thread's log. Every test here installs it: a start on a thread with no
/// subscriber can cache a log line as disabled for the thread that is reading it.
fn capture() -> (Buf, tracing::subscriber::DefaultGuard) {
    let buf = Buf::default();
    let sub = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(buf.clone())
        .finish();
    // Current-thread test runtime: the guard covers the whole start.
    (buf, tracing::subscriber::set_default(sub))
}

/// A trade of `qty` of `symbol` as the paper account books it: its charge line, then the trade
/// line (`kind` is "buy" or "sell").
async fn trade(
    store: &SqliteStore,
    ref_id: u128,
    kind: &str,
    symbol: &str,
    qty: u32,
    product: &str,
) {
    let line = |kind: &str, amount: i64, fill| LedgerEntry {
        epoch: 1,
        kind: kind.to_owned(),
        amount: Decimal::from(amount),
        ref_id: Some(ref_id),
        ts_ist_rfc3339: "2026-11-19T11:00:00+05:30".to_owned(),
        fill,
    };
    let fill = LedgerFill {
        symbol: symbol.to_owned(),
        qty,
        product: product.to_owned(),
    };
    let amount = i64::from(qty) * if kind == "buy" { -100 } else { 100 };
    store
        .append_many(vec![
            line("charge", -1, None),
            line(kind, amount, Some(fill)),
        ])
        .await
        .unwrap();
}

fn symbols(held: HeldSymbols) -> Vec<String> {
    match held {
        HeldSymbols::Read(mut s) => {
            s.sort();
            s
        }
        HeldSymbols::Unreadable => panic!("open positions should be readable"),
    }
}

/// AC-119: net open symbols, all products, each once; a position sold out is not held; no paper
/// session yet is an empty list; a ledger that cannot be read is `Unreadable`, never empty.
#[tokio::test]
async fn ac119_held_symbols_are_the_net_open_symbols_of_the_paper_ledger() {
    let _log = capture();
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("x.db");
    let store = open_store(&db).await.unwrap();
    assert!(symbols(held_symbols(&store).await).is_empty(), "no session");

    drop(boot(&db).await.unwrap());
    assert!(symbols(held_symbols(&store).await).is_empty(), "no trades");
    trade(&store, 1, "buy", "BBB", 10, "cnc").await;
    trade(&store, 2, "buy", "CCC", 5, "mis").await;
    trade(&store, 3, "buy", "CCC", 5, "cnc").await;
    trade(&store, 4, "buy", "SOLDOUT", 4, "cnc").await;
    trade(&store, 5, "sell", "SOLDOUT", 4, "cnc").await;
    trade(&store, 6, "sell", "BBB", 3, "cnc").await;
    assert_eq!(symbols(held_symbols(&store).await), ["BBB", "CCC"]);

    let mut c = SqliteConnectOptions::new()
        .filename(&db)
        .foreign_keys(false)
        .connect()
        .await
        .unwrap();
    sqlx::query("ALTER TABLE paper_ledger RENAME TO paper_ledger_gone")
        .execute(&mut c)
        .await
        .unwrap();
    c.close().await.unwrap();
    assert!(matches!(
        held_symbols(&store).await,
        HeldSymbols::Unreadable
    ));
}

/// AC-119: `build` passes the held symbols to the loader before it refuses the open lots. Neither
/// symbol still held was ever in the master, so the start-up warning names both. A first-ever
/// start says nothing about unreadable positions.
#[tokio::test]
async fn ac119_start_passes_every_held_symbol_to_the_spec_loader() {
    let (buf, _g) = capture();
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("x.db");
    drop(boot(&db).await.unwrap());
    let unreadable = SpecWarning::HeldPositionsUnreadable.log_fields().category;
    let first = buf.take();
    assert!(!first.contains(unreadable), "first start: {first}");

    let store = open_store(&db).await.unwrap();
    // A current master, so the load is not refused as empty.
    let other = Instrument {
        instrument_token: 1,
        exchange_token: 1,
        tradingsymbol: "TESTEQ".into(),
        name: "TESTEQ".into(),
        exchange: Exchange::Nse,
        instrument_type: InstrumentType::Equity,
        segment: "NSE".into(),
        expiry: None,
        strike: None,
        tick_size: "0.05".parse().unwrap(),
        lot_size: 1,
    };
    let on = chrono::NaiveDate::from_ymd_opt(2026, 11, 19).unwrap();
    store.upsert_instruments(&[other], on).await.unwrap();
    trade(&store, 1, "buy", "HELDGONEA", 5, "cnc").await;
    trade(&store, 2, "buy", "HELDGONEB", 5, "mis").await;
    trade(&store, 3, "buy", "HELDSOLD", 5, "cnc").await;
    trade(&store, 4, "sell", "HELDSOLD", 5, "cnc").await;
    drop(store);

    buf.take();
    let _ = boot(&db).await;
    let logs = buf.take();
    assert!(
        logs.lines()
            .any(|l| l.contains("WARN") && l.contains("HELDGONEA") && l.contains("HELDGONEB")),
        "no start-up warning naming both held symbols: {logs}"
    );
    assert!(!logs.contains("HELDSOLD"), "sold out, not held: {logs}");
}
