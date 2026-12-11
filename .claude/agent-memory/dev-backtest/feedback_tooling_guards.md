---
name: tooling-guards
description: Hooks in this repo block inline python/heredoc programs, recursive grep, and compound git commands in worktrees; tester tests may fail clippy
metadata:
  type: feedback
---

Run git push / gh pr create as plain separate Bash calls; write PR bodies with the Write tool to the scratchpad.
Use the Edit tool for code changes (inline `python3 - <<EOF` is blocked by the queue guard); use `rg`, not `grep -r` (secret guard).

**Why:** hooks refused these forms during F9E 15a3 (2026-12-10) and cost retries.
**How to apply:** every slice. Also expect tester test files to fail `just dev-gate` lint (e.g. many_single_char_names,
struct_field_names, assert-is-empty): fix with allow attributes or an equivalent assert only, never weaken, and say so in the handoff.
