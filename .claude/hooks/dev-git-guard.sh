#!/usr/bin/env bash
# PreToolUse (Bash) for developers, testers and cicd: no merging, promoting or branch setup, no pushing to the
# protected branches, no force push, no commits on protected branches. Only the tech lead merges.
# `--for <agent>`: agent-attached hooks can also fire for OTHER agents' tool calls; this makes the hook judge only
# that agent's calls. The command is parsed (kit/git_guard.py), not text-matched.
root="${CLAUDE_PROJECT_DIR:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)}"
command -v python3 >/dev/null 2>&1 || { echo "Blocked by git guard: python3 is missing, so the call can't be checked." >&2; exit 2; }
python3 "$root/.claude/kit/git_guard.py" dev "$@"
rc=$?
# 0 = allowed, 2 = blocked. Any other exit is the guard itself failing: that blocks too (2026-12-01, fail closed)
if [ "$rc" -ne 0 ] && [ "$rc" -ne 2 ]; then
  echo "Blocked by git guard: the guard could not check this call (exit $rc); nothing was run. Tell the manager." >&2
  exit 2
fi
exit $rc
