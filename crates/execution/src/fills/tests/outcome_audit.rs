//! Slice 5a3a, developer unit tests: the engine's refusal audit hook and the pipeline's outcome
//! commands, against in-memory fakes only.

use super::EmptyBlock;
use crate::approval::Outcome;
use crate::fills::outcomes::Outcomes;
use crate::fills::{
    ALARM_OUTCOME_AUDIT_UNSAVED, ALARM_OUTCOME_NO_ORDER_ROW, LedgerRefusal, NoLedger, OrderOutcome,
    OutcomeError, OutcomeKind, OutcomeResult,
};
use crate::killswitch::fakes::MemRepo;
use crate::pipeline::PipelineError;
use crate::pipeline::fakes::{intent, rig, start};
use crate::state::OrderState;
use crate::types::{IntentId, Product};
use rust_decimal::Decimal;
use std::sync::Arc;
use std::sync::atomic::Ordering::SeqCst;
use std::time::Duration;

const IO: Duration = Duration::from_millis(50);

async fn engine() -> Outcomes {
    Outcomes::open(Arc::new(NoLedger), 3, IO, Arc::new(EmptyBlock)).await
}

async fn audited(repo: Arc<MemRepo>) -> Outcomes {
    let mut e = engine().await;
    e.set_audit(repo);
    e
}

/// `(actor, payload)` of every `outcome_refused` row.
fn refused(repo: &MemRepo) -> Vec<(String, String)> {
    let rows = repo.rows.lock().unwrap();
    rows.iter()
        .filter(|r| r.draft.kind == "outcome_refused")
        .map(|r| (r.draft.actor.clone(), r.draft.payload.clone()))
        .collect()
}

fn row(id: u128, rule: &str) -> (String, String) {
    let payload = serde_json::json!({ "order_id": id.to_string(), "code": rule }).to_string();
    ("pipeline".into(), payload)
}

fn outcome(id: u128) -> OrderOutcome {
    OrderOutcome {
        intent_id: IntentId(id),
        kind: OutcomeKind::Reject,
        symbol: "ABC".into(),
        is_buy: true,
        product: Product::Mis,
        price: Decimal::ZERO,
        synthetic_square_off: false,
        send_epoch: 0,
    }
}

/// Each refusal writes one row with its fixed code, never `Display` text; an `Ok` writes none.
#[tokio::test]
async fn refusal_row_carries_a_fixed_rule_code() {
    let repo = Arc::new(MemRepo::default());
    let mut e = audited(repo.clone()).await;
    let cases = [
        (OutcomeError::Overfill, "overfill_refused"),
        (OutcomeError::PendingFull { max: 3 }, "pending_full"),
        (
            OutcomeError::NotSent {
                state: OrderState::Approved,
            },
            "not_sent",
        ),
        (
            OutcomeError::OutcomeUnlikeRow { id: 4 },
            "outcome_unlike_row",
        ),
        (
            OutcomeError::FillOnTerminalRow {
                state: OrderState::Filled,
            },
            "fill_on_terminal_row",
        ),
        (
            OutcomeError::SyntheticIdHasRow { id: 6 },
            "synthetic_id_has_row",
        ),
        (
            OutcomeError::LedgerRefused {
                rule: LedgerRefusal::StaleEpoch,
            },
            "ledger_refused:stale_epoch",
        ),
    ];
    let mut want = Vec::new();
    for (id, (err, code)) in (1_u128..).zip(cases) {
        e.audit_refusal(IntentId(id), &Err(err), start()).await;
        want.push(row(id, code));
    }
    e.audit_refusal(IntentId(99), &Ok(OutcomeResult::Applied), start())
        .await;
    assert_eq!(refused(&repo), want);
    assert!(!e.alarm_codes().contains(&ALARM_OUTCOME_AUDIT_UNSAVED));
}

/// A failed write, a write past `io` and a missing writer each raise the alarm; a later good
/// write never lowers it.
#[tokio::test]
async fn unsaved_refusal_row_raises_a_sticky_alarm() {
    let err = Err(OutcomeError::Overfill);
    let mut bare = engine().await;
    bare.audit_refusal(IntentId(1), &err, start()).await;
    assert!(bare.alarm_codes().contains(&ALARM_OUTCOME_AUDIT_UNSAVED));

    let repo = Arc::new(MemRepo::default());
    let mut e = audited(repo.clone()).await;
    repo.fail_write.store(true, SeqCst);
    e.audit_refusal(IntentId(1), &err, start()).await;
    assert!(e.alarm_codes().contains(&ALARM_OUTCOME_AUDIT_UNSAVED));
    repo.fail_write.store(false, SeqCst);
    e.audit_refusal(IntentId(2), &err, start()).await;
    assert_eq!(refused(&repo), vec![row(2, "overfill_refused")]);
    assert!(
        e.alarm_codes().contains(&ALARM_OUTCOME_AUDIT_UNSAVED),
        "sticky"
    );

    let slow = Arc::new(MemRepo::default());
    let mut late = audited(slow.clone()).await;
    slow.delay_ms.store(500, SeqCst);
    late.audit_refusal(IntentId(3), &err, start()).await;
    assert!(late.alarm_codes().contains(&ALARM_OUTCOME_AUDIT_UNSAVED));
}

/// Without `with_outcomes` the commands answer `NoOutcomes`, never a silent `NoOp`.
#[tokio::test]
async fn outcome_commands_need_an_opened_engine() {
    let r = rig(100, 0).await;
    let h = r.pipe.spawn();
    assert_eq!(h.outcome(outcome(1)).await, Err(PipelineError::NoOutcomes));
    assert_eq!(h.retry_outcomes().await, Err(PipelineError::NoOutcomes));
    assert_eq!(h.outcome_alarms().await, Err(PipelineError::NoOutcomes));
}

/// Through the actor: a refusal is answered, audited by rule, and nothing reaches the executor.
#[tokio::test]
async fn outcome_command_answers_and_audits_through_the_actor() {
    let mut r = rig(100, 0).await;
    assert_eq!(r.pipe.submit(intent(1, false)).await, Outcome::Queued);
    let (repo, rec) = (r.repo.clone(), r.rec.clone());
    let pipe = r
        .pipe
        .with_outcomes(Arc::new(NoLedger), 3, Arc::new(EmptyBlock), repo.clone());
    let h = pipe.await.unwrap().spawn();
    let want = OutcomeError::NotSent {
        state: OrderState::PendingApproval,
    };
    assert_eq!(h.outcome(outcome(1)).await, Ok(Err(want)));
    assert_eq!(h.outcome(outcome(7)).await, Ok(Ok(OutcomeResult::NoOp)));
    assert_eq!(refused(&repo), vec![row(1, "not_sent")]);
    let alarms = h.outcome_alarms().await.unwrap();
    assert!(alarms.contains(&ALARM_OUTCOME_NO_ORDER_ROW.to_owned()));
    assert!(!alarms.contains(&ALARM_OUTCOME_AUDIT_UNSAVED.to_owned()));
    assert_eq!(h.retry_outcomes().await, Ok(Vec::new()));
    assert!(
        rec.placed().is_empty(),
        "an outcome never reaches the executor"
    );
}

/// The body of `impl PipelineHandle`, bounded by brace matching (not by the first `}` line).
fn handle_impl(src: &str) -> &str {
    let start = src.find("impl PipelineHandle {").unwrap_or(src.len());
    let mut depth = 0_i32;
    for (i, ch) in src[start..].char_indices() {
        depth += match ch {
            '{' => 1,
            '}' => -1,
            _ => 0,
        };
        if ch == '}' && depth == 0 {
            return &src[start..=start + i];
        }
    }
    ""
}

/// L6 (pre-pr): every handle method only sends a command; none touches the engine itself.
#[test]
fn handle_methods_only_send_commands() {
    let planted =
        "impl PipelineHandle {\n    fn a() {\n    }\n    fn b() { x.apply(o) }\n}\nfn c() {}";
    assert!(handle_impl(planted).contains(".apply(") && !handle_impl(planted).contains("fn c"));
    let handle = handle_impl(include_str!("../../pipeline.rs"));
    assert!(handle.contains("Cmd::Outcome(") && handle.contains("Cmd::OutcomeAlarms"));
    for bad in [".apply(", ".retry(", "outcomes.", "Outcomes::"] {
        assert!(!handle.contains(bad), "{bad}");
    }
}

/// RISK-411-1: the actor takes only a bound the loader would take; any other bound is a startup
/// error that names it, never a silent 0 or an unbounded held set.
#[tokio::test]
async fn with_outcomes_refuses_a_bound_outside_the_loader_range() {
    for (max, opens) in [(0, false), (1001, false), (1, true), (1000, true)] {
        let r = rig(100, 0).await;
        let built = r
            .pipe
            .with_outcomes(
                Arc::new(NoLedger),
                max,
                Arc::new(EmptyBlock),
                r.repo.clone(),
            )
            .await;
        match built {
            Ok(_) => assert!(opens, "bound {max} must be refused"),
            Err(e) => {
                assert!(!opens, "bound {max} must open");
                assert_eq!(e, PipelineError::PendingBoundInvalid { max });
            }
        }
    }
}
