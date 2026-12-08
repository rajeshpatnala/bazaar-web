//! Test-only helpers for the in-memory `PaperLedgerRepo` fakes: the active-session rule of
//! `SqliteStore` after F10 slice 10 / 2b2. Active = the session of the LAST `opened` event
//! (event order, never `MAX(epoch)`, never line order); an append to any other session is
//! `Conflict`; a new session id is max + 1 over events and lines.

use bazaar_core::ports::{LedgerEntry, RepoError};

/// Session of the last event; 0 when there is none (no line carries epoch 0).
pub(crate) fn active(events: &[u32]) -> u32 {
    events.last().copied().unwrap_or(0)
}

/// Lines of the active session, in insertion order.
pub(crate) fn current<'a>(
    lines: impl Iterator<Item = &'a LedgerEntry>,
    events: &[u32],
) -> Vec<LedgerEntry> {
    let a = active(events);
    lines.filter(|l| l.epoch == a).cloned().collect()
}

/// As the store (AC-49): only one fill, [`charge`, `buy`|`sell`] with one `ref_id` and one
/// session, else `Other`, decided first. It must be for the active session, else `Conflict`.
/// The caller writes nothing on either.
pub(crate) fn check_append(events: &[u32], es: &[LedgerEntry]) -> Result<(), RepoError> {
    let [charge, trade] = es else {
        return Err(RepoError::Other);
    };
    let paired = charge.kind == "charge"
        && matches!(trade.kind.as_str(), "buy" | "sell")
        && charge.ref_id.is_some()
        && charge.ref_id == trade.ref_id
        && charge.epoch == trade.epoch;
    if !paired {
        return Err(RepoError::Other);
    }
    let a = active(events);
    if a == 0 || charge.epoch != a {
        return Err(RepoError::Conflict);
    }
    Ok(())
}

/// One well-shaped fill (charge, then buy) sharing `line`'s session, amount and time.
pub(crate) fn pair(line: LedgerEntry) -> Vec<LedgerEntry> {
    let charge = LedgerEntry {
        kind: "charge".into(),
        ref_id: Some(1),
        ..line
    };
    let buy = LedgerEntry {
        kind: "buy".into(),
        ..charge.clone()
    };
    vec![charge, buy]
}

/// The only id a new session may take: max + 1 over events and lines.
pub(crate) fn next_id<'a>(lines: impl Iterator<Item = &'a LedgerEntry>, events: &[u32]) -> u32 {
    let top = lines.map(|l| l.epoch).chain(events.iter().copied()).max();
    top.unwrap_or(0) + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(epoch: u32) -> LedgerEntry {
        LedgerEntry {
            epoch,
            kind: "charge".into(),
            amount: 1.into(),
            ref_id: None,
            ts_ist_rfc3339: "2026-01-05T10:00:00+05:30".into(),
            fill: None,
        }
    }

    #[test]
    fn rule_follows_last_event_not_max_epoch() {
        let lines = [line(1), line(2), line(1)];
        let events = [2, 1];
        assert_eq!(active(&events), 1);
        assert_eq!(current(lines.iter(), &events).len(), 2);
        let conflict = Err(RepoError::Conflict);
        assert_eq!(check_append(&events, &pair(line(2))), conflict);
        assert_eq!(check_append(&events, &pair(line(1))), Ok(()));
        assert_eq!(check_append(&[], &pair(line(1))), conflict);
        assert_eq!(next_id(lines.iter(), &events), 3);
        assert_eq!(next_id([].iter(), &[]), 1);
    }

    /// RISK-272-1 / AC-49: only one fill is taken, and the shape is judged before the session.
    #[test]
    fn fake_refuses_unpaired_batch_like_store() {
        let fill = pair(line(1));
        let (charge, buy) = (&fill[0], &fill[1]);
        let with = |base: &LedgerEntry, f: fn(&mut LedgerEntry)| {
            let mut e = base.clone();
            f(&mut e);
            e
        };
        assert_eq!(check_append(&[1], &fill), Ok(()));
        let sell = with(buy, |e| e.kind = "sell".into());
        assert_eq!(check_append(&[1], &[charge.clone(), sell]), Ok(()));
        let opening = with(buy, |e| e.kind = "opening".into());
        let other_ref = with(buy, |e| e.ref_id = Some(2));
        let other_session = with(buy, |e| e.epoch = 2);
        let no_ref = [charge, buy].map(|l| with(l, |e| e.ref_id = None));
        let bad = [
            vec![],
            vec![charge.clone()],
            vec![buy.clone()],
            vec![buy.clone(), charge.clone()],
            vec![charge.clone(), charge.clone()],
            vec![charge.clone(), opening],
            vec![charge.clone(), other_ref],
            no_ref.to_vec(),
            vec![charge.clone(), other_session],
            vec![charge.clone(), buy.clone(), buy.clone()],
        ];
        for batch in bad {
            // Active, not active and no session at all: the shape answers first.
            for events in [&[1][..], &[2], &[]] {
                let got = check_append(events, &batch);
                assert_eq!(got, Err(RepoError::Other), "{batch:?} {events:?}");
            }
        }
    }
}
