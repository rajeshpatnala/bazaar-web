# How to test backtesting (for the owner)

Status on 2026-12-12: the backtest engine, charges and walk-forward checks are built and tested inside the code,
but **no command runs a backtest on your data yet**. `just backtest` will fail until the backtest command
(slice 15b1) lands, and candles reach your store only once the candle-fetch command (slice 10b3) lands. This page
says what to do now and what to do once those are in. The commands below are yours to run; agents never run them.

## What you can do today
1. Check the connections: `just db-check` (shows whether the store and services are reachable; prints no secrets).
2. Refresh the instrument master after logging in to Kite: `just refresh-instruments`.
3. Pick your test stocks: write them in `config/watchlists.toml` (a named list), or just note the names.
4. Look at the three strategies and their parameters in `config/strategies.toml` (`donchian_breakout`,
   `trend_pullback`, `bollinger_reversion`). Each value has a sensible range in its comment; tell the team which
   values you want tried. This becomes the parameter grid.
5. Approve or change the strategy lab plan (the manager will ask): one command where you give a stock name and get
   every strategy ranked.

## Once the commands are in
1. Fetch history (about 6 years of daily candles) for your stocks with the candle-fetch command.
2. Run one strategy on a few stocks: `just backtest <strategy> <from> <to>` (with `--symbols A,B` once added).
3. Change one parameter in `config/strategies.toml`, run again, compare. Every run records the exact parameters
   (a hash of them) and the config files used, so two runs can always be told apart.
4. With the strategy lab: `bazaar-cli lab --symbol <NAME>` (exact form given when it lands).

## What to look for in a result
- **After-charges net** and **profit factor** (above 1.3 is the bar), not before-charges profit.
- **Trades count**: under 30 out-of-sample trades is "Low evidence", whatever the profit.
- **Max drawdown** (Rs and %): the worst fall from a peak; ask "could I sit through this?".
- **Out-of-sample folds**: how many 6-month test windows made money (60% or more of the non-thin ones is the bar),
  and whether one window carries all the profit.
- **Regimes**: a strategy that only worked in one market phase (up, range, down) is fragile.
- **Warnings**: "approximate charges" (today's rates applied to older years), "approximate instrument basis" (old
  dates use the earliest lot snapshot), few trades, many parameter sets tried.

## How to compare runs fairly
- Same stocks, same dates, same charges file: change one thing at a time.
- Every extra parameter set you try counts as a trial and raises the bar (2-10 sets: profit factor bar +0.1;
  11-50: +0.2 and never better than "Provisional"). Trying many and keeping the best is how backtests lie.
- Judge on the out-of-sample windows, never on the in-sample ones the parameters were picked on.
- A hand-picked stock list is marked "not assessed": fine for exploring, not evidence for live use.
- Results are research, not advice or a promise of future returns.
