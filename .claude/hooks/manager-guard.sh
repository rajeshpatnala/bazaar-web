#!/usr/bin/env bash
# PreToolUse (Bash|Read) for the manager: its conversation is re-sent on every step, so raw diffs, lockfiles and
# generated files stay out of it (summaries come from `just review-plan`, `just status`, `git diff --stat`).
# `--for manager`: agent-attached hooks can fire for other agents' calls; this judges only the manager's.
root="${CLAUDE_PROJECT_DIR:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)}"
command -v python3 >/dev/null 2>&1 || { echo "Blocked by manager guard: python3 is missing, so the call can't be checked." >&2; exit 2; }
python3 "$root/.claude/kit/git_guard.py" manager "$@"
rc=$?
# 0 = allowed, 2 = blocked. Any other exit is the guard itself failing: that blocks too (2026-12-01, fail closed)
if [ "$rc" -ne 0 ] && [ "$rc" -ne 2 ]; then
  echo "Blocked by manager guard: the guard could not check this call (exit $rc); nothing was run. Tell the manager." >&2
  exit 2
fi
exit $rc
