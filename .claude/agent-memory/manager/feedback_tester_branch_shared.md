---
name: tester-branch-shared
description: Owner 2026-12-18: tester pushes its test branch; the developer builds on that same branch (no separate feat branch)
metadata:
  type: feedback
---

Testers push their test branch to origin; the developer continues on that same branch instead of cutting a new feat branch.

**Why:** owner suggestion 2026-12-18 to avoid copying/rebasing tests between branches (test branches stayed local in tester worktrees and reviewers could not see them).

**How to apply:** in every tests-first tester brief say "push your branch to origin when you sign" (the kit brief says never push; the owner's word overrides it for test branches); the developer brief names that branch as the one to work on. Kit template text change needs owner approval, so override in briefs only.
