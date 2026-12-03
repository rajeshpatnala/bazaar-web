# F10 slice 10 step 2b: fix list (tech lead, 2026-12-01)

Developer: dev-execution (continue the 2b developer, worktree .claude/worktrees/agent-ac93d9c07314bc5ac).
Slice name for the kit: `just slice-ready F10-slice10 --slice 2b` (plan file id is F10-slice10; `F10` and
`BZ-F10-S10` do not resolve). slice-ready 2b: ready (L1 n/a).

## Decision on pre-pr FIX FIRST (major, ledger.rs:62)
Not a defect: the production reset draft already writes `"epoch":{next}` as a JSON integer, and `next` is the opening
line's epoch (crates/paper/src/account.rs:320-330). The pre-pr could not see it. Fix = prove it with a test, no
production change.

## Fix list
1. Rebase on develop (3 behind: 45a and the kit upgrade). Keep the owner-rule removal out of this branch (commit
   ce29a0c is undone by 45b24a5; check the final diff touches no `.agents/owner-rules.md`).
2. Add `real_reset_payload_passes_session_check` to crates/cli/tests/reset_guard.rs (already uses the real
   `SqliteStore` on a temp file): first open (`ResetReason::Initial`) and one `OwnerRequested` reset through
   `PaperAccount::reset`, then `ledger_current_epoch()` and `ledger_lines_since` are Ok, and a reopened store reads Ok.
3. Minor, scan cost (ledger.rs:80): accept; add one doc line on `ledger_session_events` that it reads one row per
   epoch and per event, bounded by the session count, not the line count. No code change.
4. Minor, startup refusal shown only at first read: defer: slice 3 (AC-24, startup refuses with a named reason). Add
   it to the F10 record's Deferred list in this PR.
5. Size: dev branch is 399 counted; the tester's branch test/F10-slice10-s2b-acceptance (c82ea0f, 881 test lines,
   ~440 counted) cannot be taken as is without passing 400. Blocked until the tester trims it to the AC-17/AC-42 named
   tests not already in session_events_tests.rs (target <= 400 lines), and the developer drops its own tests that
   the tester's cover. Then `just take-tests`, `just pre-pr`, open the PR.
Verify: T0 + T1.

## Round 2: pre-pr FIX FIRST on 2827092 (tech lead, 2026-12-01)
The kit has no way to accept a pre-pr major: merge-check needs pre-pr.json verdict PASS. Option (a) does not fit.
A real deterministic test needs the private fn, so it goes in the ledger.rs test module and counts in full (~25).
Replacing the racing test only frees ~8, which gives ~416. The src test churn is tiny (~15), so moving tests out
frees nothing. Decision (c), a plan change, not a bypass. The read is one transaction by construction (it takes
`&mut Transaction`, no pool). Its failing test is defer: slice 2b2 (AC-17 text, 2b C7 and 2b2 row updated).
1. Do not touch the source or the tests (no trims, no pause hook).
2. Use the docs/F10-s2b-record PR (owner Q11) to add these to the F10 record's Deferred list
   (`just deferred F10` must show them):
   - "AC-17 one-read-transaction test `session_check_reads_only_the_callers_snapshot`: defer: slice 2b2"
   - "ledger.rs:86 decode MAX(kind = ?) as i64 compared to 1: defer: slice 2b2"
   - "scan cost: accepted, bounded by sessions" (only if the doc line is not already in)
3. Rerun `just pre-pr F10-slice10 --slice 2b` (or the recipe's usual form). If it still says FIX FIRST on the same
   line, stop and report: no further edits.
4. 2b2 developer: write the test in ledger.rs `mod tests` on `SqliteStore::open(tempdir)`. Begin a tx and call
   `ledger_session_events`. Commit epoch 2 through `ledger_new_epoch` on the pool. Call it again on the same tx and
   assert an equal result. It fails if either SELECT leaves the tx. The tester may drop
   `ac17_reads_racing_new_epochs_never_see_a_half_state`, which this test supersedes. 2b2 goes to ~345 counted.
