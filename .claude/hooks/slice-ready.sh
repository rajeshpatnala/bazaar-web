#!/usr/bin/env bash
# PreToolUse (Agent/Task): before the manager launches a developer on a planned slice (its prompt names
# `just plan <F> --slice <n>`), check that the tech lead answered every line of that slice's checklist
# (`just slice-ready`). Not ready = the launch is stopped with the list to send back to the tech lead.
# A developer continued with SendMessage, and a plan without slices (`just plan <F>`), are checked too (2026-11-30).
# Launches without a plan brief, and every other agent, are never touched. team.md slice_checklist = off disables it.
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
agent = ti.get("subagent_type") or ""
# a new developer (Agent/Task) or a developer continued with SendMessage: every text field of the call counts
prompt = "\n".join(str(v) for v in ti.values() if isinstance(v, str))
if data.get("tool_name") in ("Agent", "Task") and not agent.startswith(("dev-", "tester")):
    sys.exit(0)
m = re.search(r"just plan\s+([A-Za-z]+-?[0-9]+(?:[\w-]*\w)?)(?:\s+--slice\s+([0-9][0-9A-Za-z]*))?", prompt)
if not m:
    sys.exit(0)
args = [m.group(1)] + (["--slice", m.group(2)] if m.group(2) else [])
r = subprocess.run([sys.executable, str(root / ".claude" / "kit" / "kit.py"), "slice-ready", *args],
                   cwd=root, capture_output=True, text=True, env=dict(os.environ, KIT_ROOT=str(root)))
if r.returncode == 0 or "usage:" in (r.stdout + r.stderr):
    sys.exit(0)
out = (r.stdout + r.stderr).strip()
to = str(ti.get("to") or ti.get("recipient") or ti.get("agent") or "")
if data.get("tool_name") == "SendMessage" and "HELD" not in out and not to.startswith("dev-"):
    sys.exit(0)  # a message to the tech lead about an unfinished checklist is how it gets finished
if data.get("tool_name") == "SendMessage" and re.search(r"tech.?lead|architect|plan review", to, re.I):
    sys.exit(0)
if "HELD" in out:
    hint = "The developer was not launched: this slice waits for the owner's answer. Carry on with other work."
elif "NOT YET" in out:
    hint = "The developer was not launched: the slice it builds on isn't far enough yet. Carry on with other work."
else:
    hint = "The developer was not launched. Ask the tech lead to answer those lines, then launch again."
if data.get("tool_name") == "SendMessage":
    hint = ("The message was not sent: it hands held work to an agent. If it doesn't ask anyone to build it, send it "
            "without the `just plan` line.")
print(out + "\n" + hint, file=sys.stderr)
sys.exit(2)
PY
exit $?
