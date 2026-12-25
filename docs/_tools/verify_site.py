#!/usr/bin/env python3
"""Check the generated documentation site for broken links and missing structure.

Run after build_site.py:

    python3 docs/_tools/verify_site.py

It is deliberately strict: it fails on a dead internal link, a dead anchor, a
page missing a title or a lede, a nav entry that points at nothing, and a page
that exists but is not in the navigation.
"""
from __future__ import annotations

import html
import json
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
DOCS = HERE.parent
sys.path.insert(0, str(HERE))

from content import NAV, PAGES  # noqa: E402

errors: list[str] = []
warnings: list[str] = []


def fail(message: str) -> None:
    errors.append(message)


def slug(text: str) -> str:
    text = re.sub(r"<[^>]+>", "", text)
    text = html.unescape(text).lower()
    text = re.sub(r"[^\w\s-]", "", text)
    return re.sub(r"\s+", "-", text.strip())[:60] or "section"


def anchors_in(page: str) -> set[str]:
    ids = set(re.findall(r'id="([^"]+)"', page))
    for match in re.finditer(r"<h([23])[^>]*>(.*?)</h\1>", page, flags=re.S):
        text = re.sub(r"<[^>]+>", "", match.group(2))
        ids.add(slug(text))
    return ids


def main() -> int:
    pages = sorted(p.name for p in DOCS.glob("*.html"))
    print(f"pages found: {len(pages)}")

    # 1. every page in PAGES was written
    for url in PAGES:
        if not (DOCS / url).exists():
            fail(f"missing page: {url}")

    # 2. navigation covers every page
    nav_urls = {url for _, entries in NAV for url, _ in entries}
    for url in pages:
        if url not in nav_urls and url != "404.html":
            fail(f"page not in navigation: {url}")
    for url in nav_urls:
        if not (DOCS / url).exists():
            fail(f"navigation points at a missing page: {url}")

    # 3. per-page structure
    anchors: dict[str, set[str]] = {}
    for name in pages:
        page = (DOCS / name).read_text(encoding="utf-8")
        anchors[name] = anchors_in(page)
        if "<title>" not in page:
            fail(f"{name}: no <title>")
        if 'name="description"' not in page:
            fail(f"{name}: no meta description")
        if 'class="lede"' not in page and name != "404.html":
            fail(f"{name}: no lede paragraph")
        if 'id="toc-list"' not in page:
            fail(f"{name}: no table of contents container")
        if 'id="theme-toggle"' not in page:
            fail(f"{name}: no theme toggle")
        if 'id="search-open"' not in page:
            fail(f"{name}: no search button")
        if "assets/site.css" not in page or "assets/site.js" not in page:
            fail(f"{name}: assets not linked")
        if "[cite:" in page:
            fail(f"{name}: contains a citation marker")
        if "<h1" not in page:
            fail(f"{name}: no h1")

    # 4. internal links and anchors
    link_count = 0
    for name in pages:
        page = (DOCS / name).read_text(encoding="utf-8")
        for href in re.findall(r'href="([^"]+)"', page):
            if href.startswith(("http://", "https://", "mailto:")):
                continue
            if href.startswith("#"):
                target = href[1:]
                if target and target not in anchors[name]:
                    fail(f"{name}: dead anchor #{target}")
                continue
            if href.startswith("assets/"):
                if not (DOCS / href).exists():
                    fail(f"{name}: missing asset {href}")
                continue
            link_count += 1
            path, _, anchor = href.partition("#")
            if not (DOCS / path).exists():
                fail(f"{name}: dead link {href}")
            elif anchor and anchor not in anchors.get(path, set()):
                fail(f"{name}: dead anchor {href}")

    # 5. the search index
    index_file = DOCS / "assets" / "search-index.js"
    if not index_file.exists():
        fail("missing assets/search-index.js")
    else:
        raw = index_file.read_text(encoding="utf-8")
        prefix = "window.BEDROCK_SEARCH = "
        if not raw.startswith(prefix):
            fail("search index has the wrong shape")
        else:
            data = json.loads(raw[len(prefix):].rstrip().rstrip(";"))
            print(f"search index: {len(data)} entries")
            if len(data) != len(pages) - 1:  # 404 is excluded
                fail(f"search index covers {len(data)} of {len(pages) - 1} pages")
            for entry in data:
                if not entry.get("t") or not entry.get("u"):
                    fail(f"search entry incomplete: {entry}")

    # 6. the assets exist and are not empty
    for asset in ("assets/site.css", "assets/site.js"):
        path = DOCS / asset
        if not path.exists() or path.stat().st_size < 500:
            fail(f"asset missing or too small: {asset}")

    # 7. code blocks are language-tagged
    for name in pages:
        page = (DOCS / name).read_text(encoding="utf-8")
        for block in re.findall(r"<pre><code([^>]*)>", page):
            if "language-" not in block:
                fail(f"{name}: a code block has no language class")
                break

    print(f"internal links checked: {link_count}")
    for w in warnings:
        print(f"warning: {w}")
    if errors:
        print(f"\n{len(errors)} problem(s):")
        for e in errors:
            print(f"  - {e}")
        return 1
    print("site is consistent: every link, anchor, page and asset resolves")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
