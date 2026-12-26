// The number of stars on the GitHub button, from a hundred on. Without an answer the button stays as it is.
(async () => {
  const button = document.querySelector('[data-stars]');
  let count;
  try {
    count = sessionStorage.getItem('stars');
  } catch {}
  if (!count) {
    try {
      const reply = await fetch('https://api.github.com/repos/aloky/teamsay');
      if (reply.ok) count = (await reply.json()).stargazers_count;
      sessionStorage.setItem('stars', count || '');
    } catch {}
  }
  count = Number(count);
  if (!button || !(count >= 100)) return;
  const text = count < 1000 ? String(count) : `${(count / 1000).toFixed(1).replace('.0', '')}k`;
  const stars = document.createElement('span');
  stars.className = 'stars';
  stars.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 1.8l3.1 6.5 7.1.9-5.2 4.9 1.3 7.1L12 17.7l-6.3 3.5L7 14.1 1.8 9.2l7.1-.9z"/></svg>';
  stars.append(text);
  button.append(stars);
  button.setAttribute('aria-label', `GitHub, ${count} stars`);
})();
