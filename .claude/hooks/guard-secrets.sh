#!/usr/bin/env bash
# PreToolUse guard (all agents): blocks tool calls that reference secret material.
# File tools are judged by path/pattern/glob, Bash by the words of the commands that would run (kit/secret_guard.py):
# letter case doesn't matter, globs that pick secret files, home credential files, gh/git credentials, the keychain,
# environment dumps and secret variables are blocked; commit messages and search patterns that only mention them are not.
# Exit 2 = block the call and show the reason to the agent. Fails closed if python3 is missing.
root="${CLAUDE_PROJECT_DIR:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)}"
command -v python3 >/dev/null 2>&1 || { echo "guard-secrets: python3 is required" >&2; exit 2; }
exec python3 "$root/.claude/kit/secret_guard.py"
