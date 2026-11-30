---
name: limit-parallel-builds
description: Memory limit on the owner's Mac is held by the kit's build queue (one heavy build at a time); the one-building-agent rule was retired by the owner on 2026-11-29
metadata:
  type: feedback
---

On 2026-11-26 three developers each ran a full workspace build in its own worktree at the same time and the owner's Mac ran out of memory. The fix that stays: the kit's build queue (team.md `heavy_builds_at_once = 1`) runs only one heavy build or test at a time across every worktree; other agents wait for a slot. `build_debug = lines` also lowers memory per build.

On 2026-11-29 the owner removed the older owner rule "only one building agent at once". Developers, a tests-alongside tester and an early-start developer may work in parallel; only their builds queue.

**Why:** the queue already prevents two builds at once, so holding whole agents back only slowed work.

**How to apply:** launch parallel work as the plan allows. Never bypass the queue (always build through `just` commands or `just slot`, never bare cargo/pnpm). Don't raise `heavy_builds_at_once` without the owner. If the Mac runs short of memory again, tell the owner and ask before changing anything. A shared target directory is not a fix (cicd note `shared_cargo_dir_stale`). See [[t2-only-when-complete]].
