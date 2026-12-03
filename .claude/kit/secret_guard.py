#!/usr/bin/env python3
"""PreToolUse secret guard (all agents): blocks tool calls that would read secret material (2026-11-30 rewrite).

File tools (Read/Edit/Write/Glob/Grep...) are judged by their path, pattern and glob; Bash by the words of the commands
that would run (parsed like the other guards), so a commit message, a search pattern or a jq filter that merely
mentions `.env` or `.key` is fine, while `cat .ENV`, `cat .e*`, `cat ~/.git-credentials`, `gh auth token`, an
environment dump or `$api_secret` are not. Matching ignores letter case. Exit 2 = blocked, reason on stderr.

Agents never read secrets. The durable protection is keeping real secrets out of the agent's files and environment
(the macOS Keychain, `just set-secret`, which only the owner runs).
"""
import fnmatch
import glob
import json
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
try:
    import git_guard as gg  # noqa: E402
except BaseException as _e:  # noqa: BLE001 - a broken parser must block, never let calls through (2026-12-01)
    print(f"Blocked by secret guard: its command parser could not load ({type(_e).__name__}); nothing was run.",
          file=sys.stderr)
    sys.exit(2)

ALLOWED = re.compile(r"\.env\.(example|sample|template|dist)$", re.I)
ENV_FILE = re.compile(r"(^|[/\\])\.env(rc)?([.][\w-]+)?$|(^|[/\\])\.envrc$", re.I)
KEY_FILE = re.compile(r"\.(pem|p8|p12|pfx|key|jks|keystore|asc|gpg|kdbx|ovpn|ppk)$", re.I)
SECRET_PATH = re.compile(r"(^|[/\\])id_(rsa|ecdsa|ed25519|dsa)(\.pub)?([/\\]|$)|(^|[/\\])secrets?[/\\]|[/\\]secrets?$|^(\./|~/)?secrets$|/proc/[^ ]*/environ|"
                         r"(^|[/\\])\.(git-credentials|netrc|npmrc|pypirc|pgpass|my\.cnf|boto|s3cfg|dockercfg)$|"
                         r"(^|[/\\])\.(aws|ssh|gnupg|kube|docker|azure|gcloud)([/\\]|$)|"
                         r"(^|[/\\])\.cargo[/\\]credentials(\.toml)?$|(^|[/\\])\.config[/\\](gh|gcloud|hub)([/\\]|$)|"
                         r"(^|[/\\])Library[/\\]Keychains([/\\]|$)|credentials\.json$|service[-_]account.*\.json$", re.I)
# a `secret/` or `secrets/` folder at any depth, written any way (absolute, ../, nested; 2026-12-01). Source files in
# one (src/secrets/mod.rs) are code, not secret material; anything else in it is treated as secret.
SECRETS_DIR = re.compile(r"(^|[/\\])secrets?[/\\]", re.I)
CODE_FILE = re.compile(r"\.(rs|ts|tsx|js|jsx|mjs|cjs|py|go|java|kt|swift|rb|c|h|cc|cpp|hpp|cs|svelte|vue)$", re.I)
SECRET_VAR = re.compile(r"\$\{?!|\$\{?[A-Za-z_]*(secret|passw|passwd|pass\b|_pass|token|private_?key|api_?key|apikey|"
                        r"credential|auth_?(token|key)|oauth|cookie|session_?key)[A-Za-z0-9_]*", re.I)
DUMP_CODE = re.compile(r"process\.env\b(?!\.\w)|os\.environ\b(?!\s*(\.get\s*\(|\[)\s*['\"](PATH|HOME|PWD|USER|CI|KIT_\w+|"
                       r"CLAUDE_PROJECT_DIR)['\"])|\bENV\.(to_h|each|inspect|keys)|%ENV|getenv\(\)|System\.getenv\(\)|"
                       r"Deno\.env\.toObject|environ\b\s*\)|"
                       r"(getenv|environ\.get|environ\[|ENV\[|ENV\.fetch\(|env::var(_os)?\()\s*\(?\s*['\"][^'\"]*"
                       r"(TOKEN|SECRET|PASS|KEY|AUTH|CRED|COOKIE)|process\.env\.\w*(TOKEN|SECRET|PASS|KEY|AUTH|CRED)|"
                       r"process\.env\[", re.I)
PATTERN_FIRST = {"rg", "grep", "egrep", "fgrep", "ag", "ack", "git-grep", "sed", "awk", "gawk", "jq", "yq", "perl"}
# Flags whose value is inline text (a message, a title), never a file: only these are skipped, per tool (2026-12-01).
# Every other flag's value is judged as a path, so `git commit -F <file>`, `git commit -t <file>`,
# `gh pr comment -F <file>`, `--body-file`, `--notes-file`, `--input` and `gh api -F key=@<file>` are all checked.
TEXT_FLAGS = {"git": {"-m", "--message", "-b"},
              "gh": {"-m", "--message", "-b", "--body", "-t", "--title", "--subject", "--notes", "--description",
                     "-q", "--jq", "--template", "-f", "--raw-field"},
              "jj": {"-m", "--message"}}


def data_hit(w: str) -> bool:
    """The word names the owner's data folder in the main checkout (data/: the paper ledger, audit log, market
    history), however it is written. Agents never read or change it (AUD-C-7); a worktree's own data/ is fine."""
    d = CWD.get("data") or ""
    if not d or CWD.get("nodata") or not w or re.match(r"^[a-z]+://", w):
        return False
    base = CWD["dir"] or os.getcwd()
    try:
        cands = [os.path.join(base, os.path.expanduser(w))]
        if re.search(r"[*?\[]", w):  # d?ta/ledger, */ledger: the files the shell would pick (2026-12-01 review)
            cands += glob.glob(cands[0])[:200]
        reals = [os.path.realpath(c) for c in cands]
    except (ValueError, OSError):
        return False
    # letter case is ignored: the owner's Mac disk treats DATA/ and data/ as the same folder (2026-12-01 review)
    d = d.lower()
    return any(p.lower() == d or p.lower().startswith(d + os.sep) for p in reals)


BARE_WORDS = {"data", "secret", "secrets"}  # ordinary words, unless a command reads or writes them as a path


def path_hit(word: str, bare_ok: bool = True) -> str:
    """Why the word names secret material or the owner's data, or ''. With bare_ok False, the plain words data and
    secrets are prose, not paths ("parse the market data feed", `cargo test data`; 2026-12-01 review)."""
    w = word.strip("'\"")
    if not w or ALLOWED.search(w):
        return ""
    if not bare_ok and w.lower() in BARE_WORDS:
        return ""
    if data_hit(w):
        return "the owner's data folder (data/)"
    if ENV_FILE.search(w):
        return "a .env file"
    if KEY_FILE.search(w) and not re.search(r"\.key\(|\.key\b\s*[(=]", w):
        return "a key file"
    if SECRET_PATH.search(w) and not (SECRETS_DIR.search(w) and CODE_FILE.search(w) and not SECRET_PATH.search(
            SECRETS_DIR.sub("/", w))):
        return "secret storage"
    if re.search(r"[*?\[]", w):  # a glob that could pick a secret file: .e*, .en?, .[e]nv, id_*, *.pem
        base = re.split(r"[/\\]", w)[-1]
        for cand in (".env", ".env.local", ".envrc", ".env.production", "id_rsa", "id_ed25519", "server.pem", "x.key",
                     ".git-credentials", ".netrc", ".npmrc"):
            if fnmatch.fnmatch(cand.lower(), base.lower()) and base not in ("*", "**", "*.*", "*.*.*") and \
                    not re.fullmatch(r"\*+\.[\w-]+", base):  # *.rs or *.md never pick a secret file
                return "a pattern that matches secret files"
    return ""


READERS = {"cat", "head", "tail", "less", "more", "bat", "dd", "cp", "base64", "xxd", "od", "hexdump", "strings", "source",
           ".", "grep", "rg", "awk", "sed", "sort", "uniq", "cut", "tr", "nl", "tac", "rev", "paste", "diff", "cmp", "jq",
           "python", "python3", "node", "ruby", "perl", "tar", "zip", "gzip", "openssl", "curl", "scp", "rsync", "mv", "ln"}
BUILDERS = re.compile(r"\$\(|`|<\(")
SECRET_NAME = re.compile(r"secret|passw|passwd|(^|_)pass($|_)|token|private_?key|api_?key|apikey|credential|auth_?(token|key)|"
                         r"oauth|cookie|session_?key", re.I)
WHOLE_TREE_COPIERS = {"cp", "rsync", "tar", "zip", "ditto", "scp", "cpio", "rclone", "7z", "pax"}
CWD = {"dir": ""}  # the folder the command runs in (from the hook input)
# commands that take file names as their arguments: a bare `data` there is the data folder
FILE_CMDS = set(READERS) | {"ls", "find", "fd", "rm", "rmdir", "touch", "mkdir", "tee", "cd", "pushd", "stat", "file", "du",
                            "wc", "chmod", "chown", "truncate", "shred", "vim", "vi", "nano", "code", "open", "sqlite3",
                            "duckdb", "tree", "realpath", "readlink", "install", "unzip", "ditto", "rsync", "scp", "zip",
                            "7z", "md5", "md5sum", "sha256sum", "shasum", "xattr", "split", "dd", "cpio", "sponge"}
PATH_FLAG = re.compile(r"^--?[\w-]*(dir|path|file|root|data|out|in|input|output|from|to|db|ledger)[\w-]*$", re.I)
OPEN_PIECES = re.compile(r"(open|read_text|read_bytes|readFileSync|readFile|File\.read|IO\.read|Path|fopen|slurp)\s*\("
                         r"[^)]*(['\"]\s*\+|\+\s*['\"]|\.join\(|chr\(|%|\.format\(|f['\"]|\$\{|\[::-1\]|"
                         r"decode\(|fromCharCode|reverse)", re.I)


def expand(w: str) -> str:
    """The word with variables set earlier in the same command filled in, and ANSI-C quoting ($'.env') opened
    (`x=.en; cat ${x}v`; 2026-12-01 review)."""
    vars_ = CWD.get("vars") or {}
    w = re.sub(r"\$\{(\w+)\}|\$(\w+)", lambda m: vars_.get(m.group(1) or m.group(2), ""), w)
    return re.sub(r"\$(?=['\"]|\.|/|~)", "", w)


def _repo_roots() -> list:
    out = []
    for d in (os.environ.get("CLAUDE_PROJECT_DIR"), CWD["dir"] or os.getcwd()):
        if not d:
            continue
        try:
            top = gg.subprocess.run(["git", "rev-parse", "--show-toplevel"], cwd=d, capture_output=True, text=True,
                                    timeout=10).stdout.strip()
        except Exception:  # noqa: BLE001
            top = ""
        for x in (d, top):
            if x:
                out.append(os.path.realpath(x))
    return out


def covers_checkout(target: str) -> bool:
    """The target folder is the checkout or a folder above it, however it is written ($PWD, ./., ../repo, a full path),
    or a folder only the shell knows: a recursive read of it reads .env too (2026-12-01, AUD-B-11)."""
    t = gg.known_path(target, os.environ.get("CLAUDE_PROJECT_DIR") or CWD["dir"] or ".", CWD["dir"] or None)
    if t is None:
        return True
    real = os.path.realpath(os.path.join(CWD["dir"] or os.getcwd(), os.path.expanduser(t)))
    return any(r == real or r.startswith(real.rstrip("/") + "/") for r in _repo_roots()) or real == "/"


def check_words(argv: list) -> str:
    name = os.path.basename(argv[0]) if argv else ""
    CWD["nodata"] = name in ("echo", "printf", ":")  # printing the word "data" touches nothing
    sub = argv[1] if len(argv) > 1 else ""
    for op, t in getattr(argv, "redirs", ()):  # cat <.env, echo x > .env
        if path_hit(t):
            return f"reference to {path_hit(t)}"
    if name in READERS and any(a == "$" or a.endswith("$") and not a.endswith("\\$") for a in argv[1:]):
        return "a file name the shell builds from pieces (a command inside $(...))"  # unquoted $(...): split by the parser
    if name in READERS and any(BUILDERS.search(a) for a in argv[1:]):
        # only folder names the guard can trust may come from a command ($(git rev-parse --show-toplevel)/README.md);
        # anything else, such as $(ls -a | grep env), can name a secret file (AUD-B-10)
        for a in argv[1:]:
            subs = gg.substitutions(a)
            if not subs:
                continue
            if not all(re.fullmatch(r"\s*(pwd|git rev-parse --(show-toplevel|git-common-dir|show-prefix))\s*", s) for s in subs):
                return "a file name the shell builds from pieces (a command inside $(...))"
            if path_hit(re.sub(r"\$\([^)]*\)|`[^`]*`", "", a)):
                return f"reference to {path_hit(re.sub(r'[$][(][^)]*[)]|`[^`]*`', '', a))}"
    if name in WHOLE_TREE_COPIERS:
        rec = name in ("rsync", "tar", "zip", "ditto", "scp", "cpio", "rclone", "7z", "pax") or any(
            a in ("--recursive", "--archive") or re.match(r"^-[a-zA-Z]*[rRa]", a) for a in argv[1:] if not a.startswith("--"))
        srcs = [a for a in argv[1:] if not a.startswith("-")]
        srcs = srcs[:-1] if name in ("cp", "rsync", "ditto", "scp") and len(srcs) > 1 else srcs
        if rec and any(covers_checkout(s) for s in srcs if not re.match(r"^[\w.-]+@|^[a-z]+://", s)) and not any(
                re.search(r"exclude.*\.env", a) for a in argv):
            return "copying the whole checkout (that includes .env)"
    if name in ("printenv",) and any(SECRET_NAME.search(a) for a in argv[1:] if not a.startswith("-")):
        return "printing a secret variable"
    if name in ("declare", "typeset", "export", "readonly", "local") and (
            any(a.startswith("-") and "p" in a for a in argv[1:]) and not [a for a in argv[1:] if not a.startswith("-")] or
            any(a.startswith("-") and "p" in a for a in argv[1:]) and any(SECRET_NAME.search(a) for a in argv[1:]
                                                                          if not a.startswith("-"))):
        return "printing a secret variable"
    if name == "gh" and sub == "config" and re.search(r"token|oauth", " ".join(argv[2:]), re.I):
        return "reading the GitHub token"
    if name in ("jq", "gojq", "yq") and any(re.search(r"(^|[|(,;\s])\$?env\b|\$ENV|\benv\s*\.|\$__loc__", a)
                                           for a in argv[1:] if not a.startswith("-")):
        return "environment dump"
    if name == "gh" and sub == "auth" and len(argv) > 2 and (argv[2] == "token" or any(a in ("-t", "--show-token")
                                                                                         for a in argv)):
        return "printing the GitHub token"
    if name == "git":
        gsub, gargs, _, _ = gg.git_parts(argv)
        if gsub == "credential" or (gsub == "config" and re.search(r"credential|token|password", " ".join(gargs), re.I)):
            return "reading git credentials"
        wide = ("--untracked", "--no-index", "--no-exclude-standard")
        if gsub == "grep" and any(a.split("=")[0] in wide or (len(a) >= 5 and any(w.startswith(a.split("=")[0]) for w in wide))
                                  for a in gargs if a.startswith("--")):
            return "searching untracked files (that includes .env)"  # git takes --untrack for --untracked
        for a in gargs:  # git show HEAD:.env, git cat-file -p main:.env
            if ":" in a and not a.startswith("-") and path_hit(a.split(":", 1)[1]):
                return f"reference to {path_hit(a.split(':', 1)[1])} in git history"
    if name == "security" and any(re.match(r"(find|dump|export)-", a) for a in argv[1:] if not a.startswith("-")):
        return "reading the keychain"
    if name in ("printenv", "env") and not [a for a in argv[1:] if not a.startswith("-")] or name == "env" and "-0" in argv:
        return "environment dump"
    names = [a for a in argv[1:] if not a.startswith(("-", "+"))]
    if name == "set" and len(argv) == 1 or name in ("export", "declare", "typeset", "readonly") and not names or \
            name == "compgen" and any(a in ("-v", "-e", "-A") for a in argv[1:]):
        return "environment dump"  # `set -e`, `declare -a arr=(1 2)` and `export X=1` are fine
    if name == "ps" and any(re.match(r"^-?[a-zA-Z]*[eE]", a) for a in argv[1:]) and not any(a in ("-ef", "-e") for a in argv[1:]):
        return "process environment dump"
    if name == "rg" and any(a.startswith(("--hidden", "--no-ignore", "--unrestricted")) or a in ("-.",) or
                            (re.match(r"^-[a-zA-Z.]+$", a) and set(a[1:]) & set("u.")) for a in argv[1:]):
        return "searching hidden or ignored files (that includes .env)"
    if name in ("grep", "egrep", "fgrep") and any(re.match(r"^-[a-zA-Z]*[rR]", a) or a in ("--recursive",
                                                                                          "--dereference-recursive")
                                                  for a in argv[1:]):
        pos = [a for a in argv[1:] if not a.startswith("-")]
        targets = pos if any(a.split("=")[0] in ("-e", "-f", "--regexp", "--file") or
                             (re.match(r"^-[a-zA-Z]+$", a) and set(a[1:]) & set("ef")) for a in argv[1:]) else pos[1:]
        if not targets or any(covers_checkout(t) for t in targets):
            if not any(re.match(r"^--exclude(-dir)?=['\"]?(\.env|\.env\*|\*\.env\*?|\.\*)['\"]?$", a) for a in argv):
                return "a recursive grep over the whole checkout reads .env; use rg (it skips ignored files)"
    if argv.inline and OPEN_PIECES.search(argv.inline):
        return "inline code that opens a file whose name it builds from pieces"
    if argv.inline and (DUMP_CODE.search(argv.inline) or any(path_hit(w, False) for w in re.findall(r"[\w./~*?\[\]-]+",
                                                                                              argv.inline))):
        return "inline code that reads the environment or a secret file"
    file_cmd = name in FILE_CMDS
    if name == "find" and any(a in ("-exec", "-execdir", "-ok", "-okdir") for a in argv) and not any(
            a in ("-name", "-iname", "-path", "-ipath", "-regex", "-iregex", "-wholename") for a in argv):
        roots = [a for a in argv[1:] if not a.startswith("-")][:1] or ["."]
        if covers_checkout(roots[0]):
            return "running a command on every file of the checkout (that includes .env)"
    words, skip, pathy = [], False, set()
    # grep/rg take the first word as the pattern only when no -e/-f/--regexp/--file gives it (AUD-B-10)
    pattern_given = any(a.split("=")[0] in ("-e", "-f", "--regexp", "--file") or
                        (re.match(r"^-[a-zA-Z]+$", a) and set(a[1:]) & set("ef")) for a in argv[1:]) and \
        name in ("rg", "grep", "egrep", "fgrep", "ag", "git-grep")
    first_pattern = name in PATTERN_FIRST and not pattern_given
    for i, a in enumerate(argv[1:], 1):
        if skip:
            skip = False
            continue
        if name in TEXT_FLAGS and a in TEXT_FLAGS[name]:
            skip = True
            continue
        if name in TEXT_FLAGS and re.match(r"^-[A-Za-z].", a) and not a.startswith("--") and a[:2] not in TEXT_FLAGS[name]:
            words.append(a[2:])  # a short flag with its value attached: -F.env
            continue
        if name in ("rg", "grep", "egrep", "fgrep", "ag") and a in ("-e", "--regexp", "-g", "--glob", "--iglob", "-t", "-T",
                                                                     "--type", "--type-not"):
            skip = a in ("-e", "--regexp", "-t", "-T", "--type", "--type-not")  # a glob after -g is judged as a path
            continue
        if a.startswith("-"):
            if "=" in a and not a.startswith(("--exclude", "--include", "--glob", "--iglob", "--ignore", "--type")):
                words.append(a.split("=", 1)[1])  # --file=.env, --input=x
                if PATH_FLAG.match(a.split("=", 1)[0]):
                    pathy.add(a.split("=", 1)[1])  # --data-dir=data
            continue
        if first_pattern:
            first_pattern = False
            continue
        words.append(a)
    prev = {a: argv[i - 1] for i, a in enumerate(argv[1:], 1)}
    for w in [argv[0], *words]:
        bare_ok = file_cmd or w in pathy or bool(PATH_FLAG.match(prev.get(w, "") or ""))
        if "$" in w:
            x = expand(w)
            if x != w and path_hit(x, bare_ok):
                return f"reference to {path_hit(x, bare_ok)}"
        w = re.sub(r"^[0-9]*<+", "", w)  # cat <.env
        if "=" in w and not w.startswith(("'", '"')):  # dd if=.env, key=value arguments, gh api -F body=@.env
            w2 = w.split("=", 1)[1].lstrip("@")
            if path_hit(w2):
                return f"reference to {path_hit(w2)}"
        hit = path_hit(w, bare_ok)
        if hit:
            return f"reference to {hit}"
        if SECRET_VAR.search(w):
            return "expanding a secret variable"
    return ""


def main() -> int:
    try:
        data = json.loads(sys.stdin.read() or "{}")
    except ValueError:
        print("Blocked by secret guard: the hook input could not be read.", file=sys.stderr)
        return 2
    tool = data.get("tool_name") or ""
    ti = data.get("tool_input") or {}
    CWD["dir"] = str(data.get("cwd") or "")
    CWD["nodata"] = False
    try:
        import pathlib
        main_dir = gg.main_checkout(pathlib.Path(os.environ.get("CLAUDE_PROJECT_DIR") or CWD["dir"] or os.getcwd()))
        CWD["data"] = os.path.realpath(main_dir / "data")
    except Exception:  # noqa: BLE001
        CWD["data"] = ""
    why = ""
    if tool == "Bash":
        cmd = ti.get("command") or ""
        try:
            CWD["vars"] = {}
            for raw in gg._commands_of(gg.scan(cmd)[0]):
                for w in raw:
                    m = re.match(r"^([A-Za-z_]\w*)=(.*)$", w)
                    if m:
                        CWD["vars"][m.group(1)] = m.group(2).strip("'\"")
                if len(raw) >= 4 and raw[0] == "for" and raw[2] == "in":  # for f in a b c: the last one stands
                    CWD["vars"][raw[1]] = raw[-1]
            for c in gg.simple_commands(cmd):
                if c:
                    why = check_words(c)
                    if why:
                        break
            if not why:  # F=.env; cat $F - a variable set to a secret file is read later (AUD-B-10)
                for raw in gg._commands_of(gg.scan(cmd)[0]):
                    for w in raw:
                        m = re.match(r"^[A-Za-z_]\w*=(.*)$", w)
                        if m and path_hit(m.group(1)):
                            why = f"a variable set to {path_hit(m.group(1))}"
                            break
                    if why:
                        break
            if not why:
                for raw in gg._commands_of(gg.scan(cmd)[0]):
                    rest = [a for a in raw[1:] if not a.startswith("-") and not re.match(r"^\w+=", a)]
                    if raw and os.path.basename(raw[0]) in ("env", "printenv") and (not rest or "-0" in raw):
                        why = "environment dump"
            if not why and re.search(r"/proc/[^\s]*/environ", cmd):
                why = "reading a process environment"
            if not why:  # $VAR / ${VAR} inside double quotes is expanded too
                for m in re.finditer(r'"([^"]*)"', gg.scan(cmd)[0]):
                    if SECRET_VAR.search(m.group(1)):
                        why = "expanding a secret variable"
                        break
        except gg.Unreadable:
            low = cmd.lower()
            if re.search(r"\.env|\.pem|\.key\b|id_rsa|id_ed25519|secret|token|passw|credential", low):
                why = "a command that can't be read safely and mentions secret material"
    elif tool in ("Read", "Edit", "Write", "MultiEdit", "NotebookEdit", "Glob", "Grep", "LS"):
        for k in ("file_path", "path", "pattern", "glob", "notebook_path"):
            v = ti.get(k)
            if isinstance(v, str) and v:
                for part in re.split(r"[\s,{}]+", v):
                    hit = path_hit(part)
                    if hit and not (k == "pattern" and tool == "Grep"):
                        why = f"reference to {hit}"
                        break
            if why:
                break
    else:
        # any other tool (web fetches, MCP tools, Monitor ...): every text it is given is checked the same way
        # (2026-12-01, AUD-C-9)
        def strings(v):
            if isinstance(v, str):
                yield v
            elif isinstance(v, dict):
                for x in v.values():
                    yield from strings(x)
            elif isinstance(v, list):
                for x in v:
                    yield from strings(x)
        for s in strings(ti):
            if SECRET_VAR.search(s) or re.search(r"/proc/[^\s]*/environ", s):
                why = "a secret variable in the tool's input"
            else:
                for part in re.split(r"[\s,{}'\"]+", s):
                    if path_hit(part, False) and not re.match(r"^https?://", part):
                        why = f"reference to {path_hit(part, False)}"
                        break
            if why:
                break
    if why:
        if "data folder" in why:
            print(f"Blocked by data guard: {why}. Agents never read or change the owner's data; use fixtures/ "
                  "(`just cli-fixture ...`) or a worktree's own data folder.", file=sys.stderr)
            return 2
        print(f"Blocked by secret guard: {why}. Agents never read secrets. Use 'just db-check' for connection status; key "
              "names are in .env.example and the user fills .env.", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(gg._fail_closed("secret guard", main))
