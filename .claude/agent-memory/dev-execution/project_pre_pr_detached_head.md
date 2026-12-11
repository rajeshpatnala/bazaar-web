---
name: pre-pr-detached-head
description: just pre-pr on a detached checkout (fix round while another worktree holds the branch) counts the tester's files and refuses on size
metadata:
  type: project
---

Seen 2026-12-10 (PR 286 fix round): from `git switch --detach origin/<branch>`, `just pre-pr` needs `--feature`, then cannot find the tester branch (it is found from the branch name), so the tester's test files count toward the cap: 1035 counted vs the real ~447 (cap 800). `--branch <name>` reads the other worktree's stale local ref, so a real run there would record the wrong head. Inline kit calls are blocked by a hook.

**Why:** the refusal is a kit artifact, not a real size problem, but no valid pre-pr record exists for the pushed head.

**How to apply:** estimate size by hand (earlier PR figure + fix-round diff), push as the manager instructed, and tell the manager pre-pr must be re-run from the branch worktree after it is fast-forwarded. Related: [[pre-pr-wrong-plan]], [[fix-round-in-worktree]].
