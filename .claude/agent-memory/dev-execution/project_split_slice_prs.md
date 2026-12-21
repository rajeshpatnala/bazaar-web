---
name: split-slice-prs
description: How the kit treats a slice split into stacked PRs (5a3b, 2026-12-20) - names, tester file, char cap, plan rows
metadata:
  type: project
---

A slice split after the fact into two stacked PRs (F10 5a3b, 2026-12-20):
- Part 1 on a new id (`s5a3b1`) has no plan row, so `pre-pr` lists every AC; `--slice 5a3b` lists the parent's ACs, including the ones part 2 delivers. Neither can PASS honestly; it needs a plan row from the tech lead.
- Part 2 must keep the parent id (`s5a3b-...`) so the tester's signed file is matched to the tester branch and not counted against the size cap. Build it with `just new-branch --after <part 1>` and merge the old branch head, so the tester branch tip stays an ancestor. Its `pre-pr` is refused until part 1 merges and `just catch-up` has run.
- Record edits: a hunk among long bullets costs about 9k characters at -U12. A note at the end of the record costs about 4k.

**Why:** both caps and the criteria list depend on the branch name and the base, not on what the manager decided.

**How to apply:** before splitting, choose the branch names above and ask for the plan row for part 1 before running `pre-pr`. Related: [[pre-pr-wrong-plan]], [[pre-pr-char-cap]].
