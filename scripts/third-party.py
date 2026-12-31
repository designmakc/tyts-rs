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
    files = [f for f in folder.iterdir() if f.is_file() and f.name.lower().startswith(NAMES)]
    files += [f for sub in ("LICENSES", "licenses", "license") if (folder / sub).is_dir() for f in (folder / sub).iterdir() if f.is_file()]
    if declared and (folder / declared).is_file():
        files.append(folder / declared)
    unique = {f.resolve(): f for f in files}
    return [t for f in sorted(unique.values(), key=lambda f: f.as_posix()) if (t := "\n".join(l.rstrip() for l in f.read_text(encoding="utf-8", errors="replace").splitlines()).strip())]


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
        if not OUT.is_file() or OUT.read_bytes() != result.encode("utf-8"):
            sys.exit("THIRD-PARTY.txt is out of date: run scripts/third-party.py")
        return
    OUT.write_bytes(result.encode("utf-8"))
    print(f"{len(packages)} libraries, {len(without)} without a text, {len(by_text)} texts, {len(result) // 1024} KB")
    print("\n".join(without))


main()
