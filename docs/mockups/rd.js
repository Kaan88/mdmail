/* Redesign 2026-12: builds the window, rail and settings sidebar around a page's <template id="page">.
   <body data-active="filters" data-title="..." data-note="..." data-kind="settings|mail|signin"> */
(function () {
  var b = document.body, kind = b.dataset.kind || 'settings', active = b.dataset.active || '';
  var nav = [
    ['account', 'ic-user', 'Account'], ['signin', 'ic-key', 'Password & sign-in'], ['privacy', 'ic-shield', 'Privacy & security'],
    ['notifications', 'ic-bell', 'Notifications'], ['general', 'ic-gear', 'General'], ['appearance', 'ic-palette', 'Appearance'],
    ['accessibility', 'ic-eye', 'Accessibility'],
    '|Mail', ['list', 'ic-layout-list', 'Message list'], ['reading', 'ic-mail', 'Reading'], ['composing', 'ic-edit', 'Composing'],
    ['folders', 'ic-folder', 'Folders & tags'], ['filters', 'ic-filter', 'Filters'], ['vacation', 'ic-snooze', 'Out of office'],
    ['recovery', 'ic-undo', 'Recover deleted items'],
    '|Apps', ['calendar', 'ic-calendar', 'Calendar'], ['contacts', 'ic-contacts', 'Contacts'], ['files', 'ic-folder-open', 'Files'],
    ['ai', 'ic-sparkle', 'AI Assistant'],
    '-', ['backup', 'ic-cloud', 'Backup & sync'], ['trouble', 'ic-lightning', 'Troubleshooting'], ['about', 'ic-info', 'About & updates']
  ];
  var pages = { account: 'rd-settings-account.html', signin: 'rd-settings-security.html', filters: 'rd-settings-filters.html' };
  function item(n) {
    if (n === '-') return '<div class="hr" style="margin:8px 6px"></div>';
    if (typeof n === 'string') return '<div class="pane-label" style="padding:12px 12px 4px">' + n.slice(1) + '</div>';
    var href = pages[n[0]], tag = href ? 'a href="' + href + '"' : 'div';
    return '<' + tag + ' class="set-item' + (n[0] === active ? ' on' : '') + '" style="text-decoration:none;color:inherit"><i class="ic ' + n[1] + '"></i><span>' + n[2] + '</span></' + (href ? 'a' : 'div') + '>';
  }
  var tpl = document.getElementById('page').innerHTML;
  var states = (b.dataset.states || '').split(',').filter(Boolean);
  var bar = '<div class="mk"><a href="rd-index.html">&larr; Redesign</a><span class="mk-t">' + b.dataset.title + '</span><span class="mk-n">' + (b.dataset.note || '') + '</span>' +
    (states.length ? '<span class="states">' + states.map(function (s, i) { return '<button data-state="' + s + '" aria-pressed="' + (i === 0) + '">' + s + '</button>'; }).join('') + '</span>' : '') +
    '<button id="mk-theme" aria-pressed="false">Dark</button></div>';
  var rail = '<nav class="rail"><span class="rail-btn' + (kind === 'mail' ? ' on' : '') + '"><i class="ic ic-mail s20"></i><span class="badge">12</span></span><span class="rail-btn"><i class="ic ic-calendar s20"></i></span>' +
    '<span class="rail-btn"><i class="ic ic-contacts s20"></i></span><span class="rail-btn"><i class="ic ic-folder s20"></i></span><span class="spacer"></span>' +
    '<span class="rail-btn"><i class="ic ic-bell s20"></i></span><span class="rail-btn' + (kind === 'settings' ? ' on' : '') + '"><i class="ic ic-gear s20"></i></span><span class="rail-btn"><span class="av t8 s28">RA</span></span></nav>';
  var side = '<aside class="sidebar" style="gap:2px"><div style="padding:4px 2px 4px"><span class="field search"><i class="ic ic-search"></i><span class="ph">Search settings</span></span></div>' +
    '<div class="scroll" style="overflow-y:auto">' + nav.map(item).join('') + '</div>' +
    '<div class="foot"><span>Show advanced settings</span><span class="toggle on" id="adv"></span></div></aside>';
  var title = '<header class="titlebar"><span class="appmark"><i class="ic ic-mail"></i>mdmail</span>' + (kind === 'mail' ? '<span class="field search"><i class="ic ic-search"></i><span class="ph">Search mail</span></span>' : '') +
    '<span class="capbtns"><span class="capbtn"><i class="ic ic-win-min s10"></i></span><span class="capbtn"><i class="ic ic-win-max s10"></i></span><span class="capbtn close"><i class="ic ic-win-close s10"></i></span></span></header>';
  var body;
  if (kind === 'settings') body = rail + side + '<main class="content"><div class="set-page">' + tpl + '</div></main>';
  else if (kind === 'mail') body = rail + tpl;
  else body = '<main class="content" style="border-radius:0">' + tpl + '</main>';
  b.innerHTML = bar + '<div class="stage"><div class="win rd" id="win">' + (kind === 'signin' ? title.replace('<span class="field search"><i class="ic ic-search"></i><span class="ph">Search mail</span></span>', '') : title) + '<div class="winbody">' + body + '</div></div></div>';

  var h = document.documentElement, q = location.hash;
  function rd(k) { try { return localStorage.getItem(k) } catch (e) { return null } }
  var t = /dark/.test(q) ? 'dark' : (/light/.test(q) ? 'light' : (rd('bb-theme') || (matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light')));
  h.dataset.theme = t; var tb = document.getElementById('mk-theme'); tb.setAttribute('aria-pressed', t === 'dark');
  tb.onclick = function () { t = h.dataset.theme === 'dark' ? 'light' : 'dark'; h.dataset.theme = t; try { localStorage.setItem('bb-theme', t) } catch (e) { } tb.setAttribute('aria-pressed', t === 'dark'); };
  var adv = document.getElementById('adv');
  if (adv) adv.onclick = function () { adv.classList.toggle('on'); document.querySelectorAll('[data-adv]').forEach(function (e) { e.style.display = adv.classList.contains('on') ? '' : 'none'; }); };
  document.querySelectorAll('.mk .states button').forEach(function (btn) {
    btn.onclick = function () {
      document.querySelectorAll('.mk .states button').forEach(function (x) { x.setAttribute('aria-pressed', x === btn); });
      if (window.setState) window.setState(btn.dataset.state);
    };
  });
  window.$ = function (s, r) { return (r || document).querySelector(s); };
  window.$$ = function (s, r) { return Array.prototype.slice.call((r || document).querySelectorAll(s)); };
  if (window.onShell) window.onShell();
})();
