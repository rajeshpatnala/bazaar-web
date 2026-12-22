---
name: pre-pr-wrong-plan
description: Dry-run pre-pr first on sliced plans; the kit has picked the wrong plan (F10) and extra other-slice criteria (LIVE 9a1 got slice 4's AC-41/46)
metadata:
  type: project
---

Seen 2026-12-04 (PR 222): for `feat/F10-slice10-s2b-event-checks`, the pre-PR message was built from `F10-execution-pipeline.md` (criteria 1..9), not `F10-slice10.md` (AC-nn), because `pre_pr_cmd` used `plan_path("F10")`.
Seen 2026-12-11 (LIVE slice 9a1): the right plan, but the criteria list also carried slice 4's "Slice 4 split" line, AC-41 and AC-46 next to AC-97. Same slice: the tester's agreed tests alone (652 lines, counted at half = 326) put the change at 439 counted, over `envelope_max_lines` 400 and `risky_slice_max_lines` 300, with only ~110 production lines.
Seen 2026-12-11 (PR 320 round 3): AC-119, deferred by the owner to a follow-up branch of the same slice 9a1, is still in the slice's criteria, so pre-pr gives FIX FIRST "not met". Not the developer's to fix: commit locally, don't push, report to the manager.
Seen 2026-12-11 (PR 327 fix round, slice 9a1h): slice 9a3's AC-505 sits in 9a1h's criteria; one run said "cannot tell" (PASS), the next two "not met" (FIX FIRST) on a wording-only commit. Flaky verdict on another slice's AC: stop and report, don't loop re-runs.
Seen 2026-12-18 (PR 393 fix round, split part 1 of 5a): first push PASSed, the fix round twice gave "not met" on AC-32/AC-19 (parts 2-3 hold the rest) plus a false "test passes without the lock" major (guard proof showed it fails). Committed locally, not pushed, reported. Cause: branch slice `5a1` has no plan row, so `slice_acs` gives the whole AC list; record notes with `defer: slice 5a3 (...)` do not change the verdict (pre-pr does not read deferrals).
Seen 2026-12-19 (slice 5a2): signed tests 1432 lines (716 at half) + 252 prod = 968 counted vs the plan's ~290 estimate; criteria also carried AC-19/32/48/71/72/74/77 and AC-73 (b), which was not in the brief. Committed locally, not pushed. Signed tests not fmt/clippy clean: `#[rustfmt::skip]` + clippy allows on the developer's `mod` line keep the file byte-identical.

Seen 2026-12-20 (PR 412, slice 5a3b1): `--feature F10-slice10` is refused ("disagrees with the branch's feature F10"); leaving it out picked F10-slice10.md and only AC-86 correctly. A cherry-picked tester commit does not satisfy pre-pr; `just take-tests` (a no-op content merge) is still needed.

**Why:** a run against the wrong criteria can PASS hollow (all "cannot tell") or FIX FIRST on another slice's ACs; a cap breach caused by signed tests is not the developer's to fix.

**How to apply:** run `just pre-pr --dry-run` first; if the criteria are not exactly the slice's, or the counted figure is over the cap because of the agreed tests, do not run it for real; stop at a checkpoint and report to the manager (kit bug / tech-lead split decision). Related: [[pre-pr-char-cap]].
