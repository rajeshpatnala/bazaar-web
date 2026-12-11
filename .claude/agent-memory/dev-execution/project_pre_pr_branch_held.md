---
name: pre-pr-branch-held
description: just pre-pr needs a local branch with the PR's exact name at the PR head; if another worktree holds that branch, report instead of forcing
metadata:
  type: project
---

Seen 2026-12-10 (PR 295): asked to re-run pre-pr on a PR head from my own worktree, but the branch was checked out in another agent worktree whose local ref had an unpushed commit (diverged from the remote head). `--branch origin/<name>` is refused (plan lookup and review folder are keyed by the branch name), and the record must sit under reviews/<F>/<branch-name>/.

**Why:** forcing the ref (`checkout --ignore-other-worktrees -B`, tags with the same name) would orphan another agent's commit or make refs ambiguous.

**How to apply:** check `git worktree list` first; if the branch is held elsewhere, report blocked to the manager with the holder worktree and its divergent commit. Related: [[pre-pr-wrong-plan]].
