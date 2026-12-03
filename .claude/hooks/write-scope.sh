#!/usr/bin/env bash
# PreToolUse (Edit|Write|Bash) for coordinating/reviewing agents.
# Usage: write-scope.sh --for <agent> <allowed-dir>...   e.g. write-scope.sh --for code-reviewer .agents
# Allows writes only under the given repo-relative dirs and the agent's OWN memory folder. The path is resolved first
# (`..`, links), and a Bash command's redirections, copies and in-place edits are checked the same way (kit/git_guard.py).
# `--for <agent>`: agent-attached hooks can also fire for other agents' calls; this judges only that agent's.
root="${CLAUDE_PROJECT_DIR:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)}"
command -v python3 >/dev/null 2>&1 || { echo "Blocked by write-scope guard: python3 is missing, so the call can't be checked." >&2; exit 2; }
python3 "$root/.claude/kit/git_guard.py" scope "$@"
rc=$?
# 0 = allowed, 2 = blocked. Any other exit is the guard itself failing: that blocks too (2026-12-01, fail closed)
if [ "$rc" -ne 0 ] && [ "$rc" -ne 2 ]; then
  echo "Blocked by write-scope guard: the guard could not check this call (exit $rc); nothing was run. Tell the manager." >&2
  exit 2
fi
exit $rc
