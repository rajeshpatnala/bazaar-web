//! F10 slice 10 / 5a1t acceptance (AC-74a): `FillLedger::book` on a `PaperAccount` over a real
//! file `SqliteStore` stores each booked line field by field, with exact paise amounts.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::sync::Arc;

use bazaar_core::ports::{LedgerEntry, LedgerFill, PaperLedgerRepo, SourceError};
use bazaar_core::testutil::FakeClock;
use bazaar_execution::fills::{FillLedger, FillLine, LedgerFault, LedgerRefusal};
use bazaar_execution::types::Product;
use bazaar_paper::account::{ChargeSource, PaperAccount, RefuseAll, ResetReason, ResetRequest};
use bazaar_store::SqliteStore;
use chrono::TimeZone;
use rust_decimal::Decimal;

/// Charge from the fill's own qty, 2 + 0.5 x qty, so a stored charge traces to its fill.
struct PerQty;
impl ChargeSource for PerQty {
    fn charge(
        &self,
        _: &str,
        _: bool,
        qty: u32,
        _: Decimal,
        _: &str,
    ) -> Result<Decimal, SourceError> {
        Ok(d("2") + d("0.5") * Decimal::from(qty))
    }
}

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn line(ref_id: u128, is_buy: bool, qty: u32, price: &str, product: Product) -> FillLine {
    FillLine {
        ref_id,
        symbol: "AAA".into(),
        is_buy,
        qty,
        price: d(price),
        product,
        epoch: 1,
    }
}

/// A buy then a partial sell at prices with paise, then a sell under the other product.
#[tokio::test]
async fn fill_ledger_sqlite_round_trip_ac74a() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(&dir.path().join("x.db")).await.unwrap();
    let now = chrono_tz::Asia::Kolkata.with_ymd_and_hms(2026, 12, 1, 10, 0, 0);
    let clock = Arc::new(FakeClock::at(now.unwrap()));
    let a = PaperAccount::new(store.clone(), PerQty, clock, d("1000000"));
    let req = ResetRequest {
        reason: ResetReason::Initial,
        actor: "tester".into(),
    };
    assert_eq!(a.reset(&req, &RefuseAll).await, Ok(1));
    let money = || async {
        let b = a.balances().await.unwrap();
        (b.cash, b.charges_paid)
    };

    a.book(line(1, true, 10, "123.45", Product::Cnc))
        .await
        .unwrap();
    assert_eq!(money().await, (d("998758.50"), d("7")), "-1234.50 - 7");
    a.book(line(2, false, 4, "130.05", Product::Cnc))
        .await
        .unwrap();
    assert_eq!(money().await, (d("999274.70"), d("11")), "+520.20 - 4");

    let before = PaperLedgerRepo::current_epoch(&store).await.unwrap();
    let mis = line(3, false, 1, "130.05", Product::Mis);
    assert_eq!(
        a.book(mis).await,
        Err(LedgerFault::Refused(LedgerRefusal::NoPosition))
    );
    assert_eq!(
        money().await,
        (d("999274.70"), d("11")),
        "refusal moves nothing"
    );
    // RISK-404-1: a sell of a symbol not held, same product, is refused too.
    let bbb = FillLine {
        symbol: "BBB".into(),
        ..line(4, false, 1, "130.05", Product::Cnc)
    };
    assert_eq!(
        a.book(bbb).await,
        Err(LedgerFault::Refused(LedgerRefusal::NoPosition))
    );
    assert_eq!(
        money().await,
        (d("999274.70"), d("11")),
        "BBB moves nothing"
    );
    let after = PaperLedgerRepo::current_epoch(&store).await.unwrap();
    assert_eq!(after, before, "the refused sell added no row");

    let fill = |q| {
        Some(LedgerFill {
            symbol: "AAA".into(),
            qty: q,
            product: "cnc".into(),
        })
    };
    let got: Vec<_> = after[1..]
        .iter()
        .map(|e: &LedgerEntry| (e.kind.as_str(), e.ref_id, e.amount, e.fill.clone()))
        .collect();
    assert_eq!(
        got,
        [
            ("charge", Some(1), d("-7"), None),
            ("buy", Some(1), d("-1234.50"), fill(10)),
            ("charge", Some(2), d("-4"), None),
            ("sell", Some(2), d("520.20"), fill(4)),
        ]
    );
}
