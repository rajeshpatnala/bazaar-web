---
name: check-before-suggesting-clear
description: Before suggesting /clear, verify no agents or background tasks are still running (owner, 2026-12-10)
metadata:
  type: feedback
---

Owner (2026-12-10): "before you suggest clear option, you should verify any in-progress tasks or agents".

**Why:** I suggested /clear right after a merge (the kit's ship output prompts it) while three agents were still working; he couldn't run it.

**How to apply:** check running agents and background commands first. If anything is in progress, don't suggest /clear, even when `ship` or `milestone` prints the reminder. Suggest it only once nothing is running.
