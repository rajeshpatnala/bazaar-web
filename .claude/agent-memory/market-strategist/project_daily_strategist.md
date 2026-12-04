---
name: project-daily-strategist
description: Owner wants an everyday rule-based "daily strategist" in the app; design, research and the trader-playbook re-ranking live in .agents/research/strategies/
metadata:
  type: project
---
On 2026-12-04 the owner said a list of strategies plus comparisons is not enough: he wants a strategist the app can run every day (routine, market mode, ranking, position review, lifecycle/decay, replay). The design proposal is `.agents/research/strategies/daily-strategist.md`; the research input is `index.md` in the same folder.

Same day the owner asked for a trader's critical review; `trader-playbook.md` re-ranked the test order: trend swing (F8, built) first, turn-of-month index second (cheap falsification, tiny rupees), momentum third (big build, start point-in-time bhavcopy universe now), results-drift parked and insider-follow dropped (NSE terms forbid automated website collection, so no legal event feed yet). Owner questions there (playbook 5.2) were open on 2026-12-04.

**Why:** the owner is a beginner and wants daily guidance he can trust and audit, not reading material. At Rs 1 lakh, costs (~0.09R/trade), gaps and the Rs 500/month data fee dominate any edge.
**How to apply:** frame future strategy work as parts of that daily loop. Check both docs for which owner questions (daily-strategist Q-1..Q-9, playbook 5.2 Q1-Q8) have since been answered before relying on defaults.
