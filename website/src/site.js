// What every page of the website does: the menu of a narrow screen, the reader's theme, and copying. A page works without it.
(function () {
  const root = document.documentElement, $ = (s, at = document) => at.querySelector(s), $$ = (s, at = document) => [...at.querySelectorAll(s)];

  // the menu: a dialog over the page, which waits inert behind it
  const bar = $('.bar'), menu = $('#menu'), opener = $('.bar .menu-toggle'), phone = matchMedia('(max-width: 760px)');
  const behind = [...document.body.children].filter(el => el !== menu && el.tagName !== 'SCRIPT');
  bar.classList.add('nav-ready');
  function setMenu(open) {
    if (open === menu.classList.contains('open')) return;
    menu.classList.toggle('open', open);
    menu.inert = !open;
    root.classList.toggle('menu-open', open);
    behind.forEach(el => { el.inert = open; });
    opener.setAttribute('aria-expanded', String(open));
    (open ? $('.menu-links a', menu) : opener).focus({preventScroll: true});
  }
  opener.addEventListener('click', () => setMenu(true));
  menu.addEventListener('click', event => { if (event.target.closest('a, .menu-close')) setMenu(false); });
  phone.addEventListener('change', () => setMenu(false));
  document.addEventListener('keydown', event => { if (event.key === 'Escape') setMenu(false); });

  // the theme, kept for the whole site under the docs' key (docs/site/theme.js)
  const theme = $('#theme'), radios = $$('[name="menu-theme"]');
  function applyTheme(value) {
    if (value === 'light' || value === 'dark') root.dataset.theme = value;
    else { delete root.dataset.theme; value = 'system'; }
    theme.value = value;
    radios.forEach(radio => { radio.checked = radio.value === value; });
  }
  function chooseTheme(value) {
    applyTheme(value);
    try { localStorage.setItem('fortis-theme', value); } catch { /* it holds for this page */ }
  }
  applyTheme(root.dataset.theme);
  theme.addEventListener('change', () => chooseTheme(theme.value));
  radios.forEach(radio => radio.addEventListener('change', () => chooseTheme(radio.value)));
  window.addEventListener('storage', event => { if (event.key === 'fortis-theme') applyTheme(event.newValue); });

  // copying: the text of a block of code is the program, character for character
  const said = $('#said');
  async function copy(text) {
    try { await navigator.clipboard.writeText(text); return true; } catch {
      const area = document.createElement('textarea'), focused = document.activeElement;
      area.value = text;
      area.style.cssText = 'position:fixed;top:0;left:0;opacity:0';
      document.body.append(area);
      area.select();
      let done = false;
      try { done = document.execCommand('copy'); } catch { /* said below */ }
      area.remove();
      focused?.focus({preventScroll: true});
      return done;
    }
  }
  $$('.copy').forEach(button => {
    const label = button.textContent;
    button.hidden = false;
    if (button.dataset.copy) button.setAttribute('aria-label', `Copy ${button.dataset.copy}`);
    button.addEventListener('click', async () => {
      const from = button.dataset.copyFrom;
      const code = from ? document.getElementById(from) : $('pre code', button.closest('.file'));
      const done = await copy(code.textContent + '\n');
      button.textContent = done ? 'Copied' : 'Select the text to copy it';
      button.classList.toggle('copied', done);
      if (said) said.textContent = button.textContent;
      clearTimeout(button.back);
      button.back = setTimeout(() => { button.textContent = label; button.classList.remove('copied'); }, 1800);
    });
  });
})();
