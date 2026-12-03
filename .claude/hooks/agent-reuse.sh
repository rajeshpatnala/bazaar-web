#!/usr/bin/env bash
# PreToolUse (Agent/Task): before the manager launches a FRESH tech lead, architect, reviewer (or another role in
# reuse_roles) while one already worked on the same task in this session (and its context is still small), block once and point at the warm agent to continue with SendMessage.
# A fresh launch re-pays the whole cold start (prompt, CLAUDE.md, preloaded skills). Repeating the same launch
# goes through, so genuinely parallel or unrelated work is never stuck. Only an agent whose cache is still warm counts
# (reuse_idle_minutes, or 60 with cache_ttl 1h). SendMessage to an agent idle past that is stopped once: its cache has
# expired, so a fresh agent with a `just handover` brief is cheaper (owner, 2026-11-30). Never blocks anything else.
input=$(cat)
root="${CLAUDE_PROJECT_DIR:-$(pwd)}"
INPUT="$input" ROOT="$root" python3 - <<'PY'
import csv, datetime as dt, hashlib, json, os, pathlib, re, sys
root = pathlib.Path(os.environ["ROOT"])
try:
    data = json.loads(os.environ.get("INPUT") or "{}")
except ValueError:
    sys.exit(0)
ti = data.get("tool_input") or {}
agent, session = ti.get("subagent_type") or "", data.get("session_id") or ""
roles, window, max_ctx, idle = {"tech-lead", "architect", "code-reviewer", "security-reviewer"}, 90, 80_000, 5
team = root / ".agents" / "team.md"
tt = team.read_text(errors="replace") if team.exists() else ""


def warm_minutes(name):
    """How long an agent's cache stays warm after its run: 60 minutes with cache_ttl 1h, else reuse_idle_minutes."""
    m = re.search(rf"^\|\s*{re.escape(name)}\s*\|\s*[^|]*\|\s*1h\s*\|", tt, re.M)
    return 60 if m else idle


m = re.search(r"^\|\s*reuse_idle_minutes\s*\|\s*(\d+)", tt, re.M)
if m:
    idle = int(m.group(1))
ledger = root / ".agents" / "budget.csv"
now = dt.datetime.now()
if data.get("tool_name") == "SendMessage":
    # continuing an agent whose cache has expired writes its whole conversation again at full price (owner,
    # 2026-11-30: 406 of 522 expiries came from this): stop once and suggest a fresh agent with a handover note
    to = str(ti.get("to") or ti.get("recipient") or ti.get("agent") or "").strip()
    if not to or not ledger.exists():
        sys.exit(0)
    last = None
    with ledger.open() as f:
        for r in csv.DictReader(f):
            if r.get("source") == "auto" and re.search(rf"id {re.escape(to)}$", r.get("note", "")):
                last = r
    if not last:
        sys.exit(0)
    try:
        ended = dt.datetime.fromisoformat(f"{last['date']}T{last['time']}")
    except (KeyError, ValueError):
        sys.exit(0)
    gone = (now - ended).total_seconds() / 60
    size = int(last.get("tokens") or 0)
    if gone <= warm_minutes(last.get("agent", "")) or size < 20_000:
        sys.exit(0)
    key = hashlib.sha1(f"cold|{to}|{last['date']}T{last['time']}".encode()).hexdigest()[:16]
    seen = root / ".agents" / ".reuse-nudged"
    done = seen.read_text().split() if seen.exists() else []
    if key in done:
        sys.exit(0)  # sent again: the manager decided this agent must continue
    seen.write_text("\n".join((done + [key])[-200:]) + "\n")
    print(f"Cold agent: {last.get('agent', to)} ({to}) has been idle {gone:.0f} minutes, so its cache has expired and "
          f"continuing it re-writes its whole conversation (~{size // 1000}k tokens) at full price. Start a fresh "
          f"{last.get('agent', 'agent')} instead, with `just handover` (and the open findings or next step) as its brief. "
          "If it really must be this agent, send the same message again and it goes through.", file=sys.stderr)
    sys.exit(2)
if not agent or not session:
    sys.exit(0)
if tt:
    m = re.search(r"^\|\s*reuse_roles\s*\|\s*([^|]*)\|", tt, re.M)
    if m:
        roles = {r.strip() for r in m.group(1).split(",") if r.strip() and r.strip() != "-"}
    m = re.search(r"^\|\s*reuse_window_minutes\s*\|\s*(\d+)", tt, re.M)
    if m:
        window = int(m.group(1))
    m = re.search(r"^\|\s*reuse_max_context\s*\|\s*([\d,_]+)", tt, re.M)
    if m:
        max_ctx = int(m.group(1).replace(",", "").replace("_", ""))
window = min(window, warm_minutes(agent))  # only a warm agent is worth continuing
ct = root / ".agents" / "current-task"
task_now = ct.read_text().strip() if ct.exists() else ""
if agent not in roles:
    sys.exit(0)
if not ledger.exists():
    sys.exit(0)
prev = None
with ledger.open() as f:
    for r in csv.DictReader(f):
        if r.get("agent") != agent or r.get("session") != session or r.get("source") != "auto":
            continue
        try:
            when = dt.datetime.fromisoformat(f"{r['date']}T{r['time']}")
        except (KeyError, ValueError):
            continue
        if (now - when).total_seconds() <= window * 60:
            prev = r
feat = lambda t: (re.match(r"^([A-Za-z]+\d+)", t or "") or [None, t or ""])[1]  # F1-s3 and F1-s6 are both feature F1
if prev and task_now and prev.get("task") and prev["task"] != "untracked" and feat(prev["task"]) != feat(task_now):
    sys.exit(0)  # a different feature: a fresh agent is right
if prev and int(prev.get("tokens") or 0) > max_ctx:
    sys.exit(0)  # the warm agent's context is already large; continuing it costs more than a fresh start
if not prev:
    sys.exit(0)
key = hashlib.sha1(f"{session}|{agent}|{(ti.get('prompt') or '')[:400]}".encode()).hexdigest()[:16]
seen = root / ".agents" / ".reuse-nudged"
done = seen.read_text().split() if seen.exists() else []
if key in done:
    sys.exit(0)  # second identical launch: the manager decided a fresh agent is needed
seen.write_text("\n".join((done + [key])[-200:]) + "\n")
aid = (re.search(r"id (\S+)$", prev.get("note", "")) or [None, "?"])[1]
start = int(prev.get("start") or 0)
cost = f"~{start // 1000}k tokens of cold start" if start else "its whole cold start"
print(f"Reuse first: a {agent} already worked in this session at {prev['time']} (agent id {aid}). Continue it with "
      f"SendMessage to {aid} - its context is warm, while a fresh launch re-pays {cost}. Only if you need a separate one "
      f"(parallel work or an unrelated area), repeat this exact launch and it will go through.", file=sys.stderr)
sys.exit(2)
PY
exit $?
