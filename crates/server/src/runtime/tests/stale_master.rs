//! AC-97 (slice 9a1), through the wired server: a start on a stale master (today's import was
//! refused or skipped), then a user-approved order. The money side of the exit is in the paper
//! crate (`exit_of_held_symbol_allowed_when_master_import_refused`): the server cannot yet
//! restart with an open lot.

use bazaar_risk::snapshot::Position;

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
