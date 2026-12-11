//! AC-119 (slice 9a1h): a spec marked exit-only (a held symbol off every watchlist, or gone from
//! the master) serves only a `reduce_only` sell of what is held. An entry is refused naming that
//! rule, never "unknown instrument" and never the stale master.

use super::{Audit, Flat, Ledger};
use crate::executor::*;
use crate::fill::tests::{at, cal, cfg, d, tick};
use crate::fill::{SpecFreshness, Tick};
use bazaar_core::segment::{InstrumentKind, Segment};
use bazaar_core::testutil::FakeClock;
use std::sync::atomic::{AtomicBool, Ordering};

const EXIT_ONLY: ExecError = ExecError::InvalidInput("exit-only held symbol");
const NO_POSITION: ExecError = ExecError::InvalidInput("no position to sell");

/// "ABC", lot 5, tick 0.05; marked exit-only while the flag is set (on every date).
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
                SpecFreshness::ExitOnly
            } else {
                SpecFreshness::Fresh
            },
        })
    }
    fn spec_on(&self, s: &str, _: chrono::NaiveDate) -> Option<InstrumentSpec> {
        self.spec(s)
    }
}

struct Rig {
    ex: PaperExecutor<Ledger, Flat, Audit, Master>,
    ledger: Ledger,
    clock: Arc<FakeClock>,
    master: Master,
}

/// Rs 1,00,000 paper cash, a normal spec and a reference price of Rs 100.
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

    fn go_exit_only(&self) {
        self.master.0.store(true, Ordering::SeqCst);
    }

    /// Buy `qty` at a Rs 100 limit on the normal spec and fill it.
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

    /// The one sell line's (symbol, qty, product) and the session's realised P&L today.
    fn sold(&self) -> ((String, u32, String), Decimal) {
        let entries = lock(&self.ledger.epochs).last().unwrap().clone();
        let mut found = entries.iter().filter(|e| e.kind == "sell");
        let line = found.next().unwrap();
        assert!(found.next().is_none(), "{entries:?}");
        let f = line.fill.clone().unwrap();
        let lines: Vec<_> = entries.iter().map(crate::account::replay_line).collect();
        let session = crate::cost_pool::PaperSessionId::new(line.epoch).unwrap();
        let today = self.clock.now_ist().date_naive();
        let figures = crate::pnl::session_figures(&lines, today, session, |_| None).unwrap();
        let realised = figures.get(session).unwrap().day.realised;
        ((f.symbol, f.qty, f.product), realised)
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

/// Every entry shape, flat and held: a buy (limit, market, even flagged `reduce_only`) and a sell
/// without the flag.
#[tokio::test]
async fn ac119_entries_on_an_exit_only_spec_are_refused_naming_the_rule() {
    let buy = intent(2, Side::Buy, 5, OrderKind::Limit(d("100")), Product::Cnc);
    let entries = [
        buy.clone(),
        intent(3, Side::Buy, 5, OrderKind::Market, Product::Cnc),
        OrderIntent {
            reduce_only: true,
            ..buy.clone()
        },
        intent(4, Side::Sell, 5, OrderKind::Market, Product::Cnc),
    ];
    let flat = rig().await;
    flat.go_exit_only();
    let held = rig().await;
    held.hold(50, Product::Cnc).await;
    held.go_exit_only();
    for i in &entries {
        flat.refused(i, EXIT_ONLY).await;
        held.refused(i, EXIT_ONLY).await;
    }

    // Control: the same buy on a normal spec is accepted.
    flat.master.0.store(false, Ordering::SeqCst);
    flat.ex.accept(&buy).await.unwrap();
    assert_eq!(flat.ex.working_count(), 1);
}

/// 250 held at Rs 100 (Rs 25,000), sold at Rs 96: position, cash, ledger lines all move.
#[tokio::test]
async fn ac119_reduce_only_exit_fills_on_an_exit_only_spec() {
    let r = rig().await;
    r.hold(250, Product::Cnc).await;
    assert_eq!(r.cash().await, d("74999"));
    r.go_exit_only();

    let sell = exit(2, 250, OrderKind::Limit(d("96")), Product::Cnc);
    r.ex.accept(&sell).await.unwrap();
    assert_eq!(r.cash().await, d("74999"), "nothing moves before a fill");
    r.tick("96", 3).await;
    let out = r.tick("96.05", 4).await;
    assert!(out.rejected.is_empty(), "{:?}", out.rejected);
    assert_eq!(r.ex.position("ABC", Product::Cnc), 0);
    assert_eq!(r.ex.working_count(), 0);
    // 1,00,000 - 25,000 - 1 + 24,000 - 1.
    assert_eq!(r.cash().await, d("98998"));
    let lines = r.lines();
    let of = |kind: &str| -> Vec<Decimal> {
        lines.iter().filter(|l| l.0 == kind).map(|l| l.1).collect()
    };
    assert_eq!(of("buy"), [d("-25000")], "{lines:?}");
    assert_eq!(of("sell"), [d("24000")], "{lines:?}");
    assert_eq!(of("charge"), [d("-1"), d("-1")], "{lines:?}");
    assert_eq!(lines.len(), 5, "{lines:?}");
    // TS-327-2: the sell line's fill, and realised P&L 24,000 - 1 - (25,000 + 1) = -1,002.
    let (fill, realised) = r.sold();
    assert_eq!(fill, ("ABC".into(), 250, "cnc".into()));
    assert_eq!(realised, d("-1002"));
}

/// The exit is still capped at held less pending exits, and bound by lot and tick.
#[tokio::test]
async fn ac119_exit_only_exit_keeps_the_position_lot_and_tick_checks() {
    let r = rig().await;
    r.hold(50, Product::Cnc).await;
    r.go_exit_only();
    let high = |id, qty| exit(id, qty, OrderKind::Limit(d("110")), Product::Cnc);
    r.refused(&high(3, 55), NO_POSITION).await;
    r.refused(&exit(4, 5, OrderKind::Market, Product::Mis), NO_POSITION)
        .await;
    r.refused(
        &exit(5, 7, OrderKind::Market, Product::Cnc),
        ExecError::InvalidInput("lot size"),
    )
    .await;
    r.refused(
        &exit(6, 5, OrderKind::Limit(d("96.01")), Product::Cnc),
        ExecError::InvalidInput("tick size"),
    )
    .await;
    r.ex.accept(&high(7, 30)).await.unwrap();
    r.refused(&high(8, 25), NO_POSITION).await;
    r.ex.accept(&high(9, 20)).await.unwrap();
    assert_eq!(r.ex.working_count(), 2);
}

/// The automatic MIS exit still runs on an exit-only spec.
#[tokio::test]
async fn ac119_mis_square_off_fills_on_an_exit_only_spec() {
    let r = rig().await;
    r.hold(50, Product::Mis).await;
    r.go_exit_only();
    r.clock.set(at(13, 30, 0));
    let out = r.ex.on_clock().await;
    assert!(out.square_off.failed.is_empty(), "{:?}", out.square_off);
    assert_eq!(out.square_off.queued.len(), 1, "{:?}", out.square_off);
    let filled = r
        .feed(Tick {
            at: at(13, 30, 1),
            ..tick("99", 100_000, 0)
        })
        .await;
    assert!(filled.blocked_square_offs.is_empty(), "{filled:?}");
    assert_eq!(r.ex.position("ABC", Product::Mis), 0);
    // TS-327-1: market sell at 99 less 10 bps = 98.90 on tick; 1,00,000 - 5,000 - 1 + 4,945 - 1.
    assert_eq!(r.cash().await, d("99943"));
    let lines = r.lines();
    let new = [("charge".into(), d("-1")), ("sell".into(), d("4945"))];
    assert_eq!(lines[lines.len() - 2..], new, "{lines:?}");
    assert_eq!(lines.len(), 5, "{lines:?}");
}

/// RISK-327-1: a normally fresh spec made exit-only because the held positions were unreadable.
/// Every entry is refused naming the rule; the reduce-only sell of what is held is accepted.
#[tokio::test]
async fn ac119_unreadable_held_exit_only_spec_serves_exits_only() {
    let r = rig().await;
    r.hold(50, Product::Cnc).await;
    r.go_exit_only();
    let buy = intent(2, Side::Buy, 5, OrderKind::Limit(d("100")), Product::Cnc);
    let reduce_buy = OrderIntent {
        reduce_only: true,
        ..buy.clone()
    };
    let plain_sell = intent(3, Side::Sell, 5, OrderKind::Limit(d("100")), Product::Cnc);
    for i in [&buy, &reduce_buy, &plain_sell] {
        r.refused(i, EXIT_ONLY).await;
    }
    r.ex.accept(&exit(4, 50, OrderKind::Limit(d("100")), Product::Cnc))
        .await
        .unwrap();
    assert_eq!(r.ex.working_count(), 1);
}
