---
name: size-signoff-rule
description: A manager size sign-off past the 300-line cap is valid while owner-rules.md line "Until paper trading works end to end (owner, 2026-12-16)" stands
metadata:
  type: project
---

Owner rule of 2026-12-16 in `.agents/owner-rules.md`: until paper trading works end to end, the manager decides process questions (plans, size exceptions, dependencies) itself. A size sign-off line in the feature record from the manager is therefore legitimate (F10 slice 4, 2026-12-17, 448 counted lines).

**Why:** on F10 slice 4 I first refused the manager's sign-off as an owner-only money decision; the rule was in owner-rules.md all along.

**How to apply:** when asked to record a size exception, grep `.agents/owner-rules.md` for that rule first; if it still stands, write the line as worded. If it has been removed, size exceptions go back to the owner. Money, risk and security findings still need the owner's own words.
