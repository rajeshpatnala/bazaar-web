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

/// An append must be wholly for the active session, else `Conflict` (the caller writes nothing).
pub(crate) fn check_append(events: &[u32], es: &[LedgerEntry]) -> Result<(), RepoError> {
    let a = active(events);
    if a == 0 || es.is_empty() || es.iter().any(|e| e.epoch != a) {
        return Err(RepoError::Conflict);
    }
    Ok(())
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
        assert_eq!(check_append(&events, &[line(2)]), conflict);
        assert_eq!(check_append(&events, &[line(1), line(2)]), conflict);
        assert_eq!(check_append(&events, &[line(1)]), Ok(()));
        assert_eq!(check_append(&[], &[line(1)]), conflict);
        assert_eq!(next_id(lines.iter(), &events), 3);
        assert_eq!(next_id([].iter(), &[]), 1);
    }
}
