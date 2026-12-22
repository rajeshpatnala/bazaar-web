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
Also: `cat >> file <<EOF` plus `cd && just` in one call is refused in a worktree; use Edit. Any command line containing `set-secret` (even rg) is refused.
`just handover <branch>` fails on a locked agent worktree; continuing on `<branch>-r2` from its tip works (take-tests and pre-pr resolve the slice). A split slice's tests branch can carry the parent slice's test files that won't compile yet: remove in its own commit, note the restore in the record and shared list (F9E 15a6, 2026-12-15).
pre-pr refuses without a line in docs/features/F9*.md for the slice: add it before the first pre-pr. A second `just take-tests` conflicts if you ran cargo fmt on a tester file: `git merge` the tests branch by hand, `checkout --theirs`, re-fmt (F9E 17a3, 2026-12-17).
In a fix round `just pre-pr` cannot see the tech lead's defer decisions and re-raises them as major (FIX FIRST): add a code comment naming the deferred id, push per the brief, and report the leftover FIX FIRST items explicitly (PR 419, 2026-12-23). What actually clears them: one `<ID> defer: slice N (test)` line per id in the record's Deferred list; pre-pr then drops them to minor and PASSes (PR 419 r3).
Carved "inert" slices leave guard tests (e.g. `ac109_helpers_are_not_wired_and_stay_dead_code` asserting `expect(dead_code)`) that the wiring slice must retire: check for them first and ask early (F9E 15b0, 2026-12-14).
