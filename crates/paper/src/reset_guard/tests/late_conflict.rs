use super::*;

/// RISK-246-5: a late `Conflict` withdraws only the reset's own audit row (by its seq), not
/// whichever row is last: a row from before and a row from another writer stay.
#[tokio::test]
async fn a_late_conflict_withdraws_only_its_own_audit_row() {
    let r = Rig::new();
    r.fake.audits.lock().unwrap().push(AuditRow {
        seq: 1,
        draft: AuditDraft {
            ts_ist_rfc3339: format!("{TUE}T09:00:00+05:30"),
            actor: "earlier".into(),
            kind: "note".into(),
            payload: "{}".into(),
        },
        prev_hash: [0; 32],
        hash: [0; 32],
    });
    let (lines_before, _) = r.fake.snapshot();
    let events_before = r.fake.events.lock().unwrap().clone();
    *r.fake.race_in_append.lock().unwrap() = true;
    let conflict = AccountError::Ledger(RepoError::Conflict);
    assert_eq!(r.reset().await, Err(conflict));
    let (lines, audits) = r.fake.snapshot();
    let actors: Vec<&str> = audits.iter().map(|a| a.draft.actor.as_str()).collect();
    assert_eq!(actors, ["earlier", "other"], "the reset's own row is gone");
    // No opening line and no `opened` event: only the other writer's charge landed.
    assert_eq!(lines.len(), lines_before.len() + 1);
    assert!(
        lines[lines_before.len()..]
            .iter()
            .all(|l| l.kind == "charge")
    );
    let openings = |v: &[LedgerEntry]| v.iter().filter(|l| l.kind == "opening").count();
    assert_eq!(
        openings(&lines),
        openings(&lines_before),
        "no new opening line"
    );
    assert_eq!(*r.fake.events.lock().unwrap(), events_before);
    assert!(audits.iter().all(|a| a.draft.kind != "paper_reset"));
}
