# F10-slice10 s5a3b dev progress (resumed 2026-12-20)

Branch: feat/F10-slice10-s5a3b-ledger-block-buys.

## Done
- `ExecError::LedgerBlocked` (Display exactly `ledger_refused`); `error_category` explicit arms, no `_ =>`.
- Pipeline: `ledger_blocks()` (Side::Buy and `Outcomes::buys_blocked()`, reads only ALARM_LEDGER_REFUSED), checked in
  `try_submit` before the quote/gate and in `ledger_refusal()` at the top of `send_approved` (decide) and at the top of
  `resume_approved` (before the TTL and gate re-run, so a restart resume names `ledger_refused`, not G02).
- Outcomes: `unsaved` (first `max` + one overflow slot), `flush()` after every `apply` and `retry`, one store call
  under `io` per pass, pops only after an Ok raise; UNSAVED derived in `alarm_codes()`.
- Server: `ApiError::LedgerRefused` (409, `ledger_refused`); approvals outcome_dto reads `ledger_refused`.
- Tester fix b27a3bc4 cherry-picked. d3a74117 skipped: it edits `crates/cli/tests/data_lock.rs` (slice s7), which is
  not on this branch.
- Dev tests: `fills/tests/ledger_block_unsaved.rs` (block-write timeout keeps the block up; re-attempt never starves
  another order's apply or retry; scan: unsaved shrinks only right after an Ok raise).
- `cargo fmt` reformatted the signed `ledger_block_buys.rs` (line breaks only, no assertion changed).

## Open
- Test bug (test-list question posted): `unsaved_ledger_block_is_retried_until_saved` submits intent id 9 on each of
  three ticks; the second insert hits the orders primary key (`Ok(Error(Storage))`). With ids 9+i it passes unchanged.
