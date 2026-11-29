#!/usr/bin/env bash
# PreToolUse (Bash) for ALL agents and the main session: builds and tests wait for a build slot.
# A direct `cargo build/test/clippy/...` or `pnpm test/typecheck/build ...` is blocked with the kit command to use
# instead (`just cargo`, `just slot`, `just gate`), so team.md heavy_builds_at_once holds for every build, however many
# agents run. Also: only the manager's main session may run `just answered` / `just ask-owner`.
# The command is parsed (kit/git_guard.py), not text-matched: "cargo test" inside a commit message never blocks.
root="${CLAUDE_PROJECT_DIR:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)}"
exec python3 "$root/.claude/kit/git_guard.py" queue "$@"
