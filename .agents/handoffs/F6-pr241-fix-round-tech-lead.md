# F6 PR 241 fix round: tech-lead decisions (2026-12-06)

Brief = `just fix-list 241` plus the lines below. Where these differ from a reviewer's suggestion, follow these.

## T1. CR-241-3 + RISK-241-3: fix now (one wording; also closes SEC-241-3)
docs/features/F6-risk-crate.md line 11 ("Deferred: RISK-52-6 ..."). Replace the clause that starts
"broker order-rate figure and the new hard ceilings (G04b 3, override caps, orders/min) stay Owner actions until
confirmed;" and ends "...orders per minute has no cited source)." with exactly:

> the new hard ceilings are owner confirmed: G04b 3 (Q60, 2026-12-05), override caps 1 a day and 3 a week (Q65,
> 2026-12-05), orders/min 4 (Q69, 2026-12-06). Slice 1 values (`[hard_limits]` G05/G04a/override/orders-per-minute
> ceilings, `max_orders_per_minute` 10 (owner set 4 on 2026-11-20), charges floor 20) were placeholders at that slice.
> Still Owner actions: a cited broker order-rate source for orders/min (4 is an owner policy choice, not a broker or
> SEBI figure), and deriving the charges floor (60, a stand-in) from charges.toml with the F9 cost model.

Commit label: `CR-241-3, RISK-241-3, SEC-241-3`.

## T2. Per-key question ids and real dates (how to do CR-241-1, RISK-241-2, SEC-241-1, CR-241-2, SEC-241-2)
Follow RISK-241-2 (per key), not the "2026-12-05/06 (Q60-Q70)" range. Each "owner confirmed" comment in
config/risk.toml and each status in the F6 doc tables names its question and that question's date:
- 2026-12-05: Q60 `max_total_open_risk_pct` (limits and hard_limits); Q61 `max_notional_per_order_inr` (both);
  Q62 `max_orders_per_day` (both); Q63 `max_sector_pct` (both); Q64 `max_correlated_positions`;
  Q65 override `max_per_day`/`max_per_week`, `size_factor`, hard_limits `max_override_per_day`/`_per_week`,
  `max_size_factor`; Q66 `cap_equity_at_starting_cash`; Q67 `entry_zone_tolerance_bps`, `max_entry_zone_tolerance_bps`.
- 2026-12-06: Q68 `cooloff_until`; Q70 `[gate.evidence]` keys and `min_oos_trades`; Q72 the two F10 ceilings (T3);
  Q69 every other key confirmed in this PR (blanket "keep all remaining safety settings" answer), including
  orders/min and the charges floor. Header (risk.toml lines 17-18) and the History line say so in one sentence:
  "keys not asked individually are covered by the blanket answer Q69 (2026-12-06)".
- Keys confirmed earlier (2026-11-19, 2026-11-22, 2026-11-20) keep their dates. G09/G11 per RISK-241-4.

## T3. Q72 (owner, 2026-12-06: "tighten to 15 minutes and 1%"): resolves RISK-241-1 and SEC-241-2 for the F10 ceilings
This overrides RISK-241-1's "comment-only, parsed values must stay equal": the values change. In config/risk.toml
`[hard_limits]` lines 68-69 only:
```
max_approval_ttl_secs = 900             # F10 ceiling; owner set 2026-12-06 (Q72, closes SEC-96-1); raise only with an ADR
max_quote_drift_bps = 100               # F10 ceiling; owner set 2026-12-06 (Q72); raise only with an ADR
```
- Header line 17: drop "including the [hard_limits] F10 ceilings"; add "The F10 ceilings were tightened by the owner
  to 900 s and 100 bps on 2026-12-06 (Q72)."
- Do not touch `[execution] approval_ttl_secs = 300` / `max_quote_drift_bps = 50`, the loader (`check_ceiling_u32`
  in crates/core/src/config/risk.rs), its inline test TOML (3600/500 there is test data), or fixtures/config/risk.toml.
- F6 History line (2026-12-06): replace "no value, key or ceiling changed" with "no value or key changed except the
  F10 ceilings, tightened to 900 s and 100 bps (Q72)"; cite per-key ids as in T2.
- Test first (crates/cli/tests/pipeline.rs, next to `owner_confirmed_values_reach_the_pipeline_config`), name
  `owner_f10_ceilings_are_the_q72_values`: parse OWNER_RISK; assert `hard_limits.max_approval_ttl_secs == 900` and
  `hard_limits.max_quote_drift_bps == 100`; OWNER_RISK with `approval_ttl_secs = 901` is refused naming
  `execution.approval_ttl_secs`, and with `max_quote_drift_bps = 101` (the [execution] line) refused naming
  `execution.max_quote_drift_bps`. Watch it fail on 3600/500, then change the values.
- If any golden/pinned test changes because config/risk.toml values changed, stop and report it; do not re-pin.
Commit label: `RISK-241-1, SEC-241-2` (T2 lines: `CR-241-1, CR-241-2, RISK-241-2, SEC-241-1`).
