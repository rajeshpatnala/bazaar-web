#!/usr/bin/env python3
"""Install (or upgrade) this agent kit into a repository.

  python3 install.py /path/to/your/repo      (or ./install.sh /path/to/your/repo)

Safe by design:
- never overwrites your own files: CLAUDE.md, .gitignore and justfile are merged; settings.json is
  merged key by key; instruction files (.md) you edited are merged with the kit's new version
  (.claude/kit/kit_merge.py: your edits stay, the upgrade log's weights decide clashes, every clash you
  should decide is listed in .agents/reports/kit-merge-<time>.md; team.md kit_auto_merge = no turns it off);
  other files you already have (Dockerfile, workflows, CHANGELOG.md, ...) are kept and the kit's version
  is saved next to them as <name>.kit for you or the cicd agent to merge
- keeps your team configuration (.agents/team.md, project.md, decisions.md, board) on upgrades
- backs up any kit file it replaces into .agents/backup-<timestamp>/
- creates .env from .env.example only if .env doesn't exist (and never reads it)
"""
import datetime as dt
import filecmp
import fnmatch
import json
import re
import os
import pathlib
import shutil
import subprocess
import sys

KIT = pathlib.Path(__file__).resolve().parent
SKIP = {"install.py", "install.sh", ".git", "__pycache__", ".pytest_cache", ".mypy_cache", ".ruff_cache"}
SECRET_NAMES = ("*.key", "*.pem", "*.p8", "*.p12", "*.pfx", "*.jks", "*.keystore", "id_rsa*", "id_ecdsa*", "id_ed25519*")
MARK = "agent-kit"
TITLE = json.loads((KIT / ".agents" / "stack.json").read_text()).get("title", "Agent") if (KIT / ".agents" / "stack.json").exists() else "Agent"

KEEP_PREFIXES = (".agents/plans/", ".agents/checklists/", ".agents/reviews/", ".agents/reports/", ".agents/bugs/",
                 "docs/features/README", "docs/bugs/README")
# Kit-owned: replaced on upgrade (with backup if changed locally).
KIT_OWNED = (".claude/agents/", ".claude/skills/", ".claude/hooks/", ".claude/rules/", ".claude/kit/", "AGENT-SETTINGS.md", "AGENT-GUIDE.md",
             ".agents/templates/", "AGENT-KIT.md")
# Team state: created once, never overwritten.
KEEP_IF_EXISTS = {".agents/team.md", ".agents/stack.json", ".agents/project.md", ".agents/owner-rules.md", ".agents/decisions.md", ".agents/board.md",
                  ".agents/codemap.md", ".agents/known-pitfalls.md", ".env.example", "version.txt", ".release-please-manifest.json", "CHANGELOG.md"}

report = {"added": [], "updated": [], "merged": [], "kept": [], "side": [], "settings": [], "edited": [], "problems": []}
MANIFEST = ".claude/kit/MANIFEST.json"  # what the kit shipped last time (sha256 per file): tells your edits and deletions
BASE = ".claude/kit/base/"
# never installed from a package: an exported zip can carry one project's records, which belong to that project only
# (AUD-D-12, AUD-D-24)
RECORD_PREFIXES = (".agents/reviews/", ".agents/owner-input/", ".agents/archive/", ".agents/backup-", ".agents/.gate/",
                   ".agents/board-archive/", ".agents/hiring/", ".claude/agent-memory-local/", ".agents/codemap/")
RECORD_FILES = {".agents/budget.csv", ".agents/budget-sessions.json", ".agents/owner-questions.md", ".agents/current-task",
                ".agents/kit-upgrades-applied.json", ".claude/kit/stack.kit.json", MANIFEST, ".mcp.json",
                ".claude/settings.local.json", ".agents/decisions.md", ".agents/board.md"}
# empty starting copies a new project needs (the board, the decision log): written only when the project has none
STARTER_FILES = {".agents/board.md", ".agents/decisions.md"}
# engine and guards: put back even when deleted, because the kit's safety checks need them
ENGINE = (".claude/kit/", ".claude/hooks/")
# text files merged three ways like instruction files once the kit has their earlier version (CI workflows etc.)
MERGE_TEXT = (".github/",)
# allow rules the kit no longer ships because they let agents around a guard (AUD-C-10): removed on upgrade
RETIRED_ALLOW = {"Bash(pnpm:*)", "Bash(pnpm -s -C web:*)"}


def agent_shell() -> bool:
    """True inside a Claude Code session (an agent's shell): the installer rewrites rules, so only the owner runs it."""
    return bool(os.environ.get("CLAUDECODE"))


def file_sha(p: pathlib.Path) -> str:
    import hashlib
    return hashlib.sha256(p.read_bytes()).hexdigest()


def unsafe_dst(target: pathlib.Path, dst: pathlib.Path) -> bool:
    """A destination that is (or sits under) a link, or resolves outside the repository (AUD-D-16)."""
    t = target.resolve()
    p = dst
    while p != target and p != p.parent:
        if p.is_symlink():
            return True
        p = p.parent
    try:
        dst.resolve().relative_to(t)
    except ValueError:
        return True
    return False


def backup_once(target: pathlib.Path, backup: pathlib.Path, r: str) -> None:
    src, b = target / r, backup / r
    if src.is_file() and not b.exists():
        b.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, b)


def base_text(target: pathlib.Path, r: str):
    """The kit's version of r installed last time (kept in the repo), or the package's copy of the previous kit."""
    for f in (target / BASE / r, KIT / BASE / r):
        if f.is_file() and not f.is_symlink():
            return f.read_text(errors="replace")
    return None


def keep_base(target: pathlib.Path, r: str, text: str) -> None:
    f = target / BASE / r
    f.parent.mkdir(parents=True, exist_ok=True)
    f.write_text(text)


def kit_merge_module():
    import importlib.util
    f = KIT / ".claude" / "kit" / "kit_merge.py"
    if not f.exists():
        return None
    spec = importlib.util.spec_from_file_location("kit_merge", f)
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


def split_row(line: str) -> list:
    """Cells of one markdown table row, split only on unescaped pipes (`a \\| b` stays one cell). A copy of
    kit.py split_row: keep them identical (kit-test checks)."""
    s = line.strip()
    if not s.startswith("|"):
        return []
    cells, cur, i = [], "", 1
    while i < len(s):
        if s[i] == "\\" and i + 1 < len(s):
            cur, i = cur + s[i:i + 2], i + 2
            continue
        if s[i] == "|":
            cells.append(cur)
            cur = ""
        else:
            cur += s[i]
        i += 1
    if cur.strip():  # a row without its closing pipe
        cells.append(cur)
    return cells


def rel(p: pathlib.Path) -> str:
    return p.relative_to(KIT).as_posix()


def is_secret(path: str) -> bool:
    """A file a kit folder must never hand to a repo: environment files (only the example is allowed), keys, and
    anything under secrets/."""
    *dirs, name = path.lower().split("/")
    if name == ".envrc" or (name.startswith(".env") and name != ".env.example"):
        return True
    return "secrets" in dirs or any(fnmatch.fnmatch(name, pat) for pat in SECRET_NAMES)


def terminal_answer(prompt: str):
    """The owner's typed answer, or None when no one can type one. A real terminal answers even when stdin is a pipe
    (`./install.sh repo | tee log`, a wrapper script): the question is then asked on /dev/tty (2026-12-06; the
    prompts used to read as No there). Never inside a Claude Code session."""
    if os.environ.get("CLAUDECODE"):
        return None
    if sys.stdin.isatty():
        try:
            return input(prompt)
        except EOFError:
            return None
    if not sys.stderr.isatty() or os.environ.get("KIT_NO_TTY"):  # nobody watching (tests, CI, a captured run)
        return None
    try:
        with open("/dev/tty", "r+") as tty:
            tty.write(prompt)
            tty.flush()
            return tty.readline()
    except OSError:
        return None


def ask(question: str) -> bool:
    """Without a terminal the answer is No (AUD-D-14: fail closed)."""
    a = terminal_answer(f"{question} [Y/n] ")
    return a is not None and a.strip().lower() in ("", "y", "yes")


def confirm(question: str) -> bool:
    """Go ahead: the owner says yes in the terminal, or passed --yes (--force) outside any Claude Code session."""
    if ("--yes" in sys.argv or "--force" in sys.argv) and not agent_shell():
        return True
    return ask(question)


def owner_yes(question: str) -> bool:
    """A choice only the owner makes at the terminal (widening permissions, a downgrade, another kit): no flag
    answers it, and without a terminal it is No."""
    if agent_shell():
        return False
    a = terminal_answer(f"{question} [y/N] ")
    return a is not None and a.strip().lower() in ("y", "yes")


def merge_lines(dst: pathlib.Path, src: pathlib.Path) -> None:
    have = set(dst.read_text().splitlines())
    if f"# --- rust-{MARK} ---" in have:
        have.add(f"# --- {MARK} ---")
    new = [l for l in src.read_text().splitlines() if l and l not in have]
    if new:
        with dst.open("a") as f:
            f.write(f"\n# --- {MARK} ---\n" + "\n".join(new) + "\n")
        report["merged"].append(f"{dst.name} (+{len(new)} lines)")


KIT_GUIDE_SIGNATURE = "This repo is built by an AI team of Claude Code sub-agents"


def strip_unmarked_kit_copy(text: str) -> tuple:
    """Older installs wrote the kit guide without markers; a later upgrade then appended a second copy.
    Returns (text without that unmarked kit copy, removed part)."""
    if not text.startswith("# Agent guide") or KIT_GUIDE_SIGNATURE not in text[:400]:
        return text, ""
    cut = text.find(f"<!-- {MARK}:start -->")
    if cut < 0:
        return "", text
    return text[cut:], text[:cut]


def strip_markers(text: str) -> str:
    """The kit guide without marker lines of its own, so wrapping it always leaves exactly one pair."""
    return re.sub(rf"(?m)^[ \t]*<!-- (?:rust-)?{MARK}:(?:start|end) -->[ \t]*(?:\n|\Z)", "", text).strip()


def kit_block_span(text: str, start: str, end: str):
    """(from, to) of the kit section: the first start marker to the end marker that closes it. Markers stacked by
    earlier upgrades (nested pairs, spare end markers right after) belong to it. Only a marker alone on its line
    counts: one quoted inside a line is the owner's text. None when there is no section."""
    alone = lambda mark: rf"^[ \t]*{re.escape(mark)}[ \t]*$"
    marks = list(re.finditer(f"(?m){alone(start)}|{alone(end)}", text))
    while marks and marks[0].group(0).strip() != start:
        marks.pop(0)
    ends = [m for m in marks if m.group(0).strip() == end]
    if not ends:
        return None
    close, depth = ends[0], 0  # more starts than ends: the first end closes the section
    for m in marks:
        depth += 1 if m.group(0).strip() == start else -1
        if depth == 0:
            close = m
            break
    spare = re.compile(rf"(?m)(?:\s*\n[ \t]*{re.escape(end)}[ \t]*$)*")
    return marks[0].start(), spare.match(text, close.end()).end()


def merge_claude_md(dst: pathlib.Path, src: pathlib.Path, backup: pathlib.Path = None) -> None:
    text, kit = dst.read_text(), src.read_text()
    text = text.replace("<!-- rust-agent-kit:start -->", f"<!-- {MARK}:start -->").replace("<!-- rust-agent-kit:end -->", f"<!-- {MARK}:end -->")
    start, end = f"<!-- {MARK}:start -->", f"<!-- {MARK}:end -->"
    block = f"{start}\n{strip_markers(kit)}\n{end}\n"
    original = text
    text, removed = strip_unmarked_kit_copy(text)
    if removed and backup is not None:
        b = backup / "CLAUDE.md"
        b.parent.mkdir(parents=True, exist_ok=True)
        b.write_text(original)
        report["side"].append(f"CLAUDE.md: removed an old copy of the kit guide that had no markers (it was duplicated). "
                              f"If you had added your own notes inside it, copy them back from {b.relative_to(dst.parent)} - "
                              f"outside the <!-- {MARK} --> markers they survive future upgrades")
    span = kit_block_span(text, start, end)
    target = dst.parent
    old_base = base_text(target, "CLAUDE.md")
    if span and old_base is not None and backup is not None:  # AUD-D-8: your edits inside the kit section are merged
        mine_block = strip_markers(text[span[0]:span[1]])
        base_block, kit_block = strip_markers(old_base), strip_markers(kit)
        if mine_block not in (base_block, kit_block):
            km = kit_merge_module()
            merged, raw, conf = km.three_way(mine_block + "\n", base_block + "\n", kit_block + "\n")
            if conf:
                side = dst.with_name("CLAUDE.md.kit")
                side.write_text(kit)
                report["side"].append("CLAUDE.md: you and the kit both changed the same lines inside the kit section; "
                                      "yours were kept and the kit's version is in CLAUDE.md.kit (ask the manager to merge)")
                return
            block = f"{start}\n{merged.strip()}\n{end}\n"
            report["merged"].append("CLAUDE.md (your edits inside the kit section kept)")
    if span:
        new = text[:span[0]] + block + text[span[1]:].lstrip("\n")
    elif not text.strip():
        new = block
    else:
        new = text.rstrip() + "\n\n" + block
    text = original
    if new != text:
        if backup is not None:
            backup_once(dst.parent, backup, "CLAUDE.md")
        dst.write_text(new)
        report["merged"].append("CLAUDE.md (kit section)")


def merge_justfile(target: pathlib.Path, src: pathlib.Path, backup: pathlib.Path = None) -> None:
    jf, aj = target / "justfile", target / "agents.just"
    text, kit = jf.read_text(), src.read_text()
    backup = backup or target / ".agents" / f"backup-{dt.datetime.now():%Y%m%d-%H%M%S}"
    if "import 'agents.just'" in text:  # merged before: only refresh the kit recipes
        if not aj.exists() or not filecmp.cmp(src, aj, shallow=False):
            backup_once(target, backup, "agents.just")
            shutil.copyfile(src, aj)
            report["updated"].append("agents.just")
        return
    if text.startswith("# Task runner used by humans and agents"):  # the kit's own justfile, maybe with your edits
        base = base_text(target, "justfile")
        backup_once(target, backup, "justfile")
        if base is not None and text != base:
            km = kit_merge_module()
            merged, raw, conf = km.three_way(text, base, kit)
            if conf:
                jf.with_name("justfile.kit").write_text(kit)
                report["side"].append("justfile: you and the kit changed the same recipes; yours were kept, the kit's "
                                      "version is in justfile.kit (missing kit recipes are listed below)")
                return
            jf.write_text(merged)
            report["merged"].append("justfile (your recipe edits kept)")
            return
        if base is None and text != kit:
            mine_only = sorted(just_recipes_in(text) - just_recipes_in(kit))
            report["side"].append("justfile replaced by the kit's (no earlier kit copy to merge with); your old one is in "
                                  f"{backup.name}/justfile" + (f"; recipes only you had: {', '.join(mine_only)}" if mine_only else ""))
        shutil.copyfile(src, jf)
        report["updated"].append("justfile")
        return
    backup_once(target, backup, "agents.just")
    shutil.copyfile(src, aj)
    jf.write_text(f"# {MARK}: agent recipes\nimport 'agents.just'\n\n" + text)
    report["merged"].append("justfile (imports agents.just; rename any duplicate recipe names in yours)")


def merge_settings(dst: pathlib.Path, src: pathlib.Path, backup: pathlib.Path) -> None:
    """Key by key, against the kit's settings from last time (AUD-D-10): what tightens (deny and ask rules, guard hooks,
    rules the kit retired) goes in by itself; what widens (allow rules, env values, new top-level keys) needs the
    owner's yes at the terminal, and without it is left out and listed. Rules you removed are not put back."""
    before = dst.read_text()
    mine, kit = json.loads(before), json.loads(src.read_text())
    target = dst.parent.parent
    try:
        base = json.loads(base_text(target, ".claude/settings.json") or "null")
    except ValueError:
        base = None
    base = base if isinstance(base, dict) else {}
    widened, refused = [], []
    rec = json.loads(src.read_text())  # the base for next time: without what the owner didn't accept, so it is asked again
    if mine.get("agent") and mine["agent"] != "manager":
        report["side"].append(f".claude/settings.json: your \"agent\" was {mine['agent']!r}, now \"manager\"")
    mine["agent"] = "manager"
    env = mine.setdefault("env", {})
    env_new = {k: v for k, v in kit.get("env", {}).items()
               if env.get(k) != v and not (k in base.get("env", {}) and k not in env)}  # one you removed stays removed
    if env_new:
        names = ", ".join(sorted(env_new))  # names only, never values
        if owner_yes(f"The kit sets these environment values for Claude Code: {names}. Apply them?"):
            env.update(env_new)
            widened.append(f"env keys set: {names}")
        else:
            refused.append(f"env keys not changed (no yes at the terminal): {names}")
            for k in env_new:
                rec.get("env", {}).pop(k, None)
    # a kit rule for a top-level folder (`Read(./data/**)`) is written for this repository's own folder by absolute path:
    # the relative form also matched every code folder named data (web/src/demo/data was unreadable; 2026-12-06)
    pin = lambda r: re.sub(r"^(\w+)\(\./([^*()]+)/\*\*\)$", lambda m: f"{m.group(1)}(/{(target.resolve() / m.group(2)).as_posix()}/**)", r)
    kit.setdefault("permissions", {})["deny"] = [pin(r) for r in kit.get("permissions", {}).get("deny", [])]
    perms = mine.setdefault("permissions", {})
    if perms.get("deny"):
        pinned = {pin(r) for r in perms["deny"] if pin(r) != r}
        perms["deny"] = [r for r in perms["deny"] if pin(r) == r] + [r for r in sorted(pinned) if r not in perms["deny"]]
    base_perms = base.get("permissions", {})
    for key in ("allow", "deny", "ask"):  # "ask" = the owner approves (promote, settings, rule files, kit scripts)
        cur = perms.setdefault(key, [])
        kit_rules = kit.get("permissions", {}).get(key, [])
        new = [r for r in kit_rules if r not in cur and not (key == "allow" and r in base_perms.get(key, []))]
        if key == "allow":
            gone = [r for r in cur if r in RETIRED_ALLOW or (r in base_perms.get("allow", []) and r not in kit_rules)]
            if gone:  # the kit stopped allowing these: tightening, applied by itself
                perms[key] = cur = [r for r in cur if r not in gone]
                report["merged"].append(".claude/settings.json: allow rules the kit retired were removed: " + ", ".join(gone))
            if new and not owner_yes("The kit allows these new commands without asking: " + ", ".join(new) + ". Add them?"):
                refused.append("allow rules not added (no yes at the terminal): " + ", ".join(new))
                rec["permissions"]["allow"] = [r for r in rec["permissions"]["allow"] if r not in new]
                new = []
            widened += [f"allow rule added: {r}" for r in new]
        cur += new
    hooks = mine.setdefault("hooks", {})
    cmds = lambda d: {h.get("command") for es in (d.get("hooks") or {}).values() for e in es for h in e.get("hooks", [])}
    retired = (cmds(base) - cmds(kit)) if base else set()
    if retired:  # a kit hook the kit replaced (e.g. now wrapped so it blocks when it can't run): the old one goes
        for event, entries in hooks.items():
            for e in entries:
                e["hooks"] = [h for h in e.get("hooks", []) if h.get("command") not in retired]
            hooks[event] = [e for e in entries if e.get("hooks")]
        report["merged"].append(f".claude/settings.json: {len(retired)} old kit hook command(s) replaced by the new ones")
    for event, entries in kit.get("hooks", {}).items():
        cur = hooks.setdefault(event, [])
        existing = {h.get("command") for entry in cur for h in entry.get("hooks", [])}
        for e in entries:
            if e.get("matcher"):  # a kit hook you have whose matcher the kit widened (e.g. the gate now also runs for tester)
                kit_alts = e["matcher"].split("|")
                for entry in cur:
                    if entry.get("matcher") and entry["matcher"] != e["matcher"] and any(
                            h.get("command") in {k.get("command") for k in e.get("hooks", [])} for h in entry.get("hooks", [])):
                        alts = entry["matcher"].split("|")
                        wider = alts + [a for a in kit_alts if a not in alts]
                        if wider != alts:
                            entry["matcher"] = "|".join(wider)
                            widened.append(f"guard hook now also watches: {event}: {entry['matcher']}")
            missing = [h for h in e.get("hooks", []) if h.get("command") not in existing]
            if missing:
                cur.append({**e, "hooks": missing})
                existing.update(h.get("command") for h in missing)
                widened += [f"hook added: {event}: {h.get('command')}" for h in missing]
    new_keys = [k for k in kit if k not in mine and k not in base]
    if new_keys and not owner_yes("The kit adds these Claude Code settings: " + ", ".join(new_keys) + ". Add them?"):
        refused.append("settings not added (no yes at the terminal): " + ", ".join(new_keys))
        for k in new_keys:
            rec.pop(k, None)
        new_keys = []
    for k in new_keys:
        mine[k] = kit[k]
        widened.append(f"top-level key added: {k}")
    out = json.dumps(mine, indent=2) + "\n"
    if out != before:
        b = backup / ".claude" / "settings.json"
        b.parent.mkdir(parents=True, exist_ok=True)
        b.write_text(before)
        dst.write_text(out)
        report["merged"].append(f".claude/settings.json (your old file: {backup.name}/.claude/settings.json)")
    report["settings"] += widened + refused
    keep_base(target, ".claude/settings.json", json.dumps(rec, indent=2) + "\n")


LEGACY_SCRIPTS = ["scripts/gate.sh", "scripts/test-check.sh", "scripts/codemap.sh", "scripts/budget.py",
                  "scripts/agents_sync.py", "scripts/new_agent.py", "scripts/doctor.py"]


CAP_DEFAULTS = {"manager": "-", "tech-lead": "400,000", "architect": "300,000", "tester": "600,000", "code-reviewer": "150,000",
                "security-reviewer": "150,000", "cicd": "600,000", "build-runner": "100,000"}


def add_missing_setting_rows(t: str, kit_text: str) -> str:
    """For every `| setting | value |` / `| checkpoint | required |` table in the kit's team.md, add rows the user's
    team.md lacks (new settings), at the end of the same table. Existing rows and values are never changed."""
    def tables(text):
        out = {}
        for m in re.finditer(r"^(## [^\n]+)\n(.*?)(?=^## |\Z)", text, re.S | re.M):
            rows = re.findall(r"^\|\s*([^|]+?)\s*\|\s*([^|]*?)\s*\|\s*$", m.group(2), re.M)
            out[m.group(1).split("(")[0].strip()] = [(k, v) for k, v in rows if k not in ("setting", "checkpoint") and not set(k) <= set("-: ")]
        return out
    mine, kit = tables(t), tables(kit_text)
    for heading, rows in kit.items():
        if heading not in mine:
            continue
        have = {k for k, _ in mine[heading]}
        missing = [(k, v) for k, v in rows if k not in have]
        if not missing:
            continue
        m = re.search(rf"^{re.escape(heading)}[^\n]*\n(.*?)(?=^## |\Z)", t, re.S | re.M)
        last = list(re.finditer(r"^\|[^\n]*\|[ \t]*$\n?", m.group(0), re.M))  # [ \t], not \s: never swallow the blank line
        if not last:
            continue
        cut = m.start() + last[-1].end()
        add = "".join(f"| {k} | {v} |\n" for k, v in missing)
        t = t[:cut] + ("" if t[cut - 1] == "\n" else "\n") + add + t[cut:]
    return t


def reviewers_without_memory(t: str) -> str:
    """Reviewers now start without CLAUDE.md or memory (smaller cold start). Switch rows still at the old default
    `project` to `none` for agents whose new kit file has omitClaudeMd; any other value the user chose is kept."""
    for f in sorted((KIT / ".claude" / "agents").glob("*.md")):
        if "\nomitClaudeMd: true" not in f.read_text():
            continue
        t = re.sub(rf"^(\|\s*{re.escape(f.stem)}\s*\|[^|\n]*\|[^|\n]*\|\s*)project(\s*\|)", r"\1none\2", t, count=1, flags=re.M)
    return t


DOC_START = re.compile(r"^(- )?`([a-z_]+)`:")


def setting_docs(text: str) -> dict:
    """{setting: (start, end, paragraph)} for the kit's description paragraphs ('`name`: ...' or '- `name`: ...')."""
    lines, out, i = text.split("\n"), {}, 0
    pos = [0]
    for l in lines:
        pos.append(pos[-1] + len(l) + 1)
    while i < len(lines):
        m = DOC_START.match(lines[i])
        if not m:
            i += 1
            continue
        j = i + 1
        while j < len(lines) and lines[j].strip() and not DOC_START.match(lines[j]) \
                and not lines[j].startswith(("|", "#")) and (not m.group(1) or lines[j].startswith("  ")):
            j += 1
        out.setdefault(m.group(2), (pos[i], pos[j], "\n".join(lines[i:j])))
        i = j
    return out


def refresh_setting_docs(t: str, kit_text: str) -> tuple:
    """Replace the kit's own description of each setting with the current kit's wording (rows and values are never
    touched). Only paragraphs that start with the setting's name are replaced, so your own notes stay."""
    kit_docs, refreshed = setting_docs(kit_text), []
    for name, (_, _, new) in kit_docs.items():
        mine = setting_docs(t).get(name)
        if mine and mine[2].strip() != new.strip():
            t = t[:mine[0]] + new + "\n" + t[mine[1]:]
            refreshed.append(name)
    return t, refreshed


def add_missing_agent_rows(t: str, kit_text: str, target: pathlib.Path) -> str:
    """Agents new in this kit version (e.g. prototyper) get their rows in each agent table with the same columns."""
    def agent_tables(text):
        out = []
        for m in re.finditer(r"^(\| agent \|[^\n]*\|)\n(\|[-| ]+\|)\n((?:\|[^\n]*\|\n?)*)", text, re.M):
            rows = {split_row(r)[0].strip(): r for r in m.group(3).splitlines() if r.strip()}
            out.append((m.group(1).strip(), m, rows))
        return out
    kit_tables = {h: rows for h, _, rows in agent_tables(kit_text)}
    for header, m, rows in reversed(agent_tables(t)):
        new = [r for name, r in kit_tables.get(header, {}).items()
               if name not in rows and (KIT / ".claude" / "agents" / f"{name}.md").exists()]
        if new:
            end = m.end(3)
            add = ("" if t[end - 1:end] == "\n" else "\n") + "\n".join(new) + "\n"
            t = t[:end] + add + t[end:]
    return t


def upgrade_agent_tables(t: str, kit_text: str) -> str:
    """Add max_tokens_per_run, the advanced agent table and the Session section to an older team.md."""
    lines = t.splitlines()
    agents, i = [], 0
    while i < len(lines):
        cells = [c.strip() for c in split_row(lines[i])]
        if cells and cells[0].lower() == "agent" and "max_tokens_per_run" not in [c.lower() for c in cells] and "model" in [c.lower() for c in cells]:
            lines[i] = lines[i].rstrip().rstrip("|").rstrip() + " | max_tokens_per_run |"
            lines[i + 1] = lines[i + 1].rstrip().rstrip("|") + "|---|"
            j = i + 2
            while j < len(lines) and lines[j].strip().startswith("|"):
                name = (split_row(lines[j]) or [""])[0].strip()
                agents.append(name)
                cap = CAP_DEFAULTS.get(name, "400,000" if name.startswith("dev-") else "200,000")
                lines[j] = lines[j].rstrip().rstrip("|").rstrip() + f" | {cap} |"
                j += 1
            i = j
            continue
        i += 1
    t = "\n".join(lines) + "\n"
    if "## Agents - advanced" not in t and kit_text and "## Agents - advanced" in kit_text:
        if not agents:
            in_table = False
            for l in t.splitlines():
                s = l.strip()
                if s.lower().startswith("| agent"):
                    in_table = True
                    continue
                if in_table and s.startswith("|---"):
                    continue
                if in_table and s.startswith("|"):
                    agents.append(split_row(s)[0].strip())
                elif in_table:
                    break
        sec = kit_text[kit_text.index("## Agents - advanced"):]
        sec = sec[:sec.find("\n## ", 4) + 1]
        head = [l for l in sec.splitlines() if l.startswith("| agent") or l.startswith("|---")]
        notes = [l for l in sec.splitlines() if l.startswith("- ") or l.startswith("  ")]
        rows = [f"| {a} | - | - | {'none' if a == 'build-runner' else 'project'} | - |" for a in agents]
        block = "## Agents - advanced\n\n" + "\n".join(head + rows) + "\n\n" + "\n".join(notes) + "\n\n"
        anchor = next((h for h in ("## Session", "## Parallelism", "## Review policy", "## Budget") if h in t), None)
        t = t.replace(anchor, block + anchor, 1) if anchor else t + "\n" + block
    if "## Session" not in t and kit_text and "## Session" in kit_text:
        sec = kit_text[kit_text.index("## Session"):]
        nxt = sec.find("\n## ", 4)
        sec = sec[:nxt + 1] if nxt > 0 else sec
        anchor = next((h for h in ("## Parallelism", "## Review policy", "## Budget") if h in t), None)
        t = t.replace(anchor, sec + "\n" + anchor, 1) if anchor else t + "\n" + sec
    return t


def _merge_value(mine, kit, base, path: str, kept: list):
    """Three-way merge of one stack.json value. base = the kit version installed last time (None if unknown).
    Unchanged by you -> the new kit value; changed by you -> yours (named in `kept`); new kit keys/items -> added."""
    if mine == kit:
        return mine
    if base is not None and mine == base and not (isinstance(mine, dict) and isinstance(kit, dict)):
        if isinstance(mine, list) and isinstance(kit, list):
            dropped = [x for x in mine if x not in kit]
            if dropped:  # AUD-D-11: a gate step, rule or route the kit no longer lists stays until you remove it
                kept.append(f"{path} (the kit dropped {len(dropped)} item(s); yours kept, remove by hand if you agree)")
                return list(kit) + [x for x in dropped if x not in kit]
        if not isinstance(kit, (dict, list)):
            kept.append(f"{path}: {json.dumps(mine)[:60]} -> {json.dumps(kit)[:60]} (kit's new value)")
        return kit
    if isinstance(mine, dict) and isinstance(kit, dict):
        out = dict(mine)
        for k, v in kit.items():
            if k not in mine:
                out[k] = v
            else:
                out[k] = _merge_value(mine[k], v, (base or {}).get(k) if isinstance(base, dict) else None, f"{path}.{k}", kept)
        gone = [k for k in mine if k not in kit and isinstance(base, dict) and k in base]
        if gone:
            kept.append(f"{path}: the kit no longer has {', '.join(gone)}; yours kept, remove by hand if you agree")
        return out
    named = lambda xs: isinstance(xs, list) and xs and all(isinstance(x, dict) and "name" in x for x in xs)
    if named(mine) and named(kit):
        bmap = {x["name"]: x for x in base} if named(base) else {}
        kmap = {x["name"]: x for x in kit}
        out = [_merge_value(x, kmap[x["name"]], bmap.get(x["name"]), f"{path}[{x['name']}]", kept) if x["name"] in kmap else x
               for x in mine]
        have = {x["name"] for x in mine}
        gone = [n for n in have if n not in kmap and n in bmap]
        if gone:
            kept.append(f"{path}: the kit no longer has {', '.join(gone)}; yours kept, remove by hand if you agree")
        out += [x for x in kit if x["name"] not in have and x["name"] not in bmap]  # new in the kit (not ones you removed)
        return out
    if isinstance(mine, list) and isinstance(kit, list) and (base is None or isinstance(base, list)):
        # any list (review globs, word lists such as human_only_words): the kit's new items come in, yours stay, and an
        # item you removed stays removed (2026-12-01: lists of lists used to keep only yours, so new guard words were lost)
        b = base or []
        out = list(mine) + [x for x in kit if x not in mine and x not in b]
        if any(x not in kit for x in mine):
            kept.append(path)
        return out
    kept.append(path)
    return mine


def merge_stack_json(target: pathlib.Path, backup: pathlib.Path) -> None:
    """.agents/stack.json carries the pack's data (gate commands, review routing, never-break rules, developer paths).
    Upgrades add what the kit gained and keep what you changed. The installed kit version is remembered in
    .claude/kit/stack.kit.json so the next upgrade can tell your edits from old kit values."""
    src, dst = KIT / ".agents" / "stack.json", target / ".agents" / "stack.json"
    base_f = target / ".claude" / "kit" / "stack.kit.json"
    if not src.exists():
        return
    kit = json.loads(src.read_text())
    if dst.exists():
        mine = json.loads(dst.read_text())
        base = json.loads(base_f.read_text()) if base_f.exists() else None
        kept = []
        merged = _merge_value(mine, kit, base, "stack", kept)
        if merged != mine:
            b = backup / ".agents" / "stack.json"
            b.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(dst, b)
            dst.write_text(json.dumps(merged, indent=2, ensure_ascii=False) + "\n")
            report["merged"].append(".agents/stack.json (new kit keys added)")
            report["side"] += [f".agents/stack.json: {k.replace('stack.', '', 1)}" for k in kept]
    base_f.parent.mkdir(parents=True, exist_ok=True)
    base_f.write_text(json.dumps(kit, indent=2, ensure_ascii=False) + "\n")


def migrate_legacy(target: pathlib.Path, backup: pathlib.Path) -> None:
    """Upgrade installs of the first Rust kit layout (scripts/ at the repo root). Value migrations (old defaults to new
    ones) run only for kits older than the versioned ones, so a value you chose again later is never flipped back
    (AUD-D-5); approval rows are never changed (AUD-D-6); team.md is backed up before any change."""
    moved = []
    values_once = not (target / ".claude" / "kit" / "KIT_VERSION.json").exists()
    if (target / ".agents" / "team.md").exists():
        backup_once(target, backup, ".agents/team.md")
    for r in LEGACY_SCRIPTS:
        f = target / r
        if f.exists():
            b = backup / r
            b.parent.mkdir(parents=True, exist_ok=True)
            shutil.move(str(f), b)
            moved.append(r)
    sd = target / "scripts"
    if moved and sd.is_dir() and not any(sd.iterdir()):
        sd.rmdir()
    st = target / ".claude" / "settings.json"
    if st.exists():
        s = json.loads(st.read_text())
        changed = False
        for event, entries in s.get("hooks", {}).items():
            for e in entries:
                keep = [h for h in e.get("hooks", []) if not any(x in h.get("command", "") for x in ("/scripts/codemap.sh", "/scripts/doctor.py", "/scripts/gate.sh"))]
                if len(keep) != len(e.get("hooks", [])):
                    e["hooks"], changed = keep, True
            s["hooks"][event] = [e for e in entries if e.get("hooks")]
        if changed:
            backup_once(target, backup, ".claude/settings.json")  # before the first change, not after it
            st.write_text(json.dumps(s, indent=2) + "\n")
            moved.append(".claude/settings.json (old hook commands)")
    team = target / ".agents" / "team.md"
    if team.exists() and "## Branches" not in team.read_text():
        t = team.read_text()
        section = """## Branches

Feature PRs target the integration branch; the tech lead merges them there once `just merge-check <pr>`
passes. The release branch only moves through `just promote <pr>`, which Claude Code asks you to approve.

| setting | value |
|---|---|
| integration_branch | develop |
| release_branch | main |
| require_ci_checks | yes |

"""
        t = t.replace("## Approvals", section + "## Approvals", 1) if "## Approvals" in t else t + "\n" + section
        team.write_text(t)
        moved.append(".agents/team.md (added Branches section)")
    if team.exists() and values_once:
        t = team.read_text()
        before = t
        # manager: summarise at 160k and keep its cache for an hour (only when still at the old defaults)
        t = re.sub(r"^\|\s*manager\s*\|\s*-\s*\|\s*-\s*\|", "| manager | 160,000 | 1h |", t, flags=re.M)
        # reviewers are no longer kept warm across PRs (measured: ~150k per reused review vs ~80k fresh)
        m = re.search(r"^(\|\s*reuse_roles\s*\|\s*)([^|]*?)(\s*\|)$", t, re.M)
        if m:
            reviewers = {"code-reviewer", "security-reviewer", "combined-reviewer"}
            try:
                st = json.loads((target / ".agents" / "stack.json").read_text())
                reviewers |= {ea["name"] for ea in st.get("extra_agents", []) if ea.get("kind") == "reviewer"}
            except (OSError, ValueError):
                pass
            have = [x.strip() for x in m.group(2).split(",") if x.strip()]
            keep = [x for x in have if x not in reviewers]
            if keep != have:
                t = t[:m.start()] + m.group(1) + (", ".join(keep) or "-") + m.group(3) + t[m.end():]
        t = re.sub(r"^\|\s*reuse_max_context\s*\|\s*100,000\s*\|", "| reuse_max_context | 120,000 |", t, flags=re.M)
        t = re.sub(r"^\|\s*envelope_max_lines\s*\|\s*150\s*\|", "| envelope_max_lines | 400 |", t, flags=re.M)
        # the old tester default ran a tester on every PR; the new default runs the full pass once per feature
        t = re.sub(r"^\|\s*tester_review\s*\|\s*behaviour-change\s*\|", "| tester_review | feature |", t, flags=re.M)
        # old default turn limits -> new leaner defaults (only rows still at the old default)
        for name, old_n, new_n in [("tech-lead", 60, 40), ("architect", 40, 30), ("tester", 60, 40), ("code-reviewer", 40, 15),
                                   ("security-reviewer", 40, 15), ("cicd", 60, 40), ("build-runner", 15, 10)]:
            t = re.sub(rf"^(\|\s*{name}\s*\|[^|]*\|[^|]*\|)\s*{old_n}\s*\|", rf"\g<1> {new_n} |", t, flags=re.M)
        if (KIT / ".agents" / "team.md").exists():
            t = reviewers_without_memory(t)
        old_rows = dict(re.findall(r"^\|\s*([^|\n]+?)\s*\|\s*([^|\n]*?)\s*\|", before, re.M))
        for k, v in re.findall(r"^\|\s*([^|\n]+?)\s*\|\s*([^|\n]*?)\s*\|", t, re.M):
            if k in old_rows and old_rows[k] != v:
                moved.append(f".agents/team.md: {k} {old_rows[k]} -> {v} (old kit default; once)")
        if t != before:
            team.write_text(t)
    if team.exists():
        t = team.read_text()
        before = t
        kit_team = KIT / ".agents" / "team.md"
        if kit_team.exists():
            kt = kit_team.read_text()
            for heading, anchor in (("## Review policy", "## Budget"), ("## Context (token use)", "## Budget"),
                                    ("## Safety locks", "## Approvals")):  # new sections of the kit's team.md
                if not re.search(rf"^{re.escape(heading)}", t, re.M) and re.search(rf"^{re.escape(heading)}", kt, re.M):
                    sec = kt[re.search(rf"^{re.escape(heading)}", kt, re.M).start():]
                    nxt = sec.find("\n## ", 4)
                    sec = sec[:nxt + 1] if nxt > 0 else sec
                    at = next((m.start() for a in (anchor, "## Budget") for m in [re.search(rf"^{re.escape(a)}\b", t, re.M)] if m),
                              None)
                    t = t[:at] + sec.rstrip("\n") + "\n\n" + t[at:] if at is not None else t.rstrip("\n") + "\n\n" + sec
        if kit_team.exists():
            t = add_missing_setting_rows(t, kit_team.read_text())
            t, refreshed = refresh_setting_docs(t, kit_team.read_text())
            if refreshed:
                moved.append(f".agents/team.md (descriptions refreshed: {', '.join(refreshed[:8])})")
        t = upgrade_agent_tables(t, kit_team.read_text() if kit_team.exists() else "")
        if kit_team.exists():
            t = add_missing_agent_rows(t, kit_team.read_text(), target)
        if t != before:
            team.write_text(t)
            moved.append(".agents/team.md (new settings added; your values kept)")
    board = target / ".agents" / "board.md"
    if board.exists() and "## Owner actions" not in board.read_text():
        b = board.read_text()
        sections = ("## Resume\n\n<!-- Where things stand and the next step (<= 5 lines); `just milestone \"...\"` rewrites it. -->\n\n"
                    "## Owner actions\n\n<!-- Things only the owner can do. One line each: - [ ] <what> (<where>) - since <date> -->\n\n"
                    "## Tasks\n\n")
        i = b.find("\n| id |")
        board.write_text(b[:i + 1] + sections + b[i + 1:] if i >= 0 else b + "\n" + sections)
        moved.append(".agents/board.md (added Resume and Owner actions sections; your rows kept)")
    if moved:
        report["updated"] += [f"migrated {m}" for m in moved]

def kit_identity(path: pathlib.Path) -> dict:
    """{id, title, built} of a kit folder or of the kit installed in a repo (older installs: from stack files)."""
    for f in (path / ".claude" / "kit" / "KIT_VERSION.json",):
        try:
            return json.loads(f.read_text())
        except (OSError, ValueError):
            pass
    for f in (path / ".claude" / "kit" / "stack.kit.json", path / ".agents" / "stack.json"):
        try:
            d = json.loads(f.read_text())
            return {"id": d.get("id", ""), "title": d.get("title", ""), "built": ""}
        except (OSError, ValueError):
            pass
    return {}


def ask_no(question: str) -> bool:
    """A question whose safe answer is No; without a terminal it is No unless --force was given."""
    if "--force" in sys.argv:
        return True
    a = terminal_answer(f"{question} [y/N] ")
    return a is not None and a.strip().lower() in ("y", "yes")


def check_kit_match(target: pathlib.Path, upgrading: bool) -> None:
    """Refuse another kit, an older kit, or a package that can't say what it is (AUD-D-13). Only the owner's yes at
    the terminal overrides; --force no longer does."""
    new, have = kit_identity(KIT), kit_identity(target)
    if (upgrading or have.get("id")) and (not new.get("id") or not isinstance(new.get("version"), int)):
        sys.exit("STOP: this kit package has no valid identity (.claude/kit/KIT_VERSION.json with id and version), so it "
                 "can't be checked against the kit you have. Nothing changed. Use a kit zip built by the kit itself.")
    if not have.get("id"):
        return
    if have["id"] != new["id"]:
        print(f"STOP: this repository uses the '{have.get('title') or have['id']}' kit, and you are installing the "
              f"'{new.get('title') or new['id']}' kit from {KIT}.")
        print("Installing a different kit replaces its agents, skills and recipes. Usually this is the wrong folder.")
        if not owner_yes("Install the different kit anyway?"):
            sys.exit("Nothing changed. Run the installer from the right kit folder.")
    elif new["version"] < int(have.get("version") or 0):
        print(f"STOP: the kit you are installing (version {new['version']}) is OLDER than the one installed "
              f"({have['version']}). It would take out newer guards.")
        if not owner_yes("Install the older kit anyway?"):
            sys.exit("Nothing changed. Unzip the newest kit and run its installer.")


def just_recipes_in(text: str) -> set:
    return {m.group(1) for m in re.finditer(r"^@?([A-Za-z_][A-Za-z0-9_-]*)(?:\s[^:\n]*)?:(?!=)", text, re.M)
            if m.group(1) not in ("set", "export", "import", "mod", "alias")}


def check_recipes(target: pathlib.Path) -> list:
    kit_r = just_recipes_in((KIT / "justfile").read_text()) if (KIT / "justfile").exists() else set()
    have = ""
    for f in (target / "justfile", target / "agents.just"):
        if f.exists():
            have += f.read_text()
    return sorted(kit_r - just_recipes_in(have))


def main() -> int:
    if KIT.name == "installer" and KIT.parent.name == "kit":
        sys.exit("This is the copy kept for `just export-kit`; run install.py from a kit folder or an exported kit zip.")
    target = pathlib.Path(next((a for a in sys.argv[1:] if not a.startswith("--")), ".")).expanduser().resolve()
    if target == KIT:
        sys.exit("Run this against your repository: python3 install.py /path/to/your/repo")
    if not target.exists():
        sys.exit(f"{target} does not exist")
    if agent_shell():  # AUD-D-14 / AUD-D-4: an agent never installs or upgrades the kit
        sys.exit("STOP: the installer rewrites the team's rules and guards, so only you run it, in your own terminal "
                 "(not from a Claude Code session). Nothing changed.")
    print(f"Installing the {TITLE} agent kit into {target}\n")
    upgrading = (target / ".claude" / "kit" / "kit.py").exists()  # a fresh install adds every file
    check_kit_match(target, upgrading)
    if (target / ".git").exists() and subprocess.run(["git", "rev-parse", "-q", "--verify", "HEAD"], cwd=target,
                                                     capture_output=True).returncode == 0:
        dirty = subprocess.run(["git", "status", "--porcelain", "--untracked-files=no"], cwd=target,
                               capture_output=True, text=True).stdout.strip()
        if dirty:  # a clean start means one `git checkout .` undoes the whole upgrade
            sys.exit("STOP: these files have changes that aren't committed:\n" + "\n".join(dirty.splitlines()[:10])
                     + "\nCommit or stash them first, so the upgrade can be undone in one step. Nothing changed.")
    if not confirm(f"{'Upgrade' if upgrading else 'Install'} the kit in {target}? Every file it changes is backed up "
                   "first."):
        sys.exit("Nothing changed (no yes; run it in a terminal, or pass --yes).")
    if not (target / ".git").exists():
        if ask(f"{target} is not a git repository. Initialise one?") or "--yes" in sys.argv or "--force" in sys.argv:
            subprocess.run(["git", "init", "-q", "-b", "main"], cwd=target, check=True)
            report["added"].append(".git (new repository)")
        else:
            sys.exit("The kit needs a git repository (agents use branches and worktrees).")

    backup = target / ".agents" / f"backup-{dt.datetime.now():%Y%m%d-%H%M%S}"
    try:
        shipped_before = json.loads((target / MANIFEST).read_text()) if (target / MANIFEST).exists() else {}
    except ValueError:
        shipped_before = {}
    shipped_now = {}
    km = kit_merge_module()
    if km:
        try:
            # an unreadable upgrade log or ledger stops before any file is written, the migrations included
            # (2026-12-01 review: stack.json was already changed when this said "Nothing changed")
            km.pending_entries(target, KIT)
        except km.LogError as e:
            sys.exit(f"STOP: {e}. Nothing changed.")
    migrate_legacy(target, backup)
    merge_stack_json(target, backup)
    to_merge, same_instr = [], []
    for src in sorted(KIT.rglob("*")):
        if any(part in SKIP for part in src.relative_to(KIT).parts):
            continue
        r = rel(src)
        if src.is_symlink():  # AUD-D-16: a link in the package could hand over any file on the disk
            report["side"].append(f"{r}: is a link in the kit package, not copied")
            continue
        if src.is_dir():
            continue
        if r.startswith(BASE):
            continue  # the kit's earlier versions, read by kit_merge only
        if (r in RECORD_FILES and not (r in STARTER_FILES and not (target / r).exists())) or r.startswith(RECORD_PREFIXES):
            continue  # another project's records in an exported zip: never installed (AUD-D-12)
        if is_secret(r):
            report["side"].append(f"{r}: looks like a secret file, not copied")
            continue
        dst = target / r
        if unsafe_dst(target, dst):
            report["problems"].append(f"{r}: the place it goes is a link or leads outside the repository; not written")
            continue
        shipped_now[r] = file_sha(src)
        dst.parent.mkdir(parents=True, exist_ok=True)

        if not dst.exists():
            deleted = upgrading and (r in shipped_before or (km and km.mergeable(r) and not r.startswith(KIT_OWNED) and (
                (target / BASE / r).exists() or (KIT / BASE / r).exists())))
            if deleted and not r.startswith(ENGINE):  # AUD-D-15: what you deleted stays deleted
                report["side"].append(f"{r}: you deleted it; the kit still has it, so it was not put back")
                continue
            if deleted:
                report["side"].append(f"{r}: was missing and is part of the kit's engine and guards, so it was put back")
            if r == "justfile":
                shutil.copyfile(src, dst)
            elif r == "CLAUDE.md":  # wrapped in markers so your own notes outside them survive upgrades
                dst.write_text(f"<!-- {MARK}:start -->\n{strip_markers(src.read_text())}\n<!-- {MARK}:end -->\n")
            else:
                shutil.copy2(src, dst)
            report["added"].append(r)
            if km and (km.mergeable(r) or r.startswith(MERGE_TEXT)) and not r.startswith(KEEP_PREFIXES) \
                    and r not in KEEP_IF_EXISTS:
                same_instr.append(r)  # its base for the next upgrade
            continue
        if filecmp.cmp(src, dst, shallow=False):
            if km and (km.mergeable(r) or r.startswith(MERGE_TEXT)) and not r.startswith(KEEP_PREFIXES) \
                    and r not in KEEP_IF_EXISTS:
                same_instr.append(r)
            if r in ("justfile", "CLAUDE.md", ".claude/settings.json"):
                keep_base(target, r, src.read_text())
            continue
        if r == ".gitignore":
            merge_lines(dst, src)
        elif r == "CLAUDE.md":
            merge_claude_md(dst, src, backup)
        elif r == "justfile":
            merge_justfile(target, src, backup)
        elif r == ".claude/settings.json":
            merge_settings(dst, src, backup)
        elif r == ".agents/stack.json":
            pass  # merged above (merge_stack_json)
        elif r in KEEP_IF_EXISTS or r.startswith(KEEP_PREFIXES):
            report["kept"].append(r)
        elif r.startswith(KIT_OWNED) and km and km.mergeable(r) and upgrading and base_text(target, r) is not None:
            to_merge.append(r)  # AUD-D-9: an agent or skill file you edited is merged, not replaced
        elif r.startswith(KIT_OWNED):
            b = backup / r
            b.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(dst, b)
            if r in shipped_before and file_sha(dst) != shipped_before[r]:
                report["edited"].append(r)  # you had changed the kit's file: listed in full, your copy in the backup
            shutil.copy2(src, dst)
            report["updated"].append(r)
            if km and km.mergeable(r):
                same_instr.append(r)
        elif km and km.is_state(r):
            report["kept"].append(r)  # your project's working state: never merged, no .kit copy
        elif km and km.mergeable(r):
            to_merge.append(r)  # merged below, after every kit file is in place
        elif km and r.startswith(MERGE_TEXT) and base_text(target, r) is not None:
            to_merge.append(r)  # CI and repo settings: your edits and the kit's merged three ways, clashes asked
        else:  # your own file (Dockerfile, workflows, deny.toml, ...): keep it, put ours beside it
            side = dst.with_name(dst.name + ".kit")
            shutil.copy2(src, side)
            report["side"].append(f"{r} kept; kit version saved as {side.relative_to(target)}")

    for r in ("justfile", "CLAUDE.md"):  # the kit's version becomes the base for next time, unless you still decide
        if (KIT / r).is_file() and (target / r).exists() and not (target / (r + ".kit")).exists():
            keep_base(target, r, (KIT / r).read_text())
    if (KIT / ".claude" / "settings.json").is_file() and (target / ".claude" / "settings.json").exists() \
            and not base_text(target, ".claude/settings.json"):
        keep_base(target, ".claude/settings.json", (KIT / ".claude" / "settings.json").read_text())
    (target / MANIFEST).parent.mkdir(parents=True, exist_ok=True)
    (target / MANIFEST).write_text(json.dumps(dict(sorted({**shipped_before, **shipped_now}.items())), indent=0) + "\n")

    if km:
        res = km.run_install(target, KIT, to_merge, backup)
        km.record_bases(target, KIT, same_instr)
        for r in res.get("side", []):
            side = (target / r).with_name((target / r).name + ".kit")
            shutil.copy2(KIT / r, side)
            report["side"].append(f"{r} kept; kit version saved as {side.relative_to(target)} (no earlier kit copy to merge with)")
        for key in ("merged", "taken", "_overridden_files", "questions", "optional"):
            for r in res.get(key, []):
                report["merged"].append(f"{r}: " + {"merged": "your edits and the kit's merged",
                                                    "taken": "updated (you had not changed it)",
                                                    "_overridden_files": "the kit's lines replaced yours (see the report)",
                                                    "questions": "merged; questions for you in the report",
                                                    "optional": "merged; optional suggestions in the report"}[key])
        report["merged"] += [f"owner decision: {x}" for x in res.get("owner decisions applied", [])]
        report["kept"] = [k for k in report["kept"] if k not in res.get("_touched", [])]
        report["merged"] += [f"not merged: {x}" for x in res.get("errors", [])]
        report["problems"] += [f"not merged: {x}" for x in res.get("errors", [])]
        report["side"] += [f"decision not applied (you had changed the words): {x}" for x in res.get("could not apply", [])]
        if res.get("report"):
            report["merged"].append(f"report for you and the manager: {res['report'][0]}")

    # the installer itself, kept beside the engine so `just export-kit` sends a kit someone can upgrade from
    for name in ("install.py", "install.sh"):
        src, dst = KIT / name, target / ".claude" / "kit" / "installer" / name
        if src.is_file() and not (dst.is_file() and filecmp.cmp(src, dst, shallow=False)):
            report["updated" if dst.exists() else "added"].append(f".claude/kit/installer/{name}")
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, dst)

    doctor = target / ".claude" / "kit" / "doctor.py"
    print_section("Added", report["added"], limit=12)
    print_section("Updated (backups in " + str(backup.relative_to(target)) + ")" if backup.exists() else "Updated",
                  report["updated"], limit=12)
    print_section("Merged", report["merged"])
    print_section("Kept your version", report["kept"], limit=12)
    print_section("Needs a look", report["side"])
    print_section("Check what was added to your .claude/settings.json", report["settings"], limit=1000)
    print_section("Kit files you had edited, replaced by the kit's version (yours are in the backup)", report["edited"],
                  limit=10_000)
    missing = check_recipes(target)
    if missing:
        report["problems"].append(f"missing kit recipes: {', '.join(missing)}")
    if missing:
        print("\n" + "!" * 70)
        print(f"MISSING KIT RECIPES in your justfile: {', '.join(missing[:12])}{' ...' if len(missing) > 12 else ''}")
        print("Agents will call these and fail. Your justfile was probably edited; compare it with "
              f"{KIT / 'justfile'} and add them back.")
        print("!" * 70)
    print()
    # 2026-12-01: records made before the kit checked them are trusted once, here, and never again at run time
    kit_py = target / ".claude" / "kit" / "kit.py"
    if kit_py.exists() and subprocess.run([sys.executable, str(kit_py), "trust-start"], cwd=target,
                                          env=dict(os.environ, KIT_ROOT=str(target))).returncode != 0:
        report["problems"].append("`kit.py trust-start` failed")
    if doctor.exists() and subprocess.run([sys.executable, str(doctor), "--fix"], cwd=target).returncode != 0:
        report["problems"].append("doctor reported problems (above)")
    print(f"""
Next:
  1. Fill in {target / '.env'} yourself (agents never read it).
  2. Commit the kit files on a branch (Claude Code sessions that run in a worktree or in the
     cloud only see committed files), e.g.  git switch -c chore/agent-kit && git add -A && git commit -m "chore: add agent kit"
  3. Start a NEW Claude Code session with {target} as its folder and trust the workspace.
     Check it worked: the terminal header shows @manager, or ask "who are you?" -> "the manager".
     `just agents` lists the whole team.
  4. Say: "Manager, fill in the project profile (.agents/project.md) with me"
     The manager interviews you about data stores, sources, environments and branches.
     Not the manager answering? See AGENT-KIT.md -> "If the manager doesn't answer".""")
    if any("report for you" in x for x in report["merged"]):
        print("  5. Tell the manager: \"the kit was upgraded, read the kit-merge report\". It tells you what changed and asks")
        print("     you about each place where your edit and the kit's change clash (`just kit-merge`).")
    if report["side"]:
        print("  6. Ask the manager to have the cicd agent merge the remaining *.kit files with yours.")
    if report["problems"]:  # AUD-D-14: a half-good upgrade never reports success
        print("\nFINISHED WITH PROBLEMS:")
        for x in report["problems"]:
            print(f"  - {x}")
        return 1
    return 0


def print_section(title: str, items: list, limit: int = 50) -> None:
    if not items:
        return
    print(f"{title} ({len(items)}):")
    for i in items[:limit]:
        print(f"  {i}")
    if len(items) > limit:
        print(f"  ... and {len(items) - limit} more")


if __name__ == "__main__":
    sys.exit(main())
