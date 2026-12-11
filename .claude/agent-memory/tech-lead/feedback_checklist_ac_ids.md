---
name: checklist-ac-ids
description: AC ids named anywhere in a slice's checklist answers are pulled into that slice's pre-pr AC list; keep n/a reasons free of other slices' AC ids
metadata:
  type: feedback
---

When splitting a slice or writing checklist answers, name only that slice's own AC ids; write n/a reasons as "(slice 8a)", never "(slice 8a, AC-81)".
**Why:** the kit's slice_acs picks a slice's ACs from the AC head tag AND any AC id in the slice row or its checklist text, so a stray id makes pre-pr demand tests for another slice's criterion (FIX FIRST).
**How to apply:** after a split (e.g. LIVE 9 -> 9a/9b/9, 2026-12-11), rewrite the parent checklist so it names only its remaining ACs. Bash/python writes to the plan are blocked for tech-lead; edit whole checklist sections with one Edit each (the section header makes old_string unique). With team.md plan approval = no, plan edits put no HELD on the plan.
The question column counts too: kit-written B-line text (B-RG-194-8 quoted F10's "AC-41") pulled LIVE slice 4's AC-41/AC-46 into 9a1's pre-pr (2026-12-11); fixed by rewording to "F10-slice10 criterion 41" in every checklist (slice-ready matches only the id cell). Also: pre-pr's header "N counted lines" includes tester files; the real cap check excludes them — if --dry-run prints the envelope, the size gate passed.
