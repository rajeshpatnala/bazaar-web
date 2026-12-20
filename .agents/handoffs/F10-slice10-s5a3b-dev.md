# F10-slice10 s5a3b dev progress (stopped by owner, 2026-12-20)

Branch: feat/F10-slice10-s5a3b-ledger-block-buys (local checkpoint commit, not pushed, no PR).

## Done
- `ExecError::LedgerBlocked` (Display exactly `ledger_refused`); `error_category` now has explicit arms (no `_ =>`), `LedgerBlocked => "ledger_refused"`.
- Pipeline: `ledger_blocks()` (Side::Buy and `Outcomes::buys_blocked()`, reads only ALARM_LEDGER_REFUSED); checked in `try_submit` after the proposed-row insert (GateBlocked, audit reason `ledger_refused`, `GuardBlocked(LedgerBlocked)`) and at the top of `send_approved` (covers decide and resume_approved; GuardBlocked, reason `ledger_refused`).
- Outcomes: `unsaved` VecDeque (id, rule, original at_ns), first `max` + one overflow slot holding the latest; `flush()` at the end of every `apply` and `retry`, one store call under `io`, stops on first failure, pops only after an Ok raise; UNSAVED derived in `alarm_codes()` (no-ns time stays a sticky insert).
- Server: `ApiError::LedgerRefused` (409, `ledger_refused`) + `From<PipelineError>` arm; tests `ledger_blocked_maps_to_fixed_status_and_code` (error.rs) and `ledger_blocked_send_reads_ledger_refused` (approvals.rs); executor Display assert.
- Agreed-test edits (compile/schema only): added `use bazaar_core::clock::Clock;`; `audit_naming` also accepts the hex `IntentId` form (transition audit rows carry `{:032x}`).

## Not done
- Agreed tests: 3/13 pass; 10 fail in setup, not in the code under test (see question). No build of execution unit tests, dev-gate, guard proofs, pre-pr or PR yet.
- Owed dev tests not written: `unsaved_block_write_timeout_keeps_block_up`, `unsaved_reattempt_never_starves_other_outcomes` (stalling fake, paused time, new module in execution/src/fills/tests/), no-wildcard-arm scan, kill-switch square-off sell sent while blocked (place count 1), scan "unsaved shrinks only after an Ok raise".

## Open question (test bug, for tester/tech lead)
`boot_with` pushes `long(ORDER_QTY)` (stop 40, risk Rs 2,000) before the buys, so the real gate blocks every later buy with G02 (risk Rs 2,120 > Rs 1,250 cap); and on the second boot (unreadable test) it pushes a second long, so the reduce-only sell is gate-blocked (G11/X03). Proposed helper fix: push the long only after the setup buys (or give it a stop near the price) and push it once per Env. Not proven yet.

## Next step
Post the question with `just test-list add F10-slice10 --slice 5a3b --section question`, prove the helper fix locally (uncommitted), then the owed tests, dev-gate, guard proofs, pre-pr.
