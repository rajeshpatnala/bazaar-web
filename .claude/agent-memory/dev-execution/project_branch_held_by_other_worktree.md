---
name: branch-held-by-other-worktree
description: When the assigned branch is checked out in another (stale) worktree, the isolation hook blocks using it; pre-pr then records under the wrong branch name
metadata:
  type: project
---

The worktree-isolation hook refuses `cd` into another worktree and `git checkout --ignore-other-worktrees`. Only `git checkout -b <new> origin/<branch>` works, and `git push origin HEAD:<branch>` is allowed.

**Why:** `just pre-pr` keys its pre-pr.json by the local branch name (`review_ref(branch)`) and diffs the local ref, so a run on `<branch>-fix` is not found by merge-check for `<branch>`. Copying the file is a kit workaround (forbidden).

**How to apply:** push with the explicit refspec, then tell the manager that the stale worktree's local ref needs a fast-forward and pre-pr must be re-run on the real branch name (or ask to be launched in that worktree). Related: [[fix-round-in-worktree]].
