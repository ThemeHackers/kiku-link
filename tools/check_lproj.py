#!/usr/bin/env python3
"""Check packaging/macos/*.lproj/InfoPlist.strings against Info.plist.in.

macOS shows these texts when it asks the user for a permission. Every language
of app/lang needs a folder with exactly the NS...UsageDescription keys that
Info.plist.in declares, each with a text, and CFBundleLocalizations must list
the same languages. The English texts are those of Info.plist.in.

Usage: python tools/check_lproj.py
Exit status is 1 if any error was found.
"""
# SPDX-License-Identifier: Apache-2.0 OR MIT

import plistlib
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LANG_DIR = ROOT / "app" / "lang"
MACOS_DIR = ROOT / "packaging" / "macos"
# Apple's names where they differ from those of app/lang
LPROJ = {"zh-CN": "zh-Hans", "zh-TW": "zh-Hant"}
LINE = re.compile(r'"(\w+)" = "((?:[^"\\]|\\.)+)";')


def read_strings(path):
    """The file's texts by key, and what is wrong with the file"""
    texts, errors = {}, []
    data = path.read_bytes()
    if b"\r" in data:
        errors.append("has CRLF line endings")
    for n, line in enumerate(data.decode("utf-8").splitlines(), 1):
        m = LINE.fullmatch(line)
        if not m:
            errors.append(f'line {n} is not "KEY" = "text";')
        elif m[1] in texts:
            errors.append(f"line {n} repeats {m[1]}")
        else:
            texts[m[1]] = m[2]
    return texts, errors


def main():
    with open(MACOS_DIR / "Info.plist.in", "rb") as f:
        info = plistlib.load(f)
    declared = {k: v for k, v in info.items() if re.fullmatch(r"NS\w+UsageDescription", k)}
    languages = {LPROJ.get(p.stem, p.stem) for p in LANG_DIR.glob("*.json")}
    folders = {p.stem for p in MACOS_DIR.glob("*.lproj")}
    listed = info.get("CFBundleLocalizations", [])

    errors = [f"{code}: no {code}.lproj" for code in sorted(languages - folders)]
    errors += [f"{code}: not a language of app/lang" for code in sorted(folders - languages)]
    if sorted(listed) != sorted(languages):
        errors.append(f"Info.plist.in: CFBundleLocalizations must be {sorted(languages)}")
    for code in sorted(folders):
        try:
            texts, wrong = read_strings(MACOS_DIR / f"{code}.lproj" / "InfoPlist.strings")
        except (OSError, UnicodeDecodeError) as e:
            errors.append(f"{code}: cannot load: {e}")
            continue
        errors += [f"{code}: {w}" for w in wrong]
        errors += [f"{code}: missing {k}" for k in declared if k not in texts]
        errors += [f"{code}: unknown {k}" for k in texts if k not in declared]
        if code == "en":
            errors += [f"en: {k} differs from Info.plist.in" for k in declared if texts.get(k, declared[k]) != declared[k]]
    for e in errors:
        print(f"ERROR {e}")
    print(f"{len(folders)} languages, {len(declared)} permission texts, {len(errors)} errors")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
