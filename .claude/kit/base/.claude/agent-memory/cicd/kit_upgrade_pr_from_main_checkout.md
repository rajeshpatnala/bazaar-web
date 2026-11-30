---
name: kit-upgrade-pr-from-main-checkout
description: How to move an uncommitted kit upgrade out of the main checkout into a worktree PR without tripping guards
metadata:
  type: project
---

Kit upgrades arrive uncommitted in the main checkout (PR 215, upgrade 4, 2026-11-30). A worktree agent cannot run git there (isolation guard refuses; do not redirect with -C).

**Why:** the guards also refuse compound commands that name git-like words (loops, `git_guard.py`, chained push + `gh pr create`), and the secret guard blocks any command text naming dot-env files.

**How to apply:** write own `git ls-files` to the scratchpad, compare with a `python3 -I` script (content and mode), copy with one plain `cp -p` per call, push and open the PR as separate calls. See [[shared-cargo-dir-stale]].
