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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restored {
    held: Vec<(String, Product, u32)>,
    mis_since: Option<NaiveDate>,
}

impl Restored {
    /// Held shares per symbol and product, sorted by symbol then product.
    #[must_use]
    pub fn held(&self) -> &[(String, Product, u32)] {
        &self.held
    }

    /// The earliest IST date an MIS position still open went from flat to held.
    #[must_use]
    pub const fn mis_since(&self) -> Option<NaiveDate> {
        self.mis_since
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
    let mis_since = held
        .iter()
        .filter(|(_, product, _)| *product == Product::Mis)
        .filter_map(|(symbol, _, _)| mis.get(symbol.as_str()).map(|h| h.1))
        .min();
    Ok(Restored { held, mis_since })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cost_pool::replay::{LineFault, ReplayError};
    use crate::pnl::session_figures;
    use rust_decimal::Decimal;

    fn day(d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, d).unwrap()
    }

    fn sid(n: u32) -> PaperSessionId {
        PaperSessionId::new(n).unwrap()
    }

    fn line(
        s: u32,
        kind: &str,
        amount: i64,
        d: u32,
        fill: Option<(&str, u32, &str)>,
    ) -> LedgerEntry {
        LedgerEntry {
            epoch: s,
            kind: kind.into(),
            amount: Decimal::from(amount),
            ref_id: None,
            ts_ist_rfc3339: format!("2026-11-{d:02}T10:00:00+05:30"),
            fill: fill.map(|(symbol, qty, product)| bazaar_core::ports::LedgerFill {
                symbol: symbol.into(),
                qty,
                product: product.into(),
            }),
        }
    }

    fn open(out: &mut Vec<LedgerEntry>, s: u32, d: u32) {
        out.push(line(s, "opening", 100_000, d, None));
    }

    /// A charge and its trade at 100 a share; a `qty` of 0 leaves the fill fields out.
    fn trade(
        out: &mut Vec<LedgerEntry>,
        s: u32,
        buy: bool,
        d: u32,
        symbol: &str,
        qty: u32,
        product: &str,
    ) {
        let f = (qty > 0).then_some((symbol, qty, product));
        let mut charge = line(s, "charge", -1, d, None);
        charge.ref_id = Some(u128::try_from(out.len()).unwrap());
        let amount = i64::from(qty.max(1)) * if buy { -100 } else { 100 };
        let mut t = line(s, if buy { "buy" } else { "sell" }, amount, d, f);
        t.ref_id = charge.ref_id;
        out.extend([charge, t]);
    }

    /// The MIS date is when the still-open position went from flat to held: a reopen resets it,
    /// a top-up, a partial sell, a CNC trade or a closed lot in another session does not.
    #[test]
    fn mis_since_is_when_the_open_position_started() {
        let mut l = Vec::new();
        open(&mut l, 1, 14);
        trade(&mut l, 1, true, 14, "ABC", 5, "mis");
        trade(&mut l, 1, false, 14, "ABC", 5, "mis");
        open(&mut l, 2, 15);
        trade(&mut l, 2, true, 15, "XYZ", 3, "cnc");
        trade(&mut l, 2, true, 16, "ABC", 5, "mis");
        trade(&mut l, 2, false, 16, "ABC", 5, "mis");
        let r = restore(&l, 2, day(18)).unwrap();
        assert_eq!(r.held(), [("XYZ".to_owned(), Product::Cnc, 3)]);
        assert_eq!(r.mis_since(), None);
        for (buy, d, symbol, qty, product) in [
            (true, 16, "ABC", 2, "cnc"),
            (true, 17, "ABC", 5, "mis"),
            (true, 18, "ABC", 5, "mis"),
            (false, 18, "ABC", 2, "mis"),
            (false, 18, "ABC", 1, "cnc"),
            (true, 18, "AAA", 1, "mis"),
        ] {
            trade(&mut l, 2, buy, d, symbol, qty, product);
        }
        let r = restore(&l, 2, day(18)).unwrap();
        let held = [
            ("AAA", Product::Mis, 1),
            ("ABC", Product::Cnc, 1),
            ("ABC", Product::Mis, 8),
            ("XYZ", Product::Cnc, 3),
        ];
        assert_eq!(r.held(), held.map(|(s, p, q)| (s.to_owned(), p, q)));
        assert_eq!(r.mis_since(), Some(day(17)));
    }

    /// Never an empty book: active 0, an active session with no lines, an empty ledger.
    #[test]
    fn no_active_session_is_refused() {
        let mut l = Vec::new();
        open(&mut l, 1, 16);
        for (lines, active) in [(&l[..], 0), (&l[..], 2), (&[][..], 1)] {
            assert_eq!(
                restore(lines, active, day(18)),
                Err(RestoreError::Ledger(PnlError::NoActiveSession))
            );
        }
    }

    /// Each refusal is the exact rule of the shared session checks, and its text holds no row text.
    #[test]
    fn restore_refuses_through_the_session_checks() {
        let fault = |line, fault| PnlError::Replay(ReplayError { line, fault });
        let mut cases: Vec<(Vec<LedgerEntry>, u32, PnlError)> = Vec::new();
        let mut l = Vec::new();
        open(&mut l, 1, 16);
        open(&mut l, 1, 16);
        cases.push((l, 1, PnlError::SecondOpening { line: 1 }));
        let mut l = Vec::new();
        open(&mut l, 1, 16);
        trade(&mut l, 2, true, 16, "ABC", 5, "mis");
        cases.push((l, 1, PnlError::NoOpening { line: 1 }));
        let mut l = Vec::new();
        open(&mut l, 1, 17);
        trade(&mut l, 1, true, 16, "ABC", 5, "mis");
        cases.push((l, 1, PnlError::DateOrder { line: 1 }));
        let mut l = Vec::new();
        open(&mut l, 1, 16);
        trade(&mut l, 1, true, 16, "MARKER", 0, "mis");
        cases.push((l, 1, fault(2, LineFault::MissingSymbol)));
        cases.push((
            vec![line(1, "MARKER", 1, 16, None)],
            1,
            fault(0, LineFault::UnknownKind),
        ));
        // The lowest session holding shares outside the active one, also when above it.
        for (active, outside) in [(2, 1), (1, 2)] {
            let mut l = Vec::new();
            for n in 1..=3 {
                open(&mut l, n, 16);
                if n != active {
                    trade(&mut l, n, true, 16, "MARKER", 5, "mis");
                }
            }
            cases.push((l, active, PnlError::OpenOutsideActive(sid(outside))));
        }
        for (l, active, want) in cases {
            let e = restore(&l, active, day(18)).unwrap_err();
            assert_eq!(e, RestoreError::Ledger(want));
            assert!(!format!("{e} {e:?}").contains("MARKER"), "{e:?}");
        }
    }

    /// CR-3c-T7: an open lot outside the active session now wins over a missing mark.
    #[test]
    fn open_outside_active_wins_over_missing_mark() {
        let mut l = Vec::new();
        for s in [2, 3] {
            open(&mut l, s, 16);
            trade(&mut l, s, true, 16, "ABC", 5, "mis");
        }
        let lines: Vec<_> = l.iter().map(replay_line).collect();
        let got = session_figures(&lines, day(18), sid(2), |_| None);
        assert_eq!(got, Err(PnlError::OpenOutsideActive(sid(3))));
    }
}
