//! AC-97 (slice 9a1), through the wired server: a start on a stale master (today's import was
//! refused or skipped), then a user-approved order. The server cannot yet restart with an open
//! lot, so the tests with a real held position buy it on the running server.

use bazaar_cli::commands::{CommandError, DB_FILE, import_instruments};
use bazaar_core::testutil::fixture_path;
use bazaar_data::instruments::ParseLimits;
use bazaar_paper::executor::SpecSource;
use bazaar_paper::fill::SpecFreshness;
use bazaar_risk::snapshot::Position;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{ConnectOptions, Connection};

use super::*;

/// The gate sees 10 TESTEQ held, so a `reduce_only` sell passes it and reaches the executor.
struct HeldBase(OpenBase);

impl GateContext for HeldBase {
    fn inputs(&self, i: &OrderIntent) -> Option<GateInputsOwned> {
        let mut g = self.0.inputs(i)?;
        g.snapshot.positions = Tri::Known(vec![Position {
            symbol: "TESTEQ".into(),
            side: Side::Buy,
            qty: 10,
            stop: Tri::Known(d("1940")),
            risk_price: Tri::Known(d("1950")),
            avg_cost: Tri::Known(d("1950")),
        }]);
        Some(g)
    }
}

/// Yesterday's master, today's import not stored.
async fn stale_env() -> Env {
    let e = env_aged(&["TESTEQ"], 1).await;
    let store = bazaar_cli::compose::open_store(&e.db).await.unwrap();
    let (_, warnings) = InstrumentSnapshot::load(&store, e.cfg.path(), &*e.clock).await;
    assert!(
        warnings.iter().any(|w| w.contains("master stale")),
        "precondition: {warnings:?}"
    );
    e
}

async fn open_held(e: &Env, risk: &str) -> Runtime {
    start_with(
        &e.db,
        risk,
        e.cfg.path(),
        e.clock.clone(),
        e.calendar(),
        GoodQuote(e.clock.clone()),
        HeldBase(OpenBase(e.clock.clone())),
    )
    .await
    .unwrap()
}

fn exit_order(e: &Env) -> OrderIntent {
    OrderIntent {
        side: Side::Sell,
        reduce_only: true,
        ..e.order("TESTEQ")
    }
}

#[tokio::test]
async fn ac97_approved_entry_is_refused_naming_the_stale_master() {
    let e = stale_env().await;
    let rt = e.open().await;
    let out = e.approve(&rt, "TESTEQ").await;
    assert_eq!(
        out,
        Outcome::ExecFailed(ExecError::InvalidInput("stale instrument master"))
    );
    assert_eq!(rt.paper.working_count(), 0);
    let lines = PaperLedgerRepo::current_epoch(&rt.store).await.unwrap();
    assert!(lines.iter().all(|l| l.kind == "opening"), "{lines:?}");
}

/// The exit gets past the spec lookup: this server's paper book is empty, so the executor's
/// answer is "no position to sell", not "unknown instrument" and not the stale refusal.
#[tokio::test]
async fn ac97_approved_exit_is_served_by_the_stale_spec() {
    let e = stale_env().await;
    let rt = open_held(&e, &fixture_risk()).await;
    let out = rt.handle.submit(exit_order(&e)).await.unwrap();
    assert_eq!(out, Outcome::Queued, "{out:?}");
    e.clock.advance(chrono::Duration::seconds(2));
    let out = rt
        .handle
        .decide(IntentId(1), ApprovalDecision::Approve, "owner")
        .await
        .unwrap();
    assert_eq!(
        out,
        Outcome::ExecFailed(ExecError::InvalidInput("no position to sell"))
    );
    assert_eq!(rt.paper.working_count(), 0);
}

/// A stale master opens no way round the kill switch.
#[tokio::test]
async fn ac97_kill_switch_that_disallows_exits_still_refuses_the_exit() {
    let e = stale_env().await;
    let risk = fixture_risk().replace(
        "kill_allow_reduce_only = true",
        "kill_allow_reduce_only = false",
    );
    assert!(risk.contains("kill_allow_reduce_only = false"));
    let rt = open_held(&e, &risk).await;
    rt.handle
        .set_kill_switch(true, "owner", "stop")
        .await
        .unwrap();
    let out = rt.handle.submit(exit_order(&e)).await.unwrap();
    assert!(reason(&out).contains("kill switch"), "{out:?}");
    assert_eq!(rt.paper.working_count(), 0);
}

/// The gate sees a flat account for a buy and 10 TESTEQ held for a sell.
struct HeldForSells(OpenBase);

impl GateContext for HeldForSells {
    fn inputs(&self, i: &OrderIntent) -> Option<GateInputsOwned> {
        match i.side {
            Side::Buy => self.0.inputs(i),
            Side::Sell => HeldBase(self.0.clone()).inputs(i),
        }
    }
}

fn cnc(e: &Env, id: u128, side: Side) -> OrderIntent {
    OrderIntent {
        id: IntentId(id),
        side,
        product: Product::Cnc,
        reduce_only: side == Side::Sell,
        created_at: e.clock.now_ist(),
        ..e.order("TESTEQ")
    }
}

async fn open_buying(e: &Env) -> Runtime {
    start_with(
        &e.db,
        &fixture_risk(),
        e.cfg.path(),
        e.clock.clone(),
        e.calendar(),
        GoodQuote(e.clock.clone()),
        HeldForSells(OpenBase(e.clock.clone())),
    )
    .await
    .unwrap()
}

async fn submit_and_approve(e: &Env, rt: &Runtime, order: OrderIntent) -> Outcome {
    let id = order.id;
    let out = rt.handle.submit(order).await.unwrap();
    assert_eq!(out, Outcome::Queued, "{out:?}");
    e.clock.advance(chrono::Duration::seconds(2));
    rt.handle
        .decide(id, ApprovalDecision::Approve, "owner")
        .await
        .unwrap()
}

async fn tick(e: &Env, rt: &Runtime, price: &str) -> bazaar_paper::executor::TickOutcome {
    e.clock.advance(chrono::Duration::seconds(1));
    rt.paper
        .on_tick(&Tick {
            symbol: "TESTEQ".into(),
            price: d(price),
            volume: 1_000_000,
            lower_circuit: None,
            upper_circuit: None,
            at: e.clock.now_ist(),
        })
        .await
}

/// Buy 10 TESTEQ at Rs 1950 for delivery through the gate and approval, and fill it.
async fn buy_and_fill(e: &Env, rt: &Runtime) {
    let out = submit_and_approve(e, rt, cnc(e, 1, Side::Buy)).await;
    assert!(matches!(out, Outcome::Placed(_)), "{out:?}");
    tick(e, rt, "1950").await;
    let t = tick(e, rt, "1945").await;
    assert_eq!(t.fills.len(), 1, "{t:?}");
    assert_eq!(rt.paper.position("TESTEQ", Product::Cnc), 10);
}

async fn ledger(rt: &Runtime) -> Vec<(String, Decimal)> {
    let lines = PaperLedgerRepo::current_epoch(&rt.store).await.unwrap();
    lines.into_iter().map(|l| (l.kind, l.amount)).collect()
}

/// RISK-317-1: 10 TESTEQ are held from a fresh master. The next trading day's import is really
/// refused (one bad row) and stores nothing, so the master is stale: a new entry is refused
/// (by the breaker while the lot is open, then naming the stale master once flat), and the
/// approved exit of the held lot is placed and fills.
#[tokio::test]
async fn exit_of_held_symbol_allowed_when_master_import_refused() {
    let mut e = env(&["TESTEQ"]).await;
    let data = e.db.parent().unwrap().to_path_buf();
    e.db = data.join(DB_FILE);
    let good = fixture_path("data/instruments_good.csv");
    import_instruments(&data, &good, &*e.clock, &ParseLimits::default())
        .await
        .unwrap();
    let day_one = e.clock.now_ist().date_naive();
    let rt = open_buying(&e).await;
    buy_and_fill(&e, &rt).await;

    e.clock.advance(chrono::Duration::days(1));
    // The new file changes TESTEQ's lot and then has a row with a zero tick.
    let text = std::fs::read_to_string(&good).unwrap();
    let changed = text.replacen(",0.05,1,EQ,NSE,NSE", ",0.05,7,EQ,NSE,NSE", 1);
    assert_ne!(changed, text, "setup: lot edit was a no-op");
    let bad = data.join("bad.csv");
    let bad_row = "1099,99,BADROW,BAD,0,,0,0,1,EQ,NSE,NSE";
    std::fs::write(&bad, format!("{}\n{bad_row}\n", changed.trim_end())).unwrap();
    let refused = import_instruments(&data, &bad, &*e.clock, &ParseLimits::default()).await;
    let Err(CommandError::InvalidRow { row, reason }) = refused else {
        panic!("the import must be refused for its bad row: {refused:?}");
    };
    assert_eq!(
        (row, format!("{reason:?}").as_str()),
        (6, "NonPositiveTick")
    );
    assert_eq!(rt.store.last_fetched_on().await, Ok(Some(day_one)));

    // What the next start would load from that store: the old row, marked stale.
    let held = held_symbols(&rt.store).await;
    assert_eq!(held, HeldSymbols::Read(vec!["TESTEQ".into()]));
    let (snap, _) = InstrumentSnapshot::load_held(&rt.store, e.cfg.path(), &*e.clock, held).await;
    let spec = snap.spec("TESTEQ").unwrap();
    assert_eq!((spec.lot_size, spec.freshness), (1, SpecFreshness::Stale));

    tick(&e, &rt, "1950").await;
    let before = ledger(&rt).await;
    let out = submit_and_approve(&e, &rt, cnc(&e, 2, Side::Buy)).await;
    // While the lot is open this server has no day P&L (no marks), so the daily-loss breaker
    // refuses the entry before the executor. The stale-master refusal is shown once flat.
    assert_eq!(out, Outcome::GuardBlocked(ExecError::BreakerTripped));
    assert_eq!(rt.paper.working_count(), 0);
    assert_eq!(rt.paper.position("TESTEQ", Product::Cnc), 10);
    assert_eq!(ledger(&rt).await, before, "a refused entry moves nothing");

    let out = submit_and_approve(&e, &rt, cnc(&e, 3, Side::Sell)).await;
    assert!(matches!(out, Outcome::Placed(_)), "{out:?}");
    assert_eq!(rt.paper.working_count(), 1);
    assert_eq!(ledger(&rt).await, before, "nothing moves before a fill");
    tick(&e, &rt, "1950").await;
    let t = tick(&e, &rt, "1955").await;
    assert!(t.rejected.is_empty(), "{:?}", t.rejected);
    assert_eq!(t.fills.len(), 1, "{t:?}");
    assert_eq!((t.fills[0].qty, t.fills[0].price), (10, d("1950")));
    assert_eq!(rt.paper.position("TESTEQ", Product::Cnc), 0);
    assert_eq!(rt.paper.working_count(), 0);
    let after = ledger(&rt).await;
    assert_eq!(after[..before.len()], before[..]);
    let new = &after[before.len()..];
    assert_eq!(new.len(), 2, "{new:?}");
    assert!(new.contains(&("sell".into(), d("19500"))), "{new:?}");
    assert!(
        new.iter().any(|l| l.0 == "charge" && l.1 < Decimal::ZERO),
        "{new:?}"
    );

    // The next day the book is flat and the breaker is clear, and still nothing was imported:
    // the entry now reaches the executor and is refused naming the stale master.
    e.clock.advance(chrono::Duration::days(1));
    let out = submit_and_approve(&e, &rt, cnc(&e, 4, Side::Buy)).await;
    assert_eq!(
        out,
        Outcome::ExecFailed(ExecError::InvalidInput("stale instrument master"))
    );
    assert_eq!(rt.paper.working_count(), 0);
    assert_eq!(rt.paper.position("TESTEQ", Product::Cnc), 0);
    assert_eq!(ledger(&rt).await, after, "a refused entry moves nothing");
}

/// Collects what is logged on this thread while the guard from `capture` lives.
#[derive(Clone, Default)]
struct Logs(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Logs {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Logs {
    fn capture(&self) -> tracing::subscriber::DefaultGuard {
        let w = self.clone();
        tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .with_ansi(false)
                .with_writer(move || w.clone())
                .finish(),
        )
    }

    /// Some line carries `message` and names TESTEQ.
    fn assert_names_testeq(&self, message: &str) {
        let text = String::from_utf8(self.0.lock().unwrap().clone()).unwrap();
        assert!(
            text.lines()
                .any(|l| l.contains(message) && l.contains("TESTEQ")),
            "no startup warning {message:?} naming TESTEQ: {text}"
        );
    }
}

/// Makes TESTEQ's stored row break a rule, so the real store refuses it on read.
async fn damage_testeq(e: &Env) {
    let mut c = SqliteConnectOptions::new()
        .filename(&e.db)
        .connect()
        .await
        .unwrap();
    let done = sqlx::query("UPDATE instruments SET lot_size = 0 WHERE tradingsymbol = 'TESTEQ'")
        .execute(&mut c)
        .await
        .unwrap();
    assert_eq!(done.rows_affected(), 1, "setup");
    c.close().await.unwrap();
    let store = bazaar_cli::compose::open_store(&e.db).await.unwrap();
    assert_eq!(
        InstrumentRepo::get(&store, &Exchange::Nse, "TESTEQ").await,
        Err(RepoError::Corrupt)
    );
}

const READ_FAILED: &str = "instrument store read failed: these symbols are refused";

/// RISK-317-4: TESTEQ is held and the real store then refuses its row as corrupt. Startup names
/// it, both as a failed read and as a held symbol whose exit is refused. Entries are refused
/// because the symbol has no spec. The exit is refused for the same reason (letting it through
/// needs the owner's decision).
#[tokio::test]
async fn exit_of_held_symbol_when_stored_row_refused_on_read() {
    // A start with the lot on the books (AC-11, slice 3a): it restores the 10 held, without a spec.
    let e = env(&["TESTEQ"]).await;
    let rt = open_buying(&e).await;
    buy_and_fill(&e, &rt).await;
    drop(rt);
    damage_testeq(&e).await;
    let logs = Logs::default();
    let guard = logs.capture();
    let restarted = start_with(
        &e.db,
        &fixture_risk(),
        e.cfg.path(),
        e.clock.clone(),
        e.calendar(),
        GoodQuote(e.clock.clone()),
        OpenBase(e.clock.clone()),
    )
    .await;
    drop(guard);
    let restarted = restarted.expect("a restart restores the open lot");
    assert_eq!(restarted.paper.position("TESTEQ", Product::Cnc), 10);
    drop(restarted);
    logs.assert_names_testeq(READ_FAILED);
    logs.assert_names_testeq("held symbols without a spec: their exits are refused");

    // A start on the same damaged row with an empty book serves, so orders can be tried.
    let e = env(&["TESTEQ"]).await;
    damage_testeq(&e).await;
    let logs = Logs::default();
    let guard = logs.capture();
    let rt = open_buying(&e).await;
    drop(guard);
    logs.assert_names_testeq(READ_FAILED);
    let unknown = Outcome::ExecFailed(ExecError::InvalidInput("unknown instrument"));
    for (id, side) in [(1, Side::Buy), (2, Side::Sell)] {
        let out = submit_and_approve(&e, &rt, cnc(&e, id, side)).await;
        assert_eq!(out, unknown, "{side:?}");
        assert_eq!(rt.paper.working_count(), 0);
    }
    let lines = ledger(&rt).await;
    assert!(lines.iter().all(|l| l.0 == "opening"), "{lines:?}");
}
