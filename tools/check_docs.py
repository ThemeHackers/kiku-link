#!/usr/bin/env python3
"""Check the links of docs/ and the translated pages against the English ones.

Every relative link and #anchor in README.md, docs/*.md and docs/<lang>/*.md
must point at a file and a heading that exist. A translated page must have the
headings (level and {#anchor}), links, images, tables, lists, code blocks and
callouts of the English page, in the same order. Code blocks are compared
without their comments and diagrams by their arrows only, since their labels
are translated. The links the app opens (dashsecurity.kpltgroup.com) are checked
in every language.

Usage: python tools/check_docs.py [lang ...]
Exit status is 1 if any error was found.
"""
# SPDX-License-Identifier: Apache-2.0 OR MIT

import difflib
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DOCS = ROOT / "docs"
SITE = "https://dashsecurity.kpltgroup.com/kikulink"
LINK = re.compile(r"(!?)\[(?:[^\[\]]|\[[^\[\]]*\])*\]\(([^()\s]+(?:\([^()\s]*\))?)[^()]*\)")
HEADING = re.compile(r"(#{1,6})\s+(.*?)(?:\s*\{:?\s*#([\w-]+)[^}]*\})?\s*$")
# Where the app's own links are written
APP_LINKS = [ROOT / "crates" / "app" / "ui-model" / "src" / "links.rs", ROOT / ".github" / "ISSUE_TEMPLATE"]


class Heading:
    def __init__(self, level, anchor, named):
        self.level, self.anchor, self.named = level, anchor, named

    def __repr__(self):
        return f"{self.level} #{self.anchor}"


def slug(text):
    """The id Jekyll (kramdown's GFM parser) gives a heading without an {#anchor}"""
    text = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", text)
    return re.sub(r"[^\w -]", "", text.lower()).replace(" ", "-")


def parse(path):
    """(shape, links, anchors): shape is a list of (line number, what is
    there), without the front matter"""
    shape, links, anchors = [], [], set()
    fence = None
    block = []
    text = path.read_text(encoding="utf-8")
    lines = text.splitlines()
    front = lines.index("---", 1) + 1 if lines[:1] == ["---"] else 0
    for n, line in enumerate(lines[front:], front + 1):
        s = line.strip()
        if fence is not None:
            if s.startswith("```"):
                shape.append((fence[0], code_shape(fence[1], block)))
                fence = None
            else:
                block.append(s)
            continue
        if s.startswith("```"):
            fence, block = (n, s[3:].strip()), []
            continue
        m = HEADING.fullmatch(line)
        if m:
            anchor = m[3] or slug(m[2])
            anchors.add(anchor)
            # An English heading without an {#anchor} has none to keep, unless
            # the translation names one
            shape.append((n, Heading(m[1], anchor, m[3] is not None)))
        elif s.startswith("|"):
            cells = len(re.findall(r"(?<!\\)\|", re.sub(r"`[^`]*`", "", s))) - 1
            shape.append((n, f"table row of {cells}"))
        elif s.startswith("{:"):
            shape.append((n, s))
        elif re.match(r"[-*] ", s):
            shape.append((n, "list item"))
        elif re.match(r"\d+\. ", s):
            shape.append((n, "numbered item"))
        elif s:
            shape.append((n, "text"))
        for m in re.finditer(r'\bid="([^"]+)"', line):
            anchors.add(m[1])
        for m in LINK.finditer(re.sub(r"`[^`]*`", "", line)):
            links.append((n, m[2]))
    return shape, links, anchors


def code_shape(kind, lines):
    """What must be the same in a translated code block"""
    if kind == "mermaid":
        body = "\n".join(re.sub(r'"[^"]*"|\|[^|]*\|', "", x) for x in lines)
        # Labels may hold arrows of their own: only what is outside the quotes counts
        return "diagram " + " ".join(re.findall(r"[<x]?-+[.-]*-*>+|-\.|\.->|={2,}>", body))
    if any("\u2500" in x for x in lines):
        # A folder tree: the names, not what is said about them
        return "tree " + " ".join(re.sub(r"^[\u2500-\u257f\s]*", "", x).split(" ")[0] for x in lines)
    if kind in ("", "text"):
        return f"text block of {len(lines)} lines"
    code = [re.sub(r"(^|\s)(#|//).*$", "", x).strip() for x in lines]
    return f"code {kind}: " + " / ".join(x for x in code if x)


def norm(link):
    """A link as the English page writes it: up one folder less"""
    return link[3:] if link.startswith("../") else link


def key(x, named):
    if not isinstance(x, Heading):
        return x
    return f"{x.level} #{x.anchor}" if x.anchor in named else f"{x.level} (no anchor)"


def compare(en, tr):
    """The differences of two lists of (line, text)"""
    out = []
    a, b = [x for _, x in en], [x for _, x in tr]
    # Two headings are the same without an anchor on either side: by level then
    if any(isinstance(x, Heading) for x in a):
        named = {x.anchor for x in [*a, *b] if isinstance(x, Heading) and x.named}
        a, b = ([key(x, named) for x in side] for side in (a, b))
    for op, i1, i2, j1, j2 in difflib.SequenceMatcher(None, a, b, autojunk=False).get_opcodes():
        if op != "equal":
            at = tr[j1][0] if j1 < len(tr) else "end"
            en_at = en[i1][0] if i1 < len(en) else "end"
            out.append(f"line {at} (English {en_at}): {a[i1:i2]} -> {b[j1:j2]}")
    return out


def main(argv):
    errors = 0

    def error(where, what):
        nonlocal errors
        errors += 1
        print(f"{where}: ERROR {what}")

    langs = argv or sorted(p.name for p in DOCS.iterdir() if (p / "index.md").is_file())
    pages = {p: parse(p) for d in [DOCS, *(DOCS / x for x in langs)] for p in sorted(d.glob("*.md"))}

    def target(base, link, where):
        page, _, anchor = link.partition("#")
        path = base if not page else (base.parent / page)
        if page and path not in pages and path.with_name(path.name + ".md").is_file():
            path = path.with_name(path.name + ".md")
        path = path.resolve()
        if not path.exists():
            error(where, f"no such file: {link}")
        elif anchor and path.suffix == ".md":
            if anchor not in pages.setdefault(path, parse(path))[2]:
                error(where, f"no such heading: {link}")

    for path in [ROOT / "README.md", *pages]:
        for n, link in parse(path)[1]:
            where = f"{path.relative_to(ROOT).as_posix()}:{n}"
            if link.startswith(SITE):
                target(DOCS / "index.md", link[len(SITE):] or "index", where)
            elif not re.match(r"[a-z]+:", link):
                target(path, link, where)

    for lang in langs:
        before = errors
        for path in sorted((DOCS / lang).glob("*.md")):
            name = f"docs/{lang}/{path.name}"
            english = DOCS / path.name
            if english not in pages:
                error(name, "no English page")
                continue
            en, tr = pages[english], pages[path]
            for x in compare(en[0], tr[0]):
                error(name, x)
            for x in compare([(n, norm(k)) for n, k in en[1]], [(n, norm(k)) for n, k in tr[1]]):
                error(name, "links: " + x)
        print(f"{lang}: {errors - before} errors")

    for src in APP_LINKS:
        for f in [src] if src.is_file() else sorted(src.glob("*")):
            for link in re.findall(re.escape(SITE) + r"([\w/#-]*)", f.read_text(encoding="utf-8")):
                for d in ["", *(x + "/" for x in langs)]:
                    target(DOCS / (d + "index.md"), link or "index", f"{f.relative_to(ROOT).as_posix()} ({d or 'en'})")
    return 1 if errors else 0


if __name__ == "__main__":
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8")
    sys.exit(main(sys.argv[1:]))
