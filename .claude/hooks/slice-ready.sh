#!/usr/bin/env bash
# PreToolUse (Agent/Task): before the manager launches a developer on a planned slice (its prompt names
# `just plan <F> --slice <n>`), check that the tech lead answered every line of that slice's checklist
# (`just slice-ready`). Not ready = the launch is stopped with the list to send back to the tech lead.
# Launches without a slice brief, and every other agent, are never touched. team.md slice_checklist = off disables it.
input=$(cat)
root="${CLAUDE_PROJECT_DIR:-$(pwd)}"
INPUT="$input" ROOT="$root" python3 - <<'PY'
import json, os, pathlib, re, subprocess, sys
root = pathlib.Path(os.environ["ROOT"])
try:
    data = json.loads(os.environ.get("INPUT") or "{}")
except ValueError:
    sys.exit(0)
ti = data.get("tool_input") or {}
agent, prompt = ti.get("subagent_type") or "", ti.get("prompt") or ""
if not agent.startswith("dev-"):
    sys.exit(0)
m = re.search(r"just plan\s+([A-Za-z]+[0-9]+[\w-]*)\s+--slice\s+([0-9][0-9A-Za-z]*)", prompt)
if not m:
    sys.exit(0)
r = subprocess.run([sys.executable, str(root / ".claude" / "kit" / "kit.py"), "slice-ready", m.group(1), "--slice", m.group(2)],
                   cwd=root, capture_output=True, text=True, env=dict(os.environ, KIT_ROOT=str(root)))
if r.returncode == 0 or "usage:" in (r.stdout + r.stderr):
    sys.exit(0)
out = (r.stdout + r.stderr).strip()
if "HELD" in out:
    hint = "The developer was not launched: this slice waits for the owner's answer. Carry on with other work."
elif "NOT YET" in out:
    hint = "The developer was not launched: the slice it builds on isn't far enough yet. Carry on with other work."
else:
    hint = "The developer was not launched. Ask the tech lead to answer those lines, then launch again."
print(out + "\n" + hint, file=sys.stderr)
sys.exit(2)
PY
exit $?
