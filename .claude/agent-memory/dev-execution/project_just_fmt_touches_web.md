---
name: just-fmt-touches-web
description: `just fmt` in a worktree also reformats ~67 unrelated web/ files; revert them (git checkout -- web/) before committing a Rust-only change
metadata:
  type: project
---

Seen 2026-12-16 (F10 slice 3b, PR 373): `just fmt` reformatted 67 web/ files (prettier) that the slice never touched; the gate passed with or without them.

**Why:** committing them adds hundreds of out-of-scope lines and puts other areas' files in an execution PR.

**How to apply:** for a Rust-only fmt failure, run `just cargo fmt` or revert `web/` straight after `just fmt` (wait until any running gate has finished), then check `git status` before committing.
