---
name: no-report-reask
description: When a sub-agent ends without a hand-back report, read its saved files; do not message it asking again
metadata:
  type: feedback
---

When an agent finishes with "ended without delivering a report", do not SendMessage it for the report. Read what it saved (.agents plan, task steps, review file) and run the kit check that reads it.

**Why:** the owner objected (2026-12-04) after seeing repeated re-asks; they cost tokens and usually fail again. Cause confirmed 2026-12-04: the kit tool guard (git_guard.py) blocks `SubagentHandback` because it is not in `.agents/stack.json` allowed_tools.

**How to apply:** also put "write your result to <file>" in dispatches. Fixed 2026-12-04: owner approved (Q26), `allowed_tools` added to stack.json; a kit install may drop it. Also: a fresh worktree-isolated developer cannot work in another agent's worktree; free the branch with `just handover` first.
