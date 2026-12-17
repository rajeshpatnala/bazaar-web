//! P17 line bounds of one paper session (BZ-F10-S10 slice 3a). The caps keep a session's ledger
//! small enough to replay; the read bound is the memory guard on the restore read, set above
//! anything a legitimate exit can write with freeze and lot unchanged (`EXIT_READ_GUARD` keeps
//! it when they change). Restore enforces the read bound
//! (`RestoreError::ReadBound`); `PaperExecutor` accept and fill enforce the caps and
//! `MAX_WORKING_ORDERS` (AC-26, AC-51). A sell is accepted only while [`sell_fits_read_bound`]
//! leaves room for it, every working order and every MIS square-off (AC-67, RISK-373-8).

/// Active-session lines at which a new buy is refused.
pub const SESSION_BUY_CAP: usize = 9_000;
/// Active-session lines past which a sell must close its whole pool.
pub const SESSION_EXIT_CAP: usize = 10_000;
/// Most orders the working book may hold.
pub const MAX_WORKING_ORDERS: usize = 1_000;
/// Most ledger lines one session may hold and still be restored.
pub const RESTORE_READ_BOUND: usize = 30_000;

/// Active-session lines past which every sell is refused (RISK-373-6), whatever the reserve:
/// that sell and a full working book, filled whole at two lines each, still fit the read bound.
pub const EXIT_READ_GUARD: usize = RESTORE_READ_BOUND - 2 * MAX_WORKING_ORDERS - 2;

/// Most slice sells past the exit cap (a charge and a sell line each): bounded by the buy fills
/// while freeze and lot are unchanged, those below the buy cap plus working buys filling whole.
const MAX_EXIT_SLICES: usize = SESSION_BUY_CAP / 2 + MAX_WORKING_ORDERS;

// Past the exit cap every pool can still be closed and every working order still filled, and
// the read guard refuses none of that while freeze and lot are unchanged.
const _: () = assert!(
    SESSION_BUY_CAP < SESSION_EXIT_CAP
        && RESTORE_READ_BOUND >= EXIT_READ_GUARD + 2 + 2 * MAX_WORKING_ORDERS
        && EXIT_READ_GUARD >= SESSION_EXIT_CAP + 2 * MAX_EXIT_SLICES + 2 * MAX_WORKING_ORDERS
);

/// What a new sell must leave room for in the read bound (AC-67), read from the working book.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReadReserve {
    /// Every order in the working book, queued square-offs included.
    pub working: usize,
    /// MIS pools with a non-zero position and no queued square-off (each may still need one).
    pub unqueued_mis_pools: usize,
    /// Working MIS buys, not square-offs: counted even when its symbol already has a pool
    /// (conservative: may refuse a sell a pair early, never lets the bound be passed).
    pub working_mis_buys: usize,
}

/// Whether a new sell fits the read bound (AC-67, RISK-373-8): lines are at most
/// `EXIT_READ_GUARD`, and once the sell, every working order, every unqueued MIS square-off and
/// the square-off of every working MIS buy have filled whole (two lines each), the session still
/// holds at most `RESTORE_READ_BOUND` lines. Checked maths: an overflow never fits. The one rule
/// of the paper accept guard and the driver's `session_read_bound` alarm (L10).
#[must_use]
pub fn sell_fits_read_bound(lines: usize, r: ReadReserve) -> bool {
    let total = r
        .working
        .checked_add(1)
        .and_then(|n| n.checked_add(r.unqueued_mis_pools))
        .and_then(|n| n.checked_add(r.working_mis_buys))
        .and_then(|n| n.checked_mul(2))
        .and_then(|n| n.checked_add(lines));
    lines <= EXIT_READ_GUARD && total.is_some_and(|t| t <= RESTORE_READ_BOUND)
}
