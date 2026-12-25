/* Bedrock documentation — theme, navigation, search, TOC, diagrams, highlighting.
   No dependencies; works from a file:// URL. */
(function () {
  "use strict";

  var root = document.documentElement;

  /* ------------------------------------------------------------------ theme */
  function currentTheme() {
    return root.dataset.theme === "dark" ? "dark" : "light";
  }
  function applyTheme(theme) {
    root.dataset.theme = theme;
    try { localStorage.setItem("bedrock-theme", theme); } catch (e) {}
    var btn = document.getElementById("theme-toggle");
    if (btn) btn.setAttribute("aria-label", theme === "dark" ? "Switch to light theme" : "Switch to dark theme");
  }
  var themeBtn = document.getElementById("theme-toggle");
  if (themeBtn) {
    themeBtn.addEventListener("click", function () {
      applyTheme(currentTheme() === "dark" ? "light" : "dark");
    });
  }

  /* ------------------------------------------------------------------ sidebar */
  var menuBtn = document.getElementById("menu-toggle");
  var sidebar = document.getElementById("sidebar");
  var scrim = document.getElementById("scrim");
  function closeSidebar() {
    if (sidebar) sidebar.classList.remove("open");
    if (scrim) scrim.hidden = true;
    if (menuBtn) menuBtn.setAttribute("aria-expanded", "false");
  }
  if (menuBtn && sidebar) {
    menuBtn.addEventListener("click", function () {
      var open = sidebar.classList.toggle("open");
      if (scrim) scrim.hidden = !open;
      menuBtn.setAttribute("aria-expanded", String(open));
    });
    if (scrim) scrim.addEventListener("click", closeSidebar);
    document.addEventListener("keydown", function (e) {
      if (e.key === "Escape") closeSidebar();
    });
  }

  /* ------------------------------------------------------------------ headings */
  function slug(text) {
    return text.toLowerCase().replace(/[^\w\s-]/g, "").trim().replace(/\s+/g, "-").slice(0, 60) || "section";
  }
  var article = document.querySelector(".prose");
  var headings = [];
  if (article) {
    Array.prototype.forEach.call(article.querySelectorAll("h2, h3"), function (h) {
      if (!h.id) h.id = slug(h.textContent);
      headings.push(h);
    });
  }

  /* ------------------------------------------------------------------ TOC */
  var tocList = document.getElementById("toc-list");
  if (tocList && headings.length) {
    headings.forEach(function (h) {
      var li = document.createElement("li");
      if (h.tagName === "H3") li.className = "toc-h3";
      var a = document.createElement("a");
      a.href = "#" + h.id;
      a.textContent = h.textContent;
      li.appendChild(a);
      tocList.appendChild(li);
    });
  }

  /* ------------------------------------------------------------------ scrollspy */
  var tocLinks = tocList ? Array.prototype.slice.call(tocList.querySelectorAll("a")) : [];
  var progressBar = document.getElementById("progress-bar");
  function onScroll() {
    if (progressBar) {
      var doc = document.documentElement;
      var max = doc.scrollHeight - doc.clientHeight;
      var pct = max > 0 ? Math.min(100, Math.max(0, (doc.scrollTop / max) * 100)) : 0;
      progressBar.style.width = pct.toFixed(1) + "%";
    }
    if (tocLinks.length) {
      var active = null;
      for (var i = 0; i < headings.length; i++) {
        if (headings[i].getBoundingClientRect().top <= 120) active = headings[i].id;
      }
      tocLinks.forEach(function (a) {
        a.classList.toggle("active", a.getAttribute("href") === "#" + active);
      });
    }
  }
  window.addEventListener("scroll", onScroll, { passive: true });
  onScroll();

  /* ------------------------------------------------------------------ code blocks */
  var LANG_LABELS = { sh: "Shell", rust: "Rust", toml: "TOML", json: "JSON", text: "Text" };

  Array.prototype.forEach.call(document.querySelectorAll(".prose pre"), function (pre) {
    var code = pre.querySelector("code");
    var lang = "text";
    if (code) {
      var match = /language-([a-z]+)/.exec(code.className || "");
      if (match) lang = match[1];
    }

    // Wrap the block so it can carry a header strip without the strip scrolling
    // sideways with the code.
    var wrap = document.createElement("div");
    wrap.className = "code-block";
    pre.parentNode.insertBefore(wrap, pre);
    wrap.appendChild(pre);

    var head = document.createElement("div");
    head.className = "code-head";
    var label = document.createElement("span");
    label.textContent = LANG_LABELS[lang] || lang;
    head.appendChild(label);

    var btn = document.createElement("button");
    btn.className = "copy-btn";
    btn.type = "button";
    btn.textContent = "Copy";
    btn.setAttribute("aria-label", "Copy code");
    btn.addEventListener("click", function () {
      var text = code ? code.textContent : pre.textContent;
      var done = function () {
        btn.textContent = "Copied";
        btn.classList.add("copied");
        setTimeout(function () { btn.textContent = "Copy"; btn.classList.remove("copied"); }, 1400);
      };
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(text).then(done, function () { fallback(text, done); });
      } else {
        fallback(text, done);
      }
    });
    head.appendChild(btn);
    wrap.insertBefore(head, pre);
  });

  function fallback(text, done) {
    var ta = document.createElement("textarea");
    ta.value = text;
    ta.style.position = "fixed";
    ta.style.opacity = "0";
    document.body.appendChild(ta);
    ta.select();
    try { document.execCommand("copy"); done(); } catch (e) {}
    document.body.removeChild(ta);
  }

  /* ------------------------------------------------------------------ syntax highlighting */
  function esc(s) {
    return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
  }

  var KEYWORDS = /^(fn|let|mut|pub|use|mod|struct|enum|impl|match|if|else|while|for|in|return|const|static|unsafe|extern|as|ref|self|Self|crate|where|type|trait|loop|break|continue|true|false|move|dyn)$/;

  var TOKENS = {
    rust: /(\/\/[^\n]*)|("(?:[^"\\]|\\.)*")|(\b\d[\d_]*(?:\.\d+)?\b)|([A-Za-z_][A-Za-z0-9_]*)/g,
    sh: /(#[^\n]*)|("(?:[^"\\]|\\.)*"|'[^']*')|(\b\d+\b)|([A-Za-z_][A-Za-z0-9_-]*)/g,
    toml: /(#[^\n]*)|("(?:[^"\\]|\\.)*"|'[^']*')|(\b\d+\b)|([A-Za-z_][A-Za-z0-9_-]*)/g,
    json: /("(?:[^"\\]|\\.)*")|(\b\d+(?:\.\d+)?\b|\btrue\b|\bfalse\b|\bnull\b)|([A-Za-z_][A-Za-z0-9_]*)/g
  };

  function highlight(text, lang) {
    var re = TOKENS[lang];
    if (!re) return esc(text);
    var out = "";
    var last = 0;
    var m;
    re.lastIndex = 0;
    while ((m = re.exec(text)) !== null) {
      if (m.index > last) out += esc(text.slice(last, m.index));
      var whole = m[0];
      var cls = null;
      if (m[1] !== undefined && lang !== "json") cls = "tok-com";
      else if (m[1] !== undefined && lang === "json") cls = "tok-str";
      else if (m[2] !== undefined) cls = "tok-str";
      else if (m[3] !== undefined) cls = "tok-num";
      else if (m[4] !== undefined) {
        if (lang === "rust" && KEYWORDS.test(m[4])) cls = "tok-kw";
        else if (lang === "rust" && /^[A-Z]/.test(m[4])) cls = "tok-ty";
        else cls = null;
      }
      if (cls) out += '<span class="' + cls + '">' + esc(whole) + "</span>";
      else out += esc(whole);
      last = m.index + whole.length;
    }
    if (last < text.length) out += esc(text.slice(last));
    return out;
  }

  Array.prototype.forEach.call(document.querySelectorAll(".prose pre code"), function (code) {
    var cls = code.className || "";
    var m = /language-([a-z]+)/.exec(cls);
    var lang = m ? m[1] : "text";
    if (!TOKENS[lang]) return;
    code.innerHTML = highlight(code.textContent, lang);
  });

  /* ------------------------------------------------------------------ diagrams */
  function wireDiagram(container, detailEl, buttonSelector) {
    var buttons = Array.prototype.slice.call(container.querySelectorAll(buttonSelector));
    var details = {};
    Array.prototype.forEach.call(container.querySelectorAll("[data-for]"), function (node) {
      details[node.getAttribute("data-for")] = node.innerHTML;
    });
    buttons.forEach(function (btn) {
      btn.addEventListener("click", function () {
        buttons.forEach(function (b) { b.setAttribute("aria-pressed", String(b === btn)); });
        var key = btn.getAttribute("data-detail");
        detailEl.innerHTML = details[key] || '<p class="diagram-hint">No further detail.</p>';
      });
    });
  }
  var archDiagram = document.getElementById("arch-diagram");
  if (archDiagram) {
    wireDiagram(archDiagram, document.getElementById("arch-detail"), ".dnode");
  }
  var flowDiagram = document.getElementById("flow-diagram");
  if (flowDiagram) {
    wireDiagram(flowDiagram, document.getElementById("flow-detail"), ".fnode");
  }

  /* ------------------------------------------------------------------ back to top */
  var toTop = document.createElement("button");
  toTop.className = "to-top";
  toTop.type = "button";
  toTop.setAttribute("aria-label", "Back to top");
  toTop.innerHTML = '<svg viewBox="0 0 20 20" width="16" height="16" aria-hidden="true"><path d="M10 15V5M5.5 9.5 10 5l4.5 4.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>';
  toTop.addEventListener("click", function () {
    window.scrollTo({ top: 0, behavior: "smooth" });
  });
  document.body.appendChild(toTop);
  window.addEventListener("scroll", function () {
    toTop.classList.toggle("visible", window.scrollY > 700);
  }, { passive: true });

  /* ------------------------------------------------------------------ search */
  var backdrop = document.getElementById("search-backdrop");
  var input = document.getElementById("search-input");
  var results = document.getElementById("search-results");
  var openBtn = document.getElementById("search-open");
  var closeBtn = document.getElementById("search-close");
  var open404 = document.getElementById("search-open-404");
  var index = window.BEDROCK_SEARCH || [];
  var selected = -1;

  function openSearch() {
    if (!backdrop) return;
    backdrop.hidden = false;
    if (input) { input.value = ""; input.focus(); }
    render("");
  }
  function closeSearch() {
    if (backdrop) backdrop.hidden = true;
  }

  function normalize(text) {
    return String(text).toLowerCase().replace(/[-_]/g, " ").replace(/\s+/g, " ");
  }

  function score(entry, terms) {
    var title = normalize(entry.t);
    var heads = normalize(entry.h.join(" "));
    var hay = normalize(entry.t + " " + entry.h.join(" ") + " " + entry.x);
    var total = 0;
    var hit = 0;
    for (var i = 0; i < terms.length; i++) {
      if (hay.indexOf(terms[i]) === -1) continue;
      hit += 1;
      total += 10;
      if (heads.indexOf(terms[i]) !== -1) total += 60;
      if (title.indexOf(terms[i]) !== -1) total += 40;
    }
    if (!hit) return 0;
    return { total: total + hit * 100, hit: hit };
  }

  function render(query) {
    if (!results) return;
    results.innerHTML = "";
    selected = -1;
    var terms = normalize(query).split(" ").filter(Boolean);
    var matches = [];
    index.forEach(function (entry) {
      if (!terms.length) { matches.push({ e: entry, s: 1, hit: 0 }); return; }
      var r = score(entry, terms);
      if (r) matches.push({ e: entry, s: r.total, hit: r.hit });
    });
    // A page containing every word of the query is a better answer than one
    // containing some of them, so prefer the complete matches when any exist.
    if (terms.length > 1) {
      var complete = matches.filter(function (m) { return m.hit === terms.length; });
      if (complete.length) matches = complete;
    }
    matches.sort(function (a, b) { return b.s - a.s; });
    matches = matches.slice(0, 12);

    if (!matches.length) {
      var li = document.createElement("li");
      li.className = "r-empty";
      li.textContent = "No results for \u201c" + query + "\u201d.";
      results.appendChild(li);
      return;
    }
    matches.forEach(function (m, i) {
      var li = document.createElement("li");
      li.setAttribute("role", "option");
      var a = document.createElement("a");
      a.href = m.e.u;
      var title = document.createElement("div");
      title.className = "r-title";
      title.textContent = m.e.t;
      var sub = document.createElement("div");
      sub.className = "r-sub";
      sub.textContent = m.e.h.slice(0, 3).join(" \u00b7 ");
      a.appendChild(title);
      if (m.e.h.length) a.appendChild(sub);
      li.appendChild(a);
      if (i === 0) a.setAttribute("aria-selected", "true");
      results.appendChild(li);
    });
  }

  function move(delta) {
    var items = results.querySelectorAll("a");
    if (!items.length) return;
    if (selected >= 0) items[selected].removeAttribute("aria-selected");
    selected = (selected + delta + items.length) % items.length;
    items[selected].setAttribute("aria-selected", "true");
    items[selected].scrollIntoView({ block: "nearest" });
  }

  if (openBtn) openBtn.addEventListener("click", openSearch);
  if (open404) open404.addEventListener("click", openSearch);
  if (closeBtn) closeBtn.addEventListener("click", closeSearch);
  if (backdrop) backdrop.addEventListener("click", function (e) { if (e.target === backdrop) closeSearch(); });
  if (input) {
    input.addEventListener("input", function () { render(input.value); });
    input.addEventListener("keydown", function (e) {
      if (e.key === "ArrowDown") { e.preventDefault(); move(1); }
      else if (e.key === "ArrowUp") { e.preventDefault(); move(-1); }
      else if (e.key === "Enter") {
        var items = results.querySelectorAll("a");
        var target = selected >= 0 ? items[selected] : items[0];
        if (target) { e.preventDefault(); window.location.href = target.getAttribute("href"); }
      }
    });
  }
  document.addEventListener("keydown", function (e) {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
      e.preventDefault();
      if (backdrop && backdrop.hidden) openSearch(); else closeSearch();
    } else if (e.key === "Escape") {
      closeSearch();
    } else if (e.key === "/" && document.activeElement === document.body) {
      e.preventDefault();
      openSearch();
    }
  });
})();
