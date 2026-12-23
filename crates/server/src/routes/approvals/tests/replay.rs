//! The stored form of a decision reply reads back as the reply that was sent.

use super::super::*;
use chrono::TimeZone;
use rust_decimal::Decimal;

#[test]
fn every_remembered_reply_reads_back_the_same() {
    let at = chrono_tz::Asia::Kolkata
        .with_ymd_and_hms(2026, 1, 5, 10, 0, 0)
        .unwrap();
    let mut replies: Vec<DecisionReply> = [
        Outcome::Declined,
        Outcome::Expired,
        Outcome::GateBlocked("cap".into()),
        Outcome::QuoteDrifted {
            new_risk: Decimal::new(123_450, 2),
        },
        Outcome::ExecFailed(ExecError::Unknown),
    ]
    .map(|o| finish(o).0)
    .into();
    for kind in [
        OutcomeKind::GuardBlocked,
        OutcomeKind::Placed,
        OutcomeKind::PlacedUnrecorded,
    ] {
        replies.push(Ok(reply(kind, None)));
    }
    replies.push(Err(ApiError::DecisionUnconfirmed));
    for r in replies {
        let (outcome, detail) = storable(&r).unwrap();
        let decision = if outcome == ReplayOutcome::Declined {
            ApprovalDecision::Decline
        } else {
            ApprovalDecision::Approve
        };
        let row = StoredReply::new("owner", "i", "key-0001", decision, outcome, detail, at);
        assert_eq!(replayed(&row.unwrap()), r);
    }
    for never in [
        Ok(reply(OutcomeKind::Queued, None)),
        Ok(reply(OutcomeKind::Error, None)),
        Err(ApiError::StorageUnavailable),
    ] {
        assert!(storable(&never).is_none());
    }
}
