---
name: project-strategy-lab
description: Owner wants a "strategy lab" (give a stock name, test many strategies/params like a trader); strategist positions on evidence bar, grid size and the 10-strategy expansion list
metadata:
  type: project
---
On 2026-12-12 the owner asked for a lab: type a stock name, the app tests all strategies over a parameter grid with walk-forward. Then he said 3 strategies is too few: he tests many stocks and wants many strategies and parameters.

My positions (notes in `.agents/handoffs/plan-addition-strategy-lab.md` "Strategist notes" and `.agents/handoffs/more-strategies.md`):
- Keep the 30 OOS trade bar. One stock is usually "Low evidence"; judge a strategy by pooling trades across many stocks, never by its best single stock.
- 9 sets per strategy (two keys, three values each, at least 20% apart), not 20: 20 sets push the PF penalty to +0.2 and cap the label at Provisional.
- Suggested build order: high52_leader, adx_dmi_trend, squeeze_breakout, rs_leader (needs Nifty candles). EMA cross, Supertrend and RSI(2) stay F8b-rejected; they could only come back as lab-only benchmarks if the owner agrees.

**Why:** more strategies times more parameters means more luck. With Rs 1 lakh and 1R = Rs 1,000, costs and noise outweigh small edges.
**How to apply:** before writing specs for the new strategies, check whether the owner has answered Q1-Q3 in more-strategies.md and the grid-size question. Related: [[project-daily-strategist]].
