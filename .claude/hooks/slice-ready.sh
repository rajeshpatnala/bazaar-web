#!/usr/bin/env bash
# PreToolUse (Agent/Task): before the manager launches a developer on a planned slice (its prompt names
# `just plan <F> --slice <n>`), check that the tech lead answered every line of that slice's checklist
# (`just slice-ready`). Not ready = the launch is stopped with the list to send back to the tech lead.
# A developer continued with SendMessage, and a plan without slices (`just plan <F>`), are checked too (2026-11-30).
# Launches without a plan brief, and every other agent, are never touched. team.md slice_checklist = off disables it.
input=$(cat)
root="${CLAUDE_PROJECT_DIR:-$(pwd)}"
INPUT="$input" ROOT="$root" python3 - <<'PY'
import functools, json, os, pathlib, re, subprocess, sys, time
# everything below ends before the hook's own 30 s timeout: a killed hook would not stop the launch. The variable can
# only shorten the time.
end = time.monotonic() + min(22.0, float(os.environ.get("KIT_SLICE_HOOK_SECONDS") or 22))
root = pathlib.Path(os.environ["ROOT"])
def run_in_time(cmd, **kw):
    """The command, given only the time left; none left = the launch is stopped."""
    try:
        return subprocess.run(cmd, cwd=root, capture_output=True, text=True,
                              timeout=max(0.0, end - time.monotonic()), **kw)
    except subprocess.TimeoutExpired:
        print("slice check ran out of time; nothing was launched or sent. Name less work in one brief, or try again.",
              file=sys.stderr)
        sys.exit(2)
try:
    data = json.loads(os.environ.get("INPUT") or "{}")
except ValueError:
    print("slice check: the hook input could not be read; nothing was launched or sent.", file=sys.stderr)
    sys.exit(2)
ti = data.get("tool_input") or {}
agent = ti.get("subagent_type") or ""
# a new developer (Agent/Task) or a developer continued with SendMessage: every text field of the call counts
prompt = "\n".join(str(v) for v in ti.values() if isinstance(v, str))
if data.get("tool_name") in ("Agent", "Task") and not agent.startswith(("dev-", "tester", "cicd")):
    sys.exit(0)
# every piece of work the text names is checked, not only the first (AUD-C-12): `just plan <F> [--slice <n>]` in
# any order or spelling (--slice=2, --slice 2 F3), each branch name, or a `Feature: F12` line
targets = []
for m in re.finditer(r"just\s+plan\b([^\n`;|&]*)", prompt):
    words = [w.strip(".,:;)(") for w in m.group(1).split()]
    sl = next((w.split("=", 1)[1] for w in words if w.startswith("--slice=")), "")
    if not sl and "--slice" in words and words.index("--slice") + 1 < len(words):
        sl = words[words.index("--slice") + 1]
    skip = {words.index("--slice") + 1} if "--slice" in words else set()
    feat = next((w for i, w in enumerate(words) if not w.startswith("-") and i not in skip
                 and re.fullmatch(r"[A-Za-z][\w-]*", w)), "")
    if feat:
        targets.append([feat] + (["--slice", sl.strip(".,:")] if sl else []))
@functools.lru_cache(maxsize=None)
def branch_names():
    """Local and fetched branch names, listed once; None when git can't tell."""
    g = run_in_time(["git", "for-each-ref", "--format=%(refname)", "refs/heads", "refs/remotes"])
    if g.returncode != 0:
        return None
    return {x.split("/", 2 if x.startswith("refs/heads/") else 3)[-1] for x in g.stdout.split()}
def is_docs_file(name, path):
    """A docs/ file of this checkout that no branch is named after (BZ-595). Can't tell = not skipped."""
    docs, f = (root / "docs").resolve(), (root / path).resolve()
    if not (path.startswith("docs/") and docs in f.parents and f.is_file()):
        return False
    names = branch_names()
    return names is not None and not names & {name, path}
for b in re.finditer(r"\b((?:feat|fix|refactor|perf|test|chore|docs|ci|build)/[A-Za-z][\w.-]*\w)", prompt):
    path = re.compile(r"[\w./-]*").match(prompt, b.start()).group(0).rstrip("./-")  # docs/features/F1-x.md whole
    if not is_docs_file(b.group(1), path):
        targets.append(["--branch", b.group(1)])
if not targets:
    f = re.search(r"^\s*(?:feature|bug|work)\s*:\s*([A-Za-z]+(?:-?\d+)?)\b", prompt, re.I | re.M)
    if f:
        targets.append([f.group(1)])
if not targets:
    if data.get("tool_name") == "SendMessage":
        sys.exit(0)  # a note to a running developer that names no work hands nothing new to it
    print("slice check: a developer or tester brief names its work: `just plan <F> [--slice <n>]`, its branch "
          "(feat/F12-s3-...) or a `Feature: F12` line. Nothing was launched.", file=sys.stderr)
    sys.exit(2)
to = str(ti.get("to") or ti.get("recipient") or ti.get("agent") or "")
# who the work goes to: a developer needs the agreed test list too (tests_first = team, 2026-12-06); the tester and
# the reviewers who build that list do not
dev = agent.startswith("dev-") or (data.get("tool_name") == "SendMessage"
                                    and not re.search(r"test|review|security|quant|risk|guardian|cicd|tech.?lead|architect", to, re.I))
seen, r = set(), None
for args in targets:
    args = args + ["--for", "dev" if dev else "other"]
    if tuple(args) in seen:
        continue
    seen.add(tuple(args))
    r = run_in_time([sys.executable, str(root / ".claude" / "kit" / "kit.py"), "slice-ready", *args],
                    env=dict(os.environ, KIT_ROOT=str(root)))
    if r.returncode != 0:
        break
if r.returncode == 0:
    sys.exit(0)
out = (r.stdout + r.stderr).strip()
# a message to the tech lead about an unfinished checklist is how it gets finished; every other message that carries
# the `just plan` line of a slice that isn't ready is stopped, whoever it is addressed to (an agent id included,
# 2026-12-01: a developer addressed by its id used to slip through)
if data.get("tool_name") == "SendMessage" and re.search(r"tech.?lead|architect|plan.?review", to, re.I):
    sys.exit(0)
if "HELD" in out:
    hint = "The developer was not launched: this slice waits for the owner's answer. Carry on with other work."
elif "TESTS NOT AGREED" in out:
    hint = ("The developer was not launched: the slice's tests aren't agreed yet (tests first). The tester and the "
            "reviewers finish the test list (`just test-list status`), then launch again.")
elif "NOT YET" in out:
    hint = "The developer was not launched: the slice it builds on isn't far enough yet. Carry on with other work."
else:
    hint = "The developer was not launched. Ask the tech lead to answer those lines, then launch again."
if data.get("tool_name") == "SendMessage":
    hint = ("The message was not sent: it hands held work to an agent. If it doesn't ask anyone to build it, send it "
            "without the `just plan` line. (A message to the tech lead about the checklist: address it by name, "
            "tech-lead.)")
print(out + "\n" + hint, file=sys.stderr)
sys.exit(2)
PY
rc=$?
# 0 = fine, 2 = stopped; anything else is the check itself failing, which must stop the launch too (2026-12-01)
[ "$rc" -eq 0 ] && exit 0
[ "$rc" -eq 2 ] || echo "slice check failed to run (exit $rc); nothing was launched or sent." >&2
exit 2
