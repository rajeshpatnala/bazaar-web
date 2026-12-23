---
name: daily-plan-table
description: owner wants a dated plan table saved in .agents/board.md every day (planned date, finished date, status)
metadata:
  type: feedback
---

Save a dated plan table each day in `.agents/board.md` ("## <day> Dec 2026 plan": item, planned, finished, state), and update it at day end.

**Why:** owner asked on 2026-12-18 "what is the status of planned tasks of 15, 16, 17th" and no per-day plans existed for those days; I had to rebuild them from merge history.

**How to apply:** at the first prompt of each day, add that day's table (carry unfinished rows forward with their original planned date); at each milestone or end of day fill finished dates. Answer status questions from it, as a table. Related: [[feedback-status-dates]].
