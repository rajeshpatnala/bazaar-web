# F9E-evidence slice 16b2 (seal): developer handoff

dev-backtest | F9E-evidence 16b2 | feat/F9E-evidence-s16b2-seal-v2 (continues feat/F9E-evidence-s16b2-seal at 37443273) | PR: see description
Status: done
Verify: T0 PASS (`just dev-gate`); T1 seal fixtures: P seals `Pass{Dated}`; the IS-only off-date world seals `Pass{Approximate}` with the temp key true and `Fail{"approximate costs do not count as evidence"}` with the shipped key false (label the same, not Exploratory); T2 pending
Earlier blocker: resolved by 16b2b (merged, PR 424, tech lead option (a)); this branch merged develop at cc3b03fa, then the agreed tests branch (c8d55037). All agreed tests pass.

## Changed
- core/src/backtest_run.rs: `new` accepts Plain input only; `new_walk_forward` accepts WalkForward only (named `kind` error).
- backtest/src/verdict.rs: `FingerprintCheck`, `fingerprint_check`, `is_for`, `fingerprint_state`; hand-written Debug that leaves
  out the fingerprint; `Assessed` is neither Clone nor PartialEq (a `compile_fail` doctest pins it: two `None` fingerprints
  can never compare equal); test-util `missing_fingerprint_for_test`.
- cli/src/backtest/record.rs: `seal` and `SealError` (Debug hides the fingerprint); `into_draft`; the draft owns the walk-time
  config, pooled result, stress figure and cost basis. The seal re-assesses with its own `build_verdict` over those and
  stores that verdict and the draft's basis (`backtest_seal_basis.rs` asserts `rec.cost_basis()` equals the draft basis).
- backtest/src/walkforward/stress.rs: `base_is_of_these_bars` (each fold's OOS trades must match and fall inside that fold's
  OOS bars; the warm-up bars before them no longer count, pre-pr note).
- Left for reviewers (pre-pr minor): the agreed `seal_assesses_its_own_draft` doc says a seal copying the Assessed's verdict
  would fail it; with the fingerprint check in front, that copy would give the same verdict, so the own `build_verdict` is defence in depth.

## Edits to agreed tester files
- Confirmed by the tech lead 2026-12-23 (test list): the `verdict_source.rs` allow-list, the full-path fix in
  `fingerprint_never_leaves_the_process`, the exact `into_draft` exemption, the lint-only allows.
- New, to confirm (question on the test list): `backtest_seal.rs` `world_with` now sets the named universe `nifty50`.
  After 16b2b, P passes the verdict, so the record's AC-60 rule "an ad-hoc list cannot pass" refused 4 agreed tests. No assertion changed.
- `verdict/tests/fixes.rs` (earlier dev unit test): `==` on two `Assessed` became equality of verdict and fingerprint.

## Failure modes
- Assessed of another draft -> AssessedNotForThisDraft -> seal_refuses_assessed_from_another_run
- No fingerprint -> NoFingerprint -> seal_refuses_assessed_with_no_fingerprint; `None == None` -> no PartialEq -> compile_fail doctest on `Assessed`
- Loosened or reloaded config -> the draft's own config -> seal_refuses_a_loosened_config, seal_judges_with_the_config_the_draft_hashed
- WalkForward record through `new` -> kind error -> walk_forward_record_needs_assessed_new_refuses_every_verdict_naming_kind
- Fingerprint in errors or Debug -> hidden -> assessed_never_shows_its_fingerprint_in_seal_errors
- Foreign base -> Invalid -> the_stress_pass_refuses_a_base_whose_trades_are_not_of_these_bars
- IS-only off-date run passes as Dated -> basis counts IS legs -> seal_basis_is_approximate_when_only_is_legs_are_off_date
- Approximate run passes under the shipped key -> Fail -> seal_basis_is_approximate_fails_under_the_shipped_key (RG-D12)

## Guard proof
- Seal Missing/Differs arms disabled -> 6 of 8 backtest_seal tests fail (earlier round).
- `new` kind check disabled -> backtest_run_kind fails. Window or extra-trade check disabled -> the stress base test fails.
- Base window widened by one bar before the OOS start (as the warm-up window was) -> the stress base test's warm-up case fails.
- `derive(PartialEq)` put back on `Assessed` -> the compile_fail doctest fails.
- Key check in `build_verdict` (`&& !approximate_costs_count_for_paper`) replaced by `&& false` -> seal_basis_is_approximate_fails_under_the_shipped_key fails.

## Checklists
bz-backtest-risk: Checklist; bz-core: Done checklist; risk-guardian PR checklist; KP 4,5. Self-check: the `None == None` gap fixed.
Notes: AC-75 moved to 16b3. RG-D7 still open (`new_walk_forward` refuses Plain). No new dependencies or config keys.
quant-reviewer and risk-guardian reviews needed.
