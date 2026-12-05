---
name: plan-ok-hash
description: Owner plan OK is tied to the plan file's hash and full plan id; any plan edit voids it; short ids like LIVE miss legacy OKs
metadata:
  type: feedback
---

The owner's plan OK (`owner_oks("plan", id)` in .claude/kit/kit.py) holds only while the plan file is byte-identical
(sha256 prefix). Any edit by the tech lead, even a path rename, sends `slice-ready` to HELD until the manager asks
the owner again (`just ask-owner --for plan:<id>`, then `just owner-ok plan <id> --quote ...`).
Legacy OKs (from trust-start, 2026-11-30) are keyed by the full plan id (e.g. LIVE-AND-BASE-WEBAPP): `just slice-ready
LIVE ...` reports HELD even when `LIVE-and-base-webapp` is ready.

**Why:** 2026-12-04, slice 45b looked HELD under `LIVE` while the full id was ready; my Q21 rename edit then voided it.
slice-ready checks the OK BEFORE the checklist lines, so after any edit (including `slice-checklist --write`) it
cannot confirm the answers; check by hand that every answer cites an AC inside "## Acceptance criteria" (2026-12-04).
But earlier-blocker (B-*) lines are found by the review folder id (`LIVE`): `slice-checklist`/`slice-ready
LIVE-and-base-webapp` list none and can say ready while `LIVE` is NOT READY (2026-12-04, 45e). Run checklist commands
with `LIVE`.
**How to apply:** use the full plan id for owner-OK lookups, `LIVE` for checklist lines; batch plan edits, and tell the manager each edit needs a
fresh owner plan OK. Never record the OK yourself.
