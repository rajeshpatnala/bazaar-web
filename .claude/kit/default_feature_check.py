#!/usr/bin/env python3
"""Gate step: fail when any workspace package turns on a forbidden cargo feature by default (2026-11-30).

    python3 .claude/kit/default_feature_check.py live-trading
    python3 .claude/kit/default_feature_check.py --metadata <file.json> live-trading   (tests: read saved metadata)

Reads `cargo metadata --no-deps` (no build). A feature can also be switched on through another default feature, so
the defaults are followed to the end. A dependency that asks for the feature counts when it is always on, or when it
is optional and a default feature switches it on (`dep:x`, `x`, `x/feat`; 2026-12-01: optional ones used to be
skipped). Exit 1 names the package and the chain; any error reading the metadata fails the step too."""
import json
import subprocess
import sys


def problems(meta: dict, forbidden: set) -> list:
    """For each workspace package, follow what its default features switch on, across workspace crates too
    (2026-12-01, AUD-D-26: `other-crate/extra`, where other-crate's `extra` turns on live-trading, used to pass)."""
    pkgs = {p["name"]: p for p in meta.get("packages", [])}
    bad = []
    for root in pkgs:
        hits = set()
        seen, active = set(), set()
        todo = [(root, "default", f"{root}/default")]

        def activate(pkg, dep, why):
            """A dependency of pkg is on: its own defaults (unless turned off) and the features it is asked for."""
            key = (pkg, dep.get("rename") or dep["name"])
            if key in active:
                return
            active.add(key)
            for f in dep.get("features") or []:
                if f in forbidden:
                    hits.add(f"{root}: depends on {dep['name']} with {f}" + (f" ({why})" if why else "")
                             + (" (optional, switched on by its default features)" if dep.get("optional") else ""))
                if dep["name"] in pkgs:
                    todo.append((dep["name"], f, f"{why} -> {dep['name']}/{f}"))
            if dep["name"] in pkgs and dep.get("uses_default_features", True):
                todo.append((dep["name"], "default", f"{why} -> {dep['name']}/default"))

        def dep_named(pkg, name):
            return next((d for d in pkgs[pkg].get("dependencies") or [] if (d.get("rename") or d["name"]) == name), None)

        entered, waiting = set(), []
        while todo or waiting:
            if not todo:  # weak features (dep?/feat) wait until their dependency is switched on, in any order
                ready = [w for w in waiting if (w[0], w[1]) in active]
                if not ready:
                    break
                waiting = [w for w in waiting if w not in ready]
                for pkg_, dn_, x_, why_ in ready:
                    d_ = dep_named(pkg_, dn_)
                    sub_ = x_.split("/", 1)[1]
                    if sub_ in forbidden:
                        hits.add(f"{root}: default features turn on {x_}")
                    if d_ and d_["name"] in pkgs:
                        todo.append((d_["name"], sub_, f"{why_} -> {x_}"))
                continue
            pkg, f, why = todo.pop()
            if (pkg, f) in seen:
                continue
            seen.add((pkg, f))
            if pkg not in entered:  # a package that is built: its always-on dependencies come with it
                entered.add(pkg)
                for d in pkgs[pkg].get("dependencies") or []:
                    if not d.get("optional"):
                        activate(pkg, d, why if pkg != root else "")
            if f in forbidden:
                hits.add(f"{root}: default features turn on " + (f if pkg == root else f"{pkg}/{f}")
                         + ("" if pkg == root else f" (via {why})"))
            feats = pkgs[pkg].get("features") or {}
            for x in feats.get(f, []):
                if x.startswith("dep:"):
                    d = dep_named(pkg, x[4:])
                    if d:
                        activate(pkg, d, f"{why} -> {x}")
                elif "/" in x:
                    dn, sub = x.split("/", 1)
                    weak = dn.endswith("?")
                    d = dep_named(pkg, dn.rstrip("?"))
                    if sub in forbidden and not weak:
                        hits.add(f"{root}: default features turn on {x}")
                    if d and weak and d.get("optional") and (pkg, dn.rstrip("?")) not in active:
                        waiting.append((pkg, dn.rstrip("?"), x, why))  # looked at again once the dependency is on
                    elif d:
                        if not weak:
                            activate(pkg, d, f"{why} -> {x}")
                        if sub in forbidden:
                            hits.add(f"{root}: default features turn on {x}")
                        if d["name"] in pkgs:
                            todo.append((d["name"], sub, f"{why} -> {x}"))
                elif x in feats:
                    todo.append((pkg, x, why))
                else:
                    d = dep_named(pkg, x)  # an optional dependency's implicit feature
                    if d:
                        activate(pkg, d, f"{why} -> {x}")
                    if x in forbidden:
                        hits.add(f"{root}: default features turn on {x}")
        bad += sorted(hits)
    return bad


def main(argv: list) -> int:
    meta_file = ""
    if "--metadata" in argv:
        i = argv.index("--metadata")
        meta_file = argv[i + 1] if i + 1 < len(argv) else ""
        argv = argv[:i] + argv[i + 2:]
    if not argv:
        print("usage: default_feature_check.py [--metadata <file>] <feature> [<feature> ...]", file=sys.stderr)
        return 2
    try:
        if meta_file:
            meta = json.loads(open(meta_file).read())
        else:
            r = subprocess.run(["cargo", "metadata", "--format-version", "1", "--no-deps"], capture_output=True, text=True)
            if r.returncode != 0:
                print(f"cargo metadata failed: {r.stderr.strip()[:400]}", file=sys.stderr)
                return 1
            meta = json.loads(r.stdout)
        bad = problems(meta, set(argv))
    except Exception as e:  # noqa: BLE001 - can't tell: the step fails
        print(f"default feature check could not read the workspace ({type(e).__name__}: {str(e)[:200]})", file=sys.stderr)
        return 1
    if bad:
        print("forbidden default feature (CLAUDE.md: live-trading is never a default feature):\n  " + "\n  ".join(bad))
        return 1
    print(f"no package turns on {', '.join(argv)} by default")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
