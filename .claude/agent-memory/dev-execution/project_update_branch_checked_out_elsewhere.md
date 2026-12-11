---
name: update-branch-checked-out-elsewhere
description: Updating a PR branch that another worktree holds: use a "-update" local branch; pre-pr then keys its record to that name and may refuse on size caps added later
metadata:
  type: project
---

Seen 2026-12-10 (PR 286): `git checkout` of the PR branch failed because another agent's worktree held it (and its local copy was stale). Worked: `git checkout -b <pr-branch>-update origin/<pr-branch>`, `just update-branch`, `just dev-gate`, `git push origin HEAD:<pr-branch>`.

**Why:** pre-pr writes its record under `.agents/reviews/<F>/<branch-name>/`, so a renamed local branch's run is not the record merge-check reads. It also re-applies today's caps: PR 286 (approved at 345 lines) now hit FIX FIRST at 447 against the 300 money-path cap.

**How to apply:** use `--dry-run` only. Check that the PR's own diff is unchanged (`git diff --numstat origin/develop...HEAD` before vs after). Report a size refusal to the manager rather than splitting anything. Related: [[pre-pr-wrong-plan]], [[fix-round-in-worktree]].
