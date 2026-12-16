---
name: status-dates
description: Every status table must show planned date, ETA and finished date per task (owner repeated this many times, 2026-12-16)
metadata:
  type: feedback
---

Every status table I give the owner has columns: Task | Status | Planned date | ETA | Finished date.

**Why:** owner said "i told you many times to keep planned date, and eta, finished date" (2026-12-16) after I gave a table without them.

**How to apply:** take finished dates from `git log --date=short` merge dates, planned dates from the board/roadmap row, ETA as my own estimate (state it is an estimate); write "-" only when truly unknown. Extends [[feedback_status_in_tables]].
