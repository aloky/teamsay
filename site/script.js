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
  button.textContent = 'Copy';
  button.addEventListener('click', async () => {
    try {
      await navigator.clipboard.writeText(pre.textContent);
      button.textContent = 'Copied';
    } catch {
      button.textContent = 'Select the text instead';
    }
    setTimeout(() => (button.textContent = 'Copy'), 2000);
  });
  box.append(pre, button);
}
