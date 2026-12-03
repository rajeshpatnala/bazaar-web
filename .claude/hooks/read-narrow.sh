#!/usr/bin/env bash
# PreToolUse on Read and Bash (all agents): a long file read whole costs its full size in tokens on every later step
# of that agent. Blocks a whole read of a text file over team.md read_whole_kb (default 24) and names the narrow way:
# `just codemap find`, `just plan <id> --slice <n>`, `just section <file> "<heading>"`, or Read with offset/limit.
# The same rule covers the shell (owner, 2026-11-30: `cat` and `sed` of whole files were about 6% of all spend):
# `cat`/`bat`/`nl`/`less` of a big file, and `sed -n`/`head`/`tail` ranges longer than read_max_lines (default 400).
# A cat piped into head, grep, wc ... is narrow and passes. Exit 2 = block the call and show the reason to the agent.
input=$(cat)
root="${CLAUDE_PROJECT_DIR:-$(pwd)}"
INPUT="$input" ROOT="$root" python3 - <<'PY'
import json, os, pathlib, re, shlex, sys
try:
    d = json.loads(os.environ.get("INPUT") or "{}")
except ValueError:
    sys.exit(0)
ti = d.get("tool_input") or {}
root = pathlib.Path(os.environ["ROOT"])
cwd = pathlib.Path(d.get("cwd") or root)
limit_kb, max_lines = 24.0, 400
team = root / ".agents" / "team.md"
if team.exists():
    tt = team.read_text(errors="replace")
    m = re.search(r"^\|\s*read_whole_kb\s*\|\s*`?([\d.]+)", tt, re.M)
    if m:
        limit_kb = float(m.group(1))
    m = re.search(r"^\|\s*read_max_lines\s*\|\s*`?(\d+)", tt, re.M)
    if m:
        max_lines = int(m.group(1))
BINARY = re.compile(r"\.(png|jpe?g|gif|webp|svg|pdf|ipynb|ico|bmp|zip|gz|parquet|db|sqlite|duckdb|wasm)$", re.I)


def size_of(path: str):
    f = pathlib.Path(os.path.expanduser(path))
    f = f if f.is_absolute() else cwd / f
    try:
        return f.stat().st_size if f.is_file() else None
    except OSError:
        return None


def how(path: str) -> str:
    name = path.replace("\\", "/")
    if re.search(r"\.agents/codemap(/[^/]+)?\.md$", name):
        return "`just codemap find <word>` (the file, type or route you need), or the one area file under .agents/codemap/"
    if "/.agents/plans/" in "/" + name and "roadmap" not in name.lower():
        return "`just plan <id> --slice <n>` for one slice, or `just section " + path + " \"<heading>\"`"
    if name.endswith(".md"):
        return "`just section " + path + "` to list its sections, then `just section " + path + " \"<heading>\"`"
    return ("`just codemap find <name>` or grep -n for the function you need, then read that part "
            "(Read with offset/limit, or `sed -n 'A,Bp'` of at most " + str(max_lines) + " lines)")


def block(path: str, size: int, what: str):
    print(f"Blocked by read-narrow: {what} {path} ({size // 1024} KB, ~{size // 4:,} tokens), and every later step "
          f"re-sends it. Use {how(path)}. (team.md read_whole_kb = {limit_kb:g}, read_max_lines = {max_lines})",
          file=sys.stderr)
    sys.exit(2)


if not limit_kb:
    sys.exit(0)
if d.get("tool_name") == "Read":
    path = ti.get("file_path") or ""
    if not path or ti.get("offset") or ti.get("limit") or BINARY.search(path):
        sys.exit(0)
    size = size_of(path)
    if size and size > limit_kb * 1024:
        block(path, size, "reading all of")
    sys.exit(0)
if d.get("tool_name") != "Bash":
    sys.exit(0)
cmd = ti.get("command") or ""
# here-document bodies are text, not commands (2026-12-01 review: a line "cat big.md" inside one was judged)
cmd = re.sub(r"<<-?\s*(['\"]?)(\w+)\1[^\n]*\n.*?\n\s*\2\s*(\n|$)", "\n", cmd, flags=re.S)
for part in re.split(r"&&|\|\||;|\n", cmd):
    piped = "|" in part
    seg = part.split("|")[0]
    try:
        raw = shlex.split(seg)
    except ValueError:
        continue
    # output sent to a file or /dev/null never reaches the agent's context, and a redirect target is written, not
    # read (`cat > big.md`, `cat x >> big.md`, `head -n 500 big.md > copy`); `cat < big.md` is still a read
    words, out_redirected, k = [], False, 0
    while k < len(raw):
        w = raw[k]
        m = re.match(r"^(\d*|&)(>>?|<)(&?\d*)(.*)$", w)
        if m and (m.group(2) == "<" or not m.group(1) or m.group(1) in ("1", "&")) or re.match(r"^\d*>", w):
            op, target = m.group(2) if m else ">", (m.group(4) if m else "")
            if not target and not (m and m.group(3)) and k + 1 < len(raw):
                target = raw[k + 1]
                k += 1
            if op == "<":
                words.append(target)
            elif not re.match(r"^\d+>", w) or w.startswith(("1>", "&>")):
                out_redirected = True
            k += 1
            continue
        words.append(w)
        k += 1
    if out_redirected:
        continue
    while words and (re.match(r"^\w+=", words[0]) or words[0] in ("cd",) and False):
        words = words[1:]
    if not words:
        continue
    name, args = os.path.basename(words[0]), words[1:]
    files = [a for a in args if not a.startswith("-")]
    if name in ("cat", "bat", "nl", "less", "more", "tac") and not piped:
        for f in files:
            size = size_of(f)
            if size and size > limit_kb * 1024 and not BINARY.search(f):
                block(f, size, f"`{name}` of all of")
    elif name == "sed" and "-n" in args or name == "sed" and any(re.match(r"^-[a-zA-Z]*n", a) for a in args):
        prog = next((a for a in args if re.match(r"^'?\d+,(\d+|\$)p'?$", a)), "")
        m = re.match(r"^'?(\d+),(\d+|\$)p'?$", prog)
        if m:
            target = [f for f in files if f != prog]
            for f in target:
                size = size_of(f)
                if not size:
                    continue
                last = int(m.group(2)) if m.group(2) != "$" else 10 ** 9
                span = last - int(m.group(1)) + 1
                if span > max_lines and size > limit_kb * 1024:
                    block(f, size, f"`sed -n {m.group(1)},{m.group(2)}p` ({'to the end' if last == 10 ** 9 else str(span) + ' lines'}) of")
    elif name in ("head", "tail") and not piped:
        n = next((int(x) for x in re.findall(r"(?:^-n|^--lines=|^-)(\d+)$", " ".join(args)) if x), 0)
        for i, a in enumerate(args):
            if a in ("-n", "--lines") and i + 1 < len(args) and args[i + 1].lstrip("+").isdigit():
                n = int(args[i + 1].lstrip("+"))
            elif re.match(r"^-n?\d+$", a):
                n = int(re.sub(r"\D", "", a))
        if n > max_lines:
            for f in files:
                if f.lstrip("+").isdigit():
                    continue
                size = size_of(f)
                if size and size > limit_kb * 1024:
                    block(f, size, f"`{name} -n {n}` of")
sys.exit(0)
PY
