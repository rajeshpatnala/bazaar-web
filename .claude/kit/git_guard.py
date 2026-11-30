#!/usr/bin/env python3
"""Command guards for PreToolUse hooks. Reads the hook JSON on stdin; exit 2 = blocked (reason on stderr).

    git_guard.py branch            all agents: protected branches change only through checked PRs
    git_guard.py dev [--for NAME]  developers/testers/cicd: additionally no merging, promoting or branch setup
    git_guard.py manager [--for manager]  keeps raw diffs, lockfiles and generated files out of the manager's
                                   conversation (it is re-sent on every step); summaries come from kit commands
    git_guard.py queue             everyone: builds and tests wait for a build slot (team.md heavy_builds_at_once);
                                   each kit command runs only for the role that owns it (team.md role_commands);
                                   the live rule files can't be changed by an agent (team.md protect_rule_files)
    git_guard.py scope --for NAME <dir>...   a reviewing agent's shell may write only under these dirs
    git_guard.py launch            Agent/Task: no sub-agent may be launched as the manager, nor (by default) as a
                                   built-in type outside the team (team.md allow_builtin_agents)

The command is parsed (quotes, `&&`, `;`, `|`, `cd`, `bash -c`, `git -C`, here-documents, `$(...)`), so words inside
strings, grep patterns, commit messages or PR bodies never trigger a guard - only commands that would actually run.
What can't be read safely (a command name in a variable, unbalanced quotes, inline code that starts programs) is
blocked rather than guessed. Parsing can't be a complete lock: the git hooks the kit installs (git_ref_guard.py) and
GitHub branch protection are the locks underneath it.
"""
import fnmatch
import json
import os
import pathlib
import re
import shlex
import subprocess
import sys
import urllib.parse

SEPARATORS = {"&&", "||", ";", "|", "&", "|&", "\n", "(", ")", "{", "}", "!", "then", "do", "else", "elif", "fi", "done",
              "`", "if", "while", "until", ";;", "in"}
WRAPPERS = {"sudo", "command", "time", "nice", "nohup", "exec", "env", "xargs", "timeout", "builtin", "setsid", "stdbuf",
            "ionice", "chrt", "taskset", "caffeinate", "watch", "parallel", "flock", "doas", "unbuffer"}
SHELLS = {"bash", "sh", "zsh", "dash", "ksh", "fish"}
INTERPRETERS = {"python", "python3", "python2", "node", "nodejs", "perl", "ruby", "deno", "bun", "php", "osascript", "lua",
                "Rscript", "pwsh", "tclsh", "awk", "gawk"}
INLINE_FLAGS = {"-c", "-e", "-E", "-p", "--eval", "--print", "-r", "eval", "-x"}
GIT_OPTS_WITH_ARG = {"-C", "-c", "--git-dir", "--work-tree", "--namespace", "--exec-path", "--config-env", "--super-prefix"}
JUST_OPTS_WITH_ARG = {"-f", "--justfile", "-d", "--working-directory", "--dotenv-path", "--dotenv-filename",
                      "--shell", "--shell-arg", "--chooser", "--color", "--dump-format", "--list-heading", "--list-prefix",
                      "--unstable-feature", "--alias-style", "--tempdir", "--command-color", "--cygpath", "--list-submodules",
                      "-E", "--evaluate-format", "--timestamp-format", "--request"}
UNKNOWN_DIR = "\0unknown-dir"  # after `cd "$SOMEVAR"`: only the shell knows where we are
GIT_WRITES = {"commit", "merge", "rebase", "cherry-pick", "am", "revert", "reset", "pull", "push", "checkout", "switch",
              "restore", "stash", "update-ref", "branch", "worktree", "symbolic-ref", "fetch", "tag", "apply", "clean",
              "read-tree", "checkout-index", "config", "rm", "mv"}
# git settings that run a program, change what is pushed, or move the hooks: never set by an agent
DANGEROUS_GIT_KEY = re.compile(
    r"^(alias\.|push\.|remote\..*\.(push|mirror|url|pushurl|receivepack|uploadpack|vcs)$|core\.(hookspath|editor|pager|"
    r"fsmonitor|sshcommand|askpass|gitproxy|alternaterefscommand|worktree)$|include|url\.|diff\.external$|diff\..*\.(command|"
    r"textconv)$|merge\..*\.driver$|filter\.|sequence\.editor$|credential|gpg\.|.*\.program$|pager\.|uploadpack\.|"
    r"receive\.|protocol\..*\.allow|ssh\.variant|http\..*proxy|interactive\.difffilter|instaweb|web\.browser|"
    r"browser\.|man\.|mergetool|difftool|init\.templatedir|safe\.directory)")
PUSH_LONG = ("--no-verify", "--verify", "--force", "--force-with-lease", "--force-if-includes", "--mirror", "--prune",
             "--all", "--branches", "--tags", "--follow-tags", "--delete", "--exec", "--receive-pack", "--repo",
             "--set-upstream", "--dry-run", "--porcelain", "--verbose", "--quiet", "--progress", "--atomic", "--signed",
             "--push-option", "--ipv4", "--ipv6", "--thin", "--no-thin", "--recurse-submodules", "--no-force-with-lease")


def long_opts(flag: str, known) -> list:
    """git accepts any unambiguous start of a long option (--no-verif = --no-verify): what this flag may stand for."""
    if not flag.startswith("--") or flag == "--":
        return [flag]
    name, eq, val = flag.partition("=")
    if name in known:
        return [flag]
    hits = [k for k in known if k.startswith(name)]
    return [h + eq + val for h in hits] or [flag]


LEAD_ONLY = {"merge", "ship", "promote", "approve", "verify-fixes", "setup-branches", "protect-branches"}
KNOWN_GIT = set("""add am annotate apply archive bisect blame branch bundle cat-file check-attr check-ignore check-mailmap
check-ref-format checkout checkout-index cherry cherry-pick citool clean clone column commit commit-graph commit-tree config
count-objects credential describe diff diff-files diff-index diff-tree difftool fetch fetch-pack filter-branch fmt-merge-msg
for-each-ref for-each-repo format-patch fsck gc get-tar-commit-id grep gui hash-object help init instaweb interpret-trailers
log ls-files ls-remote ls-tree mailinfo mailsplit maintenance merge merge-base merge-file merge-index merge-tree mktag
mktree multi-pack-index mv name-rev notes pack-objects pack-refs patch-id prune pull push range-diff read-tree rebase
reflog remote repack replace request-pull rerere reset restore rev-list rev-parse revert rm shortlog show show-branch
show-index show-ref sparse-checkout stage stash status stripspace submodule switch symbolic-ref tag unpack-file
unpack-objects update-index update-ref update-server-info var verify-commit verify-pack verify-tag version whatchanged
worktree write-tree lfs""".split())


class Blocked(Exception):
    pass


class Unreadable(Exception):
    """The command can't be parsed safely."""


# ----------------------------------------------------------------------------------------------- parsing
def scan(cmd: str) -> tuple:
    """Bash-like pre-pass over the whole command: drops comments (an unquoted `#` at the start of a word only, as bash
    does) and here-document bodies, which are returned separately with the line that started them. A here-document
    whose end word never comes is kept as ordinary lines (bash would read to the end), so nothing hides behind it."""
    out, bodies, pending, q = [], [], [], None
    i, n, word_start, line_start = 0, len(cmd), True, 0
    while i < n:
        c = cmd[i]
        if q == "'":
            out.append(c)
            q = None if c == "'" else q
            i += 1
            continue
        if q == '"':
            out.append(c)
            if c == "\\" and i + 1 < n:
                out.append(cmd[i + 1])
                i += 2
                continue
            q = None if c == '"' else q
            i += 1
            continue
        if c == "\\" and i + 1 < n:
            if cmd[i + 1] == "\n":  # line continuation
                i += 2
                continue
            out.append(cmd[i:i + 2])
            i += 2
            word_start = False
            continue
        if c in "'\"":
            q = c
            out.append(c)
            i += 1
            word_start = False
            continue
        if c == "#" and word_start:
            while i < n and cmd[i] != "\n":
                i += 1
            continue
        if cmd.startswith("<<<", i):  # a here-string: its text is a word of the command
            out.append("<<< ")
            i += 3
            word_start = True
            continue
        if cmd.startswith("<<", i):
            j, dash = i + 2, False
            if j < n and cmd[j] == "-":
                dash, j = True, j + 1
            while j < n and cmd[j] in " \t":
                j += 1
            word = []
            while j < n and cmd[j] not in " \t\n;&|()<>":
                ch = cmd[j]
                if ch in "'\"":
                    k = cmd.find(ch, j + 1)
                    if k < 0:
                        break
                    word.append(cmd[j + 1:k])
                    j = k + 1
                    continue
                if ch == "\\":
                    j += 1
                    continue
                word.append(ch)
                j += 1
            if word:
                pending.append(("".join(word), dash))
                out.append(" ")
                i = j
                word_start = True
                continue
        if c == "\n":
            head = "".join(out[line_start:])
            out.append("\n")
            i += 1
            word_start = True
            for d, dash in pending:
                k, body, closed = i, [], False
                while k <= n:
                    e = cmd.find("\n", k)
                    line = cmd[k:] if e < 0 else cmd[k:e]
                    if (line.lstrip("\t") if dash else line) == d:
                        closed, k = True, (n if e < 0 else e + 1)
                        break
                    if e < 0:
                        break
                    body.append(line)
                    k = e + 1
                if not closed:
                    break  # keep the rest as commands
                bodies.append((head, "\n".join(body)))
                i = k
            pending = []
            line_start = len(out)
            continue
        word_start = c in " \t;&|()`"
        out.append(c)
        i += 1
    if q:
        raise Unreadable("unbalanced quotes")
    return "".join(out), bodies


def tokens(cmd: str) -> list:
    """Shell-like split that keeps quoted text as one word and turns operators/newlines into separators."""
    text, _ = scan(cmd)
    return _split(text)


def _split(text: str) -> list:
    lex = shlex.shlex(text.replace("\n", " ; "), posix=True, punctuation_chars=";&|()`")
    lex.whitespace_split = True
    lex.commenters = ""
    try:
        return list(lex)
    except ValueError as e:
        raise Unreadable(str(e)) from None


class Cmd(list):
    """One simple command (argv) plus what the parser learned about it."""
    slotted = False     # runs inside `just slot` / `kit.py slot --`: only the build queue lets it through
    fed = False         # gets more arguments from stdin (xargs/parallel): its arguments can't be known
    inline = ""         # code passed to an interpreter (python -c, node -e, a here-document)
    cwd = None          # env -C / --chdir
    envs = ()           # NAME=value assignments in front of it


def substitutions(word: str) -> list:
    """Commands inside $(...) / backticks / <(...) in a word, including inside double quotes."""
    out, i = [], 0
    while True:
        m = re.search(r"\$\(|<\(|>\(|`", word[i:])
        if not m:
            return out
        start = i + m.end()
        if m.group() == "`":
            end = word.find("`", start)
            if end < 0:
                out.append(word[start:])
                return out
            out.append(word[start:end])
            i = end + 1
            continue
        depth, j = 1, start
        while j < len(word) and depth:
            depth += {"(": 1, ")": -1}.get(word[j], 0)
            j += 1
        out.append(word[start:j - 1] if not depth else word[start:])
        i = j


def simple_commands(cmd: str, depth: int = 0) -> list:
    """List of Cmd, with `bash -c '<script>'`, `eval`, `find -exec`, `$(...)`, `just --command`, here-documents fed to a
    shell, and inline interpreter code expanded or marked."""
    text, bodies = scan(cmd)
    out, cur, piped, seps = [], [], [], set()
    for t in _split(text) + [";"]:
        if t in SEPARATORS or set(t) <= set(";&|()`\n"):
            if cur:
                out.append(cur)
                piped.append(bool(seps & {"|", "|&"}))
                seps = set()
            cur = []
            seps.add(t)
            continue
        cur.append(t)
    expanded = []
    for idx, raw in enumerate(out):
        feed = stdin_text(raw, out[idx - 1] if idx and piped[idx] else None, depth)
        if feed is not None:  # a shell or an interpreter reading its program from a pipe or a here-string
            hs = raw.index("<<<") if "<<<" in raw else None
            stripped = strip_wrappers(raw[:hs] + raw[hs + 2:] if hs is not None else list(raw))
            hn = os.path.basename(stripped[0]) if stripped else ""
            if hn in SHELLS or hn in ("source", ".", "xargs"):
                expanded += simple_commands(feed, depth + 1)
            else:
                c = Cmd(stripped)
                c.inline = feed
                expanded.append(c)
        if depth < 4:
            for w in raw:
                for inner in substitutions(w):
                    expanded += simple_commands(inner, depth + 1)
        argv = strip_wrappers(raw)
        if not argv:
            continue
        name = os.path.basename(argv[0])
        flag = next((i for i, a in enumerate(argv[1:], 1) if re.match(r"^-[A-Za-z]*c[A-Za-z]*$", a)), None)
        script = flag + 1 if flag is not None else None
        if script is not None and script < len(argv) and argv[script] == "--":
            script += 1
        if depth < 4 and name in SHELLS and script is not None and script < len(argv):  # bash -c / -lc / -ec
            expanded += simple_commands(argv[script], depth + 1)
        elif depth < 4 and name in ("eval", "source", ".") and name == "eval":
            if any(opaque(a) for a in argv[1:]):
                raise Unreadable("eval of text only the shell knows")
            expanded += simple_commands(" ".join(argv[1:]), depth + 1)
        elif depth < 4 and name in ("script", "watch", "nix-shell") and any(
                a in ("-c", "--command", "--run") or name == "script" and re.match(r"^-[a-zA-Z]*c$", a) for a in argv):
            i = next(i for i, a in enumerate(argv) if a in ("-c", "--command", "--run") or
                     name == "script" and re.match(r"^-[a-zA-Z]*c$", a))
            expanded.append(argv)
            if i + 1 < len(argv):
                expanded += simple_commands(argv[i + 1] if name != "watch" else " ".join(argv[i + 1:]), depth + 1)
        elif depth < 4 and name == "find" and any(a in ("-exec", "-execdir", "-ok", "-okdir") for a in argv):
            i = next(i for i, a in enumerate(argv) if a in ("-exec", "-execdir", "-ok", "-okdir"))
            inner = [a for a in argv[i + 1:] if a not in ("{}", ";", "+", "\\;")]
            expanded.append(argv)
            if inner:
                expanded += simple_commands(shlex.join(inner), depth + 1)
        elif depth < 4 and name == "just" and just_command(argv) is not None:
            expanded.append(argv)
            expanded += simple_commands(just_command(argv), depth + 1)
        else:
            code = inline_code(argv)
            if code is not None:
                argv.inline = code
            expanded.append(argv)
    for head, body in bodies:  # a here-document is data, unless it is fed to a shell or an interpreter
        try:
            heads = [strip_wrappers(c) for c in _commands_of(head)]
        except Unreadable:
            heads = []
        for h in heads:
            hn = os.path.basename(h[0]) if h else ""
            positional = [a for a in h[1:] if not a.startswith("-")]
            if hn in SHELLS and not positional and depth < 4:
                expanded += simple_commands(body, depth + 1)
            elif interp_name(hn) and (not positional or positional[:1] == ["-"]) and inline_code(h) is None:
                c = Cmd(h)
                c.inline = body
                expanded.append(c)
    return expanded


def stdin_text(raw: list, producer, depth: int):
    """The program a shell (or python, node ...) reads on stdin: a here-string's text, or what `echo`/`printf` pipes in.
    None when the command doesn't read its program from stdin. Anything else piped into a shell can't be read: refused."""
    hs = raw.index("<<<") if "<<<" in raw else None
    argv = strip_wrappers(raw[:hs] + raw[hs + 2:] if hs is not None else list(raw))
    if not argv:
        return None
    name = os.path.basename(argv[0])
    pos = [a for a in argv[1:] if not a.startswith("-")]
    reads = (name in SHELLS and (not pos or pos[:1] in (["-"], ["/dev/stdin"])) and not any(
                re.match(r"^-[A-Za-z]*c[A-Za-z]*$", a) for a in argv[1:])) or \
        (name in ("source", ".") and pos[:1] in (["/dev/stdin"], ["/proc/self/fd/0"], ["-"])) or \
        (interp_name(name) and name not in ("awk", "gawk") and (not pos or pos[:1] == ["-"]) and inline_code(argv) is None)
    if not reads:
        return None
    if "<<<" in raw:
        i = raw.index("<<<")
        return raw[i + 1] if i + 1 < len(raw) else ""
    if producer is None:
        return None  # stdin is the terminal or a here-document (judged with the here-documents)
    p = strip_wrappers(producer)
    pn = os.path.basename(p[0]) if p else ""
    words = [a for a in p[1:] if not (pn == "echo" and re.match(r"^-[neE]+$", a))]
    if pn in ("echo", "printf") and not any(opaque(w) or substitutions(w) for w in words):
        if pn == "printf" and words:
            try:
                return words[0].replace("%s", " ").encode().decode("unicode_escape") + " " + " ".join(words[1:])
            except UnicodeDecodeError:
                return " ".join(words)
        return " ".join(words)
    raise Unreadable(f"`{' '.join(p[:3])} | {name}`: a program piped into {name} can't be checked - run the command "
                     "itself")


def _commands_of(text: str) -> list:
    out, cur = [], []
    for t in _split(text) + [";"]:
        if t in SEPARATORS or set(t) <= set(";&|()`\n"):
            if cur:
                out.append(cur)
            cur = []
        else:
            cur.append(t)
    return out


def interp_name(name: str) -> bool:
    return bool(re.fullmatch(r"(python[\d.]*|pypy[\d.]*|node(js)?|perl[\d.]*|ruby[\d.]*|deno|bun|php[\d.]*|osascript|lua"
                             r"[\d.]*|Rscript|pwsh|tclsh|g?awk|jshell|irb)", name))


def inline_code(argv: list):
    """The code an interpreter runs from its command line (python -c, node -e/-p, perl -e, deno eval ...), or None."""
    name = os.path.basename(argv[0]) if argv else ""
    if not interp_name(name):
        return None
    if name in ("awk", "gawk"):
        prog = [a for a in argv[1:] if not a.startswith("-")]
        return prog[0] if prog and "system" in prog[0] else None
    for i, a in enumerate(argv[1:], 1):
        if a in INLINE_FLAGS or re.match(r"^-[A-Za-z]*[ceEp]$", a) and not a.startswith("--"):
            if i + 1 < len(argv):
                return argv[i + 1]
        if a.startswith("--eval=") or a.startswith("--print="):
            return a.split("=", 1)[1]
        if not a.startswith("-"):
            return None
    return None


def slot_inner(argv: list):
    """The command `just slot X` / `python3 .claude/kit/kit.py slot -- X` runs, or None."""
    name = os.path.basename(argv[0]) if argv else ""
    if name == "just" and recipe_of(argv) == "slot":
        rest = argv[argv.index("slot") + 1:]
    elif (name.startswith("python") or argv[0].endswith("kit.py")) and recipe_of(argv) == "slot":
        rest = argv[next(i for i, x in enumerate(argv) if x.endswith("kit.py")) + 2:]
    else:
        return None
    return rest[1:] if rest[:1] == ["--"] else rest


def strip_wrappers(argv: list) -> Cmd:
    inner = slot_inner(argv)
    if inner:
        c = strip_wrappers(inner)
        c.slotted = True
        return c
    i, fed, cwd, envs = 0, False, None, []
    while i < len(argv):
        a = argv[i]
        base = os.path.basename(a)
        if re.match(r"^[A-Za-z_][A-Za-z0-9_]*=", a):  # FOO=bar cmd
            envs.append(a.split("=", 1)[0])
            i += 1
        elif base == "rustup" and i + 2 < len(argv) and argv[i + 1] == "run":
            i += 3  # rustup run <toolchain> [--] <cmd>
            if i < len(argv) and argv[i] == "--":
                i += 1
        elif base in ("uv", "uvx", "pipx", "poetry", "pdm", "hatch", "rye", "pixi") and (base == "uvx" or (
                i + 1 < len(argv) and argv[i + 1] in ("run", "exec"))):
            i += 1 if base == "uvx" else 2
            while i < len(argv) and argv[i].startswith("-"):
                i += 2 if argv[i] in ("--with", "--python", "-p", "--project", "--directory", "--from", "--env-file",
                                      "--extra", "--group", "--spec") else 1
            if i < len(argv) and argv[i] == "--":
                i += 1
        elif base in ("chrt", "taskset", "strace", "ltrace", "ionice", "cpulimit", "unbuffer", "caffeinate", "sccache",
                      "ccache", "firejail", "proxychains", "proxychains4", "torsocks", "doas", "catchsegv", "valgrind",
                      "asdf", "direnv", "mise", "rtx", "devbox", "nix", "flox", "op", "dotenv", "with-contenv", "fakeroot",
                      "chronic", "sem", "parallel", "watchexec", "cargo-watch", "entr"):
            # launchers that run the command after them: skip their options and their own arguments
            i += 1
            if base in ("asdf", "direnv", "mise", "rtx", "devbox", "flox", "op") and i < len(argv) and \
                    argv[i] in ("exec", "x", "run", "shell"):
                i += 1
                if base == "direnv" and i < len(argv):
                    i += 1  # direnv exec <dir> cmd
            if base == "nix" and i < len(argv) and argv[i] in ("develop", "shell", "run"):
                j = next((k for k in range(i, len(argv)) if argv[k] in ("-c", "--command")), None)
                i = j + 1 if j is not None else len(argv)
                continue
            if "--" in argv[i:]:
                i = argv.index("--", i) + 1
                continue
            while i < len(argv) and argv[i].startswith("-"):
                i += 2 if argv[i] in ("-o", "-e", "-p", "-s", "-u", "-E", "-I", "-b", "-a", "-X", "-P", "-c", "-n", "-l",
                                      "-j") else 1
            if base in ("chrt", "taskset", "cpulimit") and i < len(argv) and re.match(r"^(0x)?[0-9a-fA-F,-]+$", argv[i]):
                i += 1  # priority or cpu mask
        elif base in WRAPPERS:
            env = base == "env"
            fed = fed or base in ("xargs", "parallel")
            i += 1
            while i < len(argv) and argv[i].startswith("-"):
                if env and argv[i] in ("-S", "--split-string") and i + 1 < len(argv):
                    argv = argv[:i] + _split(argv[i + 1]) + argv[i + 2:]  # env -S "cargo test": the string is the command
                    continue
                if env and argv[i] in ("-C", "--chdir") and i + 1 < len(argv):
                    cwd = argv[i + 1]
                elif env and argv[i].startswith("--chdir="):
                    cwd = argv[i].split("=", 1)[1]
                i += 2 if argv[i] in ("-u", "-n", "-s", "-k", "-I", "-C", "-P", "--chdir", "--unset", "-L", "-d", "-E",
                                      "-a", "--arg-file", "-g", "-p", "-c", "-o", "-e", "-i0") else 1
            if base == "timeout" and i < len(argv) and re.match(r"^\d", argv[i]):
                i += 1
            if base == "flock" and i < len(argv):
                i += 1  # the lock file
        else:
            break
    c = Cmd(argv[i:])
    c.fed, c.cwd, c.envs = fed, cwd, envs
    return c


def git_parts(argv: list) -> tuple:
    """('push', [args...], cwd_override or None, [global options]) for a git argv."""
    i, cwd, gopts = 1, None, []
    while i < len(argv) and argv[i].startswith("-"):
        opt = argv[i].split("=", 1)[0]
        if opt in GIT_OPTS_WITH_ARG and "=" not in argv[i]:
            if opt == "-C" and i + 1 < len(argv):
                cwd = os.path.join(cwd, argv[i + 1]) if cwd else argv[i + 1]
            gopts += argv[i:i + 2]
            i += 2
        else:
            gopts.append(argv[i])
            i += 1
    return (argv[i] if i < len(argv) else "", argv[i + 1:], cwd, gopts)


def current_branch(cwd: str, gopts: list = ()) -> str:
    opts = [o for o in gopts if not o.startswith("-c") and o != "-C"]
    try:
        return subprocess.run(["git", *opts, "rev-parse", "--abbrev-ref", "HEAD"], cwd=cwd or None, capture_output=True,
                              text=True, timeout=10).stdout.strip()
    except Exception:  # noqa: BLE001
        return ""


def short(ref: str) -> str:
    ref = ref.lstrip("+")
    for p in ("refs/heads/", "refs/remotes/origin/", "origin/", "heads/", "remotes/origin/"):
        if ref.startswith(p):
            return ref[len(p):]
    return ref


def known_path(word: str, root, cwd) -> str:
    """A cd/-C target with the variables the guard can know filled in ($CLAUDE_PROJECT_DIR, $HOME, $PWD, ~); None when
    only the shell knows it."""
    w = os.path.expanduser(word)
    for var, val in (("CLAUDE_PROJECT_DIR", str(root)), ("HOME", os.path.expanduser("~")),
                     ("PWD", cwd if cwd and cwd != UNKNOWN_DIR else None)):
        if val:
            w = re.sub(rf"\$\{{{var}\}}|\${var}\b", lambda _: val, w)
    w = w.replace('"', "")
    return None if opaque(w) else w


def opaque(word: str) -> bool:
    """A word whose value only the shell knows (variables, substitutions, globs, brace lists)."""
    return bool(re.search(r"[$`*?\[{]", word))


# ----------------------------------------------------------------------------------------------- settings
def team_text(root: pathlib.Path) -> str:
    try:
        return (root / ".agents" / "team.md").read_text(errors="replace")
    except OSError:
        return ""


def team_row(root: pathlib.Path, key: str, default: str) -> str:
    m = re.search(rf"^\|\s*{re.escape(key)}\s*\|\s*`?([^|`]*?)`?\s*\|", team_text(root), re.M)
    return m.group(1).strip() if m and m.group(1).strip() else default


def switch_on(root: pathlib.Path, key: str, default: str = "yes") -> bool:
    return team_row(root, key, default).lower() not in ("no", "off", "false", "0", "-")


def main_checkout(root: pathlib.Path) -> pathlib.Path:
    try:
        c = subprocess.run(["git", "rev-parse", "--path-format=absolute", "--git-common-dir"], cwd=root,
                           capture_output=True, text=True, timeout=10).stdout.strip()
    except Exception:  # noqa: BLE001
        c = ""
    cand = pathlib.Path(c).parent if c else root
    return cand if (cand / ".agents").is_dir() else root


def stack_of(root: pathlib.Path) -> dict:
    try:
        return json.loads((root / ".agents" / "stack.json").read_text())
    except (OSError, ValueError):
        return {}


def protected_names(root: pathlib.Path):
    """(integration, release). Read from team.md directly if the kit can't load, so a renamed branch stays protected."""
    try:
        kit = kit_module(root)
        return kit.branches()
    except BaseException:  # noqa: BLE001
        return team_row(root, "integration_branch", "develop"), team_row(root, "release_branch", "main")


# ----------------------------------------------------------------------------------------------- branch / dev guard
class Guard:
    def __init__(self, mode: str, root: pathlib.Path, cwd: str, protected: tuple, main: bool = True):
        self.mode, self.root, self.cwd, self.main = mode, root, cwd, main
        self.integ, self.rel = protected
        self.prot = {self.integ, self.rel} | ({"main", "master"} if mode == "dev" else set())
        self.pr_merges = []
        self.base_edits = False
        self.switched = {}  # git dir -> branch after a `git switch X` earlier in the same command line
        self.dirstack = []

    def repo_key(self, cwd: str, gopts: list = ()) -> str:
        opts = [o for o in gopts if not o.startswith("-c") and o != "-C"]
        try:
            return subprocess.run(["git", *opts, "rev-parse", "--absolute-git-dir"], cwd=cwd or None, capture_output=True,
                                  text=True, timeout=10).stdout.strip() or os.path.abspath(cwd or ".")
        except Exception:  # noqa: BLE001
            return os.path.abspath(cwd or ".")

    def branch_in(self, cwd: str, gopts: list = ()) -> str:
        return self.switched.get(self.repo_key(cwd, gopts)) or current_branch(cwd, gopts)

    def wipe(self):
        raise Blocked(f"never delete, rename, force-move or reset {self.integ}/{self.rel} (policy). "
                      "Ask the user if you believe this is needed.")

    def check(self, argv: Cmd):
        name = os.path.basename(argv[0])
        if name in ("cd", "pushd") and len(argv) > 1:
            target = known_path(argv[-1], self.root, self.cwd)
            if argv[-1] == "-":
                target = self.dirstack[-1] if self.dirstack else self.cwd
            self.dirstack.append(self.cwd)
            if target is None or self.cwd == UNKNOWN_DIR and not os.path.isabs(target):
                self.cwd = UNKNOWN_DIR
            else:
                self.cwd = target if os.path.isabs(target) else os.path.normpath(os.path.join(self.cwd or ".", target))
            return
        if name == "popd":
            self.cwd = self.dirstack.pop() if self.dirstack else self.cwd
            return
        if re.search(r"[$`]", argv[0]) and re.search(r"\b(git|gh)\b|\$", " ".join(argv)) and not self.main_safe_var(argv[0]):
            raise Blocked(f"a command name only the shell knows ({argv[0]}) - write the command out")
        if name in ("export", "declare", "typeset", "set", "setenv") and any(re.match(r"^(-\w+\s+)?GIT_[A-Z_]+=?", x)
                                                                             for x in argv[1:]):
            raise Blocked("git settings from the environment hide what a later git command does")
        if name == "git":
            return self.check_git(argv)
        if name == "gh":
            if argv.fed:
                raise Blocked("gh with its arguments read from stdin (xargs) - write the gh command out")
            return self.check_gh(argv)
        if argv.fed and (name in SHELLS or interp_name(name) or name in ("just", "eval", "env", "sudo")):
            raise Blocked(f"{name} with its program read from stdin (xargs) - write the command out")
        if (name in ("curl", "wget", "http", "https", "xh", "httpie", "aria2c") and re.search(
                r"api\.github\.com|github\.com/.+/(git-receive-pack|pulls|merges|git/refs)|/api/v3/", " ".join(argv), re.I)) or \
                (getattr(argv, "inline", "") and re.search(r"api\.github\.com|/repos/[^\s'\"]+/(pulls|merges|git/refs)",
                                                           argv.inline, re.I)):
            raise Blocked("calling the GitHub API directly. Use the kit commands (just ship, just promote) or `gh pr view`")
        if name in ("git-receive-pack", "git-send-pack", "git-http-push", "git-upload-pack") or name.startswith("git-"):
            raise Blocked(f"`{name}` writes to a repository without the checks; use git push on your work branch")
        if self.mode == "dev":
            self.check_lead_only(argv)

    @staticmethod
    def main_safe_var(word: str) -> bool:
        return bool(re.match(r"^\"?\$\{?(CLAUDE_PROJECT_DIR|HOME|PWD|root|ROOT|KIT_ROOT)\}?\"?/", word))

    def check_git(self, argv: Cmd):
        sub, args, cwd, gopts = git_parts(argv)
        base = argv.cwd or self.cwd
        if cwd and opaque(cwd):
            cwd = known_path(cwd, self.root, base) or cwd
        cwd = os.path.join(base or ".", cwd) if cwd and not os.path.isabs(cwd) and base != UNKNOWN_DIR else (cwd or base)
        if argv.fed and sub not in ("log", "show", "diff", "status", "rev-parse", "ls-files", "cat-file", "blame", "grep",
                                    "rev-list", "describe", "shortlog", "name-rev", "check-ignore", "merge-base"):
            raise Blocked("git with its arguments read from stdin (xargs) - the guard can't see what it would change")
        for i, o in enumerate(gopts):
            val = gopts[i + 1] if o == "-c" and i + 1 < len(gopts) else (o[2:] if o.startswith("-c") and len(o) > 2 else "")
            if o.startswith("--config-env") or (val and DANGEROUS_GIT_KEY.match(val.split("=", 1)[0].strip().lower())):
                raise Blocked("a git setting for one command (`-c ...`) that runs a program or changes what git pushes or "
                              "where hooks live hides what really runs")
        if (base == UNKNOWN_DIR or opaque(cwd or "")) and sub in GIT_WRITES:
            raise Blocked("git in a folder only the shell knows (a variable in cd or -C) - cd to the folder by name")
        if sub in ("filter-branch", "filter-repo", "mergetool") or (sub == "rebase" and any(
                f in ("-x", "--exec") or f.startswith(("--exec=", "-x")) for f in args)) or (sub == "bisect" and args[:1] ==
                ["run"]) or (sub == "submodule" and "foreach" in args) or (sub == "difftool" and any(
                f in ("-x", "--extcmd") or f.startswith(("--extcmd=", "-x")) for f in args)):
            raise Blocked(f"`git {sub}` running commands for you (exec/run/foreach/extcmd) hides what runs - run them yourself")
        if any(re.match(r"^GIT_(CONFIG|DIR|WORK_TREE|INDEX_FILE|NAMESPACE|EXEC_PATH|SSH_COMMAND|OBJECT_DIRECTORY|COMMON_DIR)", a)
               for a in [*argv, *getattr(argv, "envs", ())]) or \
                argv.fed and sub in ("push", "branch", "update-ref", "reset", "checkout", "switch", "commit", "merge", "pull"):
            raise Blocked("git settings from the environment, or arguments read from stdin, hide what git would do")
        pos = [a for a in args if not a.startswith("-")]
        flags = [a for a in args if a.startswith("-")]
        if sub in ("send-pack", "http-push", "receive-pack"):
            raise Blocked(f"`git {sub}` writes to a remote without the checks; use git push on your work branch")
        if sub and sub not in KNOWN_GIT:
            alias = self.resolve_alias(sub, cwd)
            if alias is None:
                if any(short(x.split(":")[-1]) in self.prot or opaque(x) for x in args):
                    raise Blocked(f"`git {sub}` (an add-on command) with a protected branch - push your work branch and open a PR")
                return
            if alias.startswith("!"):
                for c in simple_commands(alias[1:] + " " + shlex.join(args)):
                    self.check(c)
                return
            return self.check_git(Cmd(["git", *gopts, *shlex.split(alias), *args]))
        if sub == "config":
            keys = [a.lower() for a in pos]
            if any(DANGEROUS_GIT_KEY.match(k) for k in keys) and not any(
                    f in ("--get", "--get-all", "--get-regexp", "-l", "--list", "--show-origin") for f in flags):
                raise Blocked("changing git aliases, push settings or the hooks folder (they decide what a later git command "
                              "really does)")
            return
        if sub in ("send-pack", "http-push", "receive-pack"):
            raise Blocked(f"`git {sub}` writes to a remote without the checks; use git push on your work branch")
        if sub == "subtree" and pos[:1] == ["push"]:
            raise Blocked("`git subtree push` - push your work branch and open a PR")
        if sub == "push":
            self.check_push(args, pos, flags, cwd, gopts)
        elif sub == "fetch":
            for r in pos[1:]:
                dst = r.split(":", 1)[1] if ":" in r else ""
                if dst.startswith("refs/remotes/") and not opaque(dst):
                    continue  # updating a remote-tracking ref is what every fetch does
                if ":" in r and (short(dst) in self.prot or opaque(dst)):
                    raise Blocked(f"fetching into {r.split(':', 1)[1]} moves a protected branch; fetch into origin/* only")
        elif sub == "branch":
            if any(f.split("=")[0] in ("--delete", "--move", "--force", "--copy", "--set-upstream-to", "-u") or
                   (re.match(r"^-[a-zA-Z]+$", f) and set(f[1:]) & set("dDmMfcC")) for f in flags):
                if any(short(p) in self.prot or opaque(p) for p in pos):
                    self.wipe()
            elif len(pos) >= 1 and short(pos[0]) in self.prot and len(pos) > 1:
                self.wipe()
        elif sub == "update-ref":
            if "--stdin" in flags or any(short(p) in self.prot or opaque(p) for p in pos):
                self.wipe()
        elif sub == "symbolic-ref":
            if any(short(p) in self.prot or opaque(p) for p in pos[1:]) or (pos and short(pos[0]) in self.prot):
                raise Blocked("pointing HEAD or a branch at a protected branch with symbolic-ref")
        elif sub == "worktree" and pos[:1] == ["add"]:
            new_branch = any(f in ("-b", "-B") or re.match(r"^-[bB].", f) for f in flags)  # -b feat/z origin/develop
            if any(short(p) in self.prot for p in pos[2:]) and not new_branch and not any(f in ("--detach", "-d") for f in flags):
                raise Blocked(f"a worktree on {self.integ}/{self.rel} - create a work branch instead (just new-branch)")
        elif sub in ("checkout", "switch"):
            stuck = [f for f in flags if re.match(r"^-[BC].+", f)]
            for f in stuck:
                if short(f[2:]) in self.prot:
                    self.wipe()
            if any(f in ("-B", "-C", "--force-create") or f.startswith("--force-create=") for f in flags):
                i = next((i for i, a in enumerate(args) if a in ("-B", "-C", "--force-create")), None)
                if i is not None and i + 1 < len(args) and (short(args[i + 1]) in self.prot or opaque(args[i + 1])):
                    self.wipe()
                if any(short(f.split("=", 1)[1]) in self.prot for f in flags if f.startswith("--force-create=")):
                    self.wipe()
            dd = args.index("--") if "--" in args else None
            # `git switch X --` and `git checkout X --` (nothing after --) switch branches too
            switching = dd is None or sub == "switch" or not args[dd + 1:]
            if switching and not any(f in ("-b", "-c", "--create", "--detach", "--orphan") or re.match(r"^-[bc].+", f)
                                     for f in flags):
                if dd is not None:
                    pos = [a for a in args[:dd] if not a.startswith("-")]
                if "-" in args:
                    pos = ["-"]
                if pos:
                    target = pos[0]
                    known = not (target == "-" or target.startswith("@{") or opaque(target))
                    self.switched[self.repo_key(cwd, gopts)] = short(target) if known else "?"
        elif sub == "rebase" and len(pos) >= 2 and not any(f in ("--abort", "--quit", "--continue", "--skip") for f in flags):
            if short(pos[-1]) in self.prot or opaque(pos[-1]):
                raise Blocked(f"rebasing {pos[-1]} rewrites a protected branch")
        if sub in ("commit", "merge", "rebase", "cherry-pick", "am", "revert", "reset", "pull", "stash"):
            if sub == "stash" and not (pos[:1] in (["pop"], ["apply"]) or not pos):
                return
            if sub == "stash" and not pos:
                return
            if sub == "merge" and any(f in ("--abort", "--quit") for f in flags):
                return
            if sub == "rebase" and any(f in ("--abort", "--quit") for f in flags):
                return
            cur = self.branch_in(cwd, gopts)
            if cur in self.prot or cur == "?":
                if sub in ("merge", "pull") and "--ff-only" in flags:
                    src = [p for p in pos if p not in ("origin",)]
                    if sub == "pull" and (not pos or pos == ["origin"] or pos == ["origin", cur]):
                        return
                    if sub == "merge" and (src in ([f"origin/{cur}"], ["@{u}"], ["@{upstream}"], [f"refs/remotes/origin/{cur}"])):
                        return  # catching up with origin: no new commits
                raise Blocked(f"changing {cur if cur != '?' else 'a branch the guard cannot name'} directly. Create a work "
                              "branch (just new-branch <type/id-slug>) and open a PR")

    def resolve_alias(self, sub: str, cwd: str):
        try:
            r = subprocess.run(["git", "config", "--get", f"alias.{sub}"], cwd=cwd or None, capture_output=True, text=True,
                               timeout=10)
        except Exception:  # noqa: BLE001
            return None
        return r.stdout.strip() if r.returncode == 0 and r.stdout.strip() else None

    def check_push(self, args, pos, flags, cwd, gopts):
        flags = [x for f in flags for x in long_opts(f, PUSH_LONG)]  # git takes --no-verif for --no-verify
        if any(f in ("--force", "-f") or (re.match(r"^-[a-zA-Z]*f", f) and not f.startswith("--")) for f in flags):
            raise Blocked("force push (use --force-with-lease on your own work branch)")
        if any(f.split("=")[0] in ("--mirror", "--prune", "--all", "--branches", "--tags", "--follow-tags", "--no-verify",
                                   "--exec", "--receive-pack", "--repo") for f in flags) or "-n" in flags and False:
            raise Blocked("pushing many branches or tags at once, or skipping the push checks; push your one work branch")
        refspecs = pos[1:]
        deleting = any(f in ("--delete", "-d") for f in flags)
        for r in [*pos[:1], *refspecs]:
            if opaque(r):
                raise Blocked(f"a push argument only the shell can expand ({r}) - write the branch name out")
        for r in refspecs:
            src, _, dst = r.lstrip("+").partition(":")
            if r in (":", "+:") or "*" in r or src.startswith("@") or dst.startswith("@"):
                raise Blocked("matching or pattern pushes can update protected branches; push `origin <your-branch>`")
            target = short(dst or src)
            if src in ("HEAD", "@", "") and not dst:
                target = self.branch_in(cwd, gopts)
            if dst.startswith("refs/tags/") or (not dst and src.startswith("refs/tags/")) or re.match(r"^v\d+(\.\d+)*([-+.](rc|alpha|beta|pre)\.?\d*)?$", target):
                raise Blocked("pushing tags: releases are tagged by the release workflow")
            if target in self.prot or target == "?":
                if deleting or r.startswith("+") or (":" in r and not src):
                    self.wipe()
                raise Blocked(f"pushing to {target}. Push your work branch and open a PR to {self.integ}")
        if not refspecs:
            cur = self.branch_in(cwd, gopts)
            if cur in self.prot or cur in ("?", "HEAD", ""):
                raise Blocked(f"pushing {cur or 'this checkout'} directly. Create a work branch and open a PR")

    def check_gh(self, argv: list):
        a, i = [], 1
        while i < len(argv):  # global options can come before the command: gh -R o/r pr merge 5
            x = argv[i]
            if x in ("-R", "--repo"):  # anywhere: gh pr --repo o/r merge 5
                i += 2
                continue
            if x.startswith(("--repo=", "-R=")) or (x.startswith("-R") and len(x) > 2):
                i += 1
                continue
            a.append(x)
            i += 1
        if a[:1] == ["repo"] and len(a) > 1 and a[1] in ("delete", "archive", "rename", "edit", "unarchive", "set-default"):
            raise Blocked("changing, deleting, archiving or renaming the repository")
        if a[:1] in (["alias"], ["extension"], ["ext"]) and len(a) > 1 and a[1] in ("set", "import", "install", "upgrade",
                                                                                   "exec"):
            raise Blocked("gh aliases and extensions hide what a later gh command really does")
        if a[:1] == ["auth"] and len(a) > 1 and a[1] in ("token", "status", "refresh", "login", "logout", "setup-git",
                                                          "switch"):
            if a[1] != "status" or any(x in ("-t", "--show-token") for x in a):
                raise Blocked("gh sign-in commands print or change credentials")
        if a[:1] in (["secret"], ["variable"], ["ruleset"], ["workflow"], ["release"], ["cache"], ["codespace"]) and \
                len(a) > 1 and a[1] not in ("list", "view", "ls", "check"):
            raise Blocked(f"`gh {a[0]} {a[1]}` changes the repository's settings, releases or workflows (owner only)")
        if a[:2] == ["pr", "review"] and any(x in ("--approve", "-a") for x in a):
            raise Blocked("approving a PR on GitHub: agents never approve; the kit records approvals (just approve)")
        if a[:2] == ["pr", "edit"] and any(x.startswith("--base") or x == "-B" for x in a):
            self.base_edits = True
        if a[:2] == ["pr", "ready"] and False:
            pass
        if a[:1] == ["api"]:
            self.check_gh_api(a[1:])
        if a[:2] == ["pr", "merge"]:
            if self.mode == "dev":
                raise Blocked("merging PRs (only the tech lead or the manager merges, with `just ship <pr>`)")
            raise Blocked("`gh pr merge` merges without pinning the checked commit. Use `just ship <pr>` (it runs "
                          "merge-check and merges exactly the commit it checked)")

    def check_gh_api(self, a: list):
        method, fields, path = "", False, ""
        i = 0
        while i < len(a):
            x = a[i]
            if x in ("-X", "--method") and i + 1 < len(a):
                method = a[i + 1].upper()
                i += 2
                continue
            if x.startswith("--method="):
                method = x.split("=", 1)[1].upper()
            elif x.startswith("-X") and len(x) > 2:
                method = x[2:].lstrip("=").upper()
            elif x in ("-f", "-F", "--field", "--raw-field", "--input") or x.startswith(("--field=", "--raw-field=",
                                                                                          "--input=")) or \
                    re.match(r"^-[fF].", x):
                fields = True
                if x in ("-f", "-F", "--field", "--raw-field", "--input"):
                    i += 2
                    continue
            elif x in ("-H", "--header", "-q", "--jq", "-t", "--template", "--cache", "--hostname", "-p", "--preview"):
                i += 2
                continue
            elif not x.startswith("-") and not path:
                path = urllib.parse.unquote(urllib.parse.unquote(x))
            i += 1
        if path.strip("/").lower() == "graphql":
            raise Blocked("GraphQL calls can merge or change anything. Use the kit commands or a read-only `gh` command")
        writing = method in ("POST", "PUT", "PATCH", "DELETE") or (fields and method != "GET")
        if writing:
            raise Blocked(f"a `gh api` call that changes GitHub ({method or 'POST'} {path}). Agents only read through "
                          "gh api; merges, branches and settings go through the kit commands or the owner")


    def check_lead_only(self, argv: list):
        for recipe in kit_recipes(argv, self.root):
            if recipe in LEAD_ONLY:
                raise Blocked("merging, promoting or changing branch setup (tech lead / user only)")


# ----------------------------------------------------------------------------------------------- recipes and roles
_JUST_PARAMS = {}


def just_params(root: pathlib.Path) -> dict:
    """recipe -> (fixed parameter count, takes the rest) from the main justfile."""
    key = str(root)
    if key not in _JUST_PARAMS:
        out = {}
        try:
            text = (root / "justfile").read_text(errors="replace")
        except OSError:
            text = ""
        for m in re.finditer(r"(?m)^@?([A-Za-z_][\w-]*)((?:[ \t]+[^:\n]*?)?)[ \t]*:(?!=)", text):
            params = re.findall(r"""([*+$]?[A-Za-z_][\w-]*)(?:=(?:"[^"]*"|'[^']*'|\S+))?""", m.group(2))
            fixed = [p for p in params if not p.startswith(("*", "+"))]
            out[m.group(1)] = (len(fixed), any(p.startswith(("*", "+")) for p in params))
        _JUST_PARAMS[key] = out
    return _JUST_PARAMS[key]


JUST_BOOL = {"--unstable", "-v", "--verbose", "-q", "--quiet", "-n", "--dry-run", "--highlight", "--no-highlight",
             "--yes", "--timestamp", "--check", "--clear-shell-args", "--no-deps", "--no-dotenv", "--explain",
             "--no-aliases", "-g", "--global-justfile", "--one", "--ceiling", "--allow-missing", "--man", "--fmt",
             "--changelog", "--choose", "--dump", "-e", "--edit", "--groups", "--init", "-l", "--list", "--summary",
             "--variables", "-u", "--unsorted", "--shell-command", "--version", "-V", "--help", "-h", "--completions"}


def just_command(argv: list):
    """The command `just --command X` / `just -c X` would run, or None."""
    i = 1
    while i < len(argv) and argv[i].startswith("-"):
        o = argv[i].split("=", 1)[0]
        if o in ("--command", "-c"):
            rest = argv[i + 1:] if "=" not in argv[i] else [argv[i].split("=", 1)[1], *argv[i + 1:]]
            return shlex.join(rest)
        i += 3 if o == "--set" else (2 if o in JUST_OPTS_WITH_ARG and "=" not in argv[i] else 1)
    return None


def just_recipes(argv: list, root: pathlib.Path) -> list:
    """Every recipe a `just` command line would run (just runs several when the first takes no arguments)."""
    i = 1
    while i < len(argv) and (argv[i].startswith("-") or re.match(r"^[A-Za-z_][\w-]*=", argv[i])):
        o = argv[i].split("=", 1)[0]
        if argv[i].startswith("-"):
            i += 3 if o == "--set" else (2 if o in JUST_OPTS_WITH_ARG and "=" not in argv[i] else 1)
        else:
            i += 1  # NAME=value overrides a variable
    params, out = just_params(root), []
    while i < len(argv):
        r = argv[i].split("::")[-1]
        out.append(r)
        if r not in params:
            break
        fixed, rest = params[r]
        if rest:
            break
        i += 1 + fixed
    return out


def kit_recipes(argv: list, root: pathlib.Path) -> list:
    """The kit commands a command line runs: `just <recipe>...`, `python3 <any .py> <sub>`, `./kit.py <sub>`, `-m kit`."""
    name = os.path.basename(argv[0]) if argv else ""
    if name == "just":
        return just_recipes(argv, root)
    if name.endswith(".py"):
        rest = [a for a in argv[1:] if not a.startswith("-")]
        return rest[:1]
    if re.match(r"^(python|pypy)[\d.]*$", name):
        i = 1
        while i < len(argv):
            a = argv[i]
            if a == "-m" and i + 1 < len(argv):
                rest = [x for x in argv[i + 2:] if not x.startswith("-")]
                return rest[:1]
            if a in ("-W", "-X", "--check-hash-based-pycs") and i + 1 < len(argv):
                i += 2
                continue
            if a.startswith("-") and a != "-":
                i += 1
                continue
            rest = [x for x in argv[i + 1:] if not x.startswith("-")]  # the script (a file or - for stdin), then its sub
            return rest[:1]
        return []
    return []


def recipe_of(argv: list) -> str:
    name = os.path.basename(argv[0]) if argv else ""
    if name == "just":
        i = 1
        while i < len(argv) and (argv[i].startswith("-") or re.match(r"^[A-Za-z_][\w-]*=", argv[i])):
            o = argv[i].split("=", 1)[0]
            i += (3 if o == "--set" else (2 if o in JUST_OPTS_WITH_ARG and "=" not in argv[i] else 1)) \
                if argv[i].startswith("-") else 1
        return argv[i] if i < len(argv) else ""
    if name.startswith("python") or name == "kit.py" or argv[0].endswith("kit.py"):
        idx = next((i for i, x in enumerate(argv) if x.endswith("kit.py")), None)
        return argv[idx + 1] if idx is not None and idx + 1 < len(argv) else ""
    return ""


MAIN_ONLY = {"answered", "ask-owner", "set", "owner-ok", "agents-sync", "agents-settings", "new-agent", "work-mode",
             "budget-task", "records-pr", "promote", "setup-branches", "protect-branches", "export-kit", "kit-merge"}
LEAD_ROLE = {"approve": ("tech-lead",), "verify-fixes": ("tech-lead",)}
MAIN_OR_LEAD = {"merge", "ship", "triage"}
REVIEW_OWNERS = {"code": ("code-reviewer", "combined-reviewer"), "security": ("security-reviewer", "combined-reviewer"),
                 "tests": ("tester",)}
SPAWNS = re.compile(r"subprocess|os\.(system|popen|exec|spawn|fork|posix_spawn)|\bpty\b|child_process|exec(Sync|File)?\s*\(|"
                    r"spawn(Sync)?\s*\(|\bsystem\s*\(|\bpopen\b|\bqx\b|`|Deno\.(run|Command)|Bun\.(spawn|\$)|shell_exec|"
                    r"passthru|proc_open|runpy|importlib|__import__|\bexec\s*\(|\beval\s*\(|do shell script|Process\.|"
                    r"ctypes|multiprocessing|IO\.popen|Open3|%x|spawn\b|\$\(|\bfork\b", re.I)


def role_problem(argv: Cmd, caller: str, is_main: bool, root: pathlib.Path) -> str:
    """Why this caller may not run this kit command (empty = fine)."""
    if not is_main and argv and os.path.basename(argv[0]) in ("git", "gh") and any("agents-records-" in a for a in argv):
        return ("branches named docs/agents-records-* skip review: only the manager's `just records-pr` makes them; "
                "use your own branch name")
    for rec in kit_recipes(argv, root):
        if "$" in rec or "`" in rec:
            return f"a kit command named by a variable ({rec}) - write the command out"
        who = caller if caller else "manager"
        if rec in MAIN_ONLY and not is_main:
            return (f"`{rec}` is the manager's own command (main session only: it records the owner's decisions or "
                    "changes the team's setup); tell the manager instead")
        if rec in LEAD_ROLE and who not in LEAD_ROLE[rec]:
            return f"`{rec}` is the tech lead's command; tell the tech lead (or the manager) instead"
        if rec in MAIN_OR_LEAD and not (is_main or who == "tech-lead"):
            return f"`{rec}` is run by the manager or the tech lead only"
        if rec == "save-review":
            words = [a for a in argv[argv.index(rec) + 1:] if not a.startswith("-")] if rec in argv else \
                [a for a in argv[2:] if not a.startswith("-")]
            stem = re.sub(r"(-\d+)?\.md$", "", os.path.basename(words[0])) if words else ""
            stem = "tests" if stem.startswith("tests") else stem
            owners = REVIEW_OWNERS.get(stem) or tuple(d.get("agent") for d in stack_of(root).get("domain_reviews") or []
                                                      if re.sub(r"\.md$", "", d.get("file", "")) == stem) or ()
            if owners and stem != "tests":
                owners = (*owners, "combined-reviewer")
            if owners and who not in owners:
                return f"`{stem}.md` is written by {', '.join(sorted(set(owners)))} only; each reviewer saves its own report"
        if rec == "envelope" and "--save" in argv and not (is_main or who == "combined-reviewer"):
            return "`envelope --save` records the combined review; only the manager or the combined-reviewer runs it"
    return ""


def human_only_problem(argv: Cmd, root: pathlib.Path) -> str:
    st = stack_of(root)
    recipes = set(st.get("human_only_recipes") or [])
    name = os.path.basename(argv[0]) if argv else ""
    if name == "just" and recipes & set(just_recipes(argv, root)):
        return f"`just {' '.join(sorted(recipes & set(just_recipes(argv, root))))}` is for the owner only (it uses live data, keys or the real account)"
    words = [a.strip("'\"") for a in argv]
    for seq in st.get("human_only_words") or []:
        if seq and seq[0] in words:
            at = words.index(seq[0])
            if all(w in words[at + 1:] for w in seq[1:]):
                return f"`{' '.join(seq)}` is for the owner only"
    bins = st.get("agent_cli_binaries") or {}
    names, need = bins.get("names") or [], bins.get("require") or []
    if names and need and any(name == n or name.startswith(n + "-") or name == n.split("-")[0] for n in names):
        joined = " ".join(words)
        if " ".join(need) not in joined:
            return (f"running {name} directly: agents run the app only on fixtures (`just cli-fixture ...`), never on "
                    "the real configuration or data")
    return ""


# ----------------------------------------------------------------------------------------------- rule files
RULE_FILES = (".agents/team.md", ".agents/stack.json", ".agents/owner-rules.md", ".agents/owner-questions.md",
              ".agents/owner-input/**", ".claude/settings.json", ".claude/settings.local.json", ".claude/hooks/**",
              ".claude/agents/**", ".claude/kit/**", ".claude/skills/**", "justfile", "AGENT-SETTINGS.md", "CLAUDE.md",
              ".mcp.json")
GIT_FILES = ("hooks/**", "config", "config.worktree", "kit-*", "info/**", "worktrees/*/config.worktree")
HOME_FILES = (".claude/settings.json", ".claude/settings.local.json", ".claude/projects/**", ".claude.json",
              ".gitconfig", ".config/git/**", ".claude/hooks/**", ".claude/agents/**", ".claude/CLAUDE.md")
ASK_FILES = (".agents/team.md", ".agents/stack.json", ".agents/owner-rules.md", ".claude/agents/**", ".claude/skills/**",
             "AGENT-SETTINGS.md", "CLAUDE.md")  # the manager may change these when the owner says yes in the prompt


def resolve(path: str, cwd: str) -> pathlib.Path:
    p = os.path.expanduser(path)
    p = p if os.path.isabs(p) else os.path.join(cwd or ".", p)
    try:
        return pathlib.Path(os.path.realpath(p))
    except OSError:
        return pathlib.Path(os.path.normpath(p))


def _match(rel: str, pats) -> bool:
    return any(fnmatch.fnmatchcase(rel, p) or (p.endswith("/**") and (rel == p[:-3] or rel.startswith(p[:-2])))
               for p in pats)


def rule_file(path: pathlib.Path, main: pathlib.Path, caller: str) -> str:
    """'' or the protected area this resolved path is in. Worktrees are ordinary work: only the live files count."""
    s = path.as_posix()
    roots = []
    for base in {main, pathlib.Path(os.path.realpath(main))}:
        roots.append(base.as_posix().rstrip("/"))
    for r in roots:
        if s == r or s.startswith(r + "/"):
            rel = s[len(r) + 1:]
            if rel.startswith(".claude/worktrees/"):
                inner = rel.split("/", 3)[3] if rel.count("/") >= 3 else ""
                m = re.match(r"^\.claude/agent-memory(?:-local)?/([^/]+)/", inner)
                if m and m.group(1) != (caller or "manager"):
                    return rel  # another agent's notes travel to the main checkout with notes-sync
                return ""
            if rel.startswith(".git/"):
                return ".git/" + rel[5:] if _match(rel[5:], GIT_FILES) else ""
            if _match(rel, RULE_FILES):
                return rel
            m = re.match(r"^\.claude/agent-memory(?:-local)?/([^/]+)/", rel)
            if m and m.group(1) != (caller or "manager"):
                return rel
    common = git_common(main)
    if common and (s == common or s.startswith(common + "/")):
        rel = s[len(common) + 1:]
        return ".git/" + rel if _match(rel, GIT_FILES) else ""
    home = os.path.realpath(os.path.expanduser("~"))
    if s.startswith(home + "/") and _match(s[len(home) + 1:], HOME_FILES):
        return "~/" + s[len(home) + 1:]
    return ""


_COMMON = {}


def git_common(main: pathlib.Path) -> str:
    k = str(main)
    if k not in _COMMON:
        try:
            c = subprocess.run(["git", "rev-parse", "--path-format=absolute", "--git-common-dir"], cwd=main,
                               capture_output=True, text=True, timeout=10).stdout.strip()
        except Exception:  # noqa: BLE001
            c = ""
        _COMMON[k] = os.path.realpath(c) if c else ""
    return _COMMON[k]


WRITERS = {"tee", "cp", "mv", "install", "ln", "rm", "truncate", "touch", "chmod", "chown", "rsync", "dd", "unlink",
           "shred", "patch", "rmdir", "mkdir", "unzip", "tar", "ditto", "cpio", "split", "csplit", "sponge", "ed", "ex",
           "vi", "vim", "nvim", "nano", "emacs", "code", "open", "xattr", "setfacl", "chflags", "mktemp", "curl", "wget"}
EDIT_FLAGS = {"sed": ("-i", "--in-place", "-I"), "perl": ("-i", "-pi", "-i.bak"), "ruby": ("-i",), "gsed": ("-i",)}
PATHISH = re.compile(r"team\.md|stack\.json|owner-(rules|questions|input)|settings(\.local)?\.json|\.claude/(hooks|kit|agents|"
                     r"skills|projects|agent-memory)|justfile|AGENT-SETTINGS|CLAUDE\.md|\.git/|kit-(owner|review|ref)|"
                     r"hookspath|\.claude\.json|\.gitconfig|\.mcp\.json", re.I)


def write_targets(argv: Cmd, raw_redirects: list) -> list:
    """Paths a simple command would write (best effort; interpreters and scripts are judged separately)."""
    name = os.path.basename(argv[0]) if argv else ""
    out = list(raw_redirects)
    args = [a for a in argv[1:] if not a.startswith("-")]
    if name in ("cp", "install", "ln", "rsync", "ditto", "scp") and len(args) >= 2:
        tdir = [argv[i + 1] for i, a in enumerate(argv[:-1]) if a in ("-t", "--target-directory")]
        out += tdir or [args[-1]]  # copying FROM a rule file is fine; only the destination is written
        out += [a.split("=", 1)[1] for a in argv[1:] if a.startswith("--target-directory=")]
    elif name == "tar":
        mode = next((a for a in argv[1:] if not a.startswith("--")), "")
        if "x" in mode.lstrip("-") or "--extract" in argv or "--get" in argv:
            cdir = [argv[i + 1] for i, a in enumerate(argv[:-1]) if a in ("-C", "--directory")]
            out += cdir or ["."]
        fi = [argv[i + 1] for i, a in enumerate(argv[:-1]) if a in ("-f", "--file") or re.match(r"^-?[a-zA-Z]*f$", a)]
        if "c" in mode.lstrip("-") or "r" in mode.lstrip("-") or "u" in mode.lstrip("-") or "--create" in argv:
            out += fi
    elif name in WRITERS:
        out += args if name not in ("curl", "wget") else [argv[i + 1] for i, a in enumerate(argv[:-1])
                                                          if a in ("-o", "--output", "-O", "--output-document")]
        out += [a.split("=", 1)[1] for a in argv[1:] if a.startswith(("of=", "--target-directory=", "--output="))]
    elif name in ("sort", "shuf") and any(a == "-o" or a.startswith(("-o", "--output")) for a in argv[1:]):
        out += [argv[i + 1] for i, a in enumerate(argv[:-1]) if a == "-o"] + \
            [a[2:] for a in argv[1:] if a.startswith("-o") and len(a) > 2] + \
            [a.split("=", 1)[1] for a in argv[1:] if a.startswith("--output=")]
    elif name == "uniq" and len(args) >= 2:
        out.append(args[1])
    elif name in ("gzip", "gunzip", "bzip2", "bunzip2", "xz", "unxz", "zstd", "lz4", "compress", "pigz"):
        out += args
    elif name in ("awk", "gawk") and any(a in ("-i", "--include") and argv[i + 1:i + 2] == ["inplace"]
                                         for i, a in enumerate(argv)):
        out += args[1:]
    elif name in ("sed", "gsed") and any(re.search(r"(^\s*|[;{}\n]\s*|/[gpIiMme0-9]*)w\s+(\S+)", a) for a in argv[1:]):
        out += [m.group(2) for a in argv[1:] for m in re.finditer(r"(^\s*|[;{}\n]\s*|/[gpIiMme0-9]*)w\s+(\S+)", a)]
    elif name in EDIT_FLAGS and any(a.startswith(EDIT_FLAGS[name]) or re.match(r"^-[a-zA-Z]*i", a) for a in argv[1:]):
        out += args
    elif name == "git":
        sub, gargs, _, _ = git_parts(argv)
        if sub in ("checkout", "restore", "apply", "mv", "rm", "am", "stash", "clean", "reset", "read-tree",
                   "checkout-index", "worktree", "config", "init", "clone"):
            out += [a for a in gargs if not a.startswith("-")] or ["."]
    return out


REDIRECT = re.compile(r"(?:^|[^<>&0-9])(?:[0-9]*|&)>>?[|&]?\s*([^\s;&|()<>]+)")


def redirects(segment: str) -> list:
    """Files a redirection writes. `>&2`/`2>&1` copy a stream; `>& file` and `&> file` write the file."""
    return [w for w in (m.group(1).strip("'\"") for m in REDIRECT.finditer(segment)) if not re.fullmatch(r"[0-9]+|-", w)]


def rule_dir(path: pathlib.Path, main: pathlib.Path, caller: str) -> str:
    """'' or the rule files inside a folder a command replaces wholesale (`git checkout X -- .agents`, `rm -r .claude`)."""
    s, roots = path.as_posix().rstrip("/"), {main.as_posix().rstrip("/"), os.path.realpath(main).rstrip("/")}
    for r in roots:
        if s == r:
            return "the whole main checkout (rule files included)"
        if s.startswith(r + "/"):
            rel = s[len(r) + 1:]
            if rel.startswith(".claude/worktrees/"):
                return ""
            if any(p.startswith(rel + "/") for p in RULE_FILES) or rel in (".git", ".claude/agent-memory"):
                return rel + "/ (rule files inside)"
    return ""


def bash_rule_writes(cmd: str, cwd: str, main: pathlib.Path, caller: str) -> str:
    """'' or why this shell command would change a live rule file."""
    text, bodies = scan(cmd)
    cur = cwd
    segs = re.split(r"&&|\|\||;|\n|\|", text)
    for seg in segs:
        mcd = re.match(r"^\s*(?:cd|pushd)\s+(\S+)\s*$", seg)
        if mcd:
            k = known_path(mcd.group(1).strip("'\""), main, cur)
            cur = UNKNOWN_DIR if k is None or cur == UNKNOWN_DIR and not os.path.isabs(k) else str(resolve(k, cur))
            continue
        for t in redirects(seg):
            if t.startswith("/dev/") or t == "&1" or t == "&2":
                continue
            k = known_path(t, main, cur)
            if k is None or (cur == UNKNOWN_DIR and not os.path.isabs(k)):
                if PATHISH.search(t):
                    return t
                continue
            hit = rule_file(resolve(k, cur), main, caller)
            if hit:
                return hit
    cur = cwd
    for c in simple_commands(cmd):
        name = os.path.basename(c[0]) if c else ""
        if name in ("cd", "pushd") and len(c) > 1:
            k = known_path(c[1], main, cur)
            cur = UNKNOWN_DIR if k is None or cur == UNKNOWN_DIR and not os.path.isabs(k) else str(resolve(k, cur))
            continue
        base = c.cwd and str(resolve(c.cwd, cur)) or cur
        if name == "git":
            sub, gargs, gcwd, gopts = git_parts(c)
            if gcwd:
                k = known_path(gcwd, main, base)
                base = UNKNOWN_DIR if k is None else str(resolve(k, base))
            if any(o.startswith("--work-tree") or o.startswith("--git-dir") for o in gopts):
                return "a git command aimed at another work tree or git folder (--work-tree/--git-dir)"
            folder = (sub in ("checkout", "restore", "reset", "stash", "clean", "read-tree", "checkout-index") and
                      any(a in (".", "*", ":/") or a.endswith("/") for a in gargs)) or (sub == "reset" and "--hard" in gargs)
            if base == UNKNOWN_DIR and (folder or write_targets(c, [])):
                return "a git command that restores files in a folder only the shell knows"
            for t in write_targets(c, []):
                if base != UNKNOWN_DIR and not opaque(t):
                    hit = rule_dir(resolve(t, base), main, caller)
                    if hit:
                        return hit
            if folder and base != UNKNOWN_DIR:
                hit = rule_dir(resolve(".", base), main, caller) if any(a in (".", "*", ":/") for a in gargs) or \
                    "--hard" in gargs else ""
                if hit:
                    return hit
            if sub in ("switch", "checkout") and caller not in ("", "manager") and base != UNKNOWN_DIR and \
                    str(resolve(".", base)) in (str(main), os.path.realpath(main)) and \
                    team_row(main, "work_mode", "worktrees") != "in-place" and "--" not in gargs[1:] and \
                    [a for a in gargs if not a.startswith("-")][:1] and len([a for a in gargs if not a.startswith("-")]) == 1:
                return "switching the main checkout's branch (its live rule files come from that branch)"
        for t in write_targets(c, []):
            if base == UNKNOWN_DIR and not os.path.isabs(os.path.expanduser(t)):
                if PATHISH.search(t) or name in ("rm", "mv", "cp", "rsync", "tar", "unzip"):
                    return f"{t} in a folder only the shell knows (a variable in cd)"
                continue
            if name in ("rm", "mv", "cp", "rsync", "tar", "unzip", "ditto", "install", "ln") and not opaque(t):
                hit = rule_dir(resolve(t, base), main, caller)
                if hit:
                    return hit
            if opaque(t):
                if PATHISH.search(t) or name in ("rm", "mv", "cp", "tee", "ln", "rsync", "install") and \
                        re.search(r"^[*?\[{]|/[*?\[{]", t):
                    for g in _glob(t, base):
                        hit = rule_file(resolve(g, base), main, caller)
                        if hit:
                            return hit
                    if PATHISH.search(t):
                        return t
                continue
            hit = rule_file(resolve(t, base), main, caller)
            if hit:
                return hit
        code = c.inline
        if code and PATHISH.search(code) and re.search(r"open\s*\(|write|unlink|rename|replace|remove|rmtree|copy|move|"
                                                       r"truncate|chmod|symlink|>\s*['\"]|fs\.|File\.|Path\(", code):
            return "a rule file named in inline code"
    return ""


def _glob(pattern: str, cwd: str) -> list:
    import glob as g
    p = os.path.expanduser(pattern)
    p = p if os.path.isabs(p) else os.path.join(cwd or ".", p)
    try:
        return g.glob(p, recursive=True, include_hidden=True)[:2000]
    except TypeError:  # python < 3.11
        return g.glob(p, recursive=True)[:2000]


# ----------------------------------------------------------------------------------------------- manager / queue
BULKY = re.compile(r"(^|/)(Cargo\.lock|package-lock\.json|pnpm-lock\.yaml|yarn\.lock|poetry\.lock|uv\.lock|go\.sum|"
                   r"Gemfile\.lock|composer\.lock|[^/]+\.min\.(js|css)|[^/]+\.map|[^/]+\.snap)$|(^|/)(generated|dist|target)/")
SUMMARY_FLAGS = {"--stat", "--shortstat", "--numstat", "--name-only", "--name-status", "--dirstat", "--summary", "--quiet",
                 "--exit-code", "--check", "--oneline", "--format", "--pretty"}
PATCH_FLAGS = {"-p", "--patch", "-u", "--patch-with-stat", "--patch-with-raw", "--cc", "-W", "--function-context",
               "--word-diff", "--color-words", "--full-diff", "--raw", "--binary", "--ext-diff", "-L"}
MANAGER_HINT = ("the manager's conversation is re-sent on every step, so raw diffs and lock/generated files stay out of it. "
                "Use `git diff --stat`, `just review-plan <pr>` (sizes and needed reviews), `just status`, or let the "
                "reviewers read the diff")


def check_manager(argv: list):
    name = os.path.basename(argv[0])
    if name == "git":
        sub, args, _, _ = git_parts(argv)
        flags = {a.split("=")[0] for a in args if a.startswith("-")}
        patch = bool(flags & PATCH_FLAGS) or any(re.match(r"^-U\d*$|^--unified", a) for a in args)
        if sub in ("format-patch", "difftool", "range-diff", "whatchanged") and not (sub == "whatchanged" and not patch):
            raise Blocked(f"`git {sub}` prints whole patches in the manager - {MANAGER_HINT}")
        if sub == "cat-file" and any(":" in a and BULKY.search(a.split(":", 1)[1]) for a in args):
            raise Blocked(f"reading a lock/generated file in the manager - {MANAGER_HINT}")
        if flags & SUMMARY_FLAGS and not patch:
            return
        refs = [a for a in args if not a.startswith("-")]
        if sub == "show" and refs and all(":" in r for r in refs) and not patch:  # git show <ref>:<path> reads one file
            if any(BULKY.search(r.split(":", 1)[1]) for r in refs):
                raise Blocked(f"reading a lock/generated file in the manager - {MANAGER_HINT}")
            return
        if sub in ("diff", "show") or (sub in ("log", "whatchanged", "stash") and patch):
            raise Blocked(f"`git {sub}` with full patches in the manager - {MANAGER_HINT}")
    if name == "gh" and argv[1:3] == ["pr", "diff"] and ("--name-only" not in argv or "--patch" in argv):
        raise Blocked(f"`gh pr diff` in the manager - {MANAGER_HINT}")
    if name == "gh" and argv[1:2] == ["api"] and re.search(r"application/vnd\.github(\.v3)?\.(diff|patch)", " ".join(argv)):
        raise Blocked(f"a raw diff through gh api in the manager - {MANAGER_HINT}")
    if name in ("cat", "less", "more", "head", "tail", "bat", "sed", "awk", "rg", "grep", "nl", "strings", "xxd", "od",
                "jq", "yq", "cut", "sort", "uniq", "tac") and any(BULKY.search(a) for a in argv[1:] if not a.startswith("-")):
        raise Blocked(f"reading a lock/generated file in the manager - {MANAGER_HINT}")


HEAVY_CARGO = {"build", "b", "test", "t", "nextest", "clippy", "check", "c", "run", "r", "bench", "doc", "llvm-cov",
               "mutants", "insta", "install", "rustc", "fix", "miri", "watch", "expand", "publish", "nt", "n", "rustdoc",
               "fuzz", "udeps", "careful", "hack", "tarpaulin", "criterion", "binstall", "make", "xtask", "zigbuild",
               "leptos", "tauri", "dist", "package"}
CARGO_LIGHT = {"fmt", "tree", "metadata", "version", "help", "locate-project", "pkgid", "search", "verify-project",
               "read-manifest", "deny", "audit", "outdated", "machete", "sort", "info", "config", "owner", "login", "logout",
               "yank", "report", "clean", "update", "generate-lockfile", "fetch", "vendor", "add", "remove", "new", "init",
               "set-version", "upgrade", "license", "about", "cache", "sweep"}
HEAVY_JS_WORDS = {"test", "test:ci", "typecheck", "build", "e2e", "tsc", "vitest", "playwright", "jest", "t", "tst", "it",
                  "cit", "install-test", "lint", "check"}
JS_RUNNERS = {"pnpm", "npm", "yarn", "bun", "npx", "pnpx", "bunx", "deno"}
HEAVY_TOOLS = {"tsc", "vitest", "playwright", "jest", "rustc", "vite", "esbuild", "webpack", "rollup", "turbo", "nx",
               "tsup", "swc", "parcel", "rspack", "next", "astro", "svelte-kit", "cargo-nextest", "wasm-pack", "trunk",
               "make", "gmake", "ninja", "bazel", "bazelisk", "gradle", "mvn", "cmake", "maturin"}
OWNER_ONLY = {"answered", "ask-owner"}
OWNER_FILES = (".agents/owner-questions.md",)  # what `answered` writes; only the kit writes it
CARGO_OPTS_WITH_ARG = {"--manifest-path", "--config", "--color", "-C", "-Z", "--target-dir", "--explain", "-j", "--jobs",
                       "-p", "--package", "--target", "--features", "-F", "--profile", "--bin", "--example", "--test",
                       "--bench", "--message-format", "--lockfile-path"}
HEAVY_NAMES = r"cargo|cargo-[\w-]+|rustc|pnpm|npm|yarn|bun|bunx|npx|pnpx|deno|tsc|vitest|playwright|jest|vite|esbuild"
QUEUE_HINT = ("every build and test waits its turn for a build slot (team.md heavy_builds_at_once), so parallel agents "
              "never build at the same time. Run it as `just cargo <args>` (cargo) or `just slot <command>` (anything else), "
              "or use `just gate` / `just test`")


def cargo_sub(argv: list) -> str:
    i = 1
    while i < len(argv):
        a = argv[i]
        if a.startswith("+"):
            i += 1
        elif a.startswith("-"):
            i += 2 if a in CARGO_OPTS_WITH_ARG else 1  # --manifest-path x test: x is not the subcommand
        else:
            return a
    return ""


def check_queue(argv: Cmd, caller: str):
    if not argv:
        return
    name = os.path.basename(argv[0])
    if recipe_of(argv) in OWNER_ONLY and caller and caller != "manager":
        raise Blocked("only the manager's main session records or asks the owner's questions (the owner's answer must "
                      "come from the owner); tell the manager instead")
    if argv.slotted:
        return  # already queued in a build slot
    if name.startswith("cargo-") and name != "cargo-fmt":  # cargo-nextest, cargo-llvm-cov ... called directly
        raise Blocked(f"`{name}` outside the build queue - {QUEUE_HINT}")
    if name == "cargo":
        sub = cargo_sub(argv)
        if sub and (sub in HEAVY_CARGO or sub not in CARGO_LIGHT):
            raise Blocked(f"`cargo {sub}` outside the build queue - {QUEUE_HINT}")
    elif name in ("node", "nodejs") and any(re.sub(r"\.[cm]?js$", "", os.path.basename(a)) in HEAVY_TOOLS for a in argv[1:3]):
        raise Blocked(f"`{' '.join(argv[:3])}` outside the build queue - {QUEUE_HINT}")
    elif name in JS_RUNNERS:
        words = {a.split("/")[-1] for a in argv[1:] if not a.startswith("-")}
        if name in ("npx", "pnpx", "bunx") or words & (HEAVY_JS_WORDS | HEAVY_TOOLS) or \
                any(w.startswith("test:") for w in words) or (name == "deno" and words & {"test", "bench", "compile", "check"}):
            raise Blocked(f"`{name} {' '.join(argv[1:4])}` outside the build queue - {QUEUE_HINT}")
    elif name in HEAVY_TOOLS:
        raise Blocked(f"`{name}` outside the build queue - {QUEUE_HINT}")


def kit_module(root: pathlib.Path):
    import importlib.util
    os.environ.setdefault("KIT_ROOT", str(root))
    spec = importlib.util.spec_from_file_location("kit_engine", root / ".claude" / "kit" / "kit.py")
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


def ask(reason: str) -> int:
    """Let Claude Code ask the owner (a permission prompt only a person can answer)."""
    print(json.dumps({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "ask",
                                             "permissionDecisionReason": reason}}))
    return 0


def block(label: str, why: str) -> int:
    print(f"Blocked by {label}: {why}.", file=sys.stderr)
    return 2


# ----------------------------------------------------------------------------------------------- modes
def queue_mode(data: dict, root: pathlib.Path, caller: str, is_main: bool) -> int:
    main = main_checkout(root)
    tool = data.get("tool_name") or "Bash"
    ti = data.get("tool_input") or {}
    if tool in ("Edit", "Write", "MultiEdit", "NotebookEdit"):
        path = str(ti.get("file_path") or ti.get("notebook_path") or "")
        if not path:
            return 0
        cwd = data.get("cwd") or str(root)
        hit = rule_file(resolve(path, cwd), main, caller if not is_main else "manager")
        if hit and (hit.endswith(OWNER_FILES) or hit.startswith(".agents/owner-input")):
            return block("rule-file guard", "the owner's questions and answers are written only by the kit (`just "
                         "ask-owner`, `just answered --quote`); tell the manager instead")
        if hit and switch_on(main, "protect_rule_files"):
            if is_main and _match(hit, ASK_FILES):
                return ask(f"The manager wants to change {hit}, one of the team's rule files. Approve only if you asked "
                           "for this change.")
            return block("rule-file guard", f"{hit} is a live rule file (settings, hooks, kit, the owner's rules, other "
                         "agents' notes). Agents never change it; changes go on a branch through a PR the owner approves, "
                         "or the owner makes them (team.md protect_rule_files)")
        return 0
    if tool != "Bash":
        return 0
    cmd = ti.get("command") or ""
    try:
        cmds = simple_commands(cmd)
    except Unreadable as e:
        if re.search(rf"\b({HEAVY_NAMES}|just|kit|git|gh|python\w*|node|perl|ruby|bash|sh)\b", cmd):
            return block("command guard", f"the command can't be read safely ({e}); write it out plainly")
        return 0
    roles = switch_on(main, "role_commands")
    if switch_on(main, "protect_rule_files"):
        hit = bash_rule_writes(cmd, data.get("cwd") or str(root), main, caller if not is_main else "manager")
        if hit:
            return block("rule-file guard", f"this command would change {hit}, a live rule file. Agents never change "
                         "settings, hooks, the kit, the owner's rules or other agents' notes (team.md protect_rule_files)")
        if re.search(r"\bCLAUDE(CODE|_CODE_ENTRYPOINT)=|\benv\s+(-[a-zA-Z]*i|--ignore-environment)\b|\bunset\s+[^;&|\n]*CLAUDE|"
                     r"\benv\s+(-u\s*|--unset[= ])CLAUDE|\bexport\s+-n\s+CLAUDE", cmd):
            return block("command guard", "changing the variables that mark an agent's shell")
    limit = team_row(main, "heavy_builds_at_once", "1")
    if limit != "0" and re.search(rf"(\$\(|`)\s*((which|command\s+-v|type\s+-p)\s+)?({HEAVY_NAMES})\b", cmd) and not any(
            c.slotted for c in cmds):
        return block("build queue guard", f"a build or test inside $(...) or backticks - {QUEUE_HINT}")
    try:
        for c in cmds:
            if not c:
                continue
            if roles:
                if re.search(r"[$`]", c[0]) and not Guard.main_safe_var(c[0]):
                    raise Blocked(f"a command name only the shell knows ({c[0]}) - write the command out")
                why = role_problem(c, caller, is_main, main) or human_only_problem(c, main)
                if why:
                    raise Blocked(why)
                if c.inline and re.search(r"answered|ask_owner|owner[-_](questions|input|ok|said)|kit\.py|import\s+kit|"
                                          r"kit_engine|spec_from_file_location", c.inline):
                    raise Blocked("inline code that runs the kit or writes the owner's records; run the kit command itself")
                if c.inline and SPAWNS.search(c.inline):
                    raise Blocked("inline code that starts other programs hides them from the guards; run the command "
                                  "itself (or write a script file and run it through its recipe)")
                if os.path.basename(c[0]) == "just" and any(o.split("=")[0] in ("-f", "--justfile", "-d",
                                                                               "--working-directory", "--shell",
                                                                               "--shell-arg", "--set", "--dotenv-path",
                                                                               "--dotenv-filename", "-c", "--command")
                                                           for o in c[1:] if o.startswith("-")):
                    raise Blocked("just with another justfile, shell or command line - run the project's recipes as they are")
            if limit == "0" and recipe_of(c) not in OWNER_ONLY:
                continue  # no build limit set
            check_queue(c, caller)
    except Blocked as e:
        return block("build queue guard" if "build queue" in str(e) else "command guard", str(e))
    return 0


def scope_mode(data: dict, root: pathlib.Path, caller: str, dirs: list) -> int:
    """A coordinating or reviewing agent writes only under its own folders (Edit/Write: the resolved path, so `..` and
    links don't get out; Bash: redirections, copies and in-place edits)."""
    cwd = data.get("cwd") or str(root)
    main = main_checkout(root)
    allowed = [str(resolve(d, str(root))) for d in dirs] + [str(resolve(d, str(main))) for d in dirs]
    allowed += [str(resolve(f".claude/agent-memory/{caller}", str(main))), str(resolve(f".claude/agent-memory-local/{caller}",
                                                                                     str(main)))]
    ti = data.get("tool_input") or {}
    if data.get("tool_name") in ("Edit", "Write", "MultiEdit", "NotebookEdit") or (
            not data.get("tool_name") and (ti.get("file_path") or ti.get("notebook_path"))):
        path = str(ti.get("file_path") or ti.get("notebook_path") or "")
        if not path:
            return 0
        p = str(resolve(path, cwd))
        if any(p.startswith(a.rstrip("/") + "/") for a in allowed):
            return 0
        return block("write scope", f"this agent may only write under: {', '.join(dirs)} (plus its own notes); {path} is "
                     "outside. Source changes are made by developers - report it to the manager instead")
    if data.get("tool_name") not in (None, "Bash"):
        return 0
    cmd = ti.get("command") or ""
    repos = [str(resolve(".", str(root))), str(resolve(".", str(main)))]
    temps = ["/tmp", "/private/tmp", os.path.realpath(os.environ.get("TMPDIR", "/tmp")), "/dev"]
    try:
        text, _ = scan(cmd)
        cmds = simple_commands(cmd)
    except Unreadable as e:
        return block("write scope", f"the command can't be read safely ({e})")
    targets = []
    for seg in re.split(r"&&|\|\||;|\n|\|", text):
        targets += redirects(seg)
    cur = cwd
    bad = []
    for c in cmds:
        name = os.path.basename(c[0]) if c else ""
        if name == "cd" and len(c) > 1:
            cur = str(resolve(c[1], cur))
            continue
        for t in write_targets(c, []):
            bad.append((t, cur))
        if c.inline and re.search(r"open\s*\(.*['\"][wax]|write|unlink|rename|remove|rmtree|copy|move|fs\.", c.inline):
            return block("write scope", "inline code that writes files; this agent writes only its report (Write tool)")
        if name == "git":
            sub, _, _, _ = git_parts(c)
            if sub in ("commit", "push", "merge", "rebase", "reset", "checkout", "switch", "restore", "apply", "am",
                       "cherry-pick", "revert", "stash", "clean", "rm", "mv", "add", "worktree", "branch", "tag"):
                return block("write scope", f"`git {sub}`: this agent reads code; developers change it")
    bad += [(t, cwd) for t in targets]
    for t, base in bad:
        if t.startswith("/dev/") or t in ("&1", "&2", "-"):
            continue
        p = str(resolve(t, base))
        under = lambda roots: any(p == a or p.startswith(a.rstrip("/") + "/") for a in roots)
        if under(allowed) or (under(temps) and not under(repos)):
            continue
        return block("write scope", f"this agent may only write under: {', '.join(dirs)} (plus its own notes). "
                         f"{t} is outside. Source changes are made by developers - report it instead")
    return 0


def launch_mode(data: dict, root: pathlib.Path, caller: str, is_main: bool) -> int:
    ti = data.get("tool_input") or {}
    main = main_checkout(root)
    agent = (ti.get("subagent_type") or "").strip()
    if data.get("tool_name") in ("Agent", "Task"):
        if agent == "manager":
            return block("launch guard", "the manager is the main session only; a sub-agent named manager would get the "
                         "manager's rights. Do the step yourself or launch the role that owns it")
        team = {p.stem for p in (main / ".claude" / "agents").glob("*.md")}
        if team and agent not in team and not switch_on(main, "allow_builtin_agents", "no"):
            agent = agent or "general-purpose (no agent type given)"
            return block("launch guard", f"`{agent}` is not one of the team's agents ({', '.join(sorted(team - {'manager'}))}); "
                         "built-in agents skip the team's rules and notes (team.md allow_builtin_agents)")
    return 0


def main(argv: list) -> int:
    mode = argv[0] if argv else "branch"
    for_agent = argv[argv.index("--for") + 1] if "--for" in argv and argv.index("--for") + 1 < len(argv) else ""
    try:
        data = json.loads(sys.stdin.read() or "{}")
    except ValueError:
        print("Blocked by command guard: the hook input could not be read.", file=sys.stderr)
        return 2
    caller = data.get("agent_type") or ""
    is_main = not data.get("agent_id") and caller in ("", "manager")
    if for_agent and caller and caller != for_agent:  # agent-attached hooks can fire for other agents' calls
        return 0
    if for_agent == "manager" and not caller and data.get("agent_id"):
        return 0
    root = pathlib.Path(os.environ.get("CLAUDE_PROJECT_DIR") or data.get("cwd") or os.getcwd())
    if mode == "launch":
        return launch_mode(data, root, caller, is_main)
    if mode == "scope":
        dirs = [a for a in argv[1:] if a != "--for" and a != for_agent]
        return scope_mode(data, root, caller or for_agent, dirs)
    if mode == "manager" and data.get("tool_name") == "Read":
        path = (data.get("tool_input") or {}).get("file_path") or ""
        if BULKY.search(path):
            print(f"Blocked by manager guard: reading {os.path.basename(path)} - {MANAGER_HINT}.", file=sys.stderr)
            return 2
        return 0
    if mode == "queue":
        return queue_mode(data, root, caller, is_main)
    cmd = (data.get("tool_input") or {}).get("command") or ""
    if mode == "manager":
        try:
            for c in simple_commands(cmd):
                check_manager(c)
        except Unreadable:
            return 0
        except Blocked as e:
            print(f"Blocked by manager guard: {e}.", file=sys.stderr)
            return 2
        return 0
    words = r"git|gh|bash|sh|zsh|eval|curl|wget|\$|`" + (r"|just|kit|python\w*|uv|\.py" if mode == "dev" else "")
    if not re.search(rf"\b({words})\b|\$|`", cmd) and not re.search(r"github|/api/v3/", cmd, re.I):  # fast exit
        return 0
    cwd = data.get("cwd") or os.getcwd()
    protected = protected_names(main_checkout(root))
    g = Guard(mode, root, cwd, protected, is_main)
    label = "git guard" if mode == "dev" else "branch guard"
    try:
        for c in simple_commands(cmd):
            g.check(c)
    except Unreadable as e:
        print(f"Blocked by {label}: the command can't be read safely ({e}); write it out plainly.", file=sys.stderr)
        return 2
    except Blocked as e:
        tail = " Push your own branch and open a PR; merges run through `just ship` once a PR is approved." if mode == "dev" else ""
        print(f"Blocked by {label}: {e}.{tail}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
