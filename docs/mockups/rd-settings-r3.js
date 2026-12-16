/* Interactions on the Round 3 review pages use sample data in the browser. */
(() => {
  const $ = (selector, root = document) => root.querySelector(selector);
  const all = (selector, root = document) => [...root.querySelectorAll(selector)];
  const page = document.body;
  const root = document.documentElement;
  const shell = $('.win');
  const sidebar = $('.sidebar');
  const content = $('.set-page');
  const themeButton = $('#mk-theme');
  const themePreference = matchMedia('(prefers-color-scheme: dark)');
  root.style.colorScheme = root.dataset.theme;

  function read(key) {
    try { return localStorage.getItem(key); } catch { return null; }
  }
  function store(key, value) {
    try { localStorage.setItem(key, value); } catch { /* A private session can block storage. */ }
  }

  const slugs = {
    'Account': 'account', 'Password & sign-in': 'security', 'Privacy & security': 'privacy-security',
    'Notifications': 'notifications', 'General': 'general', 'Desktop app': 'desktop-app',
    'Appearance': 'appearance', 'Accessibility': 'accessibility', 'Message list': 'message-list',
    'Reading': 'reading', 'Composing': 'composing', 'Folders & tags': 'folders',
    'Filters': 'filters', 'Out of office': 'vacation', 'Recover deleted items': 'recover-deleted-items',
    'Calendar': 'calendar', 'Contacts': 'contacts', 'Files': 'files', 'AI Assistant': 'ai-assistant',
    'Backup & sync': 'backup-sync', 'Troubleshooting': 'troubleshooting', 'About & updates': 'about-updates',
  };
  const appearance = all('.set-item', sidebar).find(item => item.textContent === 'Appearance');
  const desktop = document.createElement('div');
  desktop.className = 'set-item';
  desktop.innerHTML = '<i class="ic ic-monitor" aria-hidden="true"></i><span>Desktop app</span>';
  appearance.before(desktop);
  sidebar.id = 'settings-navigation';
  sidebar.setAttribute('aria-label', 'Settings sidebar');
  const navList = $('.scroll', sidebar);
  navList.setAttribute('role', 'navigation');
  navList.setAttribute('aria-label', 'Settings pages');
  all('.set-item', sidebar).forEach(item => {
    const name = item.textContent.trim();
    const nav = document.createElement('a');
    nav.className = 'set-item';
    nav.href = 'rd-settings-' + slugs[name] + '.html';
    nav.style.textDecoration = 'none';
    nav.innerHTML = item.innerHTML;
    if (name === $('h1', content).textContent.trim()) {
      nav.classList.add('on');
      nav.setAttribute('aria-current', 'page');
      requestAnimationFrame(() => {
        const y = nav.offsetTop - navList.clientHeight / 2;
        if (y > 0) navList.scrollTop = y;
      });
    }
    item.replaceWith(nav);
  });
  const search = $('.search', sidebar);
  search.innerHTML = '<i class="ic ic-search" aria-hidden="true"></i><input type="search" placeholder="Find a settings page" aria-label="Find a settings page">';
  $('input', search).addEventListener('input', event => {
    const query = event.target.value.trim().toLowerCase();
    all('.set-item', navList).forEach(item => { item.hidden = !item.textContent.toLowerCase().includes(query); });
    all('.pane-label, .hr', navList).forEach(label => { label.hidden = Boolean(query); });
  });
  const menu = document.createElement('button');
  menu.className = 'btn std sm r3-menu';
  menu.type = 'button';
  menu.setAttribute('aria-controls', sidebar.id);
  menu.setAttribute('aria-expanded', 'false');
  menu.textContent = 'Settings menu';
  $('.titlebar', shell).append(menu);
  menu.addEventListener('click', () => {
    const open = page.classList.toggle('r3-nav-open');
    menu.setAttribute('aria-expanded', String(open));
    menu.textContent = open ? 'Back to page' : 'Settings menu';
  });

  const footer = $('.foot', sidebar);
  footer.innerHTML = '<label for="r3-advanced">Show advanced settings</label><input class="r3-switch" id="r3-advanced" type="checkbox" role="switch">';
  const advanced = $('#r3-advanced');
  const advancedUrl = new URLSearchParams(location.search).get('advanced');
  advanced.checked = (advancedUrl ?? read('rd-settings-r3-advanced')) === 'on';
  function showAdvanced() { page.classList.toggle('r3-advanced', advanced.checked); }
  advanced.addEventListener('change', () => { showAdvanced(); store('rd-settings-r3-advanced', advanced.checked ? 'on' : 'off'); });
  showAdvanced();

  $('.mk .mk-n').remove();
  $('.mk .mk-t').textContent = 'Settings mockup';
  $('.mk > a').textContent = '‹ Redesign';
  navList.addEventListener('click', event => {
    const link = event.target.closest('a');
    if (!link) return;
    const url = new URL(link.href);
    url.searchParams.set('advanced', advanced.checked ? 'on' : 'off');
    url.hash = root.dataset.theme;
    link.href = url;
  });
  const stateControl = $('.r3-state');
  if (stateControl) $('.mk').insertBefore(stateControl, themeButton);

  function themeUi() {
    root.style.colorScheme = root.dataset.theme;
    themeButton.textContent = root.dataset.theme === 'dark' ? 'Light' : 'Dark';
    themeButton.setAttribute('aria-label', 'Switch to ' + themeButton.textContent.toLowerCase() + ' preview');
  }
  themeButton.addEventListener('click', () => {
    delete root.dataset.appearance;
    themeUi();
  });
  themePreference.addEventListener('change', event => {
    if (!location.hash && !read('bb-theme')) {
      root.dataset.theme = event.matches ? 'dark' : 'light';
      themeUi();
    }
  });
  themeUi();

  const sampleStatus = document.createElement('output');
  sampleStatus.className = 'r3-feedback';
  sampleStatus.setAttribute('role', 'status');
  page.append(sampleStatus);
  let timeout;
  function announce(message) {
    clearTimeout(timeout);
    sampleStatus.textContent = message;
    timeout = setTimeout(() => { sampleStatus.textContent = ''; }, 3400);
  }
  function control(key) { return $('[data-key="' + CSS.escape(key) + '"]'); }
  function value(input) { return input.type === 'checkbox' ? (input.checked ? 'on' : 'off') : input.value; }

  function showStates() {
    all('[data-when]').forEach(element => {
      const [label, allowed] = element.dataset.when.split('=');
      const select = $('[data-state="' + CSS.escape(label) + '"]');
      element.hidden = !allowed.split('|').includes(select.value) ||
        (element.hasAttribute('data-older-row') && !element.hasAttribute('data-loaded')) ||
        element.hasAttribute('data-removed');
    });
    const sync = $('[data-state="Sync example"]');
    if (sync) {
      const localOnly = sync.value === 'Sync off';
      const title = $('.r3-storage');
      title.lastElementChild.textContent = localOnly ? 'Kept on this computer.' : 'Saved with your account, synced to your devices.';
      $('.ic', title).className = 'ic ic-' + (localOnly ? 'monitor' : 'cloud');
      $('[data-sync-status]').textContent = sync.value === 'Synced file missing'
        ? 'The synced file is gone from Files. Use Upload again to recreate it.'
        : 'Saved on this computer and synced through the selected account’s Stalwart Files. Last sync today at 09:28.';
      all('[data-key-sync]').forEach(element => { element.hidden ||= control('deviceSync.only.keys').checked; });
    }
  }

  function updateDependents() {
    all('[data-dependency]').forEach(element => {
      const [parents, required] = element.dataset.dependency.split('=');
      element.disabled = !parents.split('|').some(key => {
        const input = control(key) || $('[data-state="' + CSS.escape(key) + '"]');
        return !input || value(input) === required;
      });
    });
  }
  showStates();
  updateDependents();

  const templateExample = ['Project follow-up','Work','Follow-up on {{project}}',false,'Hi {{recipient_name}},\n\nHere’s the latest on {{project}}.','','','',true];
  let savedTemplate = templateExample.slice();
  function fillTemplate(editing) {
    const dialog = $('#template-editor');
    const form = all('[data-template-field]', dialog);
    $('#template-editor-title').textContent = editing ? 'Edit template' : 'New template';
    $('[data-template-save]', dialog).textContent = editing ? 'Save changes' : 'Save template';
    $('[data-template-error]', dialog).hidden = true;
    form.forEach((input, index) => {
      if (input.type === 'checkbox') input.checked = editing && Boolean(savedTemplate[index]);
      else input.value = editing ? savedTemplate[index] : '';
    });
    updateTemplateBodyLabel();
  }
  function updateTemplateBodyLabel() {
    const body = $('#template-editor textarea');
    const label = $('[data-template-html]').checked ? 'Body (HTML)' : 'Body';
    body.setAttribute('aria-label', label);
    body.previousElementSibling.textContent = label;
  }
  function saveTemplate(dialog) {
    const fields = all('[data-template-field]', dialog);
    if (!fields[0].value.trim()) {
      $('[data-template-error]', dialog).hidden = false;
      fields[0].focus();
      return;
    }
    savedTemplate = fields.map(input => input.type === 'checkbox' ? input.checked : input.value);
    const templateRow = $('[data-open="delete-template"]').closest('.rd-row');
    $('.l b', templateRow).textContent = savedTemplate[0];
    $('.l > span', templateRow).textContent = [savedTemplate[1], savedTemplate[2], savedTemplate[3] ? 'Rich text' : ''].filter(Boolean).join(' · ');
    $('[data-state="Template server"]').value = 'Available';
    showStates();
    dialog.close('saved');
    announce('Template saved in this preview.');
  }

  let retentionInput;
  let retentionBefore = '';
  document.addEventListener('focusin', event => {
    if (event.target.matches('[data-retention]')) retentionBefore = event.target.value;
  });
  document.addEventListener('change', event => {
    const input = event.target;
    if (input.matches('[name="theme-preview"]')) {
      root.dataset.theme = input.value === 'system' ? (themePreference.matches ? 'dark' : 'light') : input.value === 'dark' ? 'dark' : 'light';
      root.dataset.appearance = input.value;
      themeUi();
    }
    if (input.matches('[data-state="Sync example"]')) {
      control('deviceSync.enabled').checked = ['Files sync','Synced file missing'].includes(input.value);
      control('settingsSyncDisabled').checked = input.value !== 'Sync off';
    }
    if (input.matches('[data-template-html]')) updateTemplateBodyLabel();
    if (input.matches('[data-api-address]')) {
      const editor = input.closest('[data-connection-detail]');
      const key = $('[data-api-key]', editor);
      key.value = '';
      key.type = 'password';
      $('[data-secret]', editor).textContent = 'Show';
      announce('Address changed. Re-enter the API key for this address.');
    }
    if (input.matches('[data-retention]') && Number(input.value) > 0) {
      retentionInput = input;
      input.value = Math.min(3650, Math.trunc(Number(input.value)));
      $('[data-retention-message]').textContent = 'Delete messages from ' + input.dataset.retention + ' after ' + input.value + ' days on this account?';
      $('#retention').showModal();
    }
    if (input.matches('[data-connection-kind]')) setKind(input.closest('[data-connection-detail]'));
    if (input.matches('[data-api-preset]')) applyPreset(input);
    showStates();
    updateDependents();
  });
  $('#retention')?.addEventListener('close', event => {
    if (event.target.returnValue !== 'keep' && retentionInput) retentionInput.value = retentionBefore;
    retentionInput = undefined;
  });

  const apiPresets = {
    OpenAI: ['https://api.openai.com/v1','gpt-4o-mini'],
    OpenRouter: ['https://openrouter.ai/api/v1','openai/gpt-4o-mini'],
    Ollama: ['http://localhost:11434/v1','qwen2.5:7b'],
    'LM Studio': ['http://localhost:1234/v1',''],
    Groq: ['https://api.groq.com/openai/v1','llama-3.3-70b-versatile'],
    Mistral: ['https://api.mistral.ai/v1','mistral-small-latest'],
    Custom: ['',''],
  };
  function applyPreset(select) {
    const editor = select.closest('[data-connection-detail]');
    const [url, model] = apiPresets[select.value];
    $('[data-api-address]', editor).value = url;
    $('[data-api-model]', editor).value = model;
  }
  function setKind(editor) {
    const type = $('[data-connection-kind]', editor).value;
    all('[data-connection-kind]').forEach(select => {
      const localClaude = $('option[value=claude]', select);
      localClaude.disabled = select.value !== 'claude' && all('[data-connection-kind]').some(other => other.value === 'claude');
    });
    all('[data-ai-kind]', editor).forEach(element => {
      element.hidden = !element.dataset.aiKind.split('|').includes(type);
    });
  }
  function setConnection(id) {
    all('[data-connection]').forEach(button => {
      button.setAttribute('aria-pressed', String(button.dataset.connection === id));
    });
    all('[data-connection-detail]').forEach(editor => { editor.hidden = editor.id !== 'conn-' + id; });
    $('[data-no-connections]').hidden = Boolean(id);
  }
  function makeDefault(id) {
    all('[data-connection]').forEach(button => {
      $('.r3-star', button).hidden = button.dataset.connection !== id;
    });
    all('[data-ai-default]').forEach(button => {
      button.disabled = button.closest('[data-connection-detail]').id === 'conn-' + id;
      button.textContent = button.disabled ? 'Default ★' : 'Make default';
    });
  }
  let nextConnection = 0;
  function addConnection(button) {
    const section = $('#new-connection').content.firstElementChild.cloneNode(true);
    const id = 'custom-' + ++nextConnection;
    section.id = 'conn-' + id;
    $('.r3-ai-details').append(section);
    const entry = document.createElement('button');
    entry.type = 'button';
    entry.className = 'r3-connection';
    entry.dataset.connection = id;
    entry.innerHTML = '<strong>New connection</strong><span class="r3-star" aria-label="Default connection" hidden>★</span><span class="muted">OpenAI-compatible</span>';
    button.closest('.rd-row').before(entry);
    setKind(section);
    setConnection(id);
    if (all('[data-connection]').length === 1) makeDefault(id);
    $('[data-connection-name]', section).focus();
  }
  function setTab(tab) {
    const index = tab.dataset.aiTab;
    all('[data-ai-tab]').forEach(button => {
      const active = button === tab;
      button.setAttribute('aria-selected', String(active));
      button.tabIndex = active ? 0 : -1;
      $('#' + button.getAttribute('aria-controls')).hidden = !active;
    });
    const heading = $('.r3-storage');
    heading.lastElementChild.textContent = index === '2'
      ? 'Kept on this computer. Also synced through your account’s Stalwart Files when Device sync is on.'
      : 'Saved with your account, synced to your devices.';
    $('.ic', heading).className = 'ic ic-' + (index === '2' ? 'monitor' : 'cloud');
  }
  const aiTabs = all('[data-ai-tab]');
  aiTabs.forEach((tab, index) => tab.addEventListener('keydown', event => {
    const next = {ArrowRight:(index+1)%3,ArrowLeft:(index+2)%3,Home:0,End:2}[event.key];
    if (next === undefined) return;
    event.preventDefault();
    aiTabs[next].focus();
    setTab(aiTabs[next]);
  }));
  all('[data-connection-detail]').forEach(setKind);
  all('[data-ai-lines]').forEach(input => {
    let applied = input.value;
    const dialog = input.closest('dialog');
    dialog.addEventListener('close', () => {
      if (dialog.returnValue === 'done') applied = input.value;
      else input.value = applied;
    });
  });
  document.addEventListener('input', event => {
    const input = event.target;
    if (!input.matches('[data-connection-name]')) return;
    const editor = input.closest('[data-connection-detail]');
    const id = editor.id.slice('conn-'.length);
    const label = input.value.trim() || 'New connection';
    $('h2', editor).textContent = label;
    $('[data-connection="' + id + '"] strong').textContent = label;
  });
  document.addEventListener('keydown', event => {
    if (event.ctrlKey && event.shiftKey && event.key.toLowerCase() === 'u' && event.target.matches('[data-api-key]')) {
      const button = $('[data-secret]', event.target.closest('.rd-row'));
      button.click();
    }
    if (aiTabs.length && event.ctrlKey && event.key.toLowerCase() === 's') {
      event.preventDefault();
      $('[data-ai-save]').click();
    }
  });

  document.addEventListener('click', event => {
    const button = event.target.closest('button');
    if (!button) return;
    const data = button.dataset;
    if (data.open) {
      const dialog = $('#' + data.open);
      if (data.exportFormat) $('[data-export-progress]', dialog).textContent = 'Saved 18 of 50 messages as ' + data.exportFormat + '.';
      if (data.open === 'template-editor') fillTemplate(button.textContent.startsWith('Edit'));
      dialog.returnValue = '';
      dialog.showModal();
    }
    if ('templateSave' in data) saveTemplate(button.closest('dialog'));
    if ('templateDelete' in data) {
      $('[data-state="Template server"]').value = 'Empty';
      showStates();
    }
    if ('close' in data) button.closest('dialog').close('retentionConfirm' in data ? 'keep' : button.textContent === 'Done' ? 'done' : '');
    if (data.say) announce(data.say);
    if ('resetInputs' in data) {
      all('[data-key]').forEach(input => {
        if (input.type === 'checkbox') input.checked = input.defaultChecked;
        if (input.tagName === 'SELECT') {
          input.selectedIndex = Math.max(0, [...input.options].findIndex(option => option.defaultSelected));
        }
      });
    }
    if ('loadOlder' in data) {
      all('[data-older-row]').forEach(row => { row.dataset.loaded = ''; });
      button.closest('.rd-row').dataset.removed = '';
      showStates();
    }
    if ('restoreItem' in data) {
      button.closest('.rd-row').dataset.removed = '';
      showStates();
      const remaining = all('[data-restore-item], [data-load-older]').some(action => !action.closest('.rd-row').hidden);
      $('[data-restored-empty]').hidden = remaining;
      announce('Restore requested.');
    }
    if ('retrySettings' in data) {
      $('[data-state="Settings file"]').value = 'Working';
      showStates();
      announce('Settings saved.');
    }
    if ('installLater' in data) {
      $('[data-state="Update example"]').value = 'Windows · install approved';
      showStates();
    }
    if (data.syncPassword) {
      const input = control('deviceSync.passphrase');
      if (input.value.length < 12) announce('Enter a passphrase of at least 12 characters for this preview.');
      else {
        announce(data.syncPassword === 'change' ? 'Passphrase changed in this preview.' : 'Passphrase accepted in this preview.');
        input.value = '';
      }
    }
    if ('aiTab' in data) setTab(button);
    if (data.connection) setConnection(data.connection);
    if ('aiAdd' in data) addConnection(button);
    if ('aiDefault' in data) makeDefault(button.closest('[data-connection-detail]').id.slice('conn-'.length));
    if ('aiRemove' in data) {
      const detail = button.closest('[data-connection-detail]');
      const id = detail.id.slice('conn-'.length);
      const entry = $('[data-connection="' + id + '"]');
      const wasDefault = !$('.r3-star', entry).hidden;
      entry.remove();
      detail.remove();
      all('[data-connection-detail]').forEach(setKind);
      const first = $('[data-connection]');
      setConnection(first?.dataset.connection);
      if (wasDefault && first) makeDefault(first.dataset.connection);
    }
    if ('secret' in data) {
      const key = $('[data-api-key]', button.closest('.rd-row'));
      key.type = key.type === 'password' ? 'text' : 'password';
      button.textContent = key.type === 'password' ? 'Show' : 'Hide';
    }
    if ('aiSave' in data) {
      $('[data-ai-saved]').textContent = 'Saved in this preview.';
      all('[data-api-key]').forEach(input => {
        input.type = 'password';
        $('[data-secret]', input.closest('.rd-row')).textContent = 'Show';
      });
    }
    if ('aiDeleteNote' in data) {
      button.closest('.rd-row').hidden = true;
      $('[data-ai-note-empty]').hidden = false;
      announce('Saved note deleted.');
    }
    if ('aiDeleteChat' in data) {
      $('[data-open="ai-transcript"]').closest('.rd-row').hidden = true;
      $('[data-ai-chat-empty]').hidden = false;
    }
  });
})();
