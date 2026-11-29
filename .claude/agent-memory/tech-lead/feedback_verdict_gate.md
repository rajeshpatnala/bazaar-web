---
name: verdict-gate
description: merge-check needs reviewer verdict APPROVE/PASS; tech-lead defer/reject of every finding does not clear REQUEST CHANGES or BLOCK
metadata:
  type: feedback
---

Deferring or rejecting every finding clears open blockers and lets `just approve` pass, but merge-check still fails
"code review approved" / "security review passed" while the verdict line says REQUEST CHANGES or BLOCK. Only the
reviewer can change its verdict (re-check round on the same commit); the tech lead never edits it.

**Why:** seen on PR 214 (kit upgrade 3, 2026-11-29): all 11 findings deferred, approve ok, merge-check FAIL on verdicts.
**How to apply:** when deferring everything on a REQUEST CHANGES/BLOCK review, tell the manager up front that a
reviewer re-check is needed for the verdict; use full reviewers (not the one-call recheck) on `.claude/**` PRs.
Related: [[findings-table-pipes]]. Editing decision cells by script: an empty last cell shifts split columns; check the status cell survived.
