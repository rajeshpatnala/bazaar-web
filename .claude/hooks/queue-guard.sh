#!/usr/bin/env bash
# PreToolUse (Bash) for ALL agents and the main session: builds and tests wait for a build slot.
# A direct `cargo build/test/clippy/...` or `pnpm test/typecheck/build ...` is blocked with the kit command to use
# instead (`just cargo`, `just slot`, `just gate`), so team.md heavy_builds_at_once holds for every build, however many
# agents run. Also: only the manager's main session may run `just answered` / `just ask-owner`.
# The command is parsed (kit/git_guard.py), not text-matched: "cargo test" inside a commit message never blocks.
root="${CLAUDE_PROJECT_DIR:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)}"
command -v python3 >/dev/null 2>&1 || { echo "Blocked by command guard: python3 is missing, so the call can't be checked." >&2; exit 2; }
python3 "$root/.claude/kit/git_guard.py" queue "$@"
rc=$?
# 0 = allowed, 2 = blocked. Any other exit is the guard itself failing: that blocks too (2026-12-01, fail closed)
if [ "$rc" -ne 0 ] && [ "$rc" -ne 2 ]; then
  echo "Blocked by command guard: the guard could not check this call (exit $rc); nothing was run. Tell the manager." >&2
  exit 2
fi
exit $rc
