#!/usr/bin/env python3
"""Catch cross-module reference mistakes before the compiler does.

This is a cheap name-resolution pass over the Rust sources. It exists because
two real compile errors in this repository were of exactly the kind it catches:
a module calling a helper that had moved, and a constant used but never defined.
Both would have cost a full CI cycle to discover.

It does not type-check anything. It answers one question per reference: does the
item named `module::item` exist in that module's file? That is enough to catch
typos, renamed items, items deleted in a refactor, and modules referenced but
never registered.

Exits non-zero on any problem so it can gate the build.
"""
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SRC = os.path.join(ROOT, "src")

ITEM = re.compile(
    r"\b(?:pub\s+)?(?:const\s+fn|fn|const|static|struct|enum|type|mod)\s+([A-Za-z_][A-Za-z0-9_]*)"
)
REFERENCE = re.compile(r"\b([a-z][a-z0-9_]*)::([A-Za-z_][A-Za-z0-9_]*)")
MODULE = re.compile(r"^pub mod ([a-z_][a-z0-9_]*);", re.M)
BINARY_MODULE = re.compile(r"^mod ([a-z_][a-z0-9_]*);", re.M)

# Names that are not our modules and must not be resolved against them.
EXTERNAL = {"core", "crate", "std", "alloc", "self", "super"}


def strip_comments_and_strings(text):
    """Remove comments and string literals so examples and messages do not count."""
    text = re.sub(r"//[^\n]*", "", text)
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
    text = re.sub(r'"(?:[^"\\]|\\.)*"', '""', text)
    text = re.sub(r"r#\"(?:[^\"#]|#(?!\"))*\"#", '""', text)
    return text


def import_modules(block):
    """Module names in a `use` list.

    The list mixes bare modules with grouped imports, so `catalog::{self, Entry}`
    contributes `catalog` and nothing else: the names inside the braces are items,
    not modules. Splitting on commas alone gets this wrong, which is how a false
    positive for `parse` survived the first version of this check.
    """
    modules = []
    depth = 0
    current = []
    for character in block:
        if character == "{":
            depth += 1
        elif character == "}":
            depth -= 1
        if character == "," and depth == 0:
            modules.append("".join(current))
            current = []
        else:
            current.append(character)
    modules.append("".join(current))

    names = []
    for entry in modules:
        entry = entry.strip()
        if not entry:
            continue
        if "::" in entry:
            head = entry.split("::", 1)[0].strip()
        else:
            head = entry
        if head.isidentifier():
            names.append(head)
    return names


def main():
    if not os.path.isdir(SRC):
        print(f"no source directory at {SRC}", file=sys.stderr)
        return 1

    sources = sorted(f for f in os.listdir(SRC) if f.endswith(".rs"))
    if not sources:
        print("no Rust sources found", file=sys.stderr)
        return 1

    # What each module file defines.
    defined = {}
    for name in sources:
        with open(os.path.join(SRC, name), encoding="utf-8") as handle:
            defined[name[:-3]] = set(ITEM.findall(strip_comments_and_strings(handle.read())))

    problems = []

    # Every reference must resolve.
    for name in sources:
        module = name[:-3]
        with open(os.path.join(SRC, name), encoding="utf-8") as handle:
            text = strip_comments_and_strings(handle.read())
        for target, item in sorted(set(REFERENCE.findall(text))):
            if target in EXTERNAL or target == module or target not in defined:
                continue
            if item not in defined[target]:
                problems.append(f"src/{name}: {target}::{item} is not defined in src/{target}.rs")

    # Every module imported by the binary must be registered and have a file.
    with open(os.path.join(SRC, "main.rs"), encoding="utf-8") as handle:
        main_text = strip_comments_and_strings(handle.read())
    with open(os.path.join(SRC, "lib.rs"), encoding="utf-8") as handle:
        registered = set(MODULE.findall(strip_comments_and_strings(handle.read())))
    binary = set(BINARY_MODULE.findall(main_text))

    for module in sorted(binary):
        if not os.path.exists(os.path.join(SRC, f"{module}.rs")):
            problems.append(f"src/main.rs declares `mod {module}` but src/{module}.rs does not exist")
    for module in sorted(registered):
        if not os.path.exists(os.path.join(SRC, f"{module}.rs")):
            problems.append(f"src/lib.rs declares `pub mod {module}` but src/{module}.rs does not exist")

    # Everything main.rs pulls out of the library crate must be one of those.
    match = re.search(r"use bedrock::\{(.*?)\n\};", main_text, re.S)
    if match:
        for name in import_modules(match.group(1)):
            if name in registered or name in binary:
                continue
            problems.append(f"src/main.rs imports `{name}` from the library, but it is not a module")

    # And every library module must be reachable from lib.rs.
    for name in sources:
        module = name[:-3]
        if module in ("lib", "main"):
            continue
        if module not in registered and module not in binary:
            problems.append(f"src/{name} exists but is declared in neither lib.rs nor main.rs")

    if problems:
        print(f"{len(problems)} problem(s) found before compiling:\n")
        for problem in problems:
            print(f"  {problem}")
        return 1

    print(
        f"checked {len(sources)} files, {len(registered)} library modules and "
        f"{len(binary)} binary modules: every cross-module reference resolves"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
