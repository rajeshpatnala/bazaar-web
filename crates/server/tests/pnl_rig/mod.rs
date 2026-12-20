//! Shared rig for the F10 slice 10 / 4 acceptance tests (tests first). Every name the slice's
//! code must provide is used ONLY here, so a rename is one edit:
//! - `bazaar_server::runtime::MarkSource::new(clock, max_quote_age_secs)`: marks from executor
//!   ticks; `record(&Tick)` keeps a tick; a mark is usable only when fresh (age <= the key),
//!   from today's IST date and positive.
//! - `LedgerPnl::new(store, Arc<MarkSource>, clock, starting_cash)`: a `PnlSource` over every
//!   session of the ledger (one read, `RESTORE_READ_BOUND`).
#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    unreachable_pub
)]

use std::path::Path;
use std::sync::Arc;

use bazaar_core::calendar::MarketCalendar;
use bazaar_core::clock::Clock;
use bazaar_core::config::{CalendarConfig, RiskConfig, load, parse_str};
use bazaar_core::ports::AuditRepo;
use bazaar_execution::breaker::DailyLossBreaker;
use bazaar_paper::cost_pool::PaperSessionId;
use bazaar_paper::cost_pool::replay::ReplayLine;
use bazaar_paper::fill::Tick;
use bazaar_paper::pnl::{SharedFigures, session_figures, shared_figures};
use bazaar_server::runtime::{LedgerPnl, MarkSource};
use bazaar_store::{AllSessions, SqliteStore};
use chrono::Duration;
use rust_decimal::Decimal;

use crate::restore_common::{Env, TUE, d};

pub use crate::restore_common::MON;
pub const WED: (u32, u32) = (12, 2);

fn root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// `data.max_quote_age_secs` of the shipped risk config: the one key (AC-28), never a literal.
pub fn max_age() -> u32 {
    let text = std::fs::read_to_string(root().join("fixtures/config/risk.toml")).unwrap();
    parse_str::<RiskConfig>(&text)
        .unwrap()
        .data
        .max_quote_age_secs
}

pub fn calendar() -> MarketCalendar {
    MarketCalendar::from_config(&load::<CalendarConfig>(&root().join("fixtures/config")).unwrap())
}

/// A mark source on the env's clock and the ledger source over it; `cash` is the paper
/// starting cash (the cap on both bases).
pub async fn pnl_with(env: &Env, cash: &str, max_age_secs: u32) -> (LedgerPnl, Arc<MarkSource>) {
    let marks = Arc::new(MarkSource::new(env.clock.clone(), max_age_secs));
    let pnl = LedgerPnl::new(env.store().await, marks.clone(), env.clock.clone(), d(cash));
    (pnl, marks)
}

/// One fresh tick one second after the env's clock now, kept as a mark.
pub fn mark(env: &Env, marks: &MarkSource, symbol: &str, price: &str) {
    marks.record(&env.next_tick(symbol, price, 1_000));
}

/// A tick stamped `at` (any time), kept as a mark.
pub fn mark_at(marks: &MarkSource, symbol: &str, price: &str, at: chrono::DateTime<chrono_tz::Tz>) {
    marks.record(&Tick {
        symbol: symbol.into(),
        price: d(price),
        volume: 1_000,
        lower_circuit: None,
        upper_circuit: None,
        at,
    });
}

pub fn age(env: &Env, secs: i64) {
    env.clock.advance(Duration::seconds(secs));
}

/// P#`session` created: an opening line and its `opened` event, both dated Tuesday.
pub async fn second_session(env: &Env, session: u32, cash: &str) {
    env.forge_line(session, "opening", cash, TUE).await;
    env.open_session_event(session).await;
}

/// The reference day and week figures: the pure paper functions over every stored line, with a
/// mark for the pools held (a pool with no mark would refuse, so give one when something is held).
pub async fn oracle(
    env: &Env,
    cash: &str,
    mark: impl Fn(&str) -> Option<Decimal>,
) -> SharedFigures {
    let AllSessions::Lines { active, lines } = env
        .store()
        .await
        .ledger_all_sessions(usize::MAX / 2)
        .await
        .unwrap()
    else {
        panic!("over bound");
    };
    let replay: Vec<ReplayLine<'_>> = lines
        .iter()
        .map(|l| ReplayLine {
            session: l.epoch,
            kind: &l.kind,
            amount: l.amount,
            ref_id: l.ref_id,
            ts_ist_rfc3339: &l.ts_ist_rfc3339,
            symbol: l.fill.as_ref().map(|f| f.symbol.as_str()),
            qty: l.fill.as_ref().map(|f| f.qty),
            product: l.fill.as_ref().map(|f| f.product.as_str()),
        })
        .collect();
    let today = env.clock.now_ist().date_naive();
    let s = session_figures(&replay, today, PaperSessionId::new(active).unwrap(), mark).unwrap();
    shared_figures(&s, d(cash)).unwrap()
}

/// The breaker over a ledger source: 2 % limit, 3 % hard ceiling, trip rows to the env's store.
pub async fn breaker(
    env: &Env,
    pnl: LedgerPnl,
) -> (DailyLossBreaker<LedgerPnl, SqliteStore>, Arc<SqliteStore>) {
    let audit = Arc::new(env.store().await);
    let b = DailyLossBreaker::new(
        pnl,
        audit.clone(),
        calendar(),
        Decimal::from(2),
        Decimal::from(3),
        env.clock.now_ist(),
    )
    .await
    .unwrap();
    (b, audit)
}

/// Every `breaker_tripped` audit payload, parsed.
pub async fn trip_rows(audit: &SqliteStore) -> Vec<serde_json::Value> {
    AuditRepo::read_all(audit)
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.draft.kind == "breaker_tripped")
        .map(|r| serde_json::from_str(&r.draft.payload).unwrap())
        .collect()
}

/// One ledger row inserted at the end of the table (so rows of sessions interleave by id).
/// `fill` is (symbol, qty) for a trade line.
pub async fn raw_line(
    env: &Env,
    session: u32,
    kind: &str,
    amount: &str,
    ref_id: u32,
    fill: Option<(&str, u32)>,
) {
    let (sym, qty, prod) = fill.map_or(
        ("NULL".to_owned(), "NULL".to_owned(), "NULL".to_owned()),
        |(s, q)| (format!("'{s}'"), q.to_string(), "'cnc'".to_owned()),
    );
    env.forge_unchecked(&format!(
        "INSERT INTO paper_ledger (epoch, kind, amount, ref_id, ts_ist, symbol, qty, product) \
         VALUES ({session}, '{kind}', '{amount}', '{ref_id}', '{}', {sym}, {qty}, {prod})",
        crate::restore_common::stamp(TUE)
    ))
    .await;
}

/// P#1 loses on Tuesday: buy 100 at 100, sell 100 at `sell` (charge 10 each way).
pub async fn day_loss(env: &Env, sell: &str) {
    env.fill(1, TUE, true, "ABC", "cnc", 100, "100", "10").await;
    env.fill(1, TUE, false, "ABC", "cnc", 100, sell, "10").await;
}
