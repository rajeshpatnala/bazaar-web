//! P17 line bounds of one paper session (BZ-F10-S10 slice 3a). The caps keep a session's ledger
//! small enough to replay; the read bound is the memory guard on the restore read, set above
//! anything a legitimate exit can write. Restore enforces the read bound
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

/// Most pools whose full exits may land past the exit cap (a charge and a sell line each).
const MAX_EXIT_POOLS: usize = 4_500;

// Past the exit cap every pool can still be closed and every working order still filled.
const _: () = assert!(
    SESSION_BUY_CAP < SESSION_EXIT_CAP
        && RESTORE_READ_BOUND >= SESSION_EXIT_CAP + 2 * MAX_EXIT_POOLS + 2 * MAX_WORKING_ORDERS
);
