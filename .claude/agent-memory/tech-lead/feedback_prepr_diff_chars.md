---
name: prepr-diff-chars
description: pre-pr refuses over envelope_max_diff_chars (100000) measured as git diff -U12 base...head; a develop merge can push it over; split by carving out inert prerequisites
metadata:
  type: feedback
---

`just pre-pr` measures `git diff -U12 develop...head` (generated files over GENERATED_SHOW_MAX and lockfiles excluded)
against team.md `envelope_max_diff_chars` (100000), separately from the counted-lines cap. Plain `git diff` (-U3)
under-reports it by about 30%. Measure per file with `git diff -U12 origin/develop...HEAD -- <f> | wc -c`.

**Why:** PR 287 (2026-12-10) was 100165 at head and 115906 after its fix round. The release contract
(deny_unknown_fields DTO + screen + demo) could not be split, so I carved out an inert server prerequisite
(the lost-reply fix plus error.rs helpers no route used yet) as new slice 43c merging first. Brief:
`.agents/handoffs/pr-287-split.md`.
2026-12-11 PR 332: limit now 120000; a develop merge took it 119966 -> 120570 with no extra branch code. Long-line
docs/features/*.md dominate (F3 diff 16 KB for 4 changed lines; any edit to a 600-char line costs it twice). No docs
exclusion or waiver in the kit: cheapest fix is a docs-only commit that leaves untouched long lines alone and condenses
new record lines; reviewers then re-confirm (docs-only, no round count).
**How to apply:** for contract slices near the limit, put new helpers and error variants in an earlier slice.
When splitting, add a new slice id (not 43b1: AC tags match by normalized id) with its own ACs, checklist
(write with `LIVE`, add P-rows from the full id by hand) and a pre-mortem row. See [[plan-ok-hash]].
