#!/usr/bin/env python3
"""Build the Bedrock documentation site.

Reads the page content from ``content.py`` (a plain Python dict of HTML
fragments) and writes static pages into ``docs/``.  There is no dependency on a
framework and no network access: the output is plain HTML, one stylesheet, one
script and one generated search index, so it opens correctly from a file:// URL
as well as from a web server.

Run it from anywhere:

    python3 docs/_tools/build_site.py

It is idempotent: it overwrites only the generated files it owns.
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

from content import NAV, PAGES, SITE  # noqa: E402


# --------------------------------------------------------------------------
# Helpers
# --------------------------------------------------------------------------
def strip_tags(fragment: str) -> str:
    """Turn an HTML fragment into searchable plain text."""
    text = re.sub(r"<pre.*?</pre>", " ", fragment, flags=re.S)
    text = re.sub(r"<[^>]+>", " ", text)
    text = html.unescape(text)
    return re.sub(r"\s+", " ", text).strip()


def page_title(slug: str) -> str:
    for _, entries in NAV:
        for url, title in entries:
            if url == slug:
                return title
    return slug


def breadcrumb(slug: str):
    for group, entries in NAV:
        for url, title in entries:
            if url == slug:
                return group, title
    return "", slug


def ordered_pages():
    """Every navigable page, in the order the sidebar shows them."""
    return [url for _, entries in NAV for url, _ in entries]


def page_nav(slug: str) -> str:
    """Previous/next links across the reading order."""
    order = ordered_pages()
    if slug not in order:
        return ""
    index = order.index(slug)
    parts = ['<nav class="page-nav" aria-label="Page navigation">']
    if index > 0:
        prev = order[index - 1]
        parts.append(
            f'<a class="pn-prev" href="{prev}"><div class="pn-label">Previous</div>'
            f'<div class="pn-title">{html.escape(page_title(prev))}</div></a>'
        )
    else:
        parts.append('<span class="pn-empty"></span>')
    if index + 1 < len(order):
        nxt = order[index + 1]
        parts.append(
            f'<a class="pn-next" href="{nxt}"><div class="pn-label">Next</div>'
            f'<div class="pn-title">{html.escape(page_title(nxt))}</div></a>'
        )
    else:
        parts.append('<span class="pn-empty"></span>')
    parts.append("</nav>")
    return "".join(parts)


def sidebar_html(current: str) -> str:
    parts = ['<nav class="nav" aria-label="Documentation">']
    for group, entries in NAV:
        parts.append(f'<div class="nav-group"><div class="nav-group-title">{html.escape(group)}</div><ul>')
        for url, title in entries:
            active = ' class="active" aria-current="page"' if url == current else ""
            parts.append(f'<li><a href="{url}"{active}>{html.escape(title)}</a></li>')
        parts.append("</ul></div>")
    parts.append("</nav>")
    return "".join(parts)


HEADER = """\
<header class="topbar">
  <button class="icon-btn menu-btn" id="menu-toggle" aria-label="Open navigation" aria-expanded="false">
    <span></span><span></span><span></span>
  </button>
  <a class="brand" href="index.html">
    <span class="brand-mark" aria-hidden="true">B</span>
    <span class="brand-name">Bedrock</span>
    <span class="brand-tag">docs</span>
  </a>
  <nav class="topnav" aria-label="Primary">
    <a href="index.html">Documentation</a>
    <a href="getting-started.html">Tutorials</a>
    <a href="commands.html">Reference</a>
    <a class="gh" href="https://github.com/muterornament/Bedrock" rel="noopener">GitHub</a>
  </nav>
  <div class="topbar-actions">
    <button class="icon-btn" id="search-open" aria-label="Search documentation (Ctrl+K)">
      <svg viewBox="0 0 20 20" width="16" height="16" aria-hidden="true"><circle cx="9" cy="9" r="6" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M13.5 13.5 18 18" stroke="currentColor" stroke-width="1.6" fill="none"/></svg>
      <span class="kbd-hint">Ctrl K</span>
    </button>
    <button class="icon-btn" id="theme-toggle" aria-label="Toggle colour theme">
      <svg class="sun" viewBox="0 0 20 20" width="16" height="16" aria-hidden="true"><circle cx="10" cy="10" r="4" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M10 1v3M10 16v3M1 10h3M16 10h3M3.6 3.6l2.1 2.1M14.3 14.3l2.1 2.1M16.4 3.6l-2.1 2.1M5.7 14.3l-2.1 2.1" stroke="currentColor" stroke-width="1.6"/></svg>
      <svg class="moon" viewBox="0 0 20 20" width="16" height="16" aria-hidden="true"><path d="M16 12.5A7 7 0 1 1 7.5 4a5.5 5.5 0 0 0 8.5 8.5Z" fill="none" stroke="currentColor" stroke-width="1.6"/></svg>
    </button>
  </div>
</header>
"""

SEARCH_MODAL = """\
<div class="search-backdrop" id="search-backdrop" hidden>
  <div class="search-panel" role="dialog" aria-modal="true" aria-label="Search documentation">
    <div class="search-row">
      <svg viewBox="0 0 20 20" width="16" height="16" aria-hidden="true"><circle cx="9" cy="9" r="6" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M13.5 13.5 18 18" stroke="currentColor" stroke-width="1.6" fill="none"/></svg>
      <input id="search-input" type="search" placeholder="Search the documentation" autocomplete="off" aria-label="Search">
      <button class="icon-btn" id="search-close" aria-label="Close search">&times;</button>
    </div>
    <ul id="search-results" class="search-results" role="listbox" aria-label="Search results"></ul>
    <div class="search-foot"><span><kbd>↑</kbd><kbd>↓</kbd> navigate</span><span><kbd>Enter</kbd> open</span><span><kbd>Esc</kbd> close</span></div>
  </div>
</div>
"""


def shell(slug: str, body: str, description: str, is_home: bool = False) -> str:
    title = page_title(slug) if not is_home else "Bedrock — bare-metal AI server layer"
    group, name = breadcrumb(slug)
    crumbs = (
        f'<nav class="breadcrumbs" aria-label="Breadcrumb">'
        f'<a href="index.html">Docs</a><span>/</span>'
        f'<span>{html.escape(group)}</span><span>/</span>'
        f'<span aria-current="page">{html.escape(name)}</span></nav>'
        if not is_home
        else ""
    )
    heading = "" if is_home else f"<h1>{html.escape(name)}</h1>\n"
    return f"""<!doctype html>
<html lang="en" data-theme="light">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{html.escape(title)} — Bedrock</title>
<meta name="description" content="{html.escape(description)}">
<meta name="color-scheme" content="light dark">
<meta property="og:title" content="{html.escape(title)} — Bedrock">
<meta property="og:description" content="{html.escape(description)}">
<meta property="og:type" content="website">
<link rel="stylesheet" href="assets/site.css">
<script>try{{var t=localStorage.getItem('bedrock-theme');if(t)document.documentElement.dataset.theme=t;else document.documentElement.dataset.theme=matchMedia('(prefers-color-scheme: dark)').matches?'dark':'light';}}catch(e){{}}</script>
</head>
<body>
<a class="skip-link" href="#main">Skip to content</a>
<div class="progress"><div class="progress-bar" id="progress-bar"></div></div>
{HEADER}
<div class="layout">
  <aside class="sidebar" id="sidebar">
    {sidebar_html(slug)}
    <div class="sidebar-foot">
      <a href="https://github.com/muterornament/Bedrock" rel="noopener">Source on GitHub</a>
      <span>MIT licensed</span>
    </div>
  </aside>
  <div class="scrim" id="scrim" hidden></div>
  <main class="content" id="main">
    {crumbs}
    <article class="prose">
{heading}{body}
    </article>
    {page_nav(slug)}
    <footer class="page-foot">
      <a class="foot-link" href="index.html">&larr; Documentation home</a>
      <a class="foot-link" href="https://github.com/muterornament/Bedrock/issues" rel="noopener">Report an issue</a>
    </footer>
  </main>
  <aside class="toc" aria-label="On this page">
    <div class="toc-title">On this page</div>
    <ul id="toc-list"></ul>
  </aside>
</div>
{SEARCH_MODAL}
<script src="assets/search-index.js"></script>
<script src="assets/site.js"></script>
</body>
</html>
"""


def build_search_index() -> str:
    entries = []
    for url, html_body in PAGES.items():
        if url == "404.html":
            continue
        text = strip_tags(html_body)
        headings = re.findall(r"<h[23][^>]*>(.*?)</h[23]>", html_body, flags=re.S)
        headings = [strip_tags(h) for h in headings]
        entries.append(
            {
                "u": url,
                "t": page_title(url),
                "h": headings,
                "x": text[:4000],
            }
        )
    return "window.BEDROCK_SEARCH = " + json.dumps(entries, ensure_ascii=False) + ";\n"


def main() -> int:
    pages = dict(PAGES)
    written = 0
    for url, body in pages.items():
        is_home = url == "index.html"
        description = strip_tags(body)[:180] if not is_home else (
            "Bedrock is a bare-metal AI server layer in Rust: a freestanding "
            "x86-64 UEFI kernel that runs model inference directly on hardware."
        )
        document = shell(url, body, description, is_home=is_home)
        (DOCS / url).write_text(document, encoding="utf-8")
        written += 1

    (DOCS / "assets" / "search-index.js").write_text(build_search_index(), encoding="utf-8")

    print(f"wrote {written} pages and the search index into {DOCS}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
