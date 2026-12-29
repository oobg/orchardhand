#!/usr/bin/env python3
"""Print the licenses of everything that is part of the ohand program.

    scripts/licenses.py <target>    such as aarch64-apple-darwin

Fails when a dependency has no license text, so that none is left out.
"""

import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
IS_LICENSE = re.compile(r"(?i)^((un)?licen[sc]e|copying|notice|copyright)(?!.*\.(pm|rs)$)")
# They come without the text. Same author and license as idevice.
LIKE_IDEVICE = {"idevice", "ns-keyed-archive", "plist-macro"}
# They come without the text, and choose or offer the Apache License.
APACHE = re.compile(r"cms|rusty_h265-accel|sigstore-(bundle|crypto|merkle|rekor|trust-root|tsa|types|verify)")
# They have the text only in the comment at the top of their code.
IN_CODE = {"qrcodegen"}
# Only used while OpenSSL is built, or not at all.
NOT_PART = {"external", "test", "tests", "demos"}


def built(target):
    """What `cargo metadata` lists too much are optional dependencies that nothing turned on."""
    lines = subprocess.run(
        ["cargo", "tree", "--edges=normal,build", "--prefix=none", "--locked", "--target", target],
        cwd=ROOT, check=True, stdout=subprocess.PIPE, encoding="utf-8").stdout.splitlines()
    return {tuple(line.split()[:2]) for line in lines if line}


def linked(target):
    """The packages whose code ends up in the program."""
    data = json.loads(subprocess.run(
        ["cargo", "metadata", "--format-version=1", "--locked", "--filter-platform", target],
        cwd=ROOT, check=True, stdout=subprocess.PIPE).stdout)
    packages = {p["id"]: p for p in data["packages"]}
    nodes = {n["id"]: n for n in data["resolve"]["nodes"]}
    root = data["resolve"]["root"]
    used = built(target)
    seen, todo = set(), [root]
    while todo:
        one = todo.pop()
        if one in seen:
            continue
        seen.add(one)
        for dep in nodes[one]["deps"]:
            package = packages[dep["pkg"]]
            if (package["name"], "v" + package["version"]) not in used:
                continue
            # OpenSSL itself is in a package that only the build uses.
            is_source = package["name"] == "openssl-src"
            if is_source or any(kind["kind"] is None for kind in dep["dep_kinds"]):
                todo.append(dep["pkg"])
    seen.remove(root)
    return sorted((packages[one] for one in seen), key=lambda p: (p["name"], p["version"]))


def texts(package):
    top = Path(package["manifest_path"]).parent
    found = []
    for folder, below, files in os.walk(top):
        below[:] = sorted(name for name in below if name not in NOT_PART)
        found += [Path(folder, name) for name in sorted(files) if IS_LICENSE.match(name)]
    if not found and package["name"] in LIKE_IDEVICE and package["license"].startswith("MIT"):
        found = [ROOT / "LICENSES" / "idevice.txt"]
    if not found and APACHE.fullmatch(package["name"]) and "Apache-2.0" in package["license"].split(" OR "):
        found = [ROOT / "LICENSES" / "Apache-2.0.txt"]
    if not found and package["name"] in IN_CODE:
        code = (top / "src" / "lib.rs").read_text("utf-8")
        comment = re.match(r"/\*(.*?)\*/", code, re.S)
        if comment and "Permission is hereby granted" in comment[1]:
            return [re.sub(r"(?m)^ \* ?|[ \t]+$", "", comment[1]).strip()]
    return [file.read_text("utf-8", "replace").strip() for file in found]


def source(package):
    """The MPL asks to say where the source code is."""
    if "MPL" not in package["license"]:
        return ""
    if not package["source"].startswith("registry+https://github.com/rust-lang/crates.io-index"):
        sys.exit(f"say where the source code of {package['name']} is")
    return f", source code: https://crates.io/crates/{package['name']}/{package['version']}"


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    users, missing = {}, []
    for package in linked(sys.argv[1]):
        name = f"{package['name']} {package['version']} ({package['license']}){source(package)}"
        found = texts(package)
        if not found:
            missing.append(name)
        for text in found:
            users.setdefault(text, []).append(name)
    if missing:
        sys.exit("no license text for: " + ", ".join(missing))
    print("ohand contains the software below. Its own license is in the file LICENSE.")
    for text, names in users.items():
        print("\n" + "=" * 80)
        print("\n".join(dict.fromkeys(names)))
        print("-" * 80 + "\n" + text)


main()
