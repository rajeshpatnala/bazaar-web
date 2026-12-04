#!/usr/bin/env python3
"""Upgrade merging for the kit's instruction files (2026-11-30).

An upgrade used to leave every .md file you had edited alone and drop the kit's new version beside it as
<name>.md.kit, for you to merge by hand. Now the installer merges them itself:

- it compares three versions: yours, the kit's previous version (kept in .claude/kit/base/ at each install, or the
  old <name>.kit copy), and the kit's new version;
- what only the kit changed comes in; what only you changed stays. Where both changed the same lines, the upgrade
  log's weight for that file decides:
    override  - a decision you approved or a safety fix: the kit's lines replace yours, and the report shows what
                they replaced (your old lines are in the backup);
    merge     - a normal improvement (the default): your lines stay and the spot becomes a question for you;
    optional  - a suggestion: your lines stay; the report lists it for you to take or leave;
  your edits that the log doesn't touch always stay;
- your file is backed up first (.agents/backup-<time>/), and the kit's upgrade log (.claude/kit/UPGRADES.json) is
  applied once: what changed in which rule and instruction files, and decisions you made that belong in your files
  (e.g. an owner rule you asked to remove).

team.md `kit_auto_merge | no` switches it off (the old .kit copies come back).

    python3 .claude/kit/kit_merge.py list                 open questions from the last upgrade
    python3 .claude/kit/kit_merge.py take <file> <n>...   take the kit's lines for those questions (manager)
    python3 .claude/kit/kit_merge.py keep <file> <n>...   keep yours (closes the question)
    python3 .claude/kit/kit_merge.py log                  what each upgrade changed
"""
import datetime as dt
import hashlib
import json
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile

STATE = "kit-merge.json"           # in the git folder: open questions from the last upgrade
APPLIED = "kit-upgrades-applied.json"  # in the git folder: upgrade-log entries already applied (older kits)
# committed with the project, so a fresh clone or a second machine never replays an entry (AUD-D-3)
APPLIED_COMMITTED = ".agents/kit-upgrades-applied.json"
# the only files an upgrade-log action may change (AUD-D-1): rule and instruction text, never code, hooks, settings,
# secrets or git's own files
ACTION_FILES = (".agents/team.md", ".agents/owner-rules.md", "AGENT-SETTINGS.md", "CLAUDE.md")
ACTION_DIRS = (".claude/agents/", ".claude/agent-memory/", ".claude/skills/", ".agents/plans/", ".agents/reports/",
               ".agents/archive/", ".agents/handoff-")


class LogError(Exception):
    """The upgrade log can't be read: the install stops before changing anything."""


def action_target_ok(target: pathlib.Path, r: str) -> bool:
    if not r or r.startswith(("/", "~")) or ".." in pathlib.PurePosixPath(r).parts or "\\" in r:
        return False
    if not (r in ACTION_FILES or (r.startswith(ACTION_DIRS) and r.endswith(".md"))):
        return False
    f = target / r
    try:  # no link may lead the write somewhere else
        if any(p.is_symlink() for p in [f, *f.parents] if target in [p, *p.parents]):
            return False
        return target.resolve() in f.resolve().parents
    except OSError:
        return False
PERM_KEYS = re.compile(r"^(tools|disallowedTools|allowedTools|allowed-tools|hooks|permissionMode|mcpServers|model|skills)\s*:",
                       re.I)


def frontmatter_perms(text: str) -> list:
    """The lines of an agent or skill file's frontmatter that decide what it may do (tools, hooks, permission mode),
    with their indented continuation lines. An upgrade-log edit may not change them (2026-12-01 review)."""
    if not text.startswith("---"):
        return []
    end = text.find("\n---", 3)
    out, inside = [], False
    for line in text[3:end if end > 0 else len(text)].splitlines():
        if PERM_KEYS.match(line):
            inside = True
            out.append(line.rstrip())
        elif inside and line[:1] in (" ", "\t", "-") and line.strip():
            out.append(line.rstrip())
        else:
            inside = False
    return out


def widens(cur: str, new: str) -> bool:
    return frontmatter_perms(cur) != frontmatter_perms(new)


BASE_DIR = ".claude/kit/base"
LOG = ".claude/kit/UPGRADES.json"
# your project's own working state: never merged, never given a .kit copy
STATE_PATHS = (".agents/.gate/", ".agents/archive/", ".agents/board-archive/", ".agents/codemap/", ".agents/owner-input/",
               ".agents/tasks/", ".agents/backup-", ".agents/handoff", ".claude/agent-memory-local/", ".agents/scripts/")
STATE_FILES = {".agents/owner-questions.md", ".agents/budget.csv", ".agents/budget-sessions.json", ".agents/current-task",
               ".agents/preflight.json", ".agents/.usage-limits.json", ".agents/.reuse-nudged", ".agents/notes-conflicts.md"}


def is_state(r: str) -> bool:
    return r in STATE_FILES or r.startswith(STATE_PATHS) or r.endswith((".log", ".lock"))


def mergeable(r: str) -> bool:
    return r.endswith(".md") and not is_state(r)


def sha(text: str) -> str:
    return hashlib.sha256(text.encode()).hexdigest()[:16]


def git_dir(target: pathlib.Path) -> pathlib.Path:
    r = subprocess.run(["git", "rev-parse", "--path-format=absolute", "--git-common-dir"], cwd=target, capture_output=True,
                       text=True)
    p = pathlib.Path(r.stdout.strip()) if r.returncode == 0 and r.stdout.strip() else target / ".git"
    return p if p.is_dir() else target / ".git"


def switch_on(target: pathlib.Path) -> bool:
    try:
        t = (target / ".agents" / "team.md").read_text(errors="replace")
    except OSError:
        return True
    m = re.search(r"^\|\s*kit_auto_merge\s*\|\s*`?([^|`]*?)`?\s*\|", t, re.M)
    return not (m and m.group(1).strip().lower() in ("no", "off", "false", "0", "-"))


def read(p: pathlib.Path):
    try:
        b = p.read_bytes()
    except OSError:
        return None
    if b"\0" in b:
        return None
    try:
        return b.decode()
    except UnicodeDecodeError:
        return None


MARK = 31  # conflict markers this long never occur in a Markdown file (a heading underline is usually 3-10 '=')


def three_way(mine: str, base: str, kit: str) -> tuple:
    """(merged text keeping your lines on conflict, raw text with markers, [conflicts]). Compared with LF line endings;
    a file of yours with CRLF endings gets them back."""
    crlf = "\r\n" in mine
    mine, base, kit = (x.replace("\r\n", "\n") for x in (mine, base, kit))
    with tempfile.TemporaryDirectory() as d:
        paths = []
        for name, text in (("yours", mine), ("before", base), ("kit", kit)):
            p = pathlib.Path(d) / name
            p.write_bytes(text.encode())
            paths.append(str(p))
        r = subprocess.run(["git", "merge-file", "-p", f"--marker-size={MARK}", "-L", "yours", "-L", "before", "-L", "kit",
                            *paths], capture_output=True)
    if r.returncode < 0 or r.returncode > 127:
        raise RuntimeError(r.stderr.decode(errors="replace").strip() or "git merge-file failed")
    raw = r.stdout.decode()
    if crlf:
        raw = raw.replace("\n", "\r\n")
    return resolve(raw, set()), raw, conflicts_of(raw)


BLOCK = re.compile(rf"^<{{{MARK}}} yours\r?\n(.*?)^={{{MARK}}}\r?\n(.*?)^>{{{MARK}}} kit\r?\n", re.S | re.M)


def conflicts_of(raw: str) -> list:
    out = []
    for i, m in enumerate(BLOCK.finditer(raw), 1):
        before = raw[:m.start()].rstrip("\n").splitlines()[-1:] or [""]
        out.append({"n": i, "yours": m.group(1), "kit": m.group(2), "after_line": before[0][:120]})
    return out


def resolve(raw: str, take_kit: set) -> str:
    n = [0]

    def pick(m):
        n[0] += 1
        return m.group(2) if n[0] in take_kit else m.group(1)
    return BLOCK.sub(pick, raw)


WEIGHTS = {"optional": 0, "merge": 1, "override": 2}


def log_entries(kit_root: pathlib.Path) -> list:
    """The package's upgrade log. Missing = no entries; present but unreadable = stop (AUD-D-3)."""
    f = kit_root / LOG
    if not f.exists():
        return []
    try:
        e = json.loads(f.read_text())
    except (OSError, ValueError) as ex:
        raise LogError(f"{LOG} in the kit can't be read ({ex})")
    if not isinstance(e, list):
        raise LogError(f"{LOG} in the kit is not a list of entries")
    return e


def applied_ids(target: pathlib.Path) -> set:
    out = set()
    for f in (git_dir(target) / APPLIED, target / APPLIED_COMMITTED):
        if not f.exists():
            continue
        try:
            out |= set(json.loads(f.read_text()))
        except (OSError, ValueError, TypeError) as ex:
            raise LogError(f"{f} can't be read ({ex}); fix or remove it, then run the installer again")
    return out


def save_applied(target: pathlib.Path, applied: set) -> None:
    text = json.dumps(sorted(applied), indent=1) + "\n"
    for f in (target / APPLIED_COMMITTED, git_dir(target) / APPLIED):
        try:
            f.parent.mkdir(parents=True, exist_ok=True)
            f.write_text(text)
        except OSError:
            pass


def pending_entries(target: pathlib.Path, kit_root: pathlib.Path) -> list:
    applied = applied_ids(target)
    return [e for e in log_entries(kit_root) if e.get("id") and e["id"] not in applied]


def file_weight(r: str, entries: list) -> tuple:
    """(weight, why) the upgrade log gives this file's changes; 'merge' when the log doesn't name it."""
    best, why = "merge", ""
    for e in entries:
        for c in e.get("changes") or []:
            if c.get("file") == r:
                w = c.get("weight") or e.get("weight") or "merge"
                if w in WEIGHTS and (not why or WEIGHTS[w] > WEIGHTS[best]):
                    best, why = w, c.get("what") or e.get("summary", "")
    return best, why


def merge_file(target: pathlib.Path, kit_root: pathlib.Path, r: str, backup: pathlib.Path, report: dict, state: dict,
               entries: list = ()) -> str:
    """Merge one instruction file. Returns 'merged', 'taken', 'kept', 'questions' or 'side' (no earlier kit copy)."""
    dst, src = target / r, kit_root / r
    mine, kit = read(dst), read(src)
    if mine is None or kit is None:
        report.setdefault("side", []).append(r)
        return "side"
    base = None
    # the protected base kept at install, or the package's own copy of the previous kit; never a loose <name>.kit
    # beside your file, which anyone could have written (AUD-D-17)
    for cand in (target / BASE_DIR / r, kit_root / BASE_DIR / r):
        base = read(cand)
        if base is not None:
            break
    if base is None:
        report.setdefault("side", []).append(r)
        return "side"
    if mine == kit:
        result = "kept"
    elif kit == base:
        result = "kept"  # only you changed it
    else:
        if mine == base:
            merged, raw, conf = kit, kit, []
        else:
            merged, raw, conf = three_way(mine, base, kit)
        weight, why = file_weight(r, entries)
        b = backup / r
        b.parent.mkdir(parents=True, exist_ok=True)
        if not b.exists():  # an earlier step of this same upgrade already saved your original
            shutil.copy2(dst, b)
        overridden = bool(conf and weight == "override")
        if overridden:  # a decision you approved, or a safety fix: the kit's lines win
            merged = resolve(raw, {c["n"] for c in conf})
            report.setdefault("overridden", []).append(
                f"{r} ({why or 'the upgrade log marks it override'}); your old lines: "
                + " | ".join(short(c["yours"], 400) for c in conf) + f" (backup: {b.relative_to(target)})")
            conf = []
        dst.write_text(merged)
        result = "taken" if mine == base else ("overridden" if overridden else "optional" if conf and weight == "optional"
                                              else "questions" if conf else "merged")
        if conf:
            state["files"][r] = {"raw": raw, "merged_sha": sha(merged), "conflicts": conf, "backup": str(b.relative_to(target)),
                                 "weight": weight, "kit": kit}
    old = dst.with_name(dst.name + ".kit")
    if old.exists():  # the old hand-merge copy is no longer needed (backed up)
        b = backup / (r + ".kit")
        b.parent.mkdir(parents=True, exist_ok=True)
        shutil.move(str(old), b)
    if result != "overridden":  # listed with what it replaced
        report.setdefault(result, []).append(r)
    else:
        report.setdefault("_overridden_files", []).append(r)
    return result


def record_bases(target: pathlib.Path, kit_root: pathlib.Path, files: list) -> None:
    """Keep the kit's version of each instruction file, so the next upgrade can tell your edits from the kit's."""
    for r in files:
        src = kit_root / r
        if src.is_file():
            d = target / BASE_DIR / r
            d.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(src, d)


def apply_log(target: pathlib.Path, kit_root: pathlib.Path, backup: pathlib.Path, report: dict) -> None:
    """Apply the upgrade log's owner decisions once (owner-rule lines added or removed, exact words replaced).
    Fails closed (AUD-D-1..3): only rule and instruction files, exact non-empty words that occur once, one owner-rule
    line per removal, no patterns; an entry counts as applied only when every action in it went in (or became an
    open question for the owner); the list of applied entries is committed with the project."""
    entries = log_entries(kit_root)
    applied = applied_ids(target)
    rules = target / ".agents" / "owner-rules.md"

    def question(file, why, match, text, reason):
        report.setdefault("could not apply", []).append(
            f"{file}: {why}. {reason}: \"{short(match, 160)}\"; the new words would be: \"{short(text, 160)}\"")
        report.setdefault("_decisions", []).append({"file": file, "why": why, "match": match, "text": text})

    def back_up(r):
        b = backup / r
        if not b.exists():
            b.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(target / r, b)

    for e in entries:
        eid = e.get("id")
        if not eid or eid in applied:
            continue
        done = True
        for a in e.get("actions") or []:
            weight = a.get("weight") or e.get("weight") or "merge"
            why = a.get("why", eid)
            if weight != "override":  # only decisions the owner approved change the owner's own rules by themselves
                report.setdefault("suggested owner-rule changes", []).append(
                    f"{a.get('type', '').replace('owner_rule_', '')}: {a.get('match') or a.get('text', '')}"[:160])
                continue
            kind = a.get("type")
            if kind == "replace_text":
                r, match, text = a.get("file") or "", a.get("match") or "", a.get("text", "")
                if not match.strip() or not action_target_ok(target, r):
                    report.setdefault("errors", []).append(f"upgrade log {eid}: refused an action on '{r}' (only rule and "
                                                           "instruction files, with exact non-empty words)")
                    done = False
                    continue
                f = target / r
                if not f.is_file():
                    continue  # you no longer have that file: nothing to change
                cur = f.read_text(errors="replace")
                if text and text in cur and text not in match:
                    continue  # already done
                n = cur.count(match)
                if n == 0 and a.get("if_missing") == "skip":
                    continue  # a kit default this project never had (or changed): nothing to ask
                if n != 1:
                    question(r, why, match, text, "You changed (or removed) the words it replaces" if n == 0 else
                             f"The words it replaces occur {n} times, so the kit won't guess which one")
                    continue
                if widens(cur, cur.replace(match, text, 1)):
                    report.setdefault("errors", []).append(f"upgrade log {eid}: refused a change to the tools, hooks or "
                                                           f"permissions in '{r}' (those change only through the installer)")
                    done = False
                    continue
                back_up(r)
                f.write_text(cur.replace(match, text, 1))
                report.setdefault("_touched", []).append(r)
                report.setdefault("owner decisions applied", []).append(f"{r}: replaced \"{short(match, 100)}\" ({why})")
            elif kind in ("owner_rule_remove", "owner_rule_add"):
                if not rules.exists() or not action_target_ok(target, ".agents/owner-rules.md"):
                    question(".agents/owner-rules.md", why, a.get("match", ""), a.get("text", ""),
                             "Your owner-rules file is missing, so this decision has nowhere to go")
                    continue
                text = rules.read_text(errors="replace")
                if kind == "owner_rule_remove":
                    match = (a.get("match") or "").strip()
                    if len(match) < 12:  # never a blank or a fragment that hits every rule (AUD-D-2)
                        report.setdefault("errors", []).append(f"upgrade log {eid}: refused a rule removal without exact words")
                        done = False
                        continue
                    lines = text.splitlines(keepends=True)
                    gone = [i for i, l in enumerate(lines) if l.lstrip().startswith("- ") and match in l]
                    if len(gone) != 1:
                        if gone or a.get("match_re"):  # reworded or twice: the owner decides
                            question(".agents/owner-rules.md", why, match, "", "The rule it removes isn't there word "
                                     "for word" if not gone else f"{len(gone)} rules contain those words")
                        continue
                    back_up(".agents/owner-rules.md")
                    removed = lines.pop(gone[0])
                    rules.write_text("".join(lines))
                    report.setdefault("_touched", []).append(".agents/owner-rules.md")
                    report.setdefault("owner decisions applied", []).append(
                        f"owner-rules.md: removed \"{short(removed, 400)}\" ({why})")
                elif a.get("text") and a["text"].strip() not in text:
                    back_up(".agents/owner-rules.md")
                    rules.write_text(text.rstrip("\n") + "\n" + a["text"].strip() + "\n")
                    report.setdefault("_touched", []).append(".agents/owner-rules.md")
                    report.setdefault("owner decisions applied", []).append(
                        f"owner-rules.md: added \"{a['text'].strip()[:70]}\" ({why})")
            else:
                report.setdefault("errors", []).append(f"upgrade log {eid}: unknown action '{kind}'")
                done = False
        if done:
            applied.add(eid)
    save_applied(target, applied)


def save_state(target: pathlib.Path, state: dict) -> None:
    f = git_dir(target) / STATE
    if state["files"] or state.get("decisions"):
        f.write_text(json.dumps(state, indent=1))
    elif f.exists():
        f.unlink()


def load_state(target: pathlib.Path) -> dict:
    try:
        return json.loads((git_dir(target) / STATE).read_text())
    except (OSError, ValueError):
        return {"files": {}}


def short(text: str, n: int = 240) -> str:
    t = " ".join(text.split())
    return (t[:n] + " ...") if len(t) > n else (t or "(nothing: this part is removed)")


def write_report(target: pathlib.Path, kit_root: pathlib.Path, report: dict, state: dict, stamp: str) -> pathlib.Path:
    lines = [f"# Kit upgrade merge, {stamp}", "",
             "The installer merged the kit's new instruction files into yours. Your own edits always stay. Backups of every",
             "file it changed are in the backup folder the installer printed.", ""]
    for key, title in (("merged", "Merged (the kit's changes and yours together)"),
                       ("taken", "Updated to the kit's version (you had not changed them)"),
                       ("owner decisions applied", "Your decisions from the upgrade log, applied"),
                       ("overridden", "Replaced your lines (decisions you approved or safety fixes; the old lines are in the backup)"),
                       ("questions", "Merged, with questions for you (below)"),
                       ("optional", "Merged; optional kit suggestions you can take or leave (below)"),
                       ("could not apply", "Your decisions the upgrade could not apply (you had changed the words; the manager asks you)"),
                       ("suggested owner-rule changes", "Suggested owner-rule changes (not applied; say if you want them)"),
                       ("side", "Not merged (no earlier kit copy to compare with): the kit's version is beside yours as .kit")):
        if report.get(key):
            lines += [f"## {title}", ""] + [f"- {x}" for x in report[key]] + [""]
    if state["files"]:
        lines += ["## Questions for you", "",
                  "In each place below you changed the lines and the new kit changed the same lines. Your version is in the",
                  "file now. The manager asks you one at a time; keep yours (recommended) or take the kit's.", ""]
        for r, info in state["files"].items():
            for c in info["conflicts"]:
                lines += [f"### {r}, {'optional suggestion' if info.get('weight') == 'optional' else 'question'} {c['n']}", f"After: \"{short(c['after_line'], 100)}\"", "",
                          f"- Yours (kept now): {short(c['yours'])}", f"- The kit's: {short(c['kit'])}", "",
                          f"Take the kit's: `just kit-merge take {r} {c['n']}`; keep yours: `just kit-merge keep {r} {c['n']}`", ""]
    try:
        entries = json.loads((kit_root / LOG).read_text())
    except (OSError, ValueError):
        entries = []
    if entries:
        lines += ["## What this upgrade changed", ""]
        for e in entries[-3:]:
            lines += [f"### {e.get('date', '')} - {e.get('summary', '')}"] + [f"- `{c['file']}`: {c['what']}" for c in
                                                                                e.get("changes", [])] + [""]
    out = target / ".agents" / "reports" / f"kit-merge-{stamp}.md"
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text("\n".join(lines) + "\n")
    return out


def run_install(target: pathlib.Path, kit_root: pathlib.Path, files: list, backup: pathlib.Path) -> dict:
    """Called by install.py with the instruction files it would otherwise have put beside yours as .kit.
    Returns {result: [files]}; files left in 'side' get the old .kit copy."""
    report = {}
    if not switch_on(target):
        report["side"] = list(files)
        return report
    state = {"at": dt.datetime.now().isoformat(timespec="seconds"), "files": {}}
    entries = pending_entries(target, kit_root)
    for r in files:
        try:
            merge_file(target, kit_root, r, backup, report, state, entries)
        except Exception as e:  # noqa: BLE001 - a failed merge leaves the file as it was and falls back to the .kit copy
            report.setdefault("side", []).append(r)
            report.setdefault("errors", []).append(f"{r}: {e}")
    apply_log(target, kit_root, backup, report)
    old = load_state(target)
    earlier = old["files"]
    for r, info in earlier.items():  # questions from an earlier run stay open until answered
        cur = read(target / r)
        if r not in state["files"] and cur is not None and sha(cur) == info.get("merged_sha"):
            state["files"][r] = info
    decisions = list(old.get("decisions") or [])
    for d in report.pop("_decisions", []):  # an owner decision the upgrade couldn't apply: a question until settled
        if not any(x["file"] == d["file"] and x["match"] == d["match"] for x in decisions):
            decisions.append(dict(d, n=f"d{max([int(x['n'][1:]) for x in decisions] or [0]) + 1}"))
    if decisions:
        state["decisions"] = decisions
    save_state(target, state)
    # the kit's version becomes the base for the next upgrade, except where you still have to decide (or it wasn't
    # merged): those keep the old base, so the same choices come back instead of being lost
    record_bases(target, kit_root, [r for r in files if r not in report.get("side", []) and r not in state["files"]])
    stamp = dt.datetime.now().strftime("%Y-%m-%d-%H%M%S")
    if any(report.get(k) for k in ("merged", "taken", "questions", "optional", "overridden", "owner decisions applied",
                                   "suggested owner-rule changes", "side", "could not apply")) or state["files"] or state.get("decisions"):
        report["report"] = [str(write_report(target, kit_root, report, state, stamp).relative_to(target))]
    return report


def decide_decision(target: pathlib.Path, r: str, n: str, take: bool) -> int:
    """An owner decision the upgrade couldn't apply (its words were changed). take = put it in (only while the words
    it replaces are back in the file); keep = close it, leaving the file as it is (also after a change by hand)."""
    state = load_state(target)
    ds = state.get("decisions") or []
    d = next((x for x in ds if x["file"] == r and x["n"] == n), None)
    if not d:
        print(f"kit-merge: {r} has no question {n}")
        return 1
    if take:
        if not action_target_ok(target, r):
            print(f"kit-merge: {r} is not a rule or instruction file the kit may change. Nothing was changed.")
            return 1
        cur = read(target / r) or ""
        if cur.count(d["match"]) > 1:
            print(f"kit-merge: the words it replaces occur {cur.count(d['match'])} times in {r}, so the kit won't guess "
                  "which one. Make the change by hand with the owner's OK, then close it with "
                  f"`just kit-merge keep {r} {n}`. Nothing was changed.")
            return 1
        if d["match"] in cur and widens(cur, cur.replace(d["match"], d["text"], 1)):
            print(f"kit-merge: this would change the tools, hooks or permissions in {r}. Nothing was changed.")
            return 1
        if d["match"] not in cur:
            print(f"kit-merge: the words it replaces aren't in {r} any more, so the kit can't put it in. Make the change "
                  f"by hand with the owner's OK (the new words: \"{short(d['text'], 400)}\"), then close it with "
                  f"`just kit-merge keep {r} {n}`. Nothing was changed.")
            return 1
        import datetime as _dt
        b = target / ".agents" / f"backup-{_dt.datetime.now():%Y%m%d-%H%M%S}" / r
        b.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(target / r, b)  # your file as it was, before the change
        (target / r).write_text(cur.replace(d["match"], d["text"], 1))
    state["decisions"] = [x for x in ds if x is not d]
    save_state(target, state)
    print(f"kit-merge: {r}: {'the decision is in the file' if take else 'kept yours'} ({n} closed)")
    return 0


def decide(target: pathlib.Path, r: str, ns: list, take: bool) -> int:
    state = load_state(target)
    info = state["files"].get(r)
    if not info:
        print(f"kit-merge: no open questions for {r}")
        return 1
    f = target / r
    cur = read(f)
    known = {c["n"] for c in info["conflicts"]}
    if not take and cur is not None and sha(cur) != info["merged_sha"] and all(n in known for n in ns):
        merged = None  # keeping yours changes nothing in the file: just close the question
    elif cur is None or sha(cur) != info["merged_sha"]:
        print(f"kit-merge: {r} changed since the upgrade; make the change by hand (the kit's lines are in "
              f"`just kit-merge list`). Nothing was changed.")
        return 1
    else:
        merged = ""
    bad = [n for n in ns if n not in known]
    if bad:
        print(f"kit-merge: {r} has no question {', '.join(map(str, bad))}")
        return 1
    if merged is not None:
        chosen = set(info.get("take", [])) | (set(ns) if take else set())
        merged = resolve(info["raw"], chosen)
        f.write_text(merged)
        info["take"] = sorted(chosen)
        info["merged_sha"] = sha(merged)
    info["conflicts"] = [c for c in info["conflicts"] if c["n"] not in ns]
    info["closed"] = sorted(set(info.get("closed", [])) | set(ns))
    if not info["conflicts"]:
        del state["files"][r]
        if info.get("kit") is not None:  # decided: the kit's version is the base for the next upgrade
            d = target / BASE_DIR / r
            d.parent.mkdir(parents=True, exist_ok=True)
            d.write_text(info["kit"])
    save_state(target, state)
    print(f"kit-merge: {r}: {'took the kit' if take else 'kept yours'} for question {', '.join(map(str, ns))}")
    return 0


def main(argv: list) -> int:
    import os
    target = pathlib.Path(os.environ.get("KIT_ROOT") or ".").resolve()
    common = git_dir(target).parent
    target = common if (common / ".agents").is_dir() else target
    cmd = argv[0] if argv else "list"
    if cmd in ("take", "keep"):
        if len(argv) == 3 and re.fullmatch(r"d\d+", argv[2]):
            return decide_decision(target, argv[1], argv[2], cmd == "take")
        if len(argv) < 3 or not all(a.isdigit() for a in argv[2:]):
            sys.exit(f"usage: kit_merge.py {cmd} <file> <question number>...")
        return decide(target, argv[1], [int(a) for a in argv[2:]], cmd == "take")
    if cmd == "log":
        try:
            entries = json.loads((target / LOG).read_text())
        except (OSError, ValueError):
            entries = []
        for e in entries:
            print(f"{e.get('date', '')} {e.get('summary', '')}")
            for c in e.get("changes", []):
                print(f"  {c['file']}: {c['what']}")
        return 0
    state = load_state(target)
    if not state["files"] and not state.get("decisions"):
        print("kit-merge: no open questions from the last upgrade")
        return 0
    for d in state.get("decisions") or []:
        print(f"{d['file']} question {d['n']} (a decision of yours the upgrade couldn't apply: {short(d['why'], 80)}):\n"
              f"  it replaces: {short(d['match'], 160)}\n  with:        {short(d['text'], 160)}\n"
              f"  ask the owner; make the change by hand if they want it, then `just kit-merge keep {d['file']} {d['n']}` "
              "closes it (keep also means: leave the file as it is)")
    for r, info in state["files"].items():
        for c in info["conflicts"]:
            print(f"{r} question {c['n']} (after \"{short(c['after_line'], 60)}\"):\n  yours (kept): {short(c['yours'], 160)}\n"
                  f"  the kit's:    {short(c['kit'], 160)}")
    print("Ask the owner one at a time (keep yours is the default); then `just kit-merge take|keep <file> <n>`.")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
