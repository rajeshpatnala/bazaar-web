#!/usr/bin/env python3
"""Gate step: fail when any workspace package turns on a forbidden cargo feature by default (2026-11-30).

    python3 .claude/kit/default_feature_check.py live-trading

Reads `cargo metadata --no-deps` (no build). A feature can also be switched on through another default feature, so
the defaults are followed to the end. Exit 1 names the package and the chain."""
import json
import subprocess
import sys


def main(argv: list) -> int:
    if not argv:
        print("usage: default_feature_check.py <feature> [<feature> ...]", file=sys.stderr)
        return 2
    r = subprocess.run(["cargo", "metadata", "--format-version", "1", "--no-deps"], capture_output=True, text=True)
    if r.returncode != 0:
        print(f"cargo metadata failed: {r.stderr.strip()[:400]}", file=sys.stderr)
        return 1
    bad = []
    for pkg in json.loads(r.stdout).get("packages", []):
        feats = pkg.get("features") or {}
        seen, todo = set(), list(feats.get("default", []))
        while todo:
            f = todo.pop()
            if f in seen:
                continue
            seen.add(f)
            name = f.split("/")[-1].lstrip("?")
            if name in argv or f in argv:
                bad.append(f"{pkg['name']}: default features turn on {f}")
            todo += feats.get(f, [])
        for dep in pkg.get("dependencies") or []:  # a workspace crate pulled in with the feature on
            if set(dep.get("features") or []) & set(argv) and not dep.get("optional"):
                bad.append(f"{pkg['name']}: depends on {dep['name']} with {', '.join(set(dep['features']) & set(argv))}")
    if bad:
        print("forbidden default feature (CLAUDE.md: live-trading is never a default feature):\n  " + "\n  ".join(bad))
        return 1
    print(f"no package turns on {', '.join(argv)} by default")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
