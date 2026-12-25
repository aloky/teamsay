// The invite stands after "#", so the browser does not send it to this site.
const invite = location.hash.slice(1).replace(/%5B/gi, '[').replace(/%5D/gi, ']');
const parts = /^([\p{L}\p{N}._:[\]-]{1,260})(?:\/[0-9a-f]{64})?\/?$/iu.exec(invite);
const $ = (id) => document.getElementById(id);

if (parts) {
  $('server').textContent = parts[1];
  $('server').hidden = false;
  $('invited').hidden = false;
  $('broken').hidden = true;
  $('open').href = `teamsay://join/${invite}`;
  if (/Mac/.test(navigator.userAgent)) {
    // The Mac app does not open links itself yet.
    $('open').hidden = true;
    $('paste').querySelector('strong').textContent = 'Have TeamSay?';
    $('paste').parentElement.prepend($('paste'));
  }
  $('copy').addEventListener('click', async () => {
    try {
      await navigator.clipboard.writeText(location.href);
      $('copy').textContent = 'Copied';
    } catch {
      $('copy').textContent = 'Copy the address of this page';
    }
  });
} else {
  $('title').textContent = 'The invite is not complete';
}
// Another invite opened in the same tab changes only what follows "#".
addEventListener('hashchange', () => location.reload());
