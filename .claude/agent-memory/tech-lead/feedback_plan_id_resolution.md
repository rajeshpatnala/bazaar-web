---
name: plan-id-resolution
description: kit commands with a bare feature id (F10) resolve to the feature's main plan, not side plans like F10-slice10; use the full plan id
metadata:
  type: feedback
---

`just slice-checklist F10 ...` / `just slice-ready F10 ...` resolve to `F10-execution-pipeline.md`; slices living in `F10-slice10.md` need `F10-slice10` as the id. Same for F9: bare `F9` reads `F9-backtest-costmodel.md`; slices 13-17 (15c*, 16b*, 17b*) live in `F9E-evidence.md`, id `F9E-evidence` (manager hit this again 2026-12-23).

**Why:** 2026-12-20: "slice 5a3a is not in the plan's Slices/Steps table" was the wrong plan being read, not a table format problem; `--write` with `F10` also appended stray checklist sections to the main plan (had to be removed).

**How to apply:** always pass the full plan file id to kit commands and tell the manager the exact id to use. Related: [[plan-ok-hash]].
