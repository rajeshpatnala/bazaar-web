---
name: slice-ready-dep-gap
description: slice-ready can say "ready" while the slice's dependency PR is unmerged (dep branch named with the full plan id); check depends-on by hand; add new B-lines by Edit
metadata:
  type: feedback
---

`just slice-ready LIVE --slice 7b` said "ready" on 2026-12-11 although its dependency, slice 7 (PR 313, branch
`feat/LIVE-and-base-webapp-s7-kite-routes`, held by Q248), was unmerged and 7b needs its `with_kite` hook. The
merged-base check found 9a2's dependency (branch `feat/LIVE-s9a-...`) but not 7's.

2026-12-11 later: 7b/10b/3f now say NOT YET correctly (full-id branches), but 11b said "ready" with 11a not even
built (held Q249), and 8b/9a2 said "ready" with 8a/9a only in review (short-id branches feat/LIVE-s8a-, -s9a-): treat
those as early starts at best (`new-branch --after`), never as "dependency merged".

**Why:** the kit likely maps a slice to its branch by the short id prefix only.
**How to apply:** for every "ready" slice, check each depends-on row is merged (`git log origin/develop`, `just next`)
before telling the manager it can start; report the slice as waiting otherwise. When slice-ready lists only new
B-lines ("lines missing from the checklist"), append those rows with one Edit per section (copy the check text from a
checklist that already has them) instead of `slice-checklist --write`, which can drop hand-added rows. See [[plan-ok-hash]].
