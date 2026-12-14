---
name: plan-ok-hash
description: Owner plan OK is tied to the plan file's hash and full plan id; any plan edit voids it; short ids like LIVE miss legacy OKs; slice-ready F9E says "slice not in table" (use F9E-evidence)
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
P-lines (known pitfalls in the slice's files) show only under the full id, and `slice-checklist --write` rebuilds the
table from its own id's lines, dropping rows the other id needs: write with `LIVE`, add P-rows by hand (2026-12-06).
Hand check while HELD: `rg -c "\|  \|"` on the plan (no output = no empty answer) and `rg -o "^- AC-[0-9]+"` for ids;
inline python on kit.py and `$` in shell patterns are blocked by guards. Read of `crates/data/**` was denied by the
relative `Read(./data/**)` deny until PR 245 (absolute path) lands; `rg` on those files still worked.
Pre-pr (merge-check needs its PASS) is one LLM call fed the WHOLE feature's acceptance criteria plus the diff. When a slice is split (3 into 3a/3b/3c), retag the ACs by sub-slice at split time, or the call marks the other sub-slices' ACs "not met" (PR 254, 2026-12-06).
2026-12-10 (27b2a split, owner Q217): after row/AC/checklist edits, `slice-ready` passed for BOTH `LIVE` and the full
id with no HELD, so the hash-void may be gone; verify by running slice-ready rather than assuming HELD.
2026-12-10 (43b): `slice-ready` lists missing B-lines only 12 at a time; after answering a batch, re-run - the next
batch appears (43b had 24). Count all with `just slice-checklist LIVE --slice <n> | grep -c "^| B-"` and answer all at once.
**How to apply:** use the full plan id for owner-OK lookups, `LIVE` for checklist lines; batch plan edits, and tell the manager each edit needs a
fresh owner plan OK. Never record the OK yourself.
