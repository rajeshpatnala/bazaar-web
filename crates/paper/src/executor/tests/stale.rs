//! AC-97 (slice 9a1): a spec marked stale serves only a `reduce_only` sell of what is held.
//!
//! The server cannot restart with an open lot yet, so the restart after a refused import is
//! played by the spec source: fresh while the position is bought, stale afterwards.

use super::{Audit, Flat, Ledger};
use crate::executor::*;
use crate::fill::tests::{at, cal, cfg, d, tick};
use crate::fill::{SpecFreshness, Tick};
use bazaar_core::segment::{InstrumentKind, Segment};
use bazaar_core::testutil::FakeClock;
use std::sync::atomic::{AtomicBool, Ordering};

const STALE: ExecError = ExecError::InvalidInput("stale instrument master");
const NO_POSITION: ExecError = ExecError::InvalidInput("no position to sell");
const UNKNOWN: ExecError = ExecError::InvalidInput("unknown instrument");

/// "ABC", lot 5, tick 0.05; marked stale while the flag is set.
#[derive(Clone, Default)]
struct Master(Arc<AtomicBool>);

impl SpecSource for Master {
    fn spec(&self, s: &str) -> Option<InstrumentSpec> {
        (s == "ABC").then(|| InstrumentSpec {
            segment: Segment::Equity,
            kind: InstrumentKind::CashNonFno,
            lot_size: 5,
            tick_size: d("0.05"),
            freeze_qty: None,
            freshness: if self.0.load(Ordering::SeqCst) {
                SpecFreshness::Stale
            } else {
                SpecFreshness::Fresh
            },
        })
    }
    /// Checked on the rig's start date, as `InstrumentSnapshot` does: fresh only on that date.
    fn spec_on(&self, s: &str, today: chrono::NaiveDate) -> Option<InstrumentSpec> {
        let mut spec = self.spec(s)?;
        if today != at(10, 0, 0).date_naive() {
            spec.freshness = SpecFreshness::Stale;
        }
        Some(spec)
    }
}

struct Rig {
    ex: PaperExecutor<Ledger, Flat, Audit, Master>,
    ledger: Ledger,
    clock: Arc<FakeClock>,
    master: Master,
}

/// Rs 1,00,000 paper cash, a fresh master and a reference price of Rs 100.
async fn rig() -> Rig {
    let (ledger, master) = (Ledger::default(), Master::default());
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
        Audit::default(),
        master.clone(),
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
        clock,
        master,
    };
    r.tick("100", 0).await;
    r
}

impl Rig {
    async fn tick(&self, price: &str, secs: u32) -> TickOutcome {
        self.feed(tick(price, 100_000, secs)).await
    }

    async fn feed(&self, t: Tick) -> TickOutcome {
        self.clock.set(t.at);
        self.ex.on_tick(&t).await
    }

    fn go_stale(&self) {
        self.master.0.store(true, Ordering::SeqCst);
    }

    /// Buy `qty` at a Rs 100 limit on the fresh master and fill it.
    async fn hold(&self, qty: u32, product: Product) {
        let buy = intent(1, Side::Buy, qty, OrderKind::Limit(d("100")), product);
        self.ex.accept(&buy).await.unwrap();
        self.tick("100", 1).await;
        self.tick("99.95", 2).await;
        assert_eq!(self.ex.position("ABC", product), i64::from(qty), "setup");
        assert_eq!(self.ex.working_count(), 0, "setup");
    }

    async fn cash(&self) -> Decimal {
        self.ex.account.balances().await.unwrap().cash
    }

    fn lines(&self) -> Vec<(String, Decimal)> {
        lock(&self.ledger.epochs)
            .last()
            .unwrap()
            .iter()
            .map(|l| (l.kind.clone(), l.amount))
            .collect()
    }

    /// `i` is refused for exactly `why`, and nothing moves.
    async fn refused(&self, i: &OrderIntent, why: ExecError) {
        let before = (
            self.ex.working_count(),
            self.ex.position("ABC", i.product),
            self.cash().await,
            self.lines(),
        );
        assert_eq!(self.ex.accept(i).await, Err(why), "{i:?}");
        let after = (
            self.ex.working_count(),
            self.ex.position("ABC", i.product),
            self.cash().await,
            self.lines(),
        );
        assert_eq!(after, before, "{i:?}");
    }
}

fn intent(id: u128, side: Side, qty: u32, kind: OrderKind, product: Product) -> OrderIntent {
    OrderIntent {
        id: IntentId(id),
        symbol: "ABC".into(),
        side,
        qty,
        kind,
        product,
        reduce_only: false,
        created_at: at(10, 0, 0),
    }
}

fn exit(id: u128, qty: u32, kind: OrderKind, product: Product) -> OrderIntent {
    OrderIntent {
        reduce_only: true,
        ..intent(id, Side::Sell, qty, kind, product)
    }
}

/// AC-97 with its rupee example: Rs 1,00,000 cash, a Rs 25,000 position (250 at Rs 100) with a
/// Rs 1,000 planned loss (stop Rs 96). The master goes stale; the exit is accepted and fills.
#[tokio::test]
async fn exit_of_held_symbol_allowed_when_master_import_refused() {
    let r = rig().await;
    r.hold(250, Product::Cnc).await;
    assert_eq!(r.cash().await, d("74999"), "Rs 25,000 and Rs 1 charge");
    r.go_stale();

    let sell = exit(2, 250, OrderKind::Limit(d("96")), Product::Cnc);
    let ack = r.ex.accept(&sell).await.unwrap();
    assert_eq!((ack.intent_id, ack.filled_qty), (IntentId(2), 0));
    assert_eq!(r.ex.working_count(), 1);
    assert_eq!(r.cash().await, d("74999"), "nothing moves before a fill");

    r.tick("96", 3).await;
    let out = r.tick("96.05", 4).await;
    assert!(out.rejected.is_empty(), "{:?}", out.rejected);
    assert_eq!(r.ex.position("ABC", Product::Cnc), 0);
    assert!(!r.ex.has_open_positions());
    assert_eq!(r.ex.working_count(), 0);
    // 1,00,000 - 25,000 - 1 + 24,000 - 1: the planned Rs 1,000 loss plus two charges.
    assert_eq!(r.cash().await, d("98998"));
    let lines = r.lines();
    let of = |kind: &str| -> Vec<Decimal> {
        lines.iter().filter(|l| l.0 == kind).map(|l| l.1).collect()
    };
    assert_eq!(of("buy"), [d("-25000")], "{lines:?}");
    assert_eq!(of("sell"), [d("24000")], "{lines:?}");
    assert_eq!(of("charge"), [d("-1"), d("-1")], "{lines:?}");
    assert_eq!(lines.len(), 5, "{lines:?}");
}

/// RISK-320-5: 250 bought on the checked date at Rs 100; the next trading day, with no new
/// import or restart, an entry is refused naming the stale master and the exit still fills.
#[tokio::test]
async fn exit_fills_after_session_rollover_without_new_import() {
    let r = rig().await;
    r.hold(250, Product::Cnc).await;
    let next_day = |price, s| Tick {
        at: at(10, 0, s) + chrono::Duration::days(1),
        ..tick(price, 100_000, s)
    };
    r.feed(next_day("96", 0)).await;
    let buy = intent(2, Side::Buy, 5, OrderKind::Limit(d("100")), Product::Cnc);
    r.refused(&buy, STALE).await;

    let sell = exit(3, 250, OrderKind::Limit(d("96")), Product::Cnc);
    r.ex.accept(&sell).await.unwrap();
    assert_eq!(r.ex.working_count(), 1);
    r.feed(next_day("96", 1)).await;
    let out = r.feed(next_day("96.05", 2)).await;
    assert!(out.rejected.is_empty(), "{:?}", out.rejected);
    assert_eq!(r.ex.position("ABC", Product::Cnc), 0);
    assert_eq!(r.ex.working_count(), 0);
    // 1,00,000 - 25,000 - 1 + 24,000 - 1.
    assert_eq!(r.cash().await, d("98998"));
    let lines = r.lines();
    let of = |kind: &str| -> Vec<Decimal> {
        lines.iter().filter(|l| l.0 == kind).map(|l| l.1).collect()
    };
    assert_eq!(of("sell"), [d("24000")], "{lines:?}");
    assert_eq!(of("charge"), [d("-1"), d("-1")], "{lines:?}");
    assert_eq!(lines.len(), 5, "{lines:?}");
}

/// A market exit works the same as a limit exit.
#[tokio::test]
async fn ac97_market_exit_is_accepted_on_a_stale_spec() {
    let r = rig().await;
    r.hold(250, Product::Cnc).await;
    r.go_stale();
    r.ex.accept(&exit(2, 250, OrderKind::Market, Product::Cnc))
        .await
        .unwrap();
    r.tick("96", 3).await;
    assert_eq!(r.ex.position("ABC", Product::Cnc), 0);
}

/// AC-97: anything that is not `reduce_only` is refused naming the stale master: a buy of a
/// flat or held symbol, a sell of a held one, and a sell of nothing (not "no position").
#[tokio::test]
async fn entry_refused_while_master_stale() {
    let flat = rig().await;
    flat.go_stale();
    let buy = intent(2, Side::Buy, 5, OrderKind::Limit(d("100")), Product::Cnc);
    let market = intent(3, Side::Buy, 5, OrderKind::Market, Product::Cnc);
    let sell = intent(4, Side::Sell, 5, OrderKind::Market, Product::Cnc);
    for i in [&buy, &market, &sell] {
        flat.refused(i, STALE).await;
    }

    let held = rig().await;
    held.hold(50, Product::Cnc).await;
    held.go_stale();
    for i in [&buy, &market, &sell] {
        held.refused(i, STALE).await;
    }

    // Control: the same buy on a fresh master is accepted.
    flat.master.0.store(false, Ordering::SeqCst);
    flat.ex.accept(&buy).await.unwrap();
    assert_eq!(flat.ex.working_count(), 1);
}

/// Paper is long-only: the `reduce_only` flag alone must not open or add to a position.
#[tokio::test]
async fn ac97_reduce_only_buy_refused_while_master_stale() {
    let buy = OrderIntent {
        reduce_only: true,
        ..intent(2, Side::Buy, 5, OrderKind::Limit(d("100")), Product::Cnc)
    };
    let flat = rig().await;
    flat.go_stale();
    flat.refused(&buy, STALE).await;

    let held = rig().await;
    held.hold(50, Product::Cnc).await;
    held.go_stale();
    held.refused(&buy, STALE).await;
}

/// A4: a stale exit is still capped at held less pending exits, per symbol and product.
#[tokio::test]
async fn ac97_stale_exit_above_held_less_pending_exits_refused() {
    let r = rig().await;
    r.go_stale();
    r.refused(&exit(2, 5, OrderKind::Market, Product::Cnc), NO_POSITION)
        .await;

    r.master.0.store(false, Ordering::SeqCst);
    r.hold(50, Product::Cnc).await;
    r.go_stale();
    let high = |id, qty| exit(id, qty, OrderKind::Limit(d("110")), Product::Cnc);
    r.refused(&high(3, 55), NO_POSITION).await;
    r.refused(&exit(4, 5, OrderKind::Market, Product::Mis), NO_POSITION)
        .await;
    r.ex.accept(&high(5, 30)).await.unwrap();
    r.refused(&high(6, 30), NO_POSITION).await;
    r.refused(&high(7, 25), NO_POSITION).await;
    r.ex.accept(&high(8, 20)).await.unwrap();
    assert_eq!(r.ex.working_count(), 2);
}

/// L7: the stored lot and tick still bind a stale exit.
#[tokio::test]
async fn ac97_stale_spec_still_checks_lot_and_tick() {
    let r = rig().await;
    r.hold(50, Product::Cnc).await;
    r.go_stale();
    for qty in [0, 7] {
        r.refused(
            &exit(2, qty, OrderKind::Market, Product::Cnc),
            ExecError::InvalidInput("lot size"),
        )
        .await;
    }
    r.refused(
        &exit(3, 5, OrderKind::Limit(d("96.01")), Product::Cnc),
        ExecError::InvalidInput("tick size"),
    )
    .await;
}

/// A symbol with no spec (missing master, or a row `map_row` rejects) is refused as unknown for
/// an entry and for an exit, also while the rest of the master is stale.
#[tokio::test]
async fn ac97_symbol_without_a_spec_is_refused_for_entry_and_exit() {
    let r = rig().await;
    r.go_stale();
    let other = |mut i: OrderIntent| {
        i.symbol = "ZZZ".into();
        i
    };
    r.refused(
        &other(intent(2, Side::Buy, 5, OrderKind::Market, Product::Cnc)),
        UNKNOWN,
    )
    .await;
    r.refused(&other(exit(3, 5, OrderKind::Market, Product::Cnc)), UNKNOWN)
        .await;
}

/// The automatic exit does not need a fresh master either: after a part exit on the stale spec,
/// the MIS square-off still queues the rest and fills it.
#[tokio::test]
async fn ac97_mis_square_off_fills_on_a_stale_spec() {
    let r = rig().await;
    r.hold(50, Product::Mis).await;
    r.go_stale();
    r.ex.accept(&exit(2, 20, OrderKind::Limit(d("110")), Product::Mis))
        .await
        .unwrap();
    r.clock.set(at(13, 30, 0));
    let out = r.ex.on_clock().await;
    assert!(out.square_off.failed.is_empty(), "{:?}", out.square_off);
    assert_eq!(out.square_off.queued.len(), 1, "{:?}", out.square_off);
    assert_eq!(out.square_off.queued[0].2, 50);
    let filled = r
        .feed(Tick {
            at: at(13, 30, 1),
            ..tick("99", 100_000, 0)
        })
        .await;
    assert!(filled.blocked_square_offs.is_empty(), "{filled:?}");
    assert_eq!(r.ex.position("ABC", Product::Mis), 0);
}

/// RISK-330-1 (AC-65): a seed on a date other than the master's checked date takes each spec with
/// `spec_on(symbol, today)`, so it is seeded `Stale`, never the `Fresh` that `spec` says.
#[tokio::test]
async fn restore_seed_uses_spec_on_today() {
    let r = rig().await;
    let (_, restored) = super::restored_ledger(&[("ABC", Product::Cnc, 10, 1)]).await;
    r.clock.set(at(10, 0, 0) + chrono::Duration::days(1));
    assert_eq!(r.ex.seed_positions(&restored), Ok(0));
    assert_eq!(
        r.master.spec("ABC").unwrap().freshness,
        SpecFreshness::Fresh
    );
    let seeded = lock(&r.ex.book).specs.get("ABC").map(|s| s.freshness);
    assert_eq!(seeded, Some(SpecFreshness::Stale));
}
