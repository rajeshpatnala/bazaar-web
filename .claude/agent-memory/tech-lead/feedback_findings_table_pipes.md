---
name: findings-table-pipes
description: Never put an unescaped `|` or `||` inside a findings-file table cell (decision text or suggested fix); it breaks the row, which then counts as an open finding
metadata:
  type: feedback
---

Findings files (`.agents/reviews/<feature-id>/pr-<n>/*.md`) are pipe tables parsed by the kit. An unescaped `|` or `||`
in a cell (e.g. `a || b` in a Rust condition) adds cells, so the row is malformed. A malformed row counts as an open
finding and blocks the approval and the merge check (first seen on PR 102 RISK-102-3, 2026-11-21).

**Why:** the kit matches a row's cells to the header and fails closed when the count differs.
**How to apply:** write it in words ("or"), or escape it as `\|\|`. If a closed finding still shows open, check that
row's cell count first. Same for plan checklist tables: a MISSING `|` before the answer (slice 48 B-CR-231-2,
2026-12-07) makes `slice-ready` report "no answer"; check with `awk -F'|' '{print NF}'` (expect 5). If the kit step still fails, stop and report; never edit the kit's `.saved/` copies by hand.
