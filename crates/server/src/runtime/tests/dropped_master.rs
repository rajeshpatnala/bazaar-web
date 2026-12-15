//! AC-505 (slice 9a3), through the wired server: a watchlist symbol dropped from the instrument
//! master gets no spec at start, so an approved entry in it is refused as "unknown instrument".

use bazaar_paper::executor::TickOutcome;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{ConnectOptions, Connection};

use super::*;

/// `OpenBase`, with the stop above the price for a sell, so a short entry passes the gate too.
struct EitherSide(OpenBase);

impl GateContext for EitherSide {
    fn inputs(&self, i: &OrderIntent) -> Option<GateInputsOwned> {
        let mut g = self.0.inputs(i)?;
        if i.side == Side::Sell {
            g.stop = Some(d("1960"));
        }
        Some(g)
    }
}

fn listing(symbol: &str, token: u32) -> Instrument {
    Instrument {
        instrument_token: token.into(),
        exchange_token: token.into(),
        tradingsymbol: symbol.into(),
        ..master_row()
    }
}

/// The latest import (today) lists AAA. DROPA's row is still in the master, dated yesterday:
/// the shape that loads Fresh without the date check. Written by SQL so it holds whether or not
/// an import deletes the rows it no longer lists.
async fn dropped_env() -> Env {
    let e = env_aged(&["AAA", "DROPA"], 1).await; // first import yesterday, never two on one day
    let today = e.clock.now_ist().date_naive();
    let yesterday = today - chrono::Duration::days(1);
    let store = bazaar_cli::compose::open_store(&e.db).await.unwrap();
    store
        .upsert_instruments(&[listing("AAA", 2001), listing("DROPA", 2002)], today)
        .await
        .unwrap();
    let mut c = SqliteConnectOptions::new()
        .filename(&e.db)
        .connect()
        .await
        .unwrap();
    for table in ["instruments", "instrument_snapshots"] {
        let done = sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE {table} SET fetched_on = '{yesterday}' WHERE tradingsymbol = 'DROPA'"
        )))
        .execute(&mut c)
        .await
        .unwrap();
        assert_eq!(done.rows_affected(), 1, "setup: {table}");
    }
    c.close().await.unwrap();
    assert_eq!(store.last_fetched_on().await, Ok(Some(today)), "setup");
    let row = InstrumentRepo::get(&store, &Exchange::Nse, "DROPA").await;
    assert!(matches!(row, Ok(Some(_))), "setup: {row:?}");
    e
}

fn cnc(e: &Env, id: u128, symbol: &str, side: Side) -> OrderIntent {
    OrderIntent {
        id: IntentId(id),
        side,
        product: Product::Cnc,
        created_at: e.clock.now_ist(),
        ..e.order(symbol)
    }
}

async fn submit_and_approve(e: &Env, rt: &Runtime, order: OrderIntent) -> Outcome {
    let id = order.id;
    let out = rt.handle.submit(order).await.unwrap();
    assert_eq!(out, Outcome::Queued, "the gate must pass it: {out:?}");
    e.clock.advance(chrono::Duration::seconds(2));
    rt.handle
        .decide(id, ApprovalDecision::Approve, "owner")
        .await
        .unwrap()
}

async fn tick(e: &Env, rt: &Runtime, symbol: &str, price: &str) -> TickOutcome {
    e.clock.advance(chrono::Duration::seconds(1));
    rt.paper
        .on_tick(&Tick {
            symbol: symbol.into(),
            price: d(price),
            volume: 1_000_000,
            lower_circuit: None,
            upper_circuit: None,
            at: e.clock.now_ist(),
        })
        .await
}

/// Cash is the sum of these lines, so equal lines mean no cash, trade or charge moved.
async fn ledger(rt: &Runtime) -> Vec<(String, Decimal)> {
    let lines = PaperLedgerRepo::current_epoch(&rt.store).await.unwrap();
    lines.into_iter().map(|l| (l.kind, l.amount)).collect()
}

/// AC-505: a buy and a short sale of the dropped symbol, each queued by the gate and approved,
/// are refused by the executor for the missing spec and move nothing. The same buy of the listed
/// symbol is placed and fills.
#[tokio::test]
async fn buy_of_dropped_watchlist_symbol_refused() {
    let e = dropped_env().await;
    let risk = fixture_risk().replace(
        "paper_starting_cash_inr = \"250000\"",
        "paper_starting_cash_inr = \"100000\"",
    );
    assert!(risk.contains("\"100000\""), "setup: cash edit was a no-op");
    let rt = start_with(
        &e.db,
        &risk,
        e.cfg.path(),
        e.clock.clone(),
        e.calendar(),
        GoodQuote(e.clock.clone()),
        EitherSide(OpenBase(e.clock.clone())),
    )
    .await
    .unwrap();
    let before = ledger(&rt).await;
    assert!(before.iter().all(|l| l.0 == "opening"), "{before:?}");

    for (id, side) in [(1, Side::Buy), (2, Side::Sell)] {
        // A price for the symbol, so a missing price is never the reason.
        tick(&e, &rt, "DROPA", "1950").await;
        let out = submit_and_approve(&e, &rt, cnc(&e, id, "DROPA", side)).await;
        assert_eq!(
            out,
            Outcome::ExecFailed(ExecError::InvalidInput("unknown instrument")),
            "{side:?}"
        );
        assert_eq!(rt.paper.working_count(), 0, "{side:?}");
        let t = tick(&e, &rt, "DROPA", "1945").await;
        assert!(t.fills.is_empty(), "{side:?}: {t:?}");
        assert_eq!(rt.paper.position("DROPA", Product::Cnc), 0, "{side:?}");
        assert_eq!(ledger(&rt).await, before, "{side:?}");
    }

    tick(&e, &rt, "AAA", "1950").await;
    let out = submit_and_approve(&e, &rt, cnc(&e, 3, "AAA", Side::Buy)).await;
    assert!(matches!(out, Outcome::Placed(_)), "control: {out:?}");
    tick(&e, &rt, "AAA", "1950").await;
    let t = tick(&e, &rt, "AAA", "1945").await;
    assert_eq!(t.fills.len(), 1, "control: {t:?}");
    assert_eq!(rt.paper.position("AAA", Product::Cnc), 10);
}
