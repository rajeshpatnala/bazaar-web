---
name: pre-pr-wrong-plan
description: On sliced-plan branches (feat/F10-slice10-s2b-*) check pre-pr --dry-run criteria before the real run; the kit may pick the whole-feature plan
metadata:
  type: project
---

Seen 2026-12-04 (PR 222): for `feat/F10-slice10-s2b-event-checks`, both the branch kit and the main checkout's newer kit built the pre-PR message from `F10-execution-pipeline.md` (criteria 1..9), not `F10-slice10.md` (AC-nn), because `pre_pr_cmd` used `plan_path("F10")`.

**Why:** a run against the wrong plan can PASS with every criterion "cannot tell", a hollow gate that merge-check accepts.

**How to apply:** run `just pre-pr --dry-run` first; if the criteria are not the slice's, do not run it for real, do not copy records between review folders; report the kit bug to the manager. Re-check whether the kit has since been fixed. Related: [[pre-pr-char-cap]].

Update 2026-12-10 (PR 312, slice 3a): the dry-run picked `F10-slice10.md` AC-nn correctly, so the kit looks fixed; the dry-run is still cheap, keep it. Tester test files are not counted in the size figure.
