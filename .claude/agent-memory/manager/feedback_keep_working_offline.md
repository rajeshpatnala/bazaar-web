---
name: keep-working-when-owner-offline
description: When the owner says he is logging off, keep pulling the next roadmap items (build, explore, research) instead of stopping to wait for him
metadata:
  type: feedback
---

When the owner says he is logging off, agents must keep working through ROADMAP items (fresh development, exploration, research) until the budget or a real stop condition. Stopping after a few minutes to wait for his input is a failure (owner, 2026-12-06).

**Why:** He wants the web app built faster; waiting questions that hold nothing should not stall the team.

**How to apply:** After each hand-back run `just next` and continue; park owner questions with `--holds` only the affected work; pick unblocked roadmap items; keep going within `just budget-check`. Do not end the turn just to report. Real stops: budget OVER LIMIT, a safety/money/risk decision, or nothing unblocked left (then say so once).
