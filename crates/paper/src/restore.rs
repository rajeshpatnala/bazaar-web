//! Restore after a restart: the open positions of the active paper session, rebuilt from every
//! ledger line with the same session checks the loss breaker's P&L runs. Nothing is written; any
//! fault refuses the start, so the server never runs with an empty or partial book.

use std::collections::HashMap;

use bazaar_core::ports::LedgerEntry;
use bazaar_execution::types::Product;
use chrono::NaiveDate;
use thiserror::Error;

use crate::account::{LedgerKind, replay_line};
use crate::cost_pool::PaperSessionId;
use crate::pnl::{PnlError, checked_sessions};

/// Why the paper book cannot be restored. Names the rule and a line number, never row text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum RestoreError {
    #[error(transparent)]
    Ledger(#[from] PnlError),
    #[error("paper session {session} is over the restore read bound")]
    ReadBound { session: u32 },
}

/// The open positions of the active session. Built only by [`restore`], so the executor can
/// only be seeded from a ledger that passed every check.
#[derive(Debug, PartialEq, Eq)]
pub struct Restored {
    held: Vec<(String, Product, u32)>,
    mis_since: Vec<(String, NaiveDate)>,
}

impl Restored {
    /// Held shares per symbol and product, sorted by symbol then product.
    #[must_use]
    pub fn held(&self) -> &[(String, Product, u32)] {
        &self.held
    }

    /// Per MIS symbol still open, sorted by symbol: the IST date its position went from flat to
    /// held (RISK-295-1: each symbol keeps its own date, never one earliest date for the book);
    /// `NaiveDate::MIN` when it has none (RISK-305-2: then it is carried, never skipped).
    #[must_use]
    pub fn mis_since(&self) -> &[(String, NaiveDate)] {
        &self.mis_since
    }
}

/// Rebuilds the open positions of session `active` from `entries` (every session, id order).
///
/// # Errors
/// [`RestoreError::Ledger`] for the first bad line, a broken session, shares held outside the
/// active session or no active session (`active` 0).
pub fn restore(
    entries: &[LedgerEntry],
    active: u32,
    today: NaiveDate,
) -> Result<Restored, RestoreError> {
    let active = PaperSessionId::new(active).ok_or(PnlError::NoActiveSession)?;
    let lines: Vec<_> = entries.iter().map(replay_line).collect();
    // Per MIS symbol of the active session: shares held and the date they went from none to some.
    let mut mis: HashMap<&str, (u64, NaiveDate)> = HashMap::new();
    let replayed = checked_sessions(&lines, today, active, |line, session, kind, date| {
        let (Some(symbol), Some(qty)) = (line.symbol, line.qty) else {
            return Ok(());
        };
        if session != active || line.product != Some(Product::Mis.as_str()) {
            return Ok(());
        }
        let held = mis.entry(symbol).or_insert((0, date));
        match kind {
            LedgerKind::Buy if held.0 == 0 => *held = (u64::from(qty), date),
            LedgerKind::Buy => held.0 = held.0.saturating_add(u64::from(qty)),
            LedgerKind::Sell => held.0 = held.0.saturating_sub(u64::from(qty)),
            LedgerKind::Opening | LedgerKind::Charge => {}
        }
        Ok(())
    })?;
    let mut held: Vec<_> = replayed
        .pools
        .into_iter()
        .filter(|(_, p)| p.qty() > 0)
        .map(|(k, p)| (k.symbol, k.product, p.qty()))
        .collect();
    held.sort_by(|a, b| (&a.0, a.1.as_str()).cmp(&(&b.0, b.1.as_str())));
    let mis_since = mis_dates(&held, &mis);
    Ok(Restored { held, mis_since })
}

/// Per held MIS symbol, its start date. RISK-305-2: one with no date (not reachable today, every
/// active-session MIS buy dates it) is never skipped: it gets `NaiveDate::MIN`, so it is carried
/// and overdue.
fn mis_dates(
    held: &[(String, Product, u32)],
    mis: &HashMap<&str, (u64, NaiveDate)>,
) -> Vec<(String, NaiveDate)> {
    held.iter()
        .filter(|(_, product, _)| *product == Product::Mis)
        .map(|(s, _, _)| {
            (
                s.clone(),
                mis.get(s.as_str()).map_or(NaiveDate::MIN, |h| h.1),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cost_pool::replay::{LineFault, ReplayError};
    use crate::pnl::session_figures;
    use PnlError::{DateOrder, NoActiveSession, NoOpening, OpenOutsideActive, SecondOpening};
    use rust_decimal::Decimal;
    const TODAY: NaiveDate = NaiveDate::from_ymd_opt(2026, 11, 18).unwrap();
    /// "session kind day [symbol qty product]"; `o`/`b`/`s` = opening, buy, sell at 100 + charge.
    fn ledger(spec: &str) -> Vec<LedgerEntry> {
        let mut out = Vec::new();
        for item in spec.split(';') {
            let w: Vec<_> = item.split_whitespace().collect();
            let (epoch, d): (u32, u32) = (w[0].parse().unwrap(), w[2].parse().unwrap());
            let fill = (w.len() == 6).then(|| (w[3], w[4].parse::<u32>().unwrap(), w[5]));
            let qty = fill.map_or(1, |f| i64::from(f.1));
            let (kind, amount) = match w[1] {
                "o" => ("opening", 100_000),
                "b" => ("buy", -100 * qty),
                "s" => ("sell", 100 * qty),
                kind => (kind, 1),
            };
            let ref_id = matches!(kind, "buy" | "sell").then(|| u128::try_from(out.len()).unwrap());
            let entry = |kind: &str, amount: i64, fill: Option<(&str, u32, &str)>| LedgerEntry {
                epoch,
                kind: kind.into(),
                amount: Decimal::from(amount),
                ref_id,
                ts_ist_rfc3339: format!("2026-11-{d:02}T10:00:00+05:30"),
                fill: fill.map(|(s, qty, p)| bazaar_core::ports::LedgerFill {
                    symbol: s.into(),
                    qty,
                    product: p.into(),
                }),
            };
            if ref_id.is_some() {
                out.push(entry("charge", -1, None));
            }
            out.push(entry(kind, amount, fill));
        }
        out
    }
    /// Only a reopen moves the MIS date: not a top-up, sale, CNC, closed MIS (X) or session 1.
    /// RISK-295-1: each open MIS symbol has its own date (A 11-08, B 11-07, C today), never one
    /// earliest date for the book; a closed MIS or CNC-only symbol is not listed.
    #[test]
    fn mis_since_is_when_the_open_position_started() {
        let l = ledger(concat!(
            "1 o 4;1 b 4 B 5 mis;2 o 5;2 b 5 X 3 cnc;2 b 5 X 1 mis;2 s 5 X 1 mis;2 b 6 B 5 mis;",
            "2 s 6 B 5 mis;2 b 6 B 2 cnc;2 b 7 B 5 mis;1 s 7 B 5 mis;2 b 8 B 5 mis;2 s 8 B 2 mis;",
            "2 s 8 B 1 cnc;2 b 8 A 1 mis;2 b 18 C 2 mis"
        ));
        let r = restore(&l, 2, TODAY).unwrap();
        let held = r#"[("A", Mis, 1), ("B", Cnc, 1), ("B", Mis, 8), ("C", Mis, 2), ("X", Cnc, 3)]"#;
        assert_eq!(format!("{:?}", r.held()), held);
        let day = |d| NaiveDate::from_ymd_opt(2026, 11, d).unwrap();
        let want = [
            ("A".into(), day(8)),
            ("B".into(), day(7)),
            ("C".into(), TODAY),
        ];
        assert_eq!(r.mis_since(), want);
        let l = ledger("1 o 4;1 b 4 X 1 mis;1 s 4 X 1 mis;1 b 4 X 3 cnc");
        assert_eq!(restore(&l, 1, TODAY).unwrap().mis_since(), []);
    }
    /// RISK-305-2: a held MIS symbol with no date (A) is listed as carried (`MIN`), never
    /// skipped and never given today; a dated one (B) keeps its date; CNC is not listed.
    #[test]
    fn held_mis_without_date_is_carried_not_skipped() {
        let held = [
            ("A", Product::Mis),
            ("B", Product::Mis),
            ("C", Product::Cnc),
        ]
        .map(|(s, p)| (s.to_owned(), p, 1));
        let mis = HashMap::from([("B", (1, TODAY))]);
        let want = [("A".into(), NaiveDate::MIN), ("B".into(), TODAY)];
        assert_eq!(mis_dates(&held, &mis), want);
    }
    /// Never an empty book: active 0, an active session with no lines, an empty ledger.
    #[test]
    fn no_active_session_is_refused() {
        let (one, want) = (ledger("1 o 16"), Err(RestoreError::Ledger(NoActiveSession)));
        for (l, active) in [(one.clone(), 0), (one, 2), (Vec::new(), 1)] {
            assert_eq!(restore(&l, active, TODAY), want);
        }
    }
    /// Restore and `session_figures` (no mark) give the same exact rule, with no row text.
    /// CR-3c-T7: in the active-1 case `session_figures` gave `MissingMark` before this change.
    #[test]
    fn restore_refuses_through_the_session_checks() {
        let bad = |line, fault| PnlError::Replay(ReplayError { line, fault });
        let all =
            "1 o 16;1 b 16 MARKER 5 mis;2 o 16;2 b 16 MARKER 5 mis;3 o 16;3 b 16 MARKER 5 mis";
        for (spec, active, want) in [
            ("1 o 16; 1 o 16", 1, SecondOpening { line: 1 }),
            ("1 o 16; 2 b 16 ABC 5 mis", 1, NoOpening { line: 1 }),
            ("1 o 17; 1 b 16 ABC 5 mis", 1, DateOrder { line: 1 }),
            ("1 o 16; 1 b 16", 1, bad(2, LineFault::MissingSymbol)),
            ("1 o 16; 1 MARKER 16", 1, bad(1, LineFault::UnknownKind)),
            (all, 2, OpenOutsideActive(PaperSessionId::new(1).unwrap())),
            (all, 1, OpenOutsideActive(PaperSessionId::new(2).unwrap())),
        ] {
            let l = ledger(spec);
            let lines: Vec<_> = l.iter().map(replay_line).collect();
            let id = PaperSessionId::new(active).unwrap();
            let figures = session_figures(&lines, TODAY, id, |_| None);
            assert_eq!(figures, Err(want));
            let e = restore(&l, active, TODAY).unwrap_err();
            assert_eq!(e, RestoreError::Ledger(want));
            assert!(!format!("{e} {e:?}").contains("MARKER"), "{e:?}");
        }
    }
}
