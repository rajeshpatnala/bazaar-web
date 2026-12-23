# F9E-evidence slice 16b2 (seal): developer handoff

dev-backtest | F9E-evidence 16b2 | feat/F9E-evidence-s16b2-seal | PR: not opened (2 agreed tests fail, see Blocker)
Status: needs-decision
Verify: T0 FAIL (only seal_assesses_its_own_draft and seal_refuses_a_loosened_config; everything else passes, server suite passes on default features); T1 the seal fixture P: 32 R-trades, PF 6, 0.375 R, 4 folds, label Exploratory, meets_pooled_bar=false; T2 pending
pre-pr: Pre-PR check: PASS at d57aae118 (3 criteria checked, 3 minor note(s)). Size: 256 counted lines (cap 450); the tester's 11 test file(s) not counted.

## Blocker (question added to the shared test list)
No cli walk-forward can pass today. `Assembly::cost_model` always uses `HistoryPolicy::LatestForAll` (AC-15, O2 = B).
`walkforward::summarize` sets `costs_approximate = p.cost.costs_approximate()`, which is policy-wide and pinned by
`costs_approximate_comes_from_the_cost_model`. So the assessment is Exploratory with `meets_pooled_bar = false`, even when
every leg is Dated. `build_verdict` then adds "pooled assessment does not meet the bar" to a Dated basis.
The two tests expect P to seal as `Pass{Dated}`. Pick one:
(a) the engine's costs_approximate means "any leg charged off-date", the same rule as the record's cost basis. This changes
    the walk-forward assessment, so it is a quant/owner call.
(b) the tests expect Fail with that reason, and no cli Pass exists until costs are strict.
I have changed neither.

## Changed
- core/src/backtest_run.rs: `new` accepts Plain input only; `new_walk_forward` accepts WalkForward only (named `kind` error).
- backtest/src/verdict.rs:
  - `FingerprintCheck`, `fingerprint_check`, `is_for`
  - hand-written Debug that leaves out the fingerprint; `Assessed` is no longer Clone
  - test-util `missing_fingerprint_for_test`
- cli/src/backtest/record.rs:
  - `seal` and `SealError`; its Debug does not name the fingerprint
  - `into_draft`
  - the draft owns the walk-time config
- backtest/src/walkforward/stress.rs: `base_is_of_these_bars`. Fold by fold, each fold's OOS trade count must match and
  every trade must fall inside that fold's OOS window; extra trades are refused.

## Deferred items done
1. Base bound to the bars: `the_stress_pass_refuses_a_base_whose_trades_are_not_of_these_bars`.
2. A hand-built or foreign Assessed cannot mint a Pass: the seal tests plus `walk_forward_draft_has_no_mut_access`.
3. `walk_forward_instrument_basis_comes_from_assembly` (crates/cli/tests/backtest_walk.rs).
   `WfParams.instrument_basis` stays a pub field. Making it private would touch many backtest test literals; the test
   pins the cli source.

## Edits to agreed tester files (tech lead to confirm)
- verdict_source.rs:
  - Allows the extra `Assessed` methods, the test-util hook and the one hand-written `impl std::fmt::Debug for Assessed`.
  - The returns list is in file order.
  - Bug fix in `fingerprint_never_leaves_the_process`: paths are relative to crates/cli/src, so the RECORD and backtest.rs
    exemptions could never match. It now compares the full path.
  - Lint: `type Plant`.
- backtest_draft_visibility.rs: exempts exactly `pub fn into_draft(self) -> WalkForwardDraft`.
- Lint-only:
  - backtest_seal.rs: added allows for many_single_char_names, items_after_statements and semicolon_if_nothing_returned
    (silences clippy in a test file).
  - verdict_is_for.rs: allow many_single_char_names; inlined a format argument.
  - backtest_run_kind.rs: added doc backticks.

## Failure modes
- Assessed of another draft -> AssessedNotForThisDraft -> seal_refuses_assessed_from_another_run
- No fingerprint -> NoFingerprint -> seal_refuses_assessed_with_no_fingerprint
- Loosened or reloaded config -> refused / own config -> seal_refuses_a_loosened_config (blocked), seal_judges_with_the_config_the_draft_hashed
- WalkForward record through `new` -> kind error -> walk_forward_record_needs_assessed_new_refuses_every_verdict_naming_kind
- Fingerprint in errors or Debug -> hidden -> assessed_never_shows_its_fingerprint_in_seal_errors
- Foreign base -> Invalid -> the_stress_pass_refuses_a_base_whose_trades_are_not_of_these_bars

## Guard proof
- Seal Missing/Differs arms disabled -> 6 of 8 backtest_seal tests fail.
- `new` kind check disabled -> backtest_run_kind fails.
- Window check, or the extra-trade check, disabled -> the stress base test fails.
- Basis hardcoded to AsOf -> walk_forward_instrument_basis_comes_from_assembly fails.

## Checklists
bz-backtest-risk: Checklist; bz-core: Done checklist; risk-guardian PR checklist; KP 4,5. Self-check: one gap left.
pre-pr minor: `Assessed` derives PartialEq, so None == None compares equal under `==`. The seal itself uses `fingerprint_check`,
which makes None Missing.
Notes:
- AC-75 moved to 16b3.
- RG-D7 is still open; `new_walk_forward` refuses Plain.
- No new dependencies or config keys.
- quant-reviewer and risk-guardian reviews are needed.
