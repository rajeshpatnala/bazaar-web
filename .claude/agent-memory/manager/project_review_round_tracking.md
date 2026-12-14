---
name: review-round-tracking
description: Owner wants average PR review rounds tracked after the 2026-12-10 return to 400 lines / 3 rounds
metadata:
  type: project
---

On 2026-12-10 the owner restored the limits to 400 lines, 300 for money/safety code and 3 review rounds, and asked to track average review rounds per PR from then on.

**Why:** rounds rose from 1.6 (late Nov) to 3.8 while limits were 800 / 8; he wants to see whether smaller pieces fix it.

**How to apply:** after each `just ship` of a PR opened after the change, add a row to `.agents/reports/review-rounds-tracking.md`; report the average after 10 PRs or when asked.
