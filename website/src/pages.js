// What the website's own pages do with a script: one example at a time on the home page, notes that stay lit, one record in two forms,
// and the timeline whose code turns into the next version. Every page is whole without it.
(function () {
  const root = document.documentElement, $ = (s, at = document) => at.querySelector(s), $$ = (s, at = document) => [...at.querySelectorAll(s)];
  const still = matchMedia('(prefers-reduced-motion: reduce)'), said = $('#said');
  const EASE = 'cubic-bezier(.2, .7, .2, 1)';

  // ---- the examples --------------------------------------------------------------------------------------------------
  const index = $('#index'), picker = $('.pick button'), examples = $$('.stage > .ex'), links = $$('.groups .group a');
  function openIndex(open) {
    if (!index) return;
    index.classList.toggle('open', open);
    picker.setAttribute('aria-expanded', String(open));
    const current = open && $('.groups a[aria-current]'), list = $('.groups');
    if (current) list.scrollTop = current.offsetTop - list.offsetTop - list.clientHeight / 3;
  }
  document.addEventListener('keydown', event => {
    if (event.key !== 'Escape') return;
    openIndex(false);
    $$('.on').forEach(el => el.classList.remove('on'));
  });
  // a program appears line by line, from the top
  function appear(example) {
    if (still.matches) return;
    const at = {easing: EASE, fill: 'backwards'};
    $$('.ln', example).slice(0, 45).forEach((line, i) => line.animate([{opacity: 0, transform: 'translateX(-10px)'}, {opacity: 1, transform: 'none'}], {...at, duration: 300, delay: i * 11}));
    $$('.ex-notes li', example).forEach((note, i) => note.animate([{opacity: 0, transform: 'translateY(10px)'}, {opacity: 1, transform: 'none'}], {...at, duration: 320, delay: 120 + i * 45}));
  }
  if (index) {
    picker.addEventListener('click', () => openIndex(!index.classList.contains('open')));
    document.addEventListener('pointerdown', event => { if (!index.contains(event.target)) openIndex(false); }, {passive: true});
    $('.groups').addEventListener('keydown', event => {                       // up and down move through the index, as in any list
      const at = links.indexOf(event.target), step = {ArrowDown: 1, ArrowUp: -1}[event.key];
      if (at < 0 || !step || !links[at + step]) return;
      event.preventDefault();
      links[at + step].focus();
    });
    const here = $('.groups a[aria-current]');
    if (here && here.offsetTop > index.clientHeight - 60) index.scrollTop = here.offsetTop - index.clientHeight / 2;
  }
  if (examples.length > 1) {                                                  // the home page: a few of them, one at a time
    const away = 'onbeforematch' in document.body ? 'until-found' : '';       // the browser's find still looks inside
    let shown = null;
    const show = example => {
      if (example === shown) return;
      const at = examples.indexOf(example), first = shown === null;
      shown = example;
      examples.forEach(el => { if (el === example) el.removeAttribute('hidden'); else el.setAttribute('hidden', away); });
      links.forEach(link => { if (link.hash === '#' + example.id) link.setAttribute('aria-current', 'true'); else link.removeAttribute('aria-current'); });
      const title = $('.ex-title', example).textContent;
      $('small', picker).textContent = `Program ${at + 1} of ${examples.length}`;
      $('b', picker).textContent = title;
      $$('.pick a').forEach(turn => {
        const next = examples[at + Number(turn.dataset.turn)];
        turn.href = '#' + (next || example).id;
        if (next) { turn.removeAttribute('aria-disabled'); turn.removeAttribute('tabindex'); } else { turn.setAttribute('aria-disabled', 'true'); turn.tabIndex = -1; }
      });
      if (first) return;
      appear(example);
      said.textContent = `${title}, program ${at + 1} of ${examples.length}`;
    };
    const named = () => location.hash.length > 1 && document.getElementById(decodeURIComponent(location.hash.slice(1)))?.closest('.ex');
    // an example had its address here before it had a page of its own
    const moved = () => { const old = location.hash.match(/^#example-([a-z][a-z0-9-]*)$/); if (old && !named()) location.replace(`/examples/${old[1]}/`); };
    moved();
    show(named() || examples[0]);
    root.classList.add('ready');
    window.addEventListener('hashchange', () => { moved(); openIndex(false); const example = named(); if (example) show(example); });
    links.forEach(link => link.addEventListener('click', event => {           // the program changes in place; the page does not jump to it
      event.preventDefault();
      openIndex(false);
      show(document.getElementById(link.hash.slice(1)));
      history.replaceState(null, '', link.hash);
    }));
    $$('.pick a').forEach(turn => turn.addEventListener('click', event => { event.preventDefault(); show(document.getElementById(turn.hash.slice(1))); history.replaceState(null, '', turn.hash); }));
    examples.forEach(el => el.addEventListener('beforematch', () => show(el)));
  } else root.classList.add('ready');
  // a note chosen stays lit, and its line comes into view only if it is out of it
  document.addEventListener('click', event => {
    const note = event.target.closest('.ex-notes li'), link = event.target.closest('.ex-notes a');
    $$('.ex-notes .on').forEach(el => { if (el !== note) el.classList.remove('on'); });
    if (!link) return;
    note.classList.add('on');
    const box = document.getElementById(link.hash.slice(1)).getBoundingClientRect();
    if (box.top > 130 && box.bottom < innerHeight) event.preventDefault();
  });
  // from the gallery to a program and back, its title and its code move from one page to the other
  const card = url => { const m = url && new URL(url).pathname.match(/^\/examples\/([\w-]+)\/$/); return m && $(`.card[data-id="${m[1]}"]`); };
  const name = (from, on) => { if (!from) return; $('b', from).style.viewTransitionName = on ? 'program-title' : ''; $('.peek', from).style.viewTransitionName = on ? 'program' : ''; };
  window.addEventListener('pageswap', event => { if (event.viewTransition) name(card(event.activation?.entry?.url), true); });
  window.addEventListener('pagereveal', async event => {
    if (!event.viewTransition) return;
    const from = card(window.navigation?.activation?.from?.url);
    name(from, true);
    await event.viewTransition.finished;
    name(from, false);
  });

  // ---- why it exists: its three parts arrive one after another, once -------------------------------------------------
  const creed = $('.creed');
  if (creed && !still.matches && 'IntersectionObserver' in window && creed.getBoundingClientRect().top > innerHeight) {
    const parts = [...$$('.creed-say span', creed), $('.creed-so', creed)].map((part, i) =>
      part.animate([{opacity: 0, transform: 'translateY(18px)'}, {opacity: 1, transform: 'none'}], {duration: 520, delay: i * 320, easing: EASE, fill: 'backwards'}));
    parts.forEach(part => part.pause());
    const seen = new IntersectionObserver(entries => { if (entries[0].isIntersecting) { seen.disconnect(); parts.forEach(part => part.play()); } }, {threshold: .35});
    seen.observe(creed);
    window.addEventListener('beforeprint', () => parts.forEach(part => part.cancel()));
  }

  // ---- one record, two readers ---------------------------------------------------------------------------------------
  $$('.two').forEach(two => {
    const buttons = $$('.two-choice button', two);
    let touched = false;
    function turn(form) {
      if (two.dataset.form === form) return;
      const was = two.dataset.form, moving = !still.matches && was !== 'both' && form !== 'both';
      const from = new Map();
      if (moving) $$(`.${was === 'text' ? 'person' : 'program'} .v`, two).forEach(v => from.set(v.dataset.v, v.getBoundingClientRect()));
      two.dataset.form = form;
      buttons.forEach(b => b.setAttribute('aria-pressed', String(b.dataset.form === form)));
      if (!moving) return;
      // the same values travel to their places in the other form, and the rest of it comes up around them
      $$('.two-case', two).forEach((row, at) => {
        const to = $(form === 'text' ? '.person' : '.program', row);
        $('code', to.lastElementChild).animate([{opacity: 0}, {opacity: 1}], {duration: 520, easing: 'ease-out'});
        $$('.v', to).forEach((v, i) => {
          const a = from.get(v.dataset.v), b = v.getClientRects()[0];
          if (!a || !b) return;
          fly(row, v, a, b, at * 150 + i * 22);
        });
      });
    }
    // a value's likeness travels from A to its own place, B
    function fly(row, v, a, b, delay) {
      if (still.matches) return;
      const ghost = v.cloneNode(true), stage = $('.two-stage', row), box = stage.getBoundingClientRect();
      ghost.className = 'v ghost';
      ghost.removeAttribute('data-v');
      ghost.style.cssText = `left:${b.left - box.left}px;top:${b.top - box.top}px;max-width:${box.width}px`;
      stage.append(ghost);
      ghost.animate([{transform: `translate(${a.left - b.left}px, ${a.top - b.top}px)`, opacity: 0}, {transform: `translate(${a.left - b.left}px, ${a.top - b.top}px)`, opacity: 1, offset: .12},
        {transform: 'none', opacity: 1, offset: .85}, {transform: 'none', opacity: 0}], {duration: 760, delay, easing: EASE, fill: 'both'}).finished.finally(() => ghost.remove());
    }
    // when a record is first seen, what the code gives it goes from the code into it, once
    if ('IntersectionObserver' in window && !still.matches) {
      const first = new IntersectionObserver(entries => entries.filter(e => e.isIntersecting).forEach(({target: row}, nth) => {
        first.unobserve(row);
        const gone = new Set();
        $$('.two-code .v', row).forEach((word, i) => word.dataset.v.split(' ').forEach(name => $$(`.side [data-v="${name}"]`, row).forEach(v => {
          if (gone.has(v) || v.textContent.length > 20 || getComputedStyle(v).visibility !== 'visible') return;
          gone.add(v);
          fly(row, v, word.getBoundingClientRect(), v.getClientRects()[0], 250 + nth * 350 + i * 70);
        })));
      }), {threshold: .7});
      $$('.two-case', two).filter(row => $('.two-code', row)).forEach(row => first.observe(row));
    }
    buttons.forEach(b => b.addEventListener('click', () => { touched = true; turn(b.dataset.form); }));
    // pointing at a value lights it in both forms and in the code
    const light = (names, on) => names.split(' ').forEach(v => $$(`[data-v~="${v}"]`, two).forEach(el => el.classList.toggle('lit', on)));
    two.addEventListener('pointerover', event => { const v = event.target.closest('[data-v]'); if (v) light(v.dataset.v, true); });
    two.addEventListener('pointerout', event => { const v = event.target.closest('[data-v]'); if (v) light(v.dataset.v, false); });
    // on the home page it turns once by itself, when it has been read, to show what the switch does; a reader who points at it keeps it
    two.addEventListener('pointermove', () => { touched = true; }, {once: true});
    two.addEventListener('focusin', () => { touched = true; }, {once: true});
    if (two.dataset.form === 'text' && 'IntersectionObserver' in window && !still.matches) {
      const seen = new IntersectionObserver(entries => {
        if (!entries[0].isIntersecting) return;
        seen.disconnect();
        setTimeout(() => { if (!touched) turn('json'); }, 3400);
      }, {threshold: Math.min(.6, .5 * innerHeight / two.offsetHeight)});
      seen.observe(two);
    }
  });

  // ---- changes that move ----------------------------------------------------------------------------------------------
  // A change is one list of rows that take their places from it: a row that stays slides, a new one comes in lit, and one that went fades.
  function layerOf(figure) {
    const layer = document.createElement('div'), both = figure.classList.contains('both');
    layer.className = 'layer';
    const rows = $$('.row', figure).map(row => { const copy = row.cloneNode(true); layer.append(copy); return copy; });
    rows.forEach(row => row.style.setProperty('--in', row.lastElementChild.textContent.search(/\S|$/)));       // where its text starts: a folded line hangs from there
    return {figure, layer, rows, both, places: [], length: rows.map(row => row.lastElementChild.textContent.length), at: rows.map(row => row.lastElementChild.textContent.search(/\S|$/))};
  }
  const here = (layer, row, after) => !(layer.both && row.classList.contains(after ? 'old' : 'new'));
  const air = (row, after) => row.classList.contains(after ? 'air' : 'air-was') ? 1 : 0;                        // an empty line's room above it, which goes where it goes
  // Where each row stands before and after, in lines of the pane: a long line that folds takes two, and the next one starts below it.
  function settle(layer, high) {
    layer.places = [0, 1].map(after => {
      let y = 0;
      return layer.rows.map((row, i) => { if (!here(layer, row, after)) return null; const top = y + air(row, after); y = top + high[i]; return top; });
    });
  }
  // Each change is as large as its frame lets it be, so that all of it is in sight: no line runs past the edge. One of more than 88 letters folds.
  function fit(layer, stage) {
    const wide = stage.clientWidth - 84, tall = stage.clientHeight - 34, longest = Math.min(88, Math.max(...layer.length));
    let lh = 28, fs, high;
    for (; ; lh -= .5) {
      fs = Math.min(lh * .72, Math.max(11.5, lh * .605));
      const letters = Math.floor(wide / (fs * .6));
      high = layer.rows.map((row, i) => layer.length[i] <= letters ? 1 : 1 + Math.ceil((layer.length[i] - letters) / Math.max(12, letters - layer.at[i] - 14)));
      const most = Math.max(...[0, 1].map(after => layer.rows.reduce((n, row, i) => n + (here(layer, row, after) ? high[i] + air(row, after) : 0), 0)));
      if (lh <= 15 || (letters >= longest && most * lh <= tall) || (fs <= 11.5 && most * lh <= tall)) break;
    }
    layer.layer.style.setProperty('--lh', `${lh}px`);
    layer.layer.style.setProperty('--fs', `${fs}px`);
    settle(layer, layer.rows.map(row => Math.max(1, Math.round(row.lastElementChild.offsetHeight / lh))));
  }
  // a line is measured in the typeface that is there: when the page's own has come, it may fold elsewhere, and its neighbours make room
  const measured = again => document.fonts?.addEventListener?.('loadingdone', again);
  function place(layer, after) {
    let lit = 0;
    const ys = layer.places[after], other = layer.places[1 - after];
    layer.layer.classList.toggle('was', !after);
    layer.rows.forEach((row, i) => {
      const there = ys[i] !== null, isLit = after === 1 && there && row.matches('.new:not(.gap)');
      row.style.setProperty('--y', there ? ys[i] : other[i]);
      row.classList.toggle('gone', !there);
      row.classList.toggle('lit', isLit);
      row.style.setProperty('--turn', isLit ? lit++ : 0);
    });
  }
  const frame = name => {
    const pane = document.createElement('div');
    pane.className = 'pane ' + name;
    pane.innerHTML = '<div class="pane-bar"><b class="pane-version"></b><span class="pane-file"></span><span class="pane-count"><span class="plus"></span><span class="minus"></span></span>'
      + '<span class="pane-turn" role="group" aria-label="Before or after the change"><button type="button" data-to="0">Before</button><button type="button" data-to="1">After</button></span></div><div class="pane-stage" tabindex="0" role="region" aria-label="The code of the version, with its new lines marked"></div>';
    return pane;
  };
  $$('.morph').forEach(box => {                                              // on the home page one change turns by itself while it is seen
    if (matchMedia('(max-width: 620px)').matches) return;                    // a phone keeps the change as it stands, old lines struck out
    const layer = layerOf($('.change', box)), pane = frame('small'), stage = $('.pane-stage', pane), turns = $$('.pane-turn button', pane);
    $('.pane-version', pane).textContent = layer.figure.dataset.version;
    $('.pane-file', pane).textContent = $('figcaption b', layer.figure).textContent;
    turns.forEach((b, i) => { b.textContent = [`Before: ${box.dataset.was}`, `After: ${box.dataset.now}`][i]; });      // the two sides by their names
    stage.append(layer.layer);
    layer.layer.classList.add('shown');
    box.append(pane);
    box.classList.add('moving');
    let after = 1, timer = 0;
    const turn = to => { after = to; place(layer, to); turns.forEach(b => b.setAttribute('aria-pressed', String(Number(b.dataset.to) === to))); };
    const size = () => { fit(layer, stage); turn(after); };
    if (!still.matches) after = 0;
    size();
    window.addEventListener('resize', size);
    measured(size);
    requestAnimationFrame(() => pane.classList.add('live'));
    const stop = () => { clearInterval(timer); timer = -1; };
    turns.forEach(b => b.addEventListener('click', () => { stop(); turn(Number(b.dataset.to)); }));
    if (still.matches || !('IntersectionObserver' in window)) return;
    new IntersectionObserver(entries => {
      if (timer === -1) return;
      clearInterval(timer);
      timer = 0;
      if (entries[0].isIntersecting) { let beats = 0; timer = setInterval(() => { if (++beats > 5) return stop(); turn(1 - after); }, 2600); }     // three times there and back, and it rests on the new one
    }, {threshold: .55}).observe(pane);
  });

  // ---- the timeline --------------------------------------------------------------------------------------------------
  const story = $('.story'), wide = matchMedia('(min-width: 1000px)');
  if (story) {
    const sections = $$('.version', story), rail = $$('.rail a'), track = $('.rail ol'), timeline = $('.timeline');
    const pane = frame('tall'), stage = $('.pane-stage', pane), turns = $$('.pane-turn button', pane);
    const layers = sections.map(section => { const l = layerOf($('.change', section)); stage.append(l.layer); return {...l, section, now: $('.now', section)}; });
    let at = -1, phase = -1, held = null;
    function count(el, to, word) {                                            // a number runs up to its value
      clearInterval(el.run);
      el.hidden = !to;
      let n = still.matches ? to : 0;
      el.textContent = `${n} ${word}`;
      if (n < to) el.run = setInterval(() => { n = Math.min(to, n + Math.ceil(to / 12)); el.textContent = `${n} ${word}`; if (n >= to) clearInterval(el.run); }, 32);
    }
    const size = () => { layers.forEach(l => fit(l, stage)); if (at >= 0) place(layers[at], phase); };
    function set(next, after) {
      const layer = layers[next];
      if (!layer.both) after = 1;
      if (next === at && after === phase) return;
      if (next !== at) {
        layers.forEach((l, i) => l.layer.classList.toggle('shown', i === next));
        $('.pane-version', pane).textContent = layer.section.id;
        $('.pane-file', pane).textContent = $('figcaption b', layer.figure).textContent;
        $('.pane-turn', pane).classList.toggle('only', !layer.both);
        rail.forEach((a, i) => { a.classList.toggle('past', i <= next); if (i === next) a.setAttribute('aria-current', 'true'); else a.removeAttribute('aria-current'); });
        sections.forEach((s, i) => s.classList.toggle('here', i === next));
        if (!still.matches && at >= 0) $('.pane-version', pane).animate([{opacity: 0, transform: `translateY(${next > at ? 14 : -14}px)`}, {opacity: 1, transform: 'none'}], {duration: 360, easing: EASE});
      }
      place(layer, after);
      if (after !== phase || next !== at) {
        count($('.pane-count .plus', pane), after ? Number(layer.figure.dataset.new) : 0, 'new');
        count($('.pane-count .minus', pane), after && layer.both ? Number(layer.figure.dataset.old) : 0, 'gone');
      }
      turns.forEach(b => b.setAttribute('aria-pressed', String(Number(b.dataset.to) === after)));
      at = next;
      phase = after;
    }
    turns.forEach(b => b.addEventListener('click', () => { held = at; set(at, Number(b.dataset.to)); }));
    let asked = false;
    function read() {                                                         // where the reader is decides what the pane shows
      asked = false;
      if (!wide.matches) return;
      const top = pane.getBoundingClientRect().top, line = top + 110;          // the version whose name has come level with the top of the pane
      let next = 0;
      layers.forEach((l, i) => { if (l.section.getBoundingClientRect().top < line) next = i; });
      if (held !== null && held !== next) held = null;
      const bounds = story.getBoundingClientRect();
      track.style.setProperty('--read', Math.max(0, Math.min(1, (line - bounds.top) / bounds.height)).toFixed(4));
      if (held === null) set(next, layers[next].now.getBoundingClientRect().top < top + pane.clientHeight * .56 ? 1 : 0);
    }
    const ask = () => { if (!asked) { asked = true; requestAnimationFrame(read); } };
    function arrange() {
      timeline.classList.toggle('pinned', wide.matches);
      if (wide.matches) { if (!pane.isConnected) timeline.append(pane); size(); read(); }
      else pane.remove();
    }
    arrange();
    requestAnimationFrame(() => pane.classList.add('live'));                  // the first version is simply there; what follows moves
    wide.addEventListener('change', arrange);
    const resized = () => { if (wide.matches) { size(); ask(); } };
    window.addEventListener('resize', resized);
    measured(resized);
    window.addEventListener('scroll', ask, {passive: true});
    if (location.hash) document.getElementById(decodeURIComponent(location.hash.slice(1)))?.scrollIntoView();
  }
})();
