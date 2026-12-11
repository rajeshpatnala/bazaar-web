//! F10 slice 10 / 2c acceptance (AC-19, AC-20): `PaperAccount::apply_fill` over a real file
//! `SqliteStore` writes the fill fields, and the stored lines replay into the same pools.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::Path;
use std::sync::Arc;

use bazaar_core::ports::{LedgerEntry, LedgerFill, PaperLedgerRepo, RepoError, SourceError};
use bazaar_core::testutil::FakeClock;
use bazaar_execution::types::Product;
use bazaar_paper::account::{
    AccountError, ChargeSource, FillBooking, PaperAccount, RefuseAll, ResetReason, ResetRequest,
};
use bazaar_paper::cost_pool::PaperSessionId;
use bazaar_paper::cost_pool::replay::{LineFault, PoolKey, ReplayLine, Replayed, replay_pools};
use bazaar_store::SqliteStore;
use chrono::{NaiveDate, TimeZone};
use rust_decimal::Decimal;
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteConnectOptions;

struct Flat;
impl ChargeSource for Flat {
    fn charge(
        &self,
        _: &str,
        _: bool,
        _: u32,
        _: Decimal,
        _: &str,
    ) -> Result<Decimal, SourceError> {
        Ok(Decimal::from(20))
    }
}

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn booking(
    ref_id: u128,
    symbol: &str,
    is_buy: bool,
    qty: u32,
    price: &str,
    product: &str,
) -> FillBooking {
    FillBooking {
        ref_id,
        symbol: symbol.into(),
        is_buy,
        qty,
        price: d(price),
        product: product.into(),
        held_qty: if is_buy { 0 } else { qty },
    }
}

async fn opened(db: &Path) -> (SqliteStore, PaperAccount<SqliteStore, Flat>) {
    let store = SqliteStore::open(db).await.unwrap();
    let now = chrono_tz::Asia::Kolkata.with_ymd_and_hms(2026, 12, 1, 10, 0, 0);
    let clock = Arc::new(FakeClock::at(now.unwrap()));
    let account = PaperAccount::new(store.clone(), Flat, clock, d("1000000"));
    let req = ResetRequest {
        reason: ResetReason::Initial,
        actor: "tester".into(),
    };
    assert_eq!(account.reset(&req, &RefuseAll).await, Ok(1));
    (store, account)
}

async fn lines(store: &SqliteStore) -> Vec<LedgerEntry> {
    PaperLedgerRepo::current_epoch(store).await.unwrap()
}

fn pools(lines: &[LedgerEntry]) -> Replayed {
    let replayable = lines.iter().map(|e| ReplayLine {
        session: e.epoch,
        kind: &e.kind,
        amount: e.amount,
        ref_id: e.ref_id,
        ts_ist_rfc3339: &e.ts_ist_rfc3339,
        symbol: e.fill.as_ref().map(|f| f.symbol.as_str()),
        qty: e.fill.as_ref().map(|f| f.qty),
        product: e.fill.as_ref().map(|f| f.product.as_str()),
    });
    replay_pools(replayable, NaiveDate::from_ymd_opt(2026, 12, 1).unwrap()).unwrap()
}

fn key(symbol: &str, product: Product) -> PoolKey {
    PoolKey {
        session: PaperSessionId::new(1).unwrap(),
        symbol: symbol.into(),
        product,
    }
}

/// The two lines one booked fill must leave: charge, then trade, one `ref_id` and session.
fn assert_pair(pair: &[LedgerEntry], b: &FillBooking) {
    let (charge, trade) = (&pair[0], &pair[1]);
    let kind = if b.is_buy { "buy" } else { "sell" };
    assert_eq!(
        (charge.kind.as_str(), trade.kind.as_str()),
        ("charge", kind)
    );
    assert_eq!((charge.epoch, trade.epoch), (1, 1));
    assert_eq!(
        (charge.ref_id, trade.ref_id),
        (Some(b.ref_id), Some(b.ref_id))
    );
    assert_eq!(charge.amount, d("-20"));
    assert_eq!(charge.fill, None, "the charge carries no fill field");
    let notional = b.price * Decimal::from(b.qty);
    let signed = if b.is_buy { -notional } else { notional };
    assert_eq!(trade.amount, signed, "buy < 0 < sell, qty x price exactly");
    let want = LedgerFill {
        symbol: b.symbol.clone(),
        qty: b.qty,
        product: b.product.clone(),
    };
    assert_eq!(trade.fill, Some(want), "this fill's own figures");
}

/// One order of 10 filled as 3 then 7, then 4 sold: each line holds its own increment.
#[tokio::test]
async fn booked_fill_round_trips_into_pool_ac19() {
    let dir = tempfile::tempdir().unwrap();
    let (store, account) = opened(&dir.path().join("x.db")).await;
    let first = booking(5, "M&M", true, 3, "100.05", "cnc");
    let second = booking(5, "M&M", true, 7, "101.10", "cnc");
    account.apply_fill(&first).await.unwrap();
    account.apply_fill(&second).await.unwrap();

    let got = lines(&store).await;
    assert_eq!(got.len(), 5);
    assert_eq!(got[0].fill, None, "the opening line carries no fill field");
    assert_pair(&got[1..3], &first);
    assert_pair(&got[3..5], &second);
    let held = pools(&got).pools[&key("M&M", Product::Cnc)];
    assert_eq!(held.qty(), 10);
    assert_eq!(held.cost(), d("1007.85"));
    assert_eq!(held.unsold_charges(), d("40"));

    let sale = booking(6, "M&M", false, 4, "110.00", "cnc");
    let balances = account.apply_fill(&sale).await.unwrap();
    let got = lines(&store).await;
    assert_pair(&got[5..], &sale);
    // 1000000 - 300.15 - 707.70 + 440.00 - 3 charges of 20.
    assert_eq!(balances.cash, d("999372.15"));
    assert_eq!(balances.charges_paid, d("60"));
    assert_eq!((balances.epoch, balances.entries), (Some(1), 7));
    let replayed = pools(&got);
    let left = replayed.pools[&key("M&M", Product::Cnc)];
    assert_eq!(left.qty(), 6);
    assert_eq!(left.cost(), d("604.71"));
    assert_eq!(left.unsold_charges(), d("24"));
    assert_eq!(replayed.sales.len(), 1);
}

/// The product is part of the pool: an MIS exit takes from the MIS pool only.
#[tokio::test]
async fn mis_sell_replays_against_the_mis_pool_only_ac19() {
    let dir = tempfile::tempdir().unwrap();
    let (store, account) = opened(&dir.path().join("x.db")).await;
    for b in [
        booking(1, "BAJAJ-AUTO", true, 5, "100", "mis"),
        booking(2, "BAJAJ-AUTO", true, 8, "100", "cnc"),
        booking(3, "BAJAJ-AUTO", false, 5, "99", "mis"),
    ] {
        account.apply_fill(&b).await.unwrap();
    }
    let replayed = pools(&lines(&store).await);
    assert_eq!(replayed.pools[&key("BAJAJ-AUTO", Product::Mis)].qty(), 0);
    assert_eq!(replayed.pools[&key("BAJAJ-AUTO", Product::Cnc)].qty(), 8);
}

/// Every label the executor can send is bookable: a new variant fails this match first.
#[tokio::test]
async fn product_labels_match_store_rule_ac18() {
    let dir = tempfile::tempdir().unwrap();
    let (store, account) = opened(&dir.path().join("x.db")).await;
    let all = [Product::Cnc, Product::Mis, Product::Nrml];
    for (id, product) in (1_u128..).zip(all) {
        match product {
            Product::Cnc | Product::Mis | Product::Nrml => {}
        }
        let b = booking(id, "INFY", true, 1, "100", product.as_str());
        account.apply_fill(&b).await.unwrap();
        let got = lines(&store).await;
        assert_pair(&got[got.len() - 2..], &b);
    }
}

/// A fill the store refuses leaves neither line, and the cash as it was.
#[tokio::test]
async fn apply_fill_with_a_refused_fill_field_writes_neither_line_ac18() {
    let dir = tempfile::tempdir().unwrap();
    let (store, account) = opened(&dir.path().join("x.db")).await;
    let before = (lines(&store).await, account.balances().await.unwrap());
    // Since 2d a product label replay cannot read is refused by the account before the store
    // (the store's own refusal of it is in store/tests/ledger_fill_fields.rs).
    let store_refuses = AccountError::Ledger(RepoError::Other);
    let replay_refuses = AccountError::ReplayBound(LineFault::UnknownProduct);
    for (b, want) in [
        (booking(1, "infy", true, 1, "100", "cnc"), store_refuses),
        (booking(1, "INFY ", true, 1, "100", "cnc"), store_refuses),
        (booking(1, "INFY", true, 1, "100", "MIS"), replay_refuses),
        (booking(1, "INFY", false, 1, "100", "Cnc"), replay_refuses),
    ] {
        let got = account.apply_fill(&b).await;
        assert_eq!(got, Err(want), "{b:?}");
        let now = (lines(&store).await, account.balances().await.unwrap());
        assert_eq!(now, before, "{b:?}");
    }
}

/// Charge and trade are one append: when the trade insert fails the charge is not left behind.
#[tokio::test]
async fn apply_fill_sends_one_paired_batch_ac20() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("x.db");
    let (store, account) = opened(&db).await;
    let raw = SqlitePool::connect_with(SqliteConnectOptions::new().filename(&db))
        .await
        .unwrap();
    sqlx::query(
        "CREATE TRIGGER boom BEFORE INSERT ON paper_ledger WHEN NEW.kind = 'buy' \
         BEGIN SELECT RAISE(ABORT, 'boom'); END",
    )
    .execute(&raw)
    .await
    .unwrap();
    let before = (lines(&store).await, account.balances().await.unwrap());
    let b = booking(1, "INFY", true, 1, "100", "cnc");
    let got = account.apply_fill(&b).await;
    assert_eq!(got, Err(AccountError::Ledger(RepoError::Other)));
    let now = (lines(&store).await, account.balances().await.unwrap());
    assert_eq!(now, before);
}
