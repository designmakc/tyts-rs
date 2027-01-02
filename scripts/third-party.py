#!/usr/bin/env python3
"""Writes THIRD-PARTY.txt: every library inside Tyts RS for Mac and Windows, with its license and the text of it.

Run it after a change of dependencies. `--check` writes nothing and fails if the file is out of date.
"""
import json
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "THIRD-PARTY.txt"
TARGETS = ["aarch64-apple-darwin", "x86_64-pc-windows-msvc"]
NAMES = ("license", "licence", "copying", "copyright", "notice", "unlicense")


def cargo(*args):
    return subprocess.run(["cargo", *args], cwd=ROOT, check=True, capture_output=True, text=True, encoding="utf-8").stdout


def shipped():
    """What is linked in: no build scripts' and no tests' dependencies."""
    found = set()
    for target in TARGETS:
        tree = cargo("tree", "--locked", "-p", "tyts-app", "-e", "normal,no-proc-macro", "--target", target, "--prefix", "none", "-f", "{p}")
        for line in tree.splitlines():
            if line.strip():
                name, version = line.split()[:2]
                found.add((name, version.removeprefix("v")))
    return found


def texts(folder, declared):
    inside = sorted(folder.iterdir(), key=lambda f: f.name)
    files = [f for f in inside if f.is_file() and f.name.lower().startswith(NAMES)]
    # By the names the folders have: a Mac and Windows open "licenses" as "LICENSES" too.
    files += [f for sub in inside if sub.is_dir() and sub.name.lower() in ("licenses", "license") for f in sub.iterdir() if f.is_file()]
    if declared and (folder / declared).is_file():
        files.append(folder / declared)
    unique = {}
    for f in files:
        unique.setdefault((f.stat().st_dev, f.stat().st_ino), f)
    read = ("\n".join(l.rstrip() for l in f.read_text(encoding="utf-8", errors="replace").splitlines()).strip() for f in sorted(unique.values(), key=lambda f: f.as_posix()))
    return list(dict.fromkeys(t for t in read if t))


def main():
    meta = json.loads(cargo("metadata", "--locked", "--format-version", "1"))
    ours = set(meta["workspace_members"])
    want = shipped()
    packages = sorted((p for p in meta["packages"] if p["id"] not in ours and (p["name"], p["version"]) in want), key=lambda p: (p["name"], p["version"]))
    lines, by_text, without = [], {}, []
    for p in packages:
        label = f"{p['name']} {p['version']}"
        lines.append(f"{label}: {p['license'] or 'see the text'}" + (f", {p['repository']}" if p["repository"] else ""))
        own = texts(pathlib.Path(p["manifest_path"]).parent, p.get("license_file"))
        if not own:
            without.append(label)
        for text in own:
            by_text.setdefault(text, []).append(label)
    parts = ["Libraries inside Tyts RS. Written by scripts/third-party.py, do not edit.", "\n".join(lines)]
    if without:
        parts.append("These bring no text of their own; the license named above applies:\n" + "\n".join(without))
    parts += [", ".join(names) + "\n\n" + text for text, names in by_text.items()]
    result = ("\n\n" + "=" * 80 + "\n\n").join(parts) + "\n"
    if "--check" in sys.argv[1:]:
        there = OUT.read_bytes().decode("utf-8") if OUT.is_file() else ""
        if there != result:
            line = next((n for n, (a, b) in enumerate(zip(there.split("\n"), result.split("\n")), 1) if a != b), "the end")
            sys.exit(f"THIRD-PARTY.txt is out of date, first at line {line}: run scripts/third-party.py")
        return
    OUT.write_bytes(result.encode("utf-8"))
    print(f"{len(packages)} libraries, {len(without)} without a text, {len(by_text)} texts, {len(result) // 1024} KB")
    print("\n".join(without))


main()
