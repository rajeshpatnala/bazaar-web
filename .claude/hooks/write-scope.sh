#!/usr/bin/env bash
# PreToolUse (Edit|Write|Bash) for coordinating/reviewing agents.
# Usage: write-scope.sh --for <agent> <allowed-dir>...   e.g. write-scope.sh --for code-reviewer .agents
# Allows writes only under the given repo-relative dirs and the agent's OWN memory folder. The path is resolved first
# (`..`, links), and a Bash command's redirections, copies and in-place edits are checked the same way (kit/git_guard.py).
# `--for <agent>`: agent-attached hooks can also fire for other agents' calls; this judges only that agent's.
root="${CLAUDE_PROJECT_DIR:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)}"
exec python3 "$root/.claude/kit/git_guard.py" scope "$@"
