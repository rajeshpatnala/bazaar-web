# ADR 0004: approximate-cost backtests count as paper evidence only (O2 = B)

- Status: accepted (owner Q136, 2026-12-07 IST). Plan: `.agents/plans/F9E-evidence.md`.
- Date: 2026-12-07 (IST). Decided by: owner. Written by: tech lead.
- Supersedes in part: `docs/strategy/F9-backtest-policy.md` Q1 ("`latest_for_all` runs can never reach the
  evidence bar"). This is a **loosening** of the evidence rule for paper mode; live is unchanged.

## Context
- G01 (DecisionGate) blocks every new entry without out-of-sample, cost-adjusted evidence (30+ pooled OOS trades,
  PF >= 1.3 plus trial penalty, expectancy >= 0.1R, walk-forward pass).
- Every rate set in `config/charges.toml` starts 2026-11-20. A strict backtest of older history fails with
  `NoRateSet`, and the only fallback (`HistoryPolicy::LatestForAll`) is labelled Exploratory and can never pass.
  So no strategy can earn evidence and no paper entry can pass G01.
- Dated, sourced historical rates (option A) would need per-period circulars the owner does not have today.

## Options
- A: owner supplies dated, sourced rate sets for the whole backtest window. Exact, but blocks evidence work.
- B: today's rates for every charge (brokerage, STT, exchange fees, SEBI fee, stamp duty, GST, DP) on older
  trades, labelled approximate, counted for paper only; live stays strict.
- C: a typed paper override of G01, capped 3 a week. Rejected: 50 trades would take 17+ weeks and an override
  habit is the wrong lesson.

## Decision
B (owner's words: "Yes, today's rates, labelled approximate").
1. A backtest may cost older trades with today's rate sets (`HistoryPolicy::LatestForAll`, the existing per-run
   opt-in). The run's cost basis is recorded as `Approximate` whenever any leg was charged with a set not in force
   on its trade date; it is never set by the caller.
2. An `Approximate` run that meets every other part of the evidence bar (same numbers, same floors, nothing
   else loosened) gets verdict Pass with basis Approximate. Labels and reports say "approximate charges (today's
   rates), paper only".
3. G01 accepts Approximate evidence **only when the order is known to be paper**. Live, or a mode that is
   Unknown, with Approximate evidence is refused by G01, naming the reason. No override level can lift this.
4. **Approximate-cost runs never count toward live G01, live readiness or any live-trading pre-condition.**
   Live needs runs with cost basis `Dated` (option A data), whenever the owner supplies it.
5. Results are shown before and after charges; pass or fail always uses after-charges figures.
6. The switch is a required key in `config/backtest.toml` (`[evidence] approximate_costs_count_for_paper`, with
   `source` naming Q136). Missing key = load error; it never defaults to true. Turning it off makes every
   Approximate run Fail again.

## Consequences
- Positive: evidence work (plan F9E, slices 13a-17b) starts now; paper trading can begin once a strategy earns it.
- Negative: charges on old trades can be off (rates changed over the years, e.g. STT and exchange fees), so
  paper evidence may be slightly optimistic or pessimistic. The label makes this visible.
- Follow-ups: dated rate sets before 2026-11-20 stay an owner data task (needed before live). Lot and tick size on
  dates before the first instrument snapshot is a separate owner decision (plan F9E, P3), not covered by Q136.
- How we would know it was wrong: paper results of an Approximate-pass strategy fall well below its backtest after
  charges (the auto-pause rule of Q131 applies), or a live order is ever gated on an Approximate run (a test in
  slice 17a forbids it).
