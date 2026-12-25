// The page works without this: both server instructions are then shown in full.
document.documentElement.classList.add('js');

// The visitor's own system first.
if (/Mac/.test(navigator.userAgent)) {
  const mac = document.querySelector('[data-os=mac]');
  document.querySelector('[data-os=windows]').classList.add('ghost');
  mac.classList.remove('ghost');
  mac.parentElement.prepend(mac);
}

const tabs = [...document.querySelectorAll('[role=tab]')];
function select(tab, focus) {
  for (const t of tabs) {
    const on = t === tab;
    t.setAttribute('aria-selected', on);
    t.tabIndex = on ? 0 : -1;
    document.getElementById(t.getAttribute('aria-controls')).hidden = !on;
  }
  if (focus) tab.focus();
}
tabs.forEach((t, i) => {
  t.addEventListener('click', () => select(t));
  t.addEventListener('keydown', (e) => {
    const step = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
    if (step) select(tabs[(i + step + tabs.length) % tabs.length], true);
  });
});
select(tabs[0]);

for (const pre of document.querySelectorAll('pre')) {
  const box = document.createElement('div');
  box.className = 'code';
  pre.replaceWith(box);
  const button = document.createElement('button');
  button.className = 'copy';
  button.type = 'button';
  // In the one-line command an icon, elsewhere the word.
  const icon = pre.classList.contains('line');
  const glyphs = {
    Copy: '<rect x="8" y="8" width="13" height="13" rx="3"/><path d="M4 16a2 2 0 0 1-1-2V5a2 2 0 0 1 2-2h9a2 2 0 0 1 2 1"/>',
    Copied: '<path d="M4 13l5 5L20 6"/>',
  };
  const show = (text) => {
    button.title = text;
    button.setAttribute('aria-label', text);
    if (icon && glyphs[text]) button.innerHTML = `<svg viewBox="0 0 24 24" aria-hidden="true">${glyphs[text]}</svg>`;
    else if (!icon) button.textContent = text;
  };
  show('Copy');
  button.addEventListener('click', async () => {
    try {
      await navigator.clipboard.writeText(pre.textContent);
      show('Copied');
    } catch {
      show('Select the text instead');
    }
    setTimeout(() => show('Copy'), 2000);
  });
  box.append(pre, button);
}
