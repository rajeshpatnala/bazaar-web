//! RISK-320-3, SEC-320-2: the snapshot's freshness is judged once, on the start date.

use super::*;

/// Started on a fresh master, then a trading day passes with no new import and no restart: the
/// entry is refused naming the stale master, and nothing reaches the paper book.
#[tokio::test]
async fn entry_refused_after_session_rollover_without_new_import() {
    let e = env(&["TESTEQ"]).await;
    let rt = e.open().await;
    e.clock.advance(chrono::Duration::days(1));
    let out = e.approve(&rt, "TESTEQ").await;
    assert_eq!(
        out,
        Outcome::ExecFailed(ExecError::InvalidInput("stale instrument master"))
    );
    assert_eq!(rt.paper.working_count(), 0);
}
