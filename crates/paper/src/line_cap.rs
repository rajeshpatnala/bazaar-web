//! P17 line bounds of one paper session (BZ-F10-S10 slice 3a). The caps keep a session's ledger
//! small enough to replay; the read bound is the memory guard on the restore read, set above
//! anything a legitimate exit can write with freeze and lot unchanged (`EXIT_READ_GUARD` keeps
//! it when they change). Restore enforces the read bound
//! (`RestoreError::ReadBound`); `PaperExecutor` accept and fill enforce the caps and
//! `MAX_WORKING_ORDERS` (AC-26, AC-51).

/// Active-session lines at which a new buy is refused.
pub const SESSION_BUY_CAP: usize = 9_000;
/// Active-session lines past which a sell must close its whole pool.
pub const SESSION_EXIT_CAP: usize = 10_000;
/// Most orders the working book may hold.
pub const MAX_WORKING_ORDERS: usize = 1_000;
/// Most ledger lines one session may hold and still be restored.
pub const RESTORE_READ_BOUND: usize = 30_000;

/// Active-session lines past which a sell beyond the exit cap is refused (RISK-373-6): that
/// sell and every working order, filled whole at two lines each, still fit the read bound.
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
