---
name: catchup-rebuild
description: when just catch-up conflicts after a squash-merge, a manual rebase never clears the kitAfter note; rebuild on a new branch name instead
metadata:
  type: feedback
---

`just catch-up` clears `branch.<b>.kitAfter` only when its own `git rebase --onto base after` succeeds; on a conflict it aborts and the note stays, so `pre-pr` (stacked_on) and merge-check early_checks keep failing whatever the developer does by hand. early_checks also fails if the history carries any work branch tip (feat/fix/test-classified name, not keep/) that isn't in the base, e.g. a `fix/<id>-fixround` branch of the squash-merged slice, and the tester branch built on the early branch carries it too.

**Why:** LIVE 9a2 (2026-12-11): started on 9a, 9a squash-merged as PR 317, catch-up conflicted on a docs record; origin already had the branch, so rewriting would need a force push (denied).

**How to apply:** rebuild, don't rebase: keep old tips (`git branch keep/...`), reset the local-only tester branch onto develop with the same test files (sign-offs need re-signing), developer starts a new `feat/<id>-s<n>-...-r2` from develop (no --after), `just take-tests`, `git checkout <old merged tip> -- <own files>`, prove `git diff <old tip>` is empty. Only valid when the old tip already contains current develop. Related: [[early-check-side-branch]].
