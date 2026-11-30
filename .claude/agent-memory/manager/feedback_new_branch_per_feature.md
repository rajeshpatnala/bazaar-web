---
name: new-branch-per-feature
description: Owner wants a new branch for every new feature; never work directly on develop or main
metadata:
  type: feedback
---

Create a new branch for each new feature (from `just base`, e.g. `feat/F<n>-<slug>`), never work directly on `develop` or `main`.

**Why:** On 2026-11-18 branch protection was unavailable (private repo on free plan, 403) and the owner chose to go without it. On 2026-12-01 `gh` showed the repo is PUBLIC and develop is unprotected (owner: public until the project is done, then private). Same day the owner asked to lock and merge via PRs only: develop is now protected, and the owner turned on admin enforcement (verified 2026-12-01; `just protect-branches --apply` sets it false, so re-running it would undo this); `main` did not exist on GitHub. Verify with `gh api` before relying on either. Branching per feature remains the safeguard.

**How to apply:** at the start of every Work-lane task, make sure the developer is dispatched on its own new branch (worktree) before any commit. Check the checkout is not `develop`/`main` before work starts. Revisit if the owner upgrades to GitHub Pro (`just protect-branches --apply`).
