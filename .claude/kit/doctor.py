#!/usr/bin/env python3
"""Health check for the agent kit: tools (from .agents/stack.json), hooks, settings, agents, .env presence.

  doctor.py            full report with install commands for anything missing
  doctor.py --quiet    print only problems, in a few lines (used at session start)
  doctor.py --fix      also fix what is safe to fix automatically (permissions, .env, agent sync)

Never reads .env - it only checks that the file exists.
"""
import datetime
import json
import re
import os
import pathlib
import platform
import shutil
import stat
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
QUIET = "--quiet" in sys.argv
FIX = "--fix" in sys.argv

BASE_TOOLS = [  # every kit needs these
    {"name": "git", "why": "version control", "required": True},
    {"name": "jq", "why": "used by the safety hooks", "required": True},
    {"name": "python3", "why": "kit scripts", "required": True},
    {"name": "just", "why": "task runner used by agents", "required": True, "install": "cargo install --locked just  # or brew/apt/winget install just"},
    {"name": "gh", "why": "GitHub PRs (agents open PRs with it)", "required": False},
    {"name": "actionlint", "why": "checks CI workflow files before they are pushed (preflight)", "required": False,
     "install": "brew install actionlint  # or: go install github.com/rhysd/actionlint/cmd/actionlint@latest, or pip install actionlint-py"},
    {"name": "git-cliff", "why": "offline changelog", "required": False, "install": "cargo install --locked git-cliff  # or brew install git-cliff"},
]


def stack() -> dict:
    p = ROOT / ".agents" / "stack.json"
    return json.loads(p.read_text()) if p.exists() else {}


def tools() -> list:
    seen, out = set(), []
    for t in stack().get("tools", []) + BASE_TOOLS:
        if t["name"] not in seen:
            seen.add(t["name"])
            out.append(t)
    return out


def have(t: dict) -> bool:
    """A tool's `check` runs as a plain command (no shell) with a time limit (AUD-D-23)."""
    if t.get("check"):
        import shlex
        if re.search(r"[|;&$`<>(){}\n]", t["check"]):
            return False  # not a plain command: never run through a shell
        try:
            argv = shlex.split(t["check"])
            return bool(argv) and subprocess.run(argv, capture_output=True, timeout=15).returncode == 0
        except (ValueError, OSError, subprocess.TimeoutExpired):
            return False
    return shutil.which(t["name"]) is not None


GUARDS_MIN = ("git_guard.py", "guard-secrets.sh")  # without a recorded kit settings file, at least these


def pinned(rule: str, mine: list) -> bool:
    """A kit rule for a top-level folder (`Read(./data/**)`) also counts when it is written for this repository's own
    folder by absolute path (`Read(//Users/you/repo/data/**)`): that form matches only the real data/ folder, not every
    code folder named data (2026-12-06; the warning showed every session)."""
    m = re.fullmatch(r"(\w+)\(\./([^*()]+)/\*\*\)", rule)
    if not m:
        return False
    want = f"{m.group(1)}(/{(ROOT.resolve() / m.group(2)).as_posix()}/**)"
    return want in mine or any(re.fullmatch(rf"{m.group(1)}\(//.+/{re.escape(m.group(2))}/\*\*\)", r) for r in mine)


def guard_problems(s: dict) -> list:
    """Every hook, deny rule and ask rule the kit shipped is still in settings.json, and every hook script exists
    (AUD-D-22): with a guard taken out, doctor says so instead of 'all checks passed'."""
    out = []
    try:
        kit = json.loads((ROOT / ".claude" / "kit" / "base" / ".claude" / "settings.json").read_text())
    except (OSError, ValueError):
        kit = None
    have_cmds = [h.get("command", "") for es in (s.get("hooks") or {}).values() for e in es for h in e.get("hooks", [])]
    want = [h.get("command", "") for es in (kit or {}).get("hooks", {}).values() for e in es for h in e.get("hooks", [])]
    for cmd in want:
        if cmd not in have_cmds:
            out.append(f"a kit hook is missing from .claude/settings.json: {cmd[:90]}")
    if kit is None:
        for g in GUARDS_MIN:
            if not any(g in c for c in have_cmds):
                out.append(f"the {g} guard is not registered in .claude/settings.json")
    for key in ("deny", "ask"):
        mine = (s.get("permissions") or {}).get(key, [])
        gone = [r for r in (kit or {}).get("permissions", {}).get(key, []) if r not in mine and not pinned(r, mine)]
        if gone:
            out.append(f"{key} rules the kit ships are missing from .claude/settings.json: {', '.join(gone[:6])}"
                       + (" ..." if len(gone) > 6 else ""))
    for cmd in have_cmds:
        for f in re.findall(r"\.claude/(?:hooks|kit)/[\w.-]+\.(?:sh|py)", cmd):
            if not (ROOT / f).is_file():
                out.append(f"hook script {f} is registered but missing")
    return out


def install_hint(missing: list) -> list:
    hints, plain = [], []
    for t in missing:
        if t.get("install"):
            hints.append(t["install"])
        else:
            plain.append(t["name"])
    if plain:
        sysname = platform.system()
        if sysname == "Darwin":
            hints.append("brew install " + " ".join(plain))
        elif sysname == "Linux":
            hints.append("sudo apt-get install -y " + " ".join(plain) + "   # or dnf/pacman equivalents")
        else:
            hints.append("winget/scoop install " + " ".join(plain) + "   (run Claude Code from Git Bash or WSL)")
    return list(dict.fromkeys(hints))


def just_recipes() -> set:
    jf = ROOT / "justfile"
    if shutil.which("just"):
        r = subprocess.run(["just", "--summary"], cwd=ROOT, capture_output=True, text=True)
        if r.returncode == 0:
            return set(r.stdout.split())
    names = set()
    if jf.exists():
        import re
        for line in jf.read_text(errors="replace").splitlines():
            m = re.match(r"^@?([A-Za-z_][A-Za-z0-9_-]*)(\s[^:]*)?:(?!=)", line)
            a = re.match(r"^alias\s+([A-Za-z0-9_-]+)\s*:=", line)
            directive = re.match(r"^set\s+[\w-]+\s*(:=.*)?$", line) or re.match(r"^(export|import|mod)\b", line)
            if m and not directive:  # `set positional-arguments` is a setting; `set *args:` is a recipe
                names.add(m.group(1))
            if a:
                names.add(a.group(1))
    return names


def missing_commands() -> dict:
    """`just <recipe>` named in agent files, skills, rules or CLAUDE.md/AGENTS.md that the justfile doesn't have.
    Every agent that tries one pays a failed call plus a fallback read."""
    import re
    have_r = just_recipes()
    if not have_r:
        return {}
    have_r |= set(stack().get("project_recipes", []))  # recipes the project's own justfile adds later (human-only etc.)
    files = list((ROOT / ".claude" / "agents").glob("*.md")) + list((ROOT / ".claude" / "skills").rglob("*.md")) \
        + list((ROOT / ".claude" / "rules").glob("*.md")) + [ROOT / n for n in ("CLAUDE.md", "AGENTS.md") if (ROOT / n).exists()]
    out = {}
    tick = re.compile(r"`just\s+([a-z][a-z0-9_-]*)")
    line_cmd = re.compile(r"^\s*(?:\$\s*)?just\s+([a-z][a-z0-9_-]*)")
    for f in files:
        in_code = False
        for line in f.read_text(errors="replace").splitlines():
            if re.match(r"^\s*(```|~~~)", line):
                in_code = not in_code
                continue
            found = tick.findall(line) + (line_cmd.findall(line) if in_code else [])
            for name in found:
                if name not in have_r:
                    out.setdefault(name, set()).add(str(f.relative_to(ROOT)))
    return out


def kit_engine():
    import importlib.util
    os.environ.setdefault("KIT_ROOT", str(ROOT))
    spec = importlib.util.spec_from_file_location("kit_engine", ROOT / ".claude" / "kit" / "kit.py")
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


def main() -> int:
    problems, notes, fixed = [], [], []

    all_tools = tools()
    missing_req = [t for t in all_tools if t.get("required") and not have(t)]
    missing_rec = [t for t in all_tools if not t.get("required") and not have(t)]
    if missing_req:
        problems.append("missing required tools: " + ", ".join(t["name"] for t in missing_req))
    if missing_rec:
        notes.append("missing recommended tools: " + ", ".join(t["name"] for t in missing_rec))

    # executable hooks and scripts
    not_exec = [p for p in list((ROOT / ".claude" / "hooks").glob("*.sh")) + list((ROOT / ".claude" / "kit").glob("*"))
                if p.is_file() and not os.access(p, os.X_OK)]
    if not_exec:
        if FIX:
            for p in not_exec:
                p.chmod(p.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
            fixed.append(f"made {len(not_exec)} hook/script files executable")
        else:
            problems.append(f"{len(not_exec)} hook/script files are not executable (fix: python3 .claude/kit/doctor.py --fix)")

    # settings
    settings = ROOT / ".claude" / "settings.json"
    try:
        s = json.loads(settings.read_text())
        if s.get("agent") != "manager":
            problems.append(".claude/settings.json: \"agent\" is not \"manager\" - prompts won't go to the manager")
        problems += guard_problems(s)
    except Exception as e:  # noqa: BLE001
        problems.append(f".claude/settings.json invalid: {e}")

    # the git-level lock on the protected branches (2026-11-30)
    gh_args = [sys.executable, str(ROOT / ".claude" / "kit" / "kit.py"), "git-hooks", "--quiet"] + (["--install"] if FIX else [])
    gh = subprocess.run(gh_args, capture_output=True, text=True, env=dict(os.environ, KIT_ROOT=str(ROOT)))
    if gh.returncode != 0:
        problems.append("the git hooks that lock the protected branches are missing (fix: python3 .claude/kit/doctor.py --fix)")
    elif FIX and "installed" in gh.stdout:
        fixed.append("installed the git hooks that lock the protected branches")

    # agents in sync with team.md
    sync = subprocess.run([sys.executable, str(ROOT / ".claude" / "kit" / "agents_sync.py"), "--check"],
                          capture_output=True, text=True)
    if sync.returncode != 0:
        if FIX and "ERROR" not in sync.stdout:
            subprocess.run([sys.executable, str(ROOT / ".claude" / "kit" / "agents_sync.py")], capture_output=True)
            fixed.append("applied .agents/team.md to agent files")
        else:
            problems.append("agent files differ from .agents/team.md: " + sync.stdout.strip().splitlines()[0])

    # every `just <recipe>` the agents are told to run must exist
    miss = missing_commands()
    if miss:
        problems.append("commands named in agent files/skills but missing from the justfile: " + "; ".join(
            f"just {n} ({', '.join(sorted(fs)[:2])}{'...' if len(fs) > 2 else ''})" for n, fs in sorted(miss.items())))

    # envelope reviews need the `claude` executable; without it every small PR silently falls back to reviewer agents
    try:
        eng = kit_engine()
        if eng.team_setting("envelope_reviews", "yes").lower() == "yes" and not eng.find_claude():
            if os.environ.get("CLAUDECODE") or os.environ.get("CLAUDE_CODE_EXECPATH"):
                problems.append("envelope reviews are on but the `claude` executable was not found; set envelope_command in "
                                ".agents/team.md to its full path (or envelope_reviews = no)")
            else:  # a terminal run (installer, `just doctor`): Claude Code finds itself once a session starts
                notes.append("envelope reviews: the `claude` command isn't on this terminal's PATH (normal with the desktop "
                             "app). The first Claude Code session in this repo finds and remembers it; ask the manager to run "
                             "`just envelope-check` to confirm. Meanwhile small PRs go to one combined-reviewer agent")
    except Exception as e:  # noqa: BLE001
        notes.append(f"could not load the kit engine for the envelope check: {e}")

    # .env presence (never read)
    env, example = ROOT / ".env", ROOT / ".env.example"
    if not env.exists():
        if FIX and example.exists():
            shutil.copyfile(example, env)
            fixed.append("created .env from .env.example - fill in the values yourself")
        else:
            notes.append(".env not found - copy .env.example to .env and fill it (agents never read it)")

    # git repo / gh auth
    if not (ROOT / ".git").exists():
        problems.append("not a git repository (run: git init -b main)")
    if shutil.which("gh") and subprocess.run(["gh", "auth", "status"], capture_output=True).returncode != 0:
        notes.append("gh is not authenticated (run: gh auth login) - agents will keep PRs as local branches")

    # kit not committed: worktree and cloud sessions start from the last commit and won't see it
    if (ROOT / ".git").exists():
        tracked = subprocess.run(["git", "ls-files", "--", ".claude/settings.json", ".claude/agents"], cwd=ROOT,
                                 capture_output=True, text=True).stdout.strip()
        if not tracked:
            notes.append("kit files are not committed yet - sessions in a worktree or the cloud won't see the manager; "
                         "commit them on a branch (git switch -c chore/agent-kit && git add -A && git commit -m \"chore: add agent kit\")")

    # agent notebooks: read in full (first 200 lines / 25 KB) on every start of that agent
    for mf in sorted((ROOT / ".claude" / "agent-memory").glob("*/MEMORY.md")):
        n = len(mf.read_text(errors="replace").splitlines())
        if n > 40:
            notes.append(f"{mf.parent.name}'s memory notebook is {n} lines (limit 40); it is read on every start of that agent - "
                         f"ask the manager to trim it, or set memory to none for {mf.parent.name} in team.md")

    # instruction files every agent reads on every call: keep them small
    for name, limit in (("CLAUDE.md", 12_000), ("AGENTS.md", 12_000)):
        f = ROOT / name
        if f.exists() and f.stat().st_size > limit:
            notes.append(f"{name} is {f.stat().st_size // 1000} KB; every agent re-reads it on every call. Keep it under "
                         f"{limit // 1000} KB: move history and long how-tos to docs/ and link them (ask the manager to \"slim {name}\")")
    profile = ROOT / ".agents" / "project.md"
    if profile.exists() and "<!--" in profile.read_text()[:400] and any((ROOT / n).exists() for n in ("PROJECT.md", "ARCHITECTURE.md", "docs/architecture.md")):
        notes.append("the project already has its own docs but .agents/project.md is still the template - ask the manager to "
                     "\"fill in the project profile\" (it writes a short digest that points at your docs)")

    # feature records: feature work in history but no records yet -> suggest a backfill
    if (ROOT / ".git").exists():
        feats = [p for p in (ROOT / "docs" / "features").glob("F*.md")] if (ROOT / "docs" / "features").is_dir() else []
        feat_commits = subprocess.run(["git", "log", "--oneline", "-E", "--grep=^feat(\\(|:|!)", "-n", "50"], cwd=ROOT,
                                      capture_output=True, text=True).stdout.split("\n")
        n = len([l for l in feat_commits if l.strip()])
        if n and not feats:
            notes.append(f"{n}+ feature commits but no feature records in docs/features/ - ask the manager to \"backfill the feature records\"")

    # monthly: the agents' memory indexes still say what is true (owner, 2026-12-06: stale notes about fixed kit bugs)
    mark = ROOT / ".agents" / "memory-checked"
    if "--memory-checked" in sys.argv:
        mark.write_text(datetime.date.today().isoformat() + "\n")
    else:
        try:
            last = datetime.date.fromisoformat(mark.read_text().strip()) if mark.exists() else None
        except ValueError:
            last = None
        if (ROOT / ".claude" / "agent-memory").is_dir() and (last is None or (datetime.date.today() - last).days >= 30):
            notes.append("monthly memory check due: re-read each .claude/agent-memory/*/MEMORY.md, drop notes about "
                         "problems the kit has since fixed, then `just doctor --memory-checked`")

    if QUIET:
        if problems or missing_req:
            cmd = "just doctor" if shutil.which("just") else "python3 .claude/kit/doctor.py"
            print("Kit health: " + "; ".join(problems) + f". Run `{cmd}` for fixes.")
        backfill = [n for n in notes if any(k in n for k in ("backfill the feature records", "monthly memory check", "not committed yet", " KB; every agent", "still the template", "memory notebook"))]
        for n in backfill:
            print("Kit note: " + n + ".")
        return 1 if problems else 0

    print(f"{stack().get('title', 'Agent')} kit - doctor\n")
    for f in fixed:
        print("fixed    " + f)
    for p in problems:
        print("PROBLEM  " + p)
    for n in notes:
        print("note     " + n)
    hints = install_hint(missing_req + missing_rec)
    if hints:
        print("\nInstall missing tools:")
        for h in hints:
            print("  " + h)
    if not problems:
        print("\nAll required checks passed." + (" Recommended tools are optional." if missing_rec else ""))
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
