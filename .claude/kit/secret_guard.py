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
import json
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import git_guard as gg  # noqa: E402

ALLOWED = re.compile(r"\.env\.(example|sample|template|dist)$", re.I)
ENV_FILE = re.compile(r"(^|[/\\])\.env(rc)?([.][\w-]+)?$|(^|[/\\])\.envrc$", re.I)
KEY_FILE = re.compile(r"\.(pem|p8|p12|pfx|key|jks|keystore|asc|gpg|kdbx|ovpn|ppk)$", re.I)
SECRET_PATH = re.compile(r"(^|[/\\])id_(rsa|ecdsa|ed25519|dsa)(\.pub)?([/\\]|$)|^(\./|~/)?secrets?[/\\]|^(\./|~/)?secrets$|/proc/[^ ]*/environ|"
                         r"(^|[/\\])\.(git-credentials|netrc|npmrc|pypirc|pgpass|my\.cnf|boto|s3cfg|dockercfg)$|"
                         r"(^|[/\\])\.(aws|ssh|gnupg|kube|docker|azure|gcloud)([/\\]|$)|"
                         r"(^|[/\\])\.cargo[/\\]credentials(\.toml)?$|(^|[/\\])\.config[/\\](gh|gcloud|hub)([/\\]|$)|"
                         r"(^|[/\\])Library[/\\]Keychains([/\\]|$)|credentials\.json$|service[-_]account.*\.json$", re.I)
SECRET_VAR = re.compile(r"\$\{?!|\$\{?[A-Za-z_]*(secret|passw|passwd|pass\b|_pass|token|private_?key|api_?key|apikey|"
                        r"credential|auth_?(token|key)|oauth|cookie|session_?key)[A-Za-z0-9_]*", re.I)
DUMP_CODE = re.compile(r"process\.env\b(?!\.\w)|os\.environ\b(?!\s*(\.get\s*\(|\[)\s*['\"](PATH|HOME|PWD|USER|CI|KIT_\w+|"
                       r"CLAUDE_PROJECT_DIR)['\"])|\bENV\.(to_h|each|inspect|keys)|%ENV|getenv\(\)|System\.getenv\(\)|"
                       r"Deno\.env\.toObject|environ\b\s*\)|"
                       r"(getenv|environ\.get|environ\[|ENV\[|ENV\.fetch\(|env::var(_os)?\()\s*\(?\s*['\"][^'\"]*"
                       r"(TOKEN|SECRET|PASS|KEY|AUTH|CRED|COOKIE)|process\.env\.\w*(TOKEN|SECRET|PASS|KEY|AUTH|CRED)|"
                       r"process\.env\[", re.I)
PATTERN_FIRST = {"rg", "grep", "egrep", "fgrep", "ag", "ack", "git-grep", "sed", "awk", "gawk", "jq", "yq", "perl"}
MESSAGE_FLAGS = {"-m", "--message", "-b", "--body", "-t", "--title", "--subject", "-F", "--notes", "--description"}


def path_hit(word: str) -> str:
    w = word.strip("'\"")
    if not w or ALLOWED.search(w):
        return ""
    if ENV_FILE.search(w):
        return "a .env file"
    if KEY_FILE.search(w) and not re.search(r"\.key\(|\.key\b\s*[(=]", w):
        return "a key file"
    if SECRET_PATH.search(w):
        return "secret storage"
    if re.search(r"[*?\[]", w):  # a glob that could pick a secret file: .e*, .en?, .[e]nv, id_*, *.pem
        base = re.split(r"[/\\]", w)[-1]
        for cand in (".env", ".env.local", ".envrc", ".env.production", "id_rsa", "id_ed25519", "server.pem", "x.key",
                     ".git-credentials", ".netrc", ".npmrc"):
            if fnmatch.fnmatch(cand.lower(), base.lower()) and base not in ("*", "**", "*.*", ".*", "*.*.*") and \
                    not re.fullmatch(r"\*+\.[\w-]+", base):  # *.rs or *.md never pick a secret file
                return "a pattern that matches secret files"
    return ""


READERS = {"cat", "head", "tail", "less", "more", "bat", "dd", "cp", "base64", "xxd", "od", "hexdump", "strings", "source",
           ".", "grep", "rg", "awk", "sed", "sort", "uniq", "cut", "tr", "nl", "tac", "rev", "paste", "diff", "cmp", "jq",
           "python", "python3", "node", "ruby", "perl", "tar", "zip", "gzip", "openssl", "curl", "scp", "rsync", "mv", "ln"}
BUILDERS = re.compile(r"\$\(\s*(printf|echo|tr|rev|base64|xxd|sed|awk|cut|printenv|cat|head|tail)\b|`\s*(printf|echo|tr|rev|"
                      r"base64|xxd|sed|awk|cut|cat)\b")


def check_words(argv: list) -> str:
    name = os.path.basename(argv[0]) if argv else ""
    sub = argv[1] if len(argv) > 1 else ""
    if name in READERS and any(BUILDERS.search(a) for a in argv[1:]):
        return "a file name the shell builds from pieces"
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
        if gsub == "grep" and any(a in ("--untracked", "--no-index", "--no-exclude-standard") for a in gargs):
            return "searching untracked files (that includes .env)"
    if name == "security" and re.match(r"(find|dump)-", sub):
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
        targets = [a for a in argv[1:] if not a.startswith("-")][1:]
        if not targets or any(t in (".", "./", "..", "~", "/") or t.rstrip("/") == os.getcwd() for t in targets):
            if not any(re.match(r"^--exclude(-dir)?=['\"]?(\.env|\.env\*|\*\.env\*?|\.\*)['\"]?$", a) for a in argv):
                return "a recursive grep over the whole checkout reads .env; use rg (it skips ignored files)"
    if argv.inline and (DUMP_CODE.search(argv.inline) or any(path_hit(w) for w in re.findall(r"[\w./~*?\[\]-]+",
                                                                                              argv.inline))):
        return "inline code that reads the environment or a secret file"
    words, skip = [], False
    first_pattern = name in PATTERN_FIRST
    for i, a in enumerate(argv[1:], 1):
        if skip:
            skip = False
            continue
        if a in MESSAGE_FLAGS and name in ("git", "gh", "jj"):
            skip = True
            continue
        if name in ("rg", "grep", "egrep", "fgrep", "ag") and a in ("-e", "--regexp", "-g", "--glob", "--iglob", "-t", "-T",
                                                                     "--type", "--type-not"):
            skip = a in ("-e", "--regexp", "-t", "-T", "--type", "--type-not")  # a glob after -g is judged as a path
            if a in ("-e", "--regexp"):
                first_pattern = False
            continue
        if a.startswith("-"):
            if "=" in a and not a.startswith(("--exclude", "--include", "--glob", "--iglob", "--ignore", "--type")):
                words.append(a.split("=", 1)[1])  # --file=.env, --input=x
            continue
        if first_pattern:
            first_pattern = False
            continue
        words.append(a)
    for w in [argv[0], *words]:
        w = re.sub(r"^[0-9]*<+", "", w)  # cat <.env
        if "=" in w and not w.startswith(("'", '"')):  # dd if=.env, key=value arguments
            w2 = w.split("=", 1)[1]
            if path_hit(w2):
                return f"reference to {path_hit(w2)}"
        hit = path_hit(w)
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
    why = ""
    if tool == "Bash":
        cmd = ti.get("command") or ""
        try:
            for c in gg.simple_commands(cmd):
                if c:
                    why = check_words(c)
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
    else:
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
    if why:
        print(f"Blocked by secret guard: {why}. Agents never read secrets. Use 'just db-check' for connection status; key "
              "names are in .env.example and the user fills .env.", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
