#!/usr/bin/env python3
"""Git-level lock on the protected branches, for agent shells only (2026-11-30).

The command guards read commands as text, and text can always be disguised. This runs inside git itself, so no
spelling of a command gets around it:

    git_ref_guard.py reference-transaction prepared   (git's reference-transaction hook)
        an agent's git may move the local integration/release branch only to the commit origin already has
        (catching up), or when the kit's own checked merge is doing it (`kit.py merge --branch`)
    git_ref_guard.py pre-push <remote> <url>           (git's pre-push hook)
        an agent's git never pushes to the integration/release branch or pushes tags; the kit's branch setup may
        create a missing integration branch

A person's own terminal is never affected (no CLAUDECODE variable and no Claude Code process above it).
team.md push_hook = no switches it off. Installed by `kit.py git-hooks --install` (SessionStart, doctor --fix).
"""
import os
import pathlib
import re
import subprocess
import sys

ZERO = re.compile(r"^0+$")


def git(*args, cwd=None) -> str:
    try:
        return subprocess.run(["git", *args], cwd=cwd, capture_output=True, text=True, timeout=20).stdout.strip()
    except Exception:  # noqa: BLE001
        return ""


def main_checkout() -> pathlib.Path:
    common = git("rev-parse", "--path-format=absolute", "--git-common-dir")
    return pathlib.Path(common).parent if common else pathlib.Path.cwd()


def team_row(root: pathlib.Path, key: str, default: str) -> str:
    try:
        text = (root / ".agents" / "team.md").read_text(errors="replace")
    except OSError:
        return default
    m = re.search(rf"^\|\s*{re.escape(key)}\s*\|\s*`?([^|`]*?)`?\s*\|", text, re.M)
    return m.group(1).strip() if m and m.group(1).strip() else default


def ancestors() -> list:
    """(pid, command line) of this process's parents (nearest first)."""
    out, pid = [], os.getppid()
    for _ in range(40):
        if pid <= 1:
            break
        try:
            r = subprocess.run(["ps", "-o", "ppid=,command=", "-p", str(pid)], capture_output=True, text=True, timeout=5)
        except Exception:  # noqa: BLE001
            break
        line = r.stdout.strip()
        if not line:
            break
        ppid, _, command = line.partition(" ")
        out.append((pid, command.strip()))
        try:
            pid = int(ppid)
        except ValueError:
            break
    return out


def is_agent(chain: list) -> bool:
    if os.environ.get("CLAUDECODE") or os.environ.get("CLAUDE_CODE_ENTRYPOINT"):
        return True
    for _, c in chain:
        exe = c.split()[0] if c.split() else ""
        if os.path.basename(exe) in ("claude", "claude-code") or re.search(r"[/\\]claude-code[/\\]|@anthropic-ai[/\\]claude-code",
                                                                           c):
            return True
    return False


def proc_cwd(pid: int) -> str:
    """The working folder of a running process ('' when it can't be found)."""
    try:
        return os.readlink(f"/proc/{pid}/cwd")
    except OSError:
        pass
    try:  # macOS
        r = subprocess.run(["lsof", "-a", "-p", str(pid), "-d", "cwd", "-Fn"], capture_output=True, text=True, timeout=5)
        return next((l[1:] for l in r.stdout.splitlines() if l.startswith("n")), "")
    except Exception:  # noqa: BLE001
        return ""


def kit_running(chain: list, root: pathlib.Path, subs: tuple) -> bool:
    """The main checkout's own kit.py, run by Python with one of `subs` as its command, is a parent of this git
    process. Only the process's own program and first two arguments count (never words inside a shell's -c string or
    a commit message), and a relative path is resolved against that process's own folder (a worktree's copy of
    kit.py is not the kit)."""
    kit = os.path.realpath(str(root / ".claude" / "kit" / "kit.py"))
    for pid, c in chain:
        words = c.split()
        if len(words) < 3 or not re.match(r"^python[\d.]*$", os.path.basename(words[0]), re.I) or \
                os.path.basename(words[1]) != "kit.py" or words[2] not in subs:
            continue
        path = words[1]
        if not os.path.isabs(path):
            cwd = proc_cwd(pid)
            if not cwd:
                continue
            path = os.path.join(cwd, path)
        if os.path.realpath(path) == kit:
            return True
    return False


def origin_has(name: str) -> str:
    """The commit origin's own copy of a branch has, asked from origin itself (the local origin/<name> ref can be moved
    by anyone); '' when origin can't be reached or has no such branch."""
    try:
        r = subprocess.run(["git", "ls-remote", "--heads", "origin", f"refs/heads/{name}"], capture_output=True, text=True,
                           timeout=20, env=dict(os.environ, GIT_TERMINAL_PROMPT="0"))
    except Exception:  # noqa: BLE001
        return ""
    return r.stdout.split()[0] if r.returncode == 0 and r.stdout.strip() else ""


def refuse(why: str) -> int:
    print(f"kit git lock: {why}. Agents change the protected branches only through checked PRs (`just ship`); a "
          "person can do it from their own terminal. (team.md push_hook)", file=sys.stderr)
    return 1


def reference_transaction(state: str, lines: list, root: pathlib.Path, prot: set, chain: list) -> int:
    if state != "prepared":
        return 0
    updates = {}
    for line in lines:
        parts = line.split()
        if len(parts) >= 3:
            updates[parts[2]] = (parts[0], parts[1])
    for ref, (old, new) in updates.items():
        if not ref.startswith("refs/heads/") or ref[len("refs/heads/"):] not in prot:
            continue
        name = ref[len("refs/heads/"):]
        if kit_running(chain, root, ("merge", "ship", "setup-branches")):
            continue
        if ZERO.match(new):
            return refuse(f"{name} may not be deleted")
        if new.startswith("ref:"):
            continue
        exists = bool(git("rev-parse", "-q", "--verify", f"{ref}^{{commit}}"))  # git gives zeros when no old value was named
        has_origin = bool(git("remote", "get-url", "origin"))
        if has_origin and new == origin_has(name):
            continue  # catching up with origin: nothing new
        if not exists and not has_origin:
            continue  # a repo without origin: creating the branch for the first time
        return refuse(f"moving {name} to a commit origin doesn't have ({new[:12]})" if has_origin else
                      f"moving {name} outside the kit's checked merge (`just ship --branch`)")
    return 0


def pre_push(lines: list, root: pathlib.Path, prot: set, chain: list) -> int:
    for line in lines:
        parts = line.split()
        if len(parts) < 4:
            continue
        local_ref, local_sha, remote_ref, remote_sha = parts[:4]
        if remote_ref.startswith("refs/tags/"):
            return refuse(f"pushing tag {remote_ref[len('refs/tags/'):]} (releases are tagged by the release workflow)")
        name = remote_ref[len("refs/heads/"):] if remote_ref.startswith("refs/heads/") else ""
        if name in prot:
            if ZERO.match(remote_sha) and not ZERO.match(local_sha) and kit_running(chain, root, ("setup-branches",)):
                continue  # the kit's branch setup creates a missing integration branch
            return refuse(f"pushing to {name}")
    return 0


def run(argv: list, stdin: str) -> int:
    if not argv:
        return 0
    root = main_checkout()
    if team_row(root, "push_hook", "yes").lower() in ("no", "off", "false", "0", "-"):
        return 0
    prot = {team_row(root, "integration_branch", "develop"), team_row(root, "release_branch", "main")}
    lines = [l for l in stdin.splitlines() if l.strip()]
    if argv[0] == "reference-transaction" and (argv[1:2] != ["prepared"] or not any(
            f"refs/heads/{p}" in l.split()[2:3] for l in lines for p in prot)):
        return 0  # the common case: nothing protected moves, so no process lookups
    chain = ancestors()
    if not is_agent(chain):
        return 0
    if argv[0] == "reference-transaction":
        return reference_transaction(argv[1] if len(argv) > 1 else "", lines, root, prot, chain)
    if argv[0] == "pre-push":
        return pre_push(lines, root, prot, chain)
    return 0


if __name__ == "__main__":
    sys.exit(run(sys.argv[1:], sys.stdin.read()))
