//! AC-76 (a), slice 5a2: paper is buy-first only (P19). An MIS sell that would open a short is
//! refused naming `no position to sell`, and nothing moves.
//!
//! The developer adds `mod sell_first;` beside `mod seed;` in `executor.rs` (test module).

use super::{Audit, Flat, Ledger};
use crate::executor::*;
use crate::fill::tests::{at, cal, cfg, d, tick};
use bazaar_core::segment::{InstrumentKind, Segment};
use bazaar_core::testutil::FakeClock;

const NO_POSITION: ExecError = ExecError::InvalidInput("no position to sell");

/// "ABC", lot 5, tick 0.05, always fresh.
#[derive(Clone, Default)]
struct Master;

impl SpecSource for Master {
    fn spec(&self, s: &str) -> Option<InstrumentSpec> {
        (s == "ABC").then(|| InstrumentSpec {
            segment: Segment::Equity,
            kind: InstrumentKind::CashNonFno,
            lot_size: 5,
            tick_size: d("0.05"),
            freeze_qty: None,
            freshness: crate::fill::SpecFreshness::Fresh,
        })
    }
    fn spec_on(&self, s: &str, _: chrono::NaiveDate) -> Option<InstrumentSpec> {
        self.spec(s)
    }
}

struct Rig {
    ex: PaperExecutor<Ledger, Flat, Audit, Master>,
    ledger: Ledger,
    audit: Audit,
    clock: Arc<FakeClock>,
}

/// Rs 1,00,000 paper cash, reference price Rs 100.
async fn rig() -> Rig {
    let ledger = Ledger::default();
    let audit = Audit::default();
    let clock = Arc::new(FakeClock::at(at(10, 0, 0)));
    let acct = Arc::new(PaperAccount::new(
        ledger.clone(),
        Flat::default(),
        clock.clone(),
        d("100000"),
    ));
    acct.reset(
        &crate::account::ResetRequest {
            reason: crate::account::ResetReason::Initial,
            actor: "test".into(),
        },
        &crate::account::RefuseAll,
    )
    .await
    .unwrap();
    let ex = PaperExecutor::new(
        acct,
        audit.clone(),
        Master,
        clock.clone(),
        Arc::new(cal()),
        cfg(),
        ValidatedSquareOffTime::new(
            &cal(),
            at(10, 0, 0).date_naive(),
            chrono::NaiveTime::from_hms_opt(13, 30, 0).unwrap(),
            &[(Segment::Equity, InstrumentKind::CashNonFno)],
        )
        .unwrap(),
    );
    let r = Rig {
        ex,
        ledger,
        audit,
        clock,
    };
    r.tick("100", 0).await;
    r
}

impl Rig {
    async fn tick(&self, price: &str, secs: u32) {
        let t = tick(price, 100_000, secs);
        self.clock.set(t.at);
        self.ex.on_tick(&t).await;
    }

    /// Buy `qty` at a Rs 100 limit and fill it.
    async fn hold(&self, qty: u32, product: Product) {
        let buy = intent(1, Side::Buy, qty, product);
        self.ex.accept(&buy).await.unwrap();
        self.tick("100", 1).await;
        self.tick("99.95", 2).await;
        assert_eq!(self.ex.position("ABC", product), i64::from(qty), "setup");
        assert_eq!(self.ex.working_count(), 0, "setup");
    }

    /// Working book, positions, cash, the last epoch's lines and the recorded audits.
    async fn snapshot(&self) -> (usize, i64, i64, Decimal, Vec<(String, Decimal)>, usize) {
        let lines = lock(&self.ledger.epochs)
            .last()
            .unwrap()
            .iter()
            .map(|l| (l.kind.clone(), l.amount))
            .collect();
        (
            self.ex.working_count(),
            self.ex.position("ABC", Product::Mis),
            self.ex.position("ABC", Product::Cnc),
            self.ex.account.balances().await.unwrap().cash,
            lines,
            lock(&self.audit.rows).len(),
        )
    }

    /// `i` is refused for exactly `NO_POSITION`; working book, positions, cash and lines stay.
    async fn refused(&self, i: &OrderIntent) {
        let before = self.snapshot().await;
        assert_eq!(self.ex.accept(i).await, Err(NO_POSITION), "{i:?}");
        assert_eq!(self.snapshot().await, before, "{i:?}");
    }
}

fn intent(id: u128, side: Side, qty: u32, product: Product) -> OrderIntent {
    OrderIntent {
        id: IntentId(id),
        symbol: "ABC".into(),
        side,
        qty,
        kind: OrderKind::Limit(d("100")),
        product,
        reduce_only: false,
        created_at: at(10, 0, 0),
    }
}

/// AC-76 (a): flat, an MIS sell is refused (limit and market); with only CNC held an MIS sell is
/// refused too; with MIS held, exactly the held quantity is accepted but, net of that working
/// sell, one more lot is refused (a guard that checks only "something is held" fails here).
#[tokio::test]
async fn mis_sell_first_is_refused_naming_no_position() {
    let flat = rig().await;
    flat.refused(&intent(2, Side::Sell, 5, Product::Mis)).await;
    let mut market = intent(3, Side::Sell, 5, Product::Mis);
    market.kind = OrderKind::Market;
    flat.refused(&market).await;

    let cnc = rig().await;
    cnc.hold(50, Product::Cnc).await;
    cnc.refused(&intent(2, Side::Sell, 5, Product::Mis)).await;

    let mis = rig().await;
    mis.hold(10, Product::Mis).await;
    mis.ex
        .accept(&intent(2, Side::Sell, 10, Product::Mis))
        .await
        .unwrap();
    assert_eq!(mis.ex.working_count(), 1);
    mis.refused(&intent(3, Side::Sell, 5, Product::Mis)).await;
}
