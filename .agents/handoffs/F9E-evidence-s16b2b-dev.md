# F9E-evidence slice 16b2b (cost flag from the legs): developer handoff

dev-backtest | F9E-evidence 16b2b | feat/F9E-evidence-s16b2b-cost-flag | PR: not opened (pre-pr FIX FIRST, needs decision)
Status: needs-decision
Verify: T0 PASS (dev-gate at 1f835e9f); T1 all 379 bazaar-backtest tests pass, incl. the 12 agreed tests in walkforward_cost_flag.rs and walkforward_cost_flag_pooled.rs and every golden (golden.rs, backtest_walk*, pooled_walk_forward_gated) unchanged; T2 pending
pre-pr: FIX FIRST at 10dae8e3f, 24 counted lines: AC-119 not met only because the cli test is not in the diff (see Blocker).

## Blocker
`crates/cli/tests/backtest_seal_basis.rs` does not compile on develop: it imports `bazaar_cli::backtest::seal` and calls `into_draft`, both from 16b2 (local branch feat/F9E-evidence-s16b2-seal, not pushed). 16b2 in turn waits for this slice. Removed from this branch in commit 1f835e9f so the workspace builds; the file is unchanged on test/F9E-evidence-s16b2b-acceptance.
Trial merge of 16b2 onto this branch (not committed, aborted): the test's assessment asserts pass (IS-only off-date legs: label not Exploratory, meets_pooled_bar true, draft basis Approximate). Both cli tests then fail inside the seal, outside this slice:
1. `seal_basis_is_dated_when_every_leg_is_on_date`: seal refuses `universe_source: an ad-hoc list cannot pass` (core/src/backtest_run.rs:311). Same error makes 4 of 16b2's own backtest_seal tests fail on the merge.
2. `seal_basis_is_approximate_when_only_is_legs_are_off_date`: expects Pass{Approximate}, but shipped config/backtest.toml has `approximate_costs_count_for_paper = false`, so the verdict is Fail["approximate costs do not count as evidence"]. The list line assumes "shipped key true".
Decide: (a) amend AC-119 to move the cli test to 16b2 (open this PR without it), or (b) build 16b2b and 16b2 together. Either way the tester fixes the fixture (named universe; a config with the key true, or expect Fail with that reason). Question added to the shared list .agents/handoffs/F9E-evidence-s16b2b-tests.md.

## Changed
- crates/backtest/src/walkforward.rs: `summarize` folds `CostModel::leg_is_approximate` over every pooled OOS entry and exit leg (`try_fold`, no short-circuit, `?` on each); `WfParams.cost` doc.
- crates/backtest/src/metrics.rs: `RunFacts.costs_approximate` doc only.
- crates/backtest/src/walkforward/tests.rs: removed `costs_approximate_comes_from_the_cost_model` (replaced by the tester's tests).
- docs/strategy/F9-backtest-policy.md Q1: one clarification pointing at ADR 0004 decision 1.
- docs/features/F9E-backtest-evidence.md: slice 16b2b line.
Not in the diff: cost/, pooled.rs, stress.rs, summarize's signature, config/, metrics::assess body.

## Failure modes
- LatestForAll with on-date legs still Exploratory -> flag from legs -> latest_for_all_with_no_off_date_leg_assesses_as_strict, pooled_latest_for_all_with_every_leg_on_date_assesses_as_strict
- One off-date OOS leg (entry-only, exit-only, any fold, one pooled member) -> Exploratory, bar false -> one_off_date_oos_leg_makes_the_run_exploratory, the_off_date_oos_leg_counts_in_any_fold, pooled_off_date_oos_leg_in_one_member_makes_the_run_exploratory
- Leg lookup error swallowed as false -> `?` per leg -> a_leg_lookup_error_propagates_from_the_walk_forward
- IS-only off-date legs give a Dated seal -> flag false here, draft basis counts IS (16b2) -> off_date_legs_only_in_is_leave_the_flag_false; cli seal test pending (Blocker)
- Strict never set -> leg_is_approximate returns false for Strict before any lookup (cost/mod.rs:92) -> strict_policy_never_sets_costs_approximate

## Guard proof
- policy-only flag (`off_date | p.cost.costs_approximate()`): 5 fail (latest_for_all_with_no_off_date_leg_assesses_as_strict, off_date_legs_only_in_is_leave_the_flag_false, both pooled on-date tests, single-run boundary).
- hardcoded false: 5 fail (one_off_date_oos_leg_makes_the_run_exploratory, the_off_date_oos_leg_counts_in_any_fold, a_leg_before_any_rate_set_is_off_date_not_an_error, pooled_off_date_oos_leg_in_one_member_makes_the_run_exploratory, single-run boundary).
- `unwrap_or(false)` on the lookup: a_leg_lookup_error_propagates_from_the_walk_forward fails.

## Checklists
bz-backtest-risk: Checklist; bz-quant: Done checklist; KP 4,5; rust-lean. Self-check: none open besides the Blocker. Duplicates: none (cli `Walked::note_legs` folds over all runs' legs for the record basis, a different set). Goldens: no label or meets_pooled_bar flip. No new deps or config keys. quant-reviewer and risk-guardian review needed.
