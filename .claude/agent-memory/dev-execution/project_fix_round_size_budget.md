---
name: fix-round-size-budget
description: pre-pr size counts the whole branch vs origin/develop; inline `mod tests` count in full, tests in their own files count at half; measure before writing fix-round tests
metadata:
  type: project
---

Seen 2026-12-10 (PR 295 fix round): the branch was already at 269 counted lines against a 300 cap, and the required tests pushed it to 328. The tech lead had the PR's new tests moved from the inline `mod tests` into `crates/paper/src/squareoff/tests/carry.rs` (`mod carry;` inside `mod tests`, test names unchanged). The kit counts tests in their own files at half (`.agents/templates/feature-plan.md`), so the total dropped to 286 and pre-pr passed.

**Why:** pre-pr refuses anything over the cap (FIX FIRST), so a fix round can be unpushable even after the tech lead's "drop the optional test" fallback.

Seen 2026-12-11 (PR 320 fix round, live-path slice): 444 counted = production + my own separate test files IN FULL + committed agent-memory files; docs and the tester's signed files were not counted. The half rule did not apply there. The -U12 diff was also 82k chars against the 60k cap. Five findings (new load fn, typed warnings, per-date freshness) cost ~250 production lines.

Seen again 2026-12-11 (PR 312, slice 3a): pre-pr counts added + deleted lines vs develop (tester files excluded), so a reorder that moves a 15-line block costs ~30, and deleted old tests count too. Moving `load_held` after the restore took 353 -> 408 over a 375 cap.

**How to apply:** at the start of a fix round run `git diff --numstat origin/develop...HEAD` (use the plain form: the worktree guard rejects `$(just base)` inside git arguments) and compare the total to the cap. New tests for money/live slices go in a separate `tests/<name>.rs` file from the start. If it still cannot fit, return needs-decision with the figures. Related: [[pre-pr-char-cap]], [[pre-pr-wrong-plan]].
