#!/usr/bin/env bash
# SubagentStop for developer agents: a developer can't finish while the quality gate fails
# or while production code changed without new unit tests (`just dev-gate` / .claude/kit/kit.py test-check).
# Runs only when the agent's checkout has changes relative to the integration branch; otherwise does nothing.
# The build-runner check before merge and CI remain the authoritative gates.
input=$(cat)
# read with python3, which the kit needs anyway (2026-12-01: a missing jq used to skip the gate without a word)
field() { INPUT="$input" python3 -c 'import json,os,sys
try:
    d = json.loads(os.environ.get("INPUT") or "{}")
except ValueError:
    d = {}
v = d.get(sys.argv[1]) if isinstance(d, dict) else None
print("" if v is None else (str(v).lower() if isinstance(v, bool) else v))' "$1"; }
command -v python3 >/dev/null 2>&1 || { echo "Quality gate could not run: python3 is missing. Report Gate: FAIL." >&2; exit 2; }

cwd=$(field cwd)
[ -n "$cwd" ] && cd "$cwd" 2>/dev/null
# the checkout's top folder, also when the agent stopped in web/ or docs/ (AUD-C-4)
top=$(git rev-parse --show-toplevel 2>/dev/null) || {
  echo "Quality gate could not run: $(pwd) is not inside the checkout. Report Gate: FAIL with this reason." >&2; exit 2; }
cd "$top" || exit 2
failed_log="$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null)/kit-gate-failed.log"
head_sha=$(git rev-parse HEAD 2>/dev/null)

# Avoid infinite loops: if we already blocked once and the agent stops again, let it go. The failure stays recorded
# for this commit, and merge-check refuses a branch whose gate failed at its head (AUD-C-13).
if [ "$(field stop_hook_active)" = "true" ]; then
  # record the commit it stops at now, too: a new commit made after the failure (even an empty one) must not hide it
  # (2026-12-01 review). A later full pass at that commit clears it (gate_failed_at checks gate_passed).
  printf '%s\t%s\t%s\n' "$head_sha" "$(git rev-parse --abbrev-ref HEAD 2>/dev/null)" "stopped again without a passing gate" \
    >> "$failed_log" 2>/dev/null
  echo "Quality gate: still failing at ${head_sha:0:9}; recorded. Report Gate: FAIL in your hand-back." >&2
  exit 0
fi

# the main checkout's kit and stack.json decide (a developer's own copy in its branch can't switch the gate off)
main="${CLAUDE_PROJECT_DIR:-$top}"
kit="$main/.claude/kit/kit.py"
if [ ! -f "$kit" ] || [ ! -f "$main/.agents/stack.json" ]; then
  echo "Quality gate could not run: the kit or .agents/stack.json is missing in $main. Report Gate: FAIL with this reason." >&2
  exit 2
fi
fail() {  # block, and remember that the gate failed at this commit
  printf '%s\t%s\t%s\n' "$head_sha" "$(git rev-parse --abbrev-ref HEAD 2>/dev/null)" "$1" >> "$failed_log" 2>/dev/null
  exit 2
}
base=$(KIT_ROOT="$top" python3 "$kit" base-ref 2>/dev/null || echo main)
# uncommitted or new files are work too: they are never left unchecked (AUD-C-4)
dirty=$(git status --porcelain --untracked-files=all 2>/dev/null | grep -v '^.. \.agents/' | head -n 5)
if [ -n "$dirty" ]; then
  { echo "Quality gate: you have work that isn't committed. Commit it (or remove what isn't yours), then finish:"
    echo "$dirty"; } >&2
  fail "uncommitted work"
fi
if git diff --quiet "$base"...HEAD 2>/dev/null; then
  exit 0
fi

# one time budget for the whole gate, inside the hook's own 900 s limit (a hook that runs out does not block):
# 3 minutes per heavy step for a build slot, and the gate is stopped at 840 s, which blocks (AUD-C-13)
run_gate() { KIT_ROOT="$top" KIT_BUILD_WAIT="${KIT_BUILD_WAIT:-180}" GATE_MAX_LINES=15 python3 "$kit" gate && \
             KIT_ROOT="$top" python3 "$kit" test-check "$base"; }
if command -v timeout >/dev/null 2>&1; then
  out=$( { timeout "${KIT_GATE_DEADLINE:-840}" bash -c "$(declare -f run_gate); top='$top' kit='$kit' base='$base' run_gate"; } 2>&1 ); rc=$?
else
  out=$( { run_gate; } 2>&1 ); rc=$?
fi
if [ "$rc" -ne 0 ]; then
  {
    [ "$rc" -eq 124 ] && echo "Quality gate ran out of time (${KIT_GATE_DEADLINE:-840} s); it counts as failed."
    echo "Quality gate failed in $top. Fix it before finishing (or report Gate: FAIL with the reason):"
    echo "$out" | tail -n 25
  } >&2
  fail "gate failed"
fi
exit 0
