---
name: just-fmt-rewrites-signed
description: `just fmt` in a worktree reformats signed test files and ~67 web files; check git status and diff vs the take-tests commit before committing
metadata:
  type: project
---

Seen 2026-12-20 (F10 5a2r): `just fmt` rewrote both signed test files (whitespace only), and the commit carried that change. It also reformatted about 67 web/ files outside the slice.

**Why:** signed files must stay byte-identical, and the web churn is out of scope.

**How to apply:**
- Prefer `just cargo fmt -p <crate>`. Put `#[rustfmt::skip]` on the signed file's mod line.
- Before each commit, run `git diff <take-tests commit> --stat -- <signed files>`.
- A signed integration test that is not fmt-clean is a test-list question.
- A signed REPLACE check whose row fails NOT NULL/CHECK does not prove a no_replace trigger. Add a dev test with a valid row.
