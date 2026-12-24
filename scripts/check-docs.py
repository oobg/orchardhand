#!/usr/bin/env python3
"""Find broken links in the Markdown files of this repository.

Checks relative links, headings after `#`, images, and that every page under
docs/ can be reached from docs/README.md. Other websites are not contacted.

    python3 scripts/check-docs.py
"""

import re
import subprocess
import sys
from pathlib import Path
from urllib.parse import unquote

ROOT = Path(__file__).resolve().parent.parent
INDEX = ROOT / "docs/README.md"
SELF = re.compile(r"https://github\.com/oobg/orchardhand/(?:blob|tree)/main/")
FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})")
INLINE = re.compile(r"\]\(\s*(<[^>]*>|[^\s)]+)(?:\s+\"[^\"]*\")?\s*\)")
REFERENCE = re.compile(r"^ {0,3}\[[^\]]+\]:\s*(\S+)")
HTML = re.compile(r"<(?:a|img)\b[^>]*?\b(?:href|src)=\"([^\"]+)\"")
ANCHOR = re.compile(r"<\w+\b[^>]*?\b(?:id|name)=\"([^\"]+)\"")


def lines(file):
    """Lines with their numbers, without code blocks."""
    fence = None
    for number, line in enumerate(file.read_text("utf-8").splitlines(), 1):
        mark = FENCE.match(line)
        if fence:
            if mark and mark[1].startswith(fence) and not line.strip(" `~"):
                fence = None
        elif mark:
            fence = mark[1]
        else:
            yield number, line


def slug(heading):
    """The anchor GitHub makes for a heading."""
    text = re.sub(r"!?\[([^\]]*)\]\([^)]*\)", r"\1", heading)
    text = re.sub(r"[^\w\- ]", "", text.strip().lower())
    return text.replace(" ", "-")


def anchors(file):
    found, seen = set(), {}
    for _, line in lines(file):
        found.update(ANCHOR.findall(line))
        heading = re.match(r"^ {0,3}#{1,6}\s+(.*?)\s*#*\s*$", line)
        if heading:
            name = slug(heading[1])
            count = seen.get(name, 0)
            seen[name] = count + 1
            found.add(f"{name}-{count}" if count else name)
    return found


def links(file):
    for number, line in lines(file):
        line = re.sub(r"(`+).*?\1", "", line)
        for pattern in (INLINE, REFERENCE, HTML):
            for target in pattern.findall(line):
                yield number, target.strip("<>")


def main():
    listed = subprocess.run(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "*.md"],
        cwd=ROOT, check=True, capture_output=True, text=True, encoding="utf-8",
    ).stdout
    files = [ROOT / name for name in listed.split("\0") if name and (ROOT / name).exists()]
    known = {file: anchors(file) for file in files}
    problems, leads_to = [], {file: set() for file in files}

    for file in files:
        for number, target in links(file):
            where = f"{file.relative_to(ROOT)}:{number}"
            if SELF.match(target):
                problems.append(f"{where}: use a relative link: {target}")
                continue
            if re.match(r"[a-z][a-z0-9+.-]*:|//", target, re.I):
                continue
            path, _, anchor = unquote(target).partition("#")
            goal = (file.parent / path).resolve() if path else file
            if path.startswith("/") or not goal.is_relative_to(ROOT):
                problems.append(f"{where}: not a relative link in this repository: {target}")
            elif not goal.exists():
                problems.append(f"{where}: no such file: {target}")
            elif anchor and goal in known and anchor not in known[goal]:
                problems.append(f"{where}: no such heading: {target}")
            elif goal in known:
                leads_to[file].add(goal)

    if INDEX in leads_to:
        reached, waiting = {INDEX}, [INDEX]
        while waiting:
            new = leads_to[waiting.pop()] - reached
            reached |= new
            waiting.extend(new)
        for file in files:
            if file.is_relative_to(ROOT / "docs") and file not in reached:
                problems.append(f"{file.relative_to(ROOT)}: no way here from docs/README.md")
    else:
        problems.append("docs/README.md is missing")

    print("\n".join(problems) or f"{len(files)} files, no broken links")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
