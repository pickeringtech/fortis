// What a page of the documentation does beside being read: the contents follow the reader, code is copied, the chapters fold away on
// a phone, and search. A page works without it. conformance/tools/site.py writes the search index, a script of its own that defines
// window.FORTIS_SEARCH, one entry per section: {u: address from the site's root, p: page, h: heading, m: mode, x: text}.
(function () {
  "use strict";
  const html = document.documentElement, body = document.body, root = body.dataset.root || ".";
  const $ = (s, at = document) => at.querySelector(s), $$ = (s, at = document) => [...at.querySelectorAll(s)];
  const said = $("#said"), say = text => { if (said) said.textContent = text; };

  // ---- on this page: the section being read, and a mark that moves to it
  const toc = $(".toc"), list = toc && $("nav > ol", toc);
  if (list) {
    const links = $$("a", list), heads = links.map(link => document.getElementById(decodeURIComponent(link.hash.slice(1))));
    const mark = document.createElement("i");
    mark.className = "mark";
    list.append(mark);
    let tops = [], now = -1, waiting = false;
    const measure = () => { tops = heads.map(head => head.getBoundingClientRect().top + scrollY); follow(); };
    function follow() {
      waiting = false;
      const line = scrollY + Math.min(innerHeight * .3, 240);
      let at = 0;
      while (at + 1 < tops.length && tops[at + 1] <= line) at++;
      if (innerHeight + scrollY >= html.scrollHeight - 4) {                       // the last sections may never reach the line
        const named = heads.findIndex(head => "#" + head.id === location.hash);
        at = named > at ? named : at;
      }
      if (at === now) return;
      now = at;
      links.forEach((link, i) => { if (i === at) link.setAttribute("aria-current", "true"); else link.removeAttribute("aria-current"); });
      const section = links[at].closest(".toc nav > ol > li");
      [...list.children].forEach(item => item.classList.toggle("here", item === section));
      const link = links[at].getBoundingClientRect(), from = list.getBoundingClientRect().top;
      mark.style.transform = `translateY(${link.top - from}px) scaleY(${link.height})`;
      const box = toc.getBoundingClientRect();
      if (link.top < box.top + 40 || link.bottom > box.bottom - 40) toc.scrollTop += link.top - box.top - box.height / 2;
    }
    measure();
    addEventListener("scroll", () => { if (!waiting) { waiting = true; requestAnimationFrame(follow); } }, { passive: true });
    addEventListener("hashchange", () => requestAnimationFrame(follow));
    new ResizeObserver(() => { now = -1; measure(); }).observe($("main"));
  }
  $$(".fold a").forEach(link => link.addEventListener("click", () => { link.closest("details").open = false; }));

  // ---- the chapters: the list keeps its place from page to page, with this page in sight
  const side = $(".side");
  if (side) {
    const key = "fortis-chapters:" + ($(".sets [aria-current]", side) || {}).textContent;
    const show = () => {
      const here = $(".group [aria-current]", side);
      if (!here) return;
      const link = here.getBoundingClientRect(), box = side.getBoundingClientRect();
      if (link.top < box.top + 60 || link.bottom > box.bottom - 60) side.scrollTop += link.top - box.top - box.height / 2;
    };
    try { side.scrollTop = Number(sessionStorage.getItem(key)) || 0; } catch { /* storage may be off */ }
    show();
    addEventListener("pagehide", () => { try { sessionStorage.setItem(key, side.scrollTop); } catch { /* it starts at this page */ } });

    // on a phone it opens over the page, from the bar that says where you are
    const opener = $(".where"), narrow = matchMedia("(max-width: 980px)");
    const isOpen = () => html.classList.contains("chapters-open");
    const open = (want, focus = true) => {
      if (want === isOpen()) return;
      html.classList.toggle("chapters-open", want);
      opener.setAttribute("aria-expanded", String(want));
      $$("main, .foot").forEach(el => { el.inert = want; });
      if (want) { show(); ($(".group [aria-current]", side) || side).focus({ preventScroll: true }); } else if (focus) opener.focus({ preventScroll: true });
    };
    opener.setAttribute("role", "button");
    opener.setAttribute("aria-expanded", "false");
    opener.setAttribute("aria-controls", "docs-chapters");
    opener.addEventListener("click", event => { event.preventDefault(); open(!isOpen()); });
    opener.addEventListener("keydown", event => { if (event.key === " ") { event.preventDefault(); open(!isOpen()); } });
    side.addEventListener("click", event => { if (event.target.closest("a[aria-current=page]") && isOpen()) { event.preventDefault(); open(false); } });
    addEventListener("keydown", event => { if (event.key === "Escape") open(false); });
    narrow.addEventListener("change", () => open(false, false));
    addEventListener("pageshow", event => { if (event.persisted) open(false, false); });
  }

  // ---- copying: a program as it is; of a terminal, the commands without their prompts and what they printed
  const commands = text => {
    const out = [];
    let joined = false;
    text.split("\n").forEach(line => {
      if (!joined && !line.startsWith("$ ")) return;
      out.push(joined ? line : line.slice(2));
      joined = line.endsWith("\\");
    });
    return out.join("\n");
  };
  async function copy(text) {
    try { await navigator.clipboard.writeText(text); return true; } catch {
      const area = document.createElement("textarea"), focused = document.activeElement;
      area.value = text;
      area.style.cssText = "position:fixed;top:0;left:0;opacity:0";
      body.append(area);
      area.select();
      let done = false;
      try { done = document.execCommand("copy"); } catch { /* said below */ }
      area.remove();
      if (focused) focused.focus({ preventScroll: true });
      return done;
    }
  }
  document.addEventListener("click", async event => {
    const button = event.target.closest(".take");
    if (!button) return;
    const block = button.closest("div.code"), text = $("pre code", block).textContent;
    const done = await copy((block.dataset.lang === "console" ? commands(text) : text) + "\n");
    button.textContent = done ? "Copied" : "Select it to copy";
    button.classList.toggle("copied", done);
    say(button.textContent);
    clearTimeout(button.back);
    button.back = setTimeout(() => { button.textContent = "Copy"; button.classList.remove("copied"); }, 1800);
  });

  // ---- search: the index is loaded when the box is first wanted
  const SETS = { human: "Guide", agent: "For agents", spec: "Reference", release: "Releases", home: "README" };
  const FIRST = body.classList.contains("mode-agent") ? { agent: 1.3, human: 1, spec: 1, release: .5, home: .7 } : { human: 1.4, spec: 1, agent: .6, release: .5, home: .9 };
  let index = null, loading = null, box = null, at = 0, shown = "";

  function load() {
    return loading || (loading = new Promise((done, failed) => {
      const script = document.createElement("script");
      script.src = root + "/" + body.dataset.search;
      script.onload = () => {
        index = (window.FORTIS_SEARCH || []).map(entry => ({ ...entry, head: entry.h.toLowerCase(), page: entry.p.toLowerCase(), text: entry.x.toLowerCase() }));
        done();
      };
      script.onerror = () => { loading = null; script.remove(); failed(); };
      document.head.append(script);
    }));
  }

  const starts = (text, term) => { const i = text.indexOf(term); return i === 0 || (i > 0 && !/[\p{L}\p{N}]/u.test(text[i - 1])) || (i > 0 && text.includes(" " + term)); };
  function score(entry, terms, whole) {
    let points = 0;
    for (const term of terms) {
      const head = entry.head.includes(term), page = entry.page.includes(term), text = entry.text.includes(term);
      if (!head && !page && !text) return 0;
      points += (head ? (starts(entry.head, term) ? 12 : 5) : 0) + (page ? (starts(entry.page, term) ? 6 : 2) : 0) + (text ? Math.min(entry.text.split(term).length - 1, 8) * (starts(entry.text, term) ? 1.2 : .5) : 0);
    }
    if (entry.head === whole) points += 40;
    else if (entry.head.startsWith(whole)) points += 18;
    if (entry.page === whole && !entry.u.includes("#")) points += 40;             // the chapter itself
    if (!entry.u.includes("#")) points += 1;
    if (terms.length > 1 && entry.text.includes(whole)) points += 6;
    return points * FIRST[entry.m] * (entry.u.includes("known-limitations") ? .4 : 1);
  }

  // the words of TEXT as nodes, with the terms marked
  function marked(into, text, terms) {
    const any = new RegExp("(" + terms.map(t => t.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).sort((a, b) => b.length - a.length).join("|") + ")", "ig");
    text.split(any).forEach((part, i) => {
      if (!part) return;
      if (i % 2) { const mark = document.createElement("mark"); mark.textContent = part; into.append(mark); } else into.append(part);
    });
    return into;
  }
  const make = (tag, text = "", set = {}) => { const el = document.createElement(tag); el.textContent = text; Object.entries(set).forEach(([k, v]) => el.setAttribute(k, v)); return el; };

  function hit(address, title, where, terms = [], text = "") {
    const link = make("a", "", { href: root + "/" + address, role: "option", tabindex: "-1" });
    link.append(terms.length ? marked(make("b"), title, terms) : make("b", title), make("small", where));
    if (text) {
      const lower = text.toLowerCase(), found = Math.max(0, Math.min(...terms.map(t => lower.indexOf(t)).filter(i => i >= 0)));
      const from = Number.isFinite(found) && found > 70 ? text.indexOf(" ", found - 60) + 1 : 0;
      link.append(marked(make("span"), (from ? "… " : "") + text.slice(from, from + 220), terms));
    }
    return link;
  }

  function results() {
    const input = $("input", box), hits = $(".hits", box), whole = input.value.trim().toLowerCase().replace(/\s+/g, " "), terms = [...new Set(whole.split(" ").filter(Boolean))];
    if (terms.length && !index) { hits.replaceChildren(make("p", "Loading the index…")); return; }
    if (hits.childElementCount && whole === shown) return;
    shown = whole;
    hits.replaceChildren();
    hits.scrollTop = 0;
    if (!terms.length) {
      [["guide/tour.html", "A tour of Fortis", "Start here"], ["guide/07-ownership.html", "Ownership", "The language"], ["guide/web-service.html", "Build a web service", "Build something"],
        ["guide/errors.html", "Error codes, explained", "Type a code, such as E-OWN-020, to go to its entry"], ["guide/library.html", "The core library", "Look it up"]]
        .forEach(entry => hits.append(hit(...entry)));
    } else {
      const best = new Map();                                                    // a long section is indexed in pieces: it is shown once
      index.forEach(entry => {
        const points = score(entry, terms, whole), old = best.get(entry.u);
        if (points > 0 && (!old || old[0] < points)) best.set(entry.u, [points, entry]);
      });
      const found = [...best.values()].sort((a, b) => b[0] - a[0]).slice(0, 30);
      found.forEach(([, e]) => hits.append(hit(e.u, e.h, SETS[e.m] + (e.p === e.h ? "" : " / " + e.p), terms, e.x.startsWith(e.h) ? e.x.slice(e.h.length).trim() : e.x)));
      if (!found.length) hits.append(make("p", `Nothing has all of “${input.value.trim()}”. Try fewer words, or one code or name.`));
      say(found.length ? `${found.length} results` : "No results");
    }
    $$("a", hits).forEach((link, i) => { link.id = "hit-" + i; });
    choose(0);
  }

  function choose(to, scroll = true) {
    const links = $$(".hits a", box), input = $("input", box);
    if (!links.length) { input.removeAttribute("aria-activedescendant"); return; }
    at = (to + links.length) % links.length;
    links.forEach((link, i) => link.setAttribute("aria-selected", String(i === at)));
    input.setAttribute("aria-activedescendant", links[at].id);
    if (scroll) links[at].scrollIntoView({ block: "nearest" });
  }

  function build() {
    box = make("dialog", "", { class: "search", "aria-label": "Search the documentation" });
    const form = make("form", "", { role: "search" }), hits = make("div", "", { class: "hits", role: "listbox", id: "hits", "aria-label": "Results" });
    const input = make("input", "", { type: "search", placeholder: "A word, a name or an error code", autocomplete: "off", autocapitalize: "off", spellcheck: "false", role: "combobox", "aria-label": "Search", "aria-expanded": "true", "aria-controls": "hits", "aria-autocomplete": "list" });
    const close = make("button", "Close", { type: "button", class: "close" }), keys = make("p", "", { class: "keys", "aria-hidden": "true" });
    [["↑↓", "choose"], ["↵", "open"], ["esc", "close"]].forEach(([key, what]) => { const one = make("span"); one.append(make("kbd", key), what); keys.append(one); });
    const glass = $(".find svg");
    form.append(...(glass ? [glass.cloneNode(true)] : []), input, close);
    box.append(form, hits, keys);
    body.append(box);
    input.addEventListener("input", results);
    input.addEventListener("keydown", event => {
      const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
      if (step) { event.preventDefault(); choose(at + step); }
      if (event.key === "Escape" && !event.isComposing) { event.preventDefault(); box.close(); }     // at the first press: a browser may only empty the box with it
    });
    form.addEventListener("submit", event => { event.preventDefault(); const link = $$(".hits a", box)[at]; if (link) link.click(); });
    hits.addEventListener("pointermove", event => { const link = event.target.closest("a"); if (link && link.getAttribute("aria-selected") !== "true") choose($$("a", hits).indexOf(link), false); });
    hits.addEventListener("click", event => { const link = event.target.closest("a"); if (link && !event.ctrlKey && !event.metaKey && !event.shiftKey) box.close(); });
    close.addEventListener("click", () => box.close());
    box.addEventListener("click", event => { if (event.target === box) box.close(); });
  }

  function find() {
    if (!box) build();
    if (box.open) return;
    shown = null;
    box.showModal();
    $("input", box).select();
    results();
    load().then(() => { shown = null; results(); }, () => $(".hits", box).replaceChildren(make("p", "The search index did not load. Check the connection, and open search again.")));
  }
  $$(".find").forEach(button => {
    button.addEventListener("click", find);
    button.addEventListener("pointerenter", () => { load().catch(() => {}); }, { once: true });
  });
  addEventListener("keydown", event => {
    const typing = event.target.closest && event.target.closest("input, textarea, select, [contenteditable]");
    if ((event.key === "/" && !typing && !event.ctrlKey && !event.metaKey && !event.altKey) || (event.key.toLowerCase() === "k" && (event.ctrlKey || event.metaKey))) {
      event.preventDefault();
      find();
    }
  });
})();
