#!/usr/bin/env bash
# PreToolUse (Bash) for ALL agents: protected branches only change through checked PRs.
# - no push to the integration or release branch, no commits/merges/rebases/resets while on them
# - POLICY: never delete, rename, force-move or overwrite the integration or release branch (or the repo)
# - `gh pr merge` runs the merge-check first; PRs into the release branch must use `just promote`
#   (a command Claude Code asks the user about every time)
# The command is parsed (kit/git_guard.py), not text-matched: a branch name inside a grep, a commit message or a
# PR body never blocks anything. GitHub branch protection is the authoritative safeguard; this hook stops mistakes early.
root="${CLAUDE_PROJECT_DIR:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)}"
command -v python3 >/dev/null 2>&1 || { echo "Blocked by branch guard: python3 is missing, so the call can't be checked." >&2; exit 2; }
python3 "$root/.claude/kit/git_guard.py" branch "$@"
rc=$?
# 0 = allowed, 2 = blocked. Any other exit is the guard itself failing: that blocks too (2026-12-01, fail closed)
if [ "$rc" -ne 0 ] && [ "$rc" -ne 2 ]; then
  echo "Blocked by branch guard: the guard could not check this call (exit $rc); nothing was run. Tell the manager." >&2
  exit 2
fi
exit $rc
