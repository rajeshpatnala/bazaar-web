#!/usr/bin/env python3
"""Where do the tokens go? Read-only summary of Claude Code transcripts for one project.

Usage:  python3 token_breakdown.py [--days 7] [--project bazaar]
Reads   ~/.claude/projects/*<project>*/**/*.jsonl  (main sessions and subagents)
Prints  totals only: no file contents, no commands, no secrets. Nothing is written.

Each tool result is charged what it really costs: written once to the cache (x1.25), then re-read on every later
step of that conversation (x0.1 each). Steps that rewrote most of the context after an idle gap over 5 minutes are
counted as "cache expired". Weights match the kit's cost-eq.
"""
import argparse, collections, datetime as dt, glob, json, os, pathlib, re

EXPIRED_AFTER = collections.Counter()
W_IN, W_WRITE, W_READ, W_OUT = 1.0, 1.25, 0.1, 5.0
CH_PER_TOK = 3.5


def toks(x) -> float:
    if isinstance(x, list):
        return sum(toks(i.get("text", "") if isinstance(i, dict) else str(i)) for i in x)
    return len(str(x)) / CH_PER_TOK


def bash_kind(cmd: str) -> str:
    c = cmd.strip()
    c = re.sub(r"^(cd\s+\S+\s*&&\s*|[A-Z_]+=\S+\s+)+", "", c)
    c = "\n".join(l for l in c.splitlines() if not l.strip().startswith("#")).strip()
    c = re.sub(r"^(cd\s+\S+\s*(&&|;)\s*|[A-Z_]+=\S+\s+|timeout\s+\d+\s+)+", "", c)
    w = c.split()
    if not w:
        return "bash: other"
    head = w[0].strip("\"'(").rsplit("/", 1)[-1]
    if head in ("bash", "sh") and len(w) > 2 and w[1] in ("-c", "-lc"):
        return "bash -c: " + bash_kind(" ".join(w[2:]).strip("\"'"))
    if head == "just" and len(w) > 1:
        return f"just {w[1]}"
    if head in ("git", "gh", "cargo", "pnpm") and len(w) > 1:
        return f"{head} {w[1] if not w[1].startswith('-') else (w[2] if len(w) > 2 else '')}".strip()
    if head in ("python3", "python") and len(w) > 1 and "kit.py" in w[1]:
        return f"kit.py {w[2] if len(w) > 2 else ''}".strip()
    if head in ("rg", "grep", "cat", "sed", "head", "tail", "ls", "find", "wc"):
        return f"bash: {head}"
    if re.fullmatch(r"[\w.+-]{1,20}", head):
        return f"bash: {head}"
    return "bash: other"


def label(tool: str, inp: dict) -> str:
    if tool == "Bash":
        return bash_kind(inp.get("command", ""))
    if tool == "Read":
        return "Read (part of a file)" if (inp.get("offset") or inp.get("limit")) else "Read (whole file)"
    return tool


def ts(obj):
    try:
        return dt.datetime.fromisoformat(obj["timestamp"].replace("Z", "+00:00"))
    except Exception:
        return None


def analyse(path: str, agg: dict, roles: dict):
    steps, pending, results = [], {}, []  # results: (step_index, label, tokens)
    role = "subagent" if "subagent" in path else "manager"
    meta = pathlib.Path(path[:-len(".jsonl")] + ".meta.json")
    try:
        role = json.loads(meta.read_text()).get("agentType") or role
    except (OSError, ValueError):
        pass
    with open(path, errors="replace") as f:
        for line in f:
            try:
                obj = json.loads(line)
            except ValueError:
                continue
            if obj.get("agentType") or obj.get("agent_type"):
                role = obj.get("agentType") or obj.get("agent_type")
            msg = obj.get("message") or {}
            if not isinstance(msg, dict):
                continue
            content = msg.get("content")
            if obj.get("type") == "assistant":
                u = msg.get("usage") or {}
                mid = msg.get("id") or len(steps)
                if u:
                    rec = {k: int(u.get(k) or 0) for k in ("input_tokens", "cache_creation_input_tokens",
                                                          "cache_read_input_tokens", "output_tokens")}
                    rec["t"] = ts(obj)
                    if steps and steps[-1]["id"] == mid:
                        steps[-1].update(rec)
                    else:
                        rec["id"] = mid
                        steps.append(rec)
                if isinstance(content, list):
                    for b in content:
                        if isinstance(b, dict) and b.get("type") == "tool_use":
                            pending[b.get("id")] = label(b.get("name", "?"), b.get("input") or {})
                            steps[-1]["last_tool"] = pending[b.get("id")] if steps else "?"
            elif obj.get("type") == "user" and isinstance(content, list):
                for b in content:
                    if isinstance(b, dict) and b.get("type") == "tool_result":
                        results.append((len(steps), pending.get(b.get("tool_use_id"), "?"), toks(b.get("content", ""))))
    if not steps:
        return
    n = len(steps)
    r = roles[role]
    r["runs"] += 1
    r["steps"] += n
    prev = None
    for s in steps:
        cost_out = W_OUT * s["output_tokens"]
        r["output"] += cost_out
        r["reads"] += W_READ * s["cache_read_input_tokens"]
        r["writes"] += W_WRITE * s["cache_creation_input_tokens"] + W_IN * s["input_tokens"]
        ctx = s["input_tokens"] + s["cache_creation_input_tokens"] + s["cache_read_input_tokens"]
        if prev and s["t"] and prev["t"] and (s["t"] - prev["t"]).total_seconds() > 300 \
                and s["cache_creation_input_tokens"] > 0.5 * ctx:
            r["expired"] += W_WRITE * s["cache_creation_input_tokens"]
            r["expired_n"] += 1
            EXPIRED_AFTER[prev.get("last_tool", "?")] += 1
        prev = s
    for i, lab, t in results:
        later = max(0, n - i - 1)
        a = agg[(role, lab)]
        a["calls"] += 1
        a["tokens"] += t
        a["cost"] += t * (W_WRITE + W_READ * later)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--days", type=int, default=7)
    ap.add_argument("--project", default="bazaar")
    a = ap.parse_args()
    base = pathlib.Path.home() / ".claude" / "projects"
    since = dt.datetime.now().timestamp() - a.days * 86400
    files = [p for d in base.glob(f"*{a.project}*") for p in glob.glob(str(d / "**" / "*.jsonl"), recursive=True)
             if os.path.getmtime(p) >= since]
    agg = collections.defaultdict(collections.Counter)
    roles = collections.defaultdict(collections.Counter)
    for p in files:
        analyse(p, agg, roles)
    total = sum(r["output"] + r["reads"] + r["writes"] for r in roles.values()) or 1
    print(f"{len(files)} transcripts, last {a.days} days, total cost-eq {total:,.0f}\n")
    print("WHERE THE SPEND GOES (by role)")
    print(f"{'role':20} {'runs':>5} {'steps':>6} {'share':>6} {'re-reads':>8} {'writes':>7} {'output':>7} {'cache expired':>14}")
    for k, r in sorted(roles.items(), key=lambda x: -(x[1]["output"] + x[1]["reads"] + x[1]["writes"])):
        c = r["output"] + r["reads"] + r["writes"]
        print(f"{k:20.20} {r['runs']:5} {r['steps']:6} {c/total:6.1%} {r['reads']/c:8.0%} {r['writes']/c:7.0%} "
              f"{r['output']/c:7.0%} {r['expired']/c:8.0%} ({r['expired_n']}x)")
    print("\nWHAT TOOL RESULTS COST (each charged for every later step that re-sends it)")
    by_lab = collections.defaultdict(collections.Counter)
    for (role, lab), v in agg.items():
        by_lab[lab].update(v)
    print(f"{'tool / command':28} {'calls':>6} {'avg tokens':>10} {'share of spend':>15}")
    for lab, v in sorted(by_lab.items(), key=lambda x: -x[1]["cost"])[:30]:
        print(f"{lab:28} {v['calls']:6} {v['tokens']/max(v['calls'],1):10,.0f} {v['cost']/total:15.1%}")
    print("\nCACHE EXPIRED WHILE WAITING ON (the tool call before the gap)")
    for lab, c in EXPIRED_AFTER.most_common(12):
        print(f"{lab:28} {c:5}x")
    print("\nTOP 15 (role, tool) PAIRS")
    for (role, lab), v in sorted(agg.items(), key=lambda x: -x[1]["cost"])[:15]:
        print(f"{role:18} {lab:28} {v['calls']:5} calls  {v['cost']/total:6.1%}")


if __name__ == "__main__":
    main()
