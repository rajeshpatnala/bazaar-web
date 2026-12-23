# F9E-evidence slice 16b2b (cost flag from the legs): developer handoff

dev-backtest | F9E-evidence 16b2b | feat/F9E-evidence-s16b2b-cost-flag | PR: see below
Status: done
Verify: T0 PASS (dev-gate after take-tests at 25c5bd03e); T1 all bazaar-backtest tests pass, incl. the 12 agreed tests in walkforward_cost_flag.rs and walkforward_cost_flag_pooled.rs and every golden (golden.rs, backtest_walk*, pooled_walk_forward_gated) unchanged; T2 pending

## Scope note (resolved)
The cli seal test (`crates/cli/tests/backtest_seal_basis.rs`) needs the 16b2 seal and `into_draft`; the tech lead moved it to AC-120, slice 16b2 (2026-12-23). AC-119 is now the backtest-crate cost flag only; the agreed list (tests 25c5bd03e) has no cli file. The seal-side findings from the trial merge (ad-hoc universe refused; shipped `approximate_costs_count_for_paper = false`) are already in AC-120's wording.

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
- IS-only off-date legs give a Dated seal -> flag false here, draft basis counts IS (16b2) -> off_date_legs_only_in_is_leave_the_flag_false; the seal part is AC-120 (slice 16b2)
- Strict never set -> leg_is_approximate returns false for Strict before any lookup (cost/mod.rs:92) -> strict_policy_never_sets_costs_approximate

## Guard proof
- policy-only flag (`off_date | p.cost.costs_approximate()`): 5 fail (latest_for_all_with_no_off_date_leg_assesses_as_strict, off_date_legs_only_in_is_leave_the_flag_false, both pooled on-date tests, single-run boundary).
- hardcoded false: 5 fail (one_off_date_oos_leg_makes_the_run_exploratory, the_off_date_oos_leg_counts_in_any_fold, a_leg_before_any_rate_set_is_off_date_not_an_error, pooled_off_date_oos_leg_in_one_member_makes_the_run_exploratory, single-run boundary).
- `unwrap_or(false)` on the lookup: a_leg_lookup_error_propagates_from_the_walk_forward fails.

## Checklists
bz-backtest-risk: Checklist; bz-quant: Done checklist; KP 4,5; rust-lean. Self-check: none open. Duplicates: none (cli `Walked::note_legs` folds over all runs' legs for the record basis, a different set). Goldens: no label or meets_pooled_bar flip. No new deps or config keys. quant-reviewer and risk-guardian review needed.
