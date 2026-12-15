/* Orbit Desk. Local UI with no network destinations other than this session's server. */
(() => {
  'use strict';
  const $ = id => document.getElementById(id);
  const html = document.documentElement;
  const token = document.querySelector('meta[name="orbit-token"]').content;
  const terminal = new Set(['completed', 'failed', 'cancelled']);
  const states = {
    queued: 'В очереди', planning: 'Планирование', running: 'В работе',
    stopping: 'Остановка', completed: 'Готово', failed: 'Ошибка', cancelled: 'Остановлен',
  };
  const labels = {
    queued: 'Задача в очереди', planning: 'Распределяю задачи', running: 'Агенты работают',
    stopping: 'Останавливаю агентов', completed: 'Задача выполнена', failed: 'Запуск завершён с ошибкой',
    cancelled: 'Запуск остановлен', synthesis: 'Собираю результат',
  };
  const examples = {
    code: 'Проведи ревью проекта. Найди три наиболее важных риска, укажи затронутые файлы и предложи исправления.',
    plan: 'Изучи структуру проекта и составь план следующего релиза. Раздели изменения на независимые этапы и укажи критерии готовности.',
    test: 'Найди в проекте сценарии без тестов. Подготовь набор проверок для обычных и граничных случаев с ожидаемыми результатами.',
  };
  const state = {
    providers: [], baseProviders: [], provider: null, model: 'default', max: 4, limit: 3, workspace: '',
    profile: null, profilesIssue: '', checks: new Map(), checking: null,
    run: null, latest: null, busy: false, polling: 0, version: 0, toast: 0,
    connectionsBusy: false, motionEnabled: true, closing: false, canBrowse: false,
    elapsedTimer: 0, lastSeen: 0, failures: 0, stopping: false, stopUnclear: false,
    title: document.title, unread: false, retryBootstrap: 0, draft: null, uncertainStart: false,
  };
  const reduced = window.matchMedia('(prefers-reduced-motion: reduce)');
  const demo = () => state.provider?.id === 'demo';
  const active = () => !!state.run && !terminal.has(state.run.status);
  const providerName = id => state.providers.find(p => p.id === id)?.label || id;
  const modelName = id => !id || id === 'default' ? 'Авто' : id;
  const taskStatus = id => Object.hasOwn(states, id) ? states[id] : 'Неизвестно';
  const setText = (node, text) => {
    const value = String(text ?? '');
    if (node.textContent !== value) node.textContent = value;
  };
  function el(tag, className = '', text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined) setText(node, text);
    return node;
  }
  function icon(name) {
    const ns = 'http://www.w3.org/2000/svg';
    const svg = document.createElementNS(ns, 'svg');
    const use = document.createElementNS(ns, 'use');
    svg.setAttribute('aria-hidden', 'true');
    use.setAttribute('href', '#i-' + name);
    svg.append(use);
    return svg;
  }
  function button(label, className, click, glyph) {
    const node = el('button', className);
    node.type = 'button';
    if (glyph) node.append(icon(glyph));
    if (label) node.append(document.createTextNode(label));
    if (click) node.addEventListener('click', click);
    return node;
  }
  function hint(text) { return el('p', 'hint', text); }
  function row(...children) {
    const node = el('div', 'actions');
    node.append(...children);
    return node;
  }
  function choice(label, subtitle, selected, click, glyph = '') {
    const node = button('', 'choice', click, glyph);
    const copy = el('span');
    copy.append(el('strong', '', label));
    if (subtitle) copy.append(el('small', '', subtitle));
    node.append(copy);
    if (selected !== null) node.setAttribute('aria-pressed', String(selected));
    if (selected) node.append(icon('check'));
    return node;
  }
  function message(id, text = '') {
    $(id).hidden = !text;
    setText($(id), text);
  }
  function feedback(text) {
    clearTimeout(state.toast);
    message('toast', text);
    state.toast = window.setTimeout(() => message('toast'), 3000);
  }
  function title(node, name) {
    node.title = name;
    node.setAttribute('aria-label', name);
  }
  function signal(status, activeAgents = 0, progress = 0, totalAgents = 0, completedAgents = 0) {
    const detail = { status, activeAgents, progress, totalAgents, completedAgents };
    window.dispatchEvent(new CustomEvent('orbit:state', { detail }));
  }
  function updateMotion() {
    const enabled = state.motionEnabled && !reduced.matches;
    html.dataset.motion = enabled ? 'on' : 'off';
    $('toggleMotion').disabled = reduced.matches;
    title($('toggleMotion'), reduced.matches ? 'Анимация отключена в системе' :
      enabled ? 'Приостановить анимацию' : 'Включить анимацию');
    $('toggleMotion').querySelector('use').setAttribute('href', enabled ? '#i-pause' : '#i-play');
    window.dispatchEvent(new CustomEvent('orbit:motion', { detail: { enabled } }));
  }

  // Only a transition observed in this window can raise the title badge.
  // Never put project names, prompts or model-generated text into the title.
  function setTitle(text, completed = false) {
    state.title = text;
    state.unread = completed && (document.hidden || !document.hasFocus());
    document.title = (state.unread ? '● ' : '') + text;
  }
  function acknowledgeTitle() {
    if (state.unread && !document.hidden && document.hasFocus()) setTitle(state.title);
  }
  window.addEventListener('focus', acknowledgeTitle);
  document.addEventListener('visibilitychange', acknowledgeTitle);

  async function api(endpoint, payload) {
    const controller = new AbortController();
    const timeoutMs = endpoint === 'browse' ? 300000 : endpoint.startsWith('runs/') ? 6500 : 15000;
    const timeout = window.setTimeout(() => controller.abort(), timeoutMs);
    try {
      const options = {
        method: payload === undefined ? 'GET' : 'POST',
        signal: controller.signal, mode: 'same-origin', credentials: 'omit',
        redirect: 'error', cache: 'no-store', headers: { 'X-Orbit-Token': token },
      };
      if (payload !== undefined) {
        options.headers['Content-Type'] = 'application/json';
        options.body = JSON.stringify(payload);
      }
      const response = await fetch('/api/' + endpoint, options);
      const data = await response.json();
      if (!response.ok) {
        const error = new Error(data.error || 'Не удалось выполнить запрос.');
        error.status = response.status;
        throw error;
      }
      return data;
    } catch (error) {
      if (error.status) throw error;
      throw new Error('Нет ответа от локального сервера. Проверьте, запущен ли Orbit Desk.');
    } finally { clearTimeout(timeout); }
  }

  function showDialog(name, ...content) {
    const dialog = $('dialog');
    const body = $('dialogContent');
    setText($('dialogTitle'), name);
    message('dialogError');
    body.replaceChildren(...content);
    if (!dialog.open) {
      dialog.showModal();
      window.dispatchEvent(new CustomEvent('orbit:modal', { detail: { open: true } }));
    }
    dialog.scrollTop = 0; body.scrollTop = 0;
    // On the launch review, keep the resolved scope at the top and the
    // action out of the default focus path. Enter must not confirm a launch.
    const initial = ($('confirmStart') || $('refreshProviders')) ? $('dismiss') :
      body.querySelector('input, .choice[aria-pressed="true"]:not(:disabled)') ||
      body.querySelector('.choice:not(:disabled), button:not(:disabled)') || $('dismiss');
    initial.focus({ preventScroll: true });
    if (initial.matches('input, .choice')) initial.scrollIntoView({ block: 'nearest' });
  }
  function closeDialog() { $('dialog').close(); }
  function updateComposer() {
    const p = state.provider;
    const unavailable = !p || state.busy || state.connectionsBusy || !!state.checking;
    const liveCount = state.providers.filter(x => x.id !== 'demo' && x.available).length;
    const total = state.providers.filter(x => x.id !== 'demo').length;
    const versionConfirmed = state.providers.some(provider => validCheck(provider)?.status === 'version');
    $('connectionDot').className = 'dot' + (!p ? ' error' : versionConfirmed ? ' online' : liveCount ? ' found' : '');
    setText($('connectionsCount'), p ? liveCount + '/' + total : '…');
    title($('connections'), 'Подключения: найдено CLI ' + liveCount + ' из ' + total);
    $('connections').disabled = state.busy || state.connectionsBusy;
    $('recent').hidden = !state.latest || active();
    $('recent').disabled = state.busy || state.uncertainStart || state.connectionsBusy || !!state.checking;
    $('exit').disabled = state.busy;
    $('prompt').readOnly = state.busy;
    $('templates').disabled = unavailable;
    $('prompt').placeholder = 'Опишите задачу и нужный результат…';
    $('provider').disabled = state.busy || state.connectionsBusy;
    setText($('providerName'), p?.label || 'Подключения');
    title($('provider'), 'Выбрать провайдера: ' + (p?.label || 'нет связи'));
    for (const id of ['model', 'agents', 'skills']) $(id).disabled = unavailable;
    $('start').disabled = unavailable || !p?.available || state.uncertainStart;
    $('workspace').disabled = unavailable;
    $('projectProfile').disabled = unavailable || !!state.run;
    setText($('profileLabel'), state.profile ? 'Профиль сохранён' : 'Профиль проекта');
    const model = demo() ? 'Без ИИ' : modelName(state.model);
    setText($('modelName'), model);
    title($('model'), demo() ? 'Как работает демо' : 'Выбрать модель: ' + model);
    setText($('agentCount'), state.limit === 1 ? '1 агент' : 'До ' + state.limit + ' агентов');
    title($('agents'), state.limit === 1 ? 'Лимит: 1 агент' : 'Лимит: до ' + state.limit + ' агентов');
    title($('skills'), 'Установленные навыки' + (demo() ? '' : ': ' + (p?.skills?.length || 0)));
    const path = state.workspace;
    setText($('pathLabel'), path || 'Папка проекта');
    title($('workspace'), (path ? 'Изменить папку: ' + path : 'Указать путь к проекту') +
      (demo() ? '. Демо не читает файлы.' : ''));
    setText($('modeLabel'), !p ? 'Нет связи с сервером' : demo() ? 'Демо · без запросов к ИИ' : 'Только чтение');
    setText($('start').querySelector('span'), state.busy ? 'Запускаю…' : state.uncertainStart ? 'Проверяю…' : 'Запустить');
    for (const sample of document.querySelectorAll('[data-example]')) sample.disabled = state.busy;
  }
  const sourceNames = {
    project: 'Ручной путь проекта', environment: 'Переменная окружения',
    path: 'PATH', home: 'Папка пользователя .local/bin',
    npm: 'Папка npm пользователя', desktop: 'Встроенный CLI Codex Desktop', auto: 'Автопоиск',
  };
  function applyProject(data, restoreSaved = true, reset = false) {
    const old = state.provider?.id || 'demo';
    state.checks.clear();
    state.workspace = data?.workspace || '';
    state.profile = data?.profile || null;
    state.providers = data?.providers || state.baseProviders;
    const desired = restoreSaved && state.profile ? state.profile.provider : reset ? 'demo' : old;
    state.provider = state.providers.find(p => p.id === desired) || state.providers[0] || null;
    if (restoreSaved && state.profile) {
      state.model = state.profile.model || 'default';
      state.limit = Math.min(state.max, Math.max(1, Number(state.profile.max_agents) || 3));
    } else if (reset) {
      state.model = 'default';
      state.limit = Math.min(state.max, 3);
    }
    updateComposer();
  }
  async function loadProviders(initial = false) {
    if (state.connectionsBusy || state.closing || state.checking) return;
    clearTimeout(state.retryBootstrap);
    if (state.uncertainStart && $('dialog').open && !$('refreshProviders')) {
      state.retryBootstrap = window.setTimeout(() => loadProviders(), 2000);
      return;
    }
    state.connectionsBusy = true;
    updateComposer();
    const old = state.provider?.id;
    const refresh = $('refreshProviders');
    if (refresh) refresh.disabled = true;
    try {
      const data = await api('providers');
      if (state.closing) return;
      state.checks.clear();
      state.baseProviders = data.providers;
      state.providers = data.providers;
      state.canBrowse = data.can_browse === true;
      state.max = Math.min(4, Math.max(1, Number(data.max_agents) || 4));
      state.limit = Math.min(state.max, state.limit);
      state.provider = data.providers.find(p => p.id === old) ||
        data.providers.find(p => p.available && p.id === 'demo') ||
        data.providers.find(p => p.available) || null;
      if (state.provider?.id !== old) state.model = 'default';
      state.profilesIssue = data.profiles_issue || '';
      const workspace = state.workspace || (initial ? data.default_workspace : '');
      if (workspace && !state.uncertainStart) {
        try {
          const project = await api('project', { workspace });
          if (!state.closing) applyProject(project, initial);
        } catch (error) {
          state.profilesIssue = error.message;
          // Do not display or check an automatic fallback for a broken saved selection.
          state.providers = state.providers.map(p => p.id === 'demo' ? p :
            { ...p, available: false, issue: error.message, cli_path: '' });
          state.provider = state.providers.find(p => p.id === state.provider?.id) || state.providers[0];
        }
      }
      const newResult = state.uncertainStart && data.latest && data.latest.id !== state.latest?.id;
      state.uncertainStart = false;
      if (!state.run) {
        state.latest = data.latest || null;
        message('notice');
      }
      if (!state.run && state.latest && (newResult || !terminal.has(state.latest.status))) {
        if ($('dialog').open) closeDialog();
        if (!newResult || state.latest.prompt !== $('prompt').value.trim()) rememberDraft();
        displayRun(state.latest, true);
        if (newResult) feedback('Связь восстановлена. Показан последний запуск сервера.');
      } else if ($('dialog').open && $('refreshProviders')) {
        showConnections();
      }
    } catch (error) {
      if (state.closing) return;
      if (refresh?.isConnected && $('dialog').open) message('dialogError', error.message);
      else if (!state.run) message('notice', (state.uncertainStart ? 'Старт не подтверждён. ' : '') +
        error.message + ' Нажмите «Подключения», чтобы повторить проверку.');
      if ((!state.provider || state.uncertainStart) && ![403, 404].includes(error.status)) {
        state.retryBootstrap = window.setTimeout(() => loadProviders(!state.provider), 5000);
      }
    } finally {
      if (refresh) refresh.disabled = false;
      state.connectionsBusy = false;
      updateComposer();
    }
  }
  const probeErrors = {
    spawn: 'Не удалось запустить файл. Проверьте права и путь.',
    timeout: 'За 3 с ответа нет. Проверьте установку CLI.',
    exit: 'CLI завершился с ошибкой. Проверьте его установку.',
    io: 'Не удалось прочитать ответ CLI.',
    overflow: 'Ответ слишком большой для номера версии.',
    unknown: 'CLI запустился, но номер версии не распознан.',
    unconfirmed: 'Не удалось подтвердить остановку CLI. Проверьте процесс.',
  };
  function validCheck(p) {
    const saved = state.checks.get(p.id);
    return saved && saved.path === p.cli_path && saved.source === p.source &&
      saved.workspace === state.workspace ? saved : null;
  }
  async function checkCLI(p) {
    if (active() || state.checking || state.connectionsBusy || !p.available || state.closing) return;
    const pending = { id: p.id, workspace: state.workspace, path: p.cli_path, source: p.source };
    state.checking = pending;
    state.checks.delete(p.id);
    updateComposer();
    paintChecks();
    let result;
    try {
      result = await api('cli/check', {
        workspace: pending.workspace, provider: p.id, cli_path: p.cli_path, source: p.source,
      });
    } catch (error) {
      result = { status: 'error', issue: error.message };
    } finally {
      state.checking = null;
    }
    if (state.closing) return;
    if (state.workspace === pending.workspace && state.providers.includes(p)) {
      state.checks.set(p.id, { ...pending, ...result, when: Date.now() });
    }
    updateComposer();
    paintChecks();
  }
  function paintChecks() {
    const refresh = $('refreshProviders');
    if (!refresh) return;
    refresh.disabled = !!state.checking;
    $('connectionProfile').disabled = !!state.checking || !!state.run;
    for (const p of state.providers) {
      const probe = $('probe-' + p.id);
      if (!probe) continue;
      const result = $('probeState-' + p.id);
      const record = validCheck(p);
      const pending = state.checking?.id === p.id;
      const known = record?.status === 'version';
      const text = pending ? 'Жду ответ…' :
        known ? 'Версия ' + record.version + ' · ' + time(record.when) :
        record ? (record.issue || probeErrors[record.status] || 'Версия не подтверждена.') :
        'Файл найден';
      setText(result, text);
      result.title = Number.isFinite(record?.elapsed_ms) ? 'Проверка заняла ' + record.elapsed_ms + ' мс' : '';
      result.dataset.kind = pending ? 'busy' : known ? 'success' : record ? 'error' : 'found';
      probe.disabled = !!state.checking || active();
      probe.setAttribute('aria-busy', String(pending));
      setText(probe.querySelector('span'), pending ? 'Проверяю…' : record ? 'Повторить' : 'Проверить CLI');
    }
  }
  function showConnections() {
    const list = el('div', 'choice-list connections-list');
    const order = [...state.providers].sort((a,b) => Number(a.id === 'demo') - Number(b.id === 'demo'));
    for (const p of order) {
      const local = p.id === 'demo';
      const help = local ? 'Без ИИ и чтения файлов' :
        p.available ? sourceNames[p.source] || 'Автопоиск' : (p.issue || 'CLI не найден. Укажите путь в профиле.');
      const item = choice(p.label, help, p.id === state.provider?.id, () => {
        if (!p.available || state.run || state.connectionsBusy) return;
        if (state.provider?.id !== p.id) state.model = 'default';
        state.provider = p;
        closeDialog(); if (!state.uncertainStart) message('notice');
        message('warning'); updateComposer();
      }, local ? 'play' : 'terminal');
      item.id = 'select-' + p.id;
      item.disabled = !p.available || !!state.run;
      if (local) { list.append(item); continue; }
      const card = el('div', 'provider-card');
      card.dataset.selected = String(p.id === state.provider?.id);
      card.append(item);
      if (p.available) {
        const path = el('span', 'mono cli-path', p.cli_path);
        item.querySelector('span').append(path);
        const row = el('div', 'probe-row');
        const result = el('span', 'probe-state');
        result.id = 'probeState-' + p.id;
        result.setAttribute('role','status');
        const check = button('', 'outline probe', () => checkCLI(p), 'activity');
        check.append(el('span'));
        check.id = 'probe-' + p.id;
        title(check, 'Проверить CLI: ' + p.label + ' --version');
        row.append(result, check);
        card.append(row);
      }
      list.append(card);
    }
    const refresh = button('Обновить', 'outline', () => loadProviders(), 'refresh');
    refresh.id = 'refreshProviders';
    const paths = button('Профиль и пути CLI', 'outline', showProfile, 'folder');
    paths.id = 'connectionProfile';
    let description = 'Выберите провайдера для запуска команды.';
    if (state.run) description = active() ? 'Проверка доступна после завершения задачи.' :
      'Сменить провайдера можно в новой задаче.';
    const note = hint('Проверяйте только знакомые файлы. Команда --version показывает версию CLI без запроса к модели. Она не проверяет вход в аккаунт и доступ к моделям.');
    showDialog('Подключения', el('p', 'connections-lead', description), list, note, row(refresh, paths));
    paintChecks();
  }
  async function showHistory() {
    if (active() || state.busy || state.closing || state.uncertainStart) return;
    const wait = hint('Открываю журнал…');
    showDialog('Журнал запусков', wait);
    let records;
    try {
      const response = await api('history');
      if (!wait.isConnected || !$('dialog').open || state.closing) return;
      records = response.runs;
    } catch (error) {
      if (wait.isConnected && $('dialog').open) {
        showDialog('Журнал запусков', hint(error.message), row(button('Повторить', 'outline', showHistory, 'refresh')));
      }
      return;
    }
    const list = el('div', 'journal-list');
    list.id = 'journalList';
    const heading = el('div', 'journal-tools');
    const search = el('input', 'field');
    search.type = 'search'; search.id = 'journalSearch';
    search.placeholder = 'Начало запроса или модель';
    search.setAttribute('aria-label', search.placeholder);
    search.autocomplete = 'off'; search.spellcheck = false;
    const filter = el('select', 'field');
    filter.id = 'journalStatus'; filter.setAttribute('aria-label','Статус');
    for (const [status, name] of [['', 'Все статусы'],['completed','Готово'],['failed','Ошибки'],['cancelled','Остановлены']]) {
      const option = el('option', '', name); option.value = status; filter.append(option);
    }
    heading.append(search, filter);
    const total = el('p','hint journal-count');
    total.setAttribute('role','status');
    let waiting = false;
    function render() {
      const query = search.value.trim().toLocaleLowerCase();
      const matches = records.filter(record =>
        (!filter.value || record.status === filter.value) &&
        [record.preview, record.model, providerName(record.provider)].join(' ').toLocaleLowerCase().includes(query));
      list.replaceChildren();
      setText(total, 'Показано ' + matches.length + ' из ' + records.length + ' · последние 12 запусков до выхода из приложения');
      if (!matches.length) list.append(hint('Ничего не найдено. Измените запрос или статус.'));
      for (const item of matches) {
        const entry = button('', 'journal-entry', async () => {
          if (waiting || state.closing || active()) return;
          waiting = true;
          entry.setAttribute('aria-busy', 'true');
          message('dialogError');
          try {
            const run = await api('runs/' + encodeURIComponent(item.id));
            if (!entry.isConnected || !$('dialog').open || state.closing || active()) return;
            if (!state.run) rememberDraft();
            closeDialog();
            displayRun(run, true);
            window.scrollTo(0,0);
          } catch (error) {
            if (entry.isConnected && $('dialog').open) message('dialogError', error.message);
          } finally {
            waiting = false; entry.removeAttribute('aria-busy');
          }
        });
        entry.dataset.id = item.id;
        entry.dataset.state = item.status;
        if (state.run?.id === item.id) entry.setAttribute('aria-current', 'true');
        const head = el('span', 'journal-head');
        const badge = el('span', 'status');
        badge.dataset.state = item.status;
        badge.append(el('span', 'dot'), document.createTextNode(taskStatus(item.status)));
        const span = duration(item, Date.now());
        const when = time(item.started_at || item.updated_at);
        head.append(badge, el('span', 'journal-meta', when + (span ? ' · ' + (span === '00:00' ? '< 1 с' : span) : '')));
        const source = item.provider === 'demo' ? 'Демо' : providerName(item.provider) + ' · ' + modelName(item.model);
        const detail = el('span', 'journal-meta', source + (item.agents ? ' · агентов: ' + item.agents : ''));
        entry.append(head, el('strong','journal-preview',item.preview), detail);
        list.append(entry);
      }
    }
    search.addEventListener('input',render);
    filter.addEventListener('change',render);
    render();
    showDialog('Журнал запусков', heading, total, list);
  }
  function showModels() {
    if (demo()) {
      showDialog('Демо без модели',
        el('p', '', 'В демо работают тестовые роли с готовыми ответами. Запрос не отправляется провайдеру. Чтобы выбрать модель, подключите локальный CLI.'),
        row(button('Подключения', 'primary', showConnections)));
      return;
    }
    const p = state.provider;
    const list = el('div', 'choice-list');
    function setModel(id) {
      state.model = id; closeDialog(); updateComposer();
    }
    const models = new Set(['default', ...(p.models || [])]);
    for (const id of models) {
      list.append(choice(modelName(id), id === 'default' ? 'Модель по умолчанию в ' + p.label : '',
        state.model === id, () => setModel(id), 'model'));
    }
    const form = el('form', 'dialog-form');
    const field = el('input', 'field mono');
    field.id = 'modelId'; field.autocomplete = 'off'; field.spellcheck = false;
    field.maxLength = 128; field.placeholder = 'ID модели';
    field.value = models.has(state.model) ? '' : state.model;
    const label = el('label', '', 'Другая модель');
    label.append(field);
    const apply = button('Применить', 'primary'); apply.type = 'submit';
    form.append(label, row(apply));
    form.addEventListener('submit', event => {
      event.preventDefault();
      const id = field.value.trim();
      if (!/^[a-zA-Z0-9][a-zA-Z0-9._:/-]{0,127}$/.test(id)) {
        message('dialogError', 'Проверьте ID модели: используйте латинские буквы, цифры и знаки . _ : / -');
        field.focus(); return;
      }
      setModel(id);
    });
    showDialog('Модель · ' + p.label, hint('Список содержит подсказки, а не проверенные модели аккаунта. Для настроек CLI выберите «Авто».'), list, form);
  }
  function showAgents() {
    const list = el('div', 'choice-list');
    for (let count = 1; count <= state.max; count++) {
      const caption = count === 1 ? '1 агент' : 'До ' + count + ' агентов';
      list.append(choice(caption, '', count === state.limit, () => {
        state.limit = count; closeDialog(); updateComposer();
      }, 'agent'));
    }
    showDialog('Размер команды',
      el('p', '', 'Выберите максимум параллельных агентов. Для простой задачи планировщик может назначить меньше ролей.'),
      list, hint('Планирование и финальная сводка не входят в лимит исполнителей.'));
  }
  function showSkills() {
    const p = state.provider;
    const skills = p.skills || [];
    if (demo() || !skills.length) {
      showDialog('Навыки', el('p', '', demo() ? 'Демо не подключается к навыкам. Выберите Codex CLI или Claude Code.' :
        'Пользовательские навыки ' + p.label + ' не найдены. Проверьте установку в CLI и обновите подключения.'),
        row(button('Подключения', 'primary', showConnections)));
      return;
    }
    const list = el('div', 'choice-list');
    const search = el('input', 'field');
    search.type = 'search'; search.placeholder = 'Найти навык'; search.setAttribute('aria-label', 'Найти навык');
    const prefix = p.id === 'codex' ? '$' : '/';
    function paint() {
      list.replaceChildren();
      for (const name of skills) {
        if (!String(name).toLowerCase().includes(search.value.trim().toLowerCase())) continue;
        list.append(choice(prefix + name, '', null, () => {
          const field = $('prompt');
          const start = field.selectionStart;
          const token = (start && !/\s/.test(field.value[start - 1]) ? ' ' : '') + prefix + name + ' ';
          if (field.value.length + token.length - (field.selectionEnd - start) > field.maxLength) {
            message('dialogError', 'Сократите запрос перед вставкой навыка.'); return;
          }
          field.setRangeText(token, start, field.selectionEnd, 'end');
          closeDialog(); field.focus();
        }, 'skill'));
      }
      if (!list.children.length) list.append(hint('Навык не найден.'));
    }
    paint(); search.addEventListener('input', paint);
    showDialog('Навыки · ' + skills.length,
      hint('Нажмите на навык, чтобы вставить его в запрос. CLI сам решает, какие навыки использовать. Выбирайте только доверенные.'),
      search, list);
  }
  function showWorkspace(thenStart = false, thenProfile = false) {
    const field = el('input', 'field');
    field.id = 'workspacePath'; field.autocomplete = 'off'; field.spellcheck = false;
    field.maxLength = 4096; field.value = state.workspace; field.required = thenStart || thenProfile;
    field.placeholder = 'C:\\Projects\\my-app';
    const form = el('form', 'dialog-form');
    const label = el('label', '', 'Полный путь к локальной папке');
    label.append(field);
    const save = button(thenStart || thenProfile ? 'Продолжить' : 'Применить', 'primary'); save.type = 'submit';
    form.append(label);
    if (state.canBrowse) {
      const browse = button('Обзор…', 'outline', async () => {
        browse.disabled = true;
        save.disabled = true;
        message('dialogError');
        try {
          const selected = await api('browse', {});
          if (selected.path && field.isConnected && $('dialog').open) {
            field.value = selected.path;
            field.focus();
          }
        } catch (error) {
          if (field.isConnected && $('dialog').open) message('dialogError', error.message + ' Можно вставить путь вручную.');
        } finally {
          browse.disabled = false;
          save.disabled = false;
        }
      }, 'folder');
      form.append(row(browse));
    }
    form.append(
      hint('Можно скопировать путь из Проводника. Выберите доверенный проект без ключей и личных данных. Для Codex нужен Git-репозиторий.'),
      row(button('Назад', 'outline', closeDialog), save));
    form.addEventListener('submit', async event => {
      event.preventDefault();
      const path = field.value.trim().replace(/^"([^"]+)"$/, '$1');
      if (((thenStart || thenProfile) && !path) || (path && !/^(?:[a-zA-Z]:[\\/][^\\/]|\/[^/])/.test(path))) {
        message('dialogError', 'Нужен полный путь к папке, а не корень диска или сетевой адрес.');
        field.focus(); return;
      }
      const old = state.workspace;
      save.disabled = true;
      message('dialogError');
      try {
        const selected = path ? await api('project', { workspace: path }) : null;
        if (!save.isConnected || !$('dialog').open || state.closing) return;
        applyProject(selected, !thenStart, thenStart ? false : !!old && old !== selected?.workspace && !selected?.profile);
        if (thenStart && state.provider?.available && !demo()) confirmLive();
        else if (thenProfile || thenStart) {
          showProfile();
          if (thenStart) message('dialogError', 'Выбранный CLI недоступен в этом проекте. Запуск не выполнялся.');
        } else closeDialog();
      } catch (error) {
        if (save.isConnected && $('dialog').open) message('dialogError', error.message);
      } finally { save.disabled = false; }
    });
    const children = [];
    if (demo()) children.push(hint('В демо файлы не читаются. Путь пригодится при переключении на CLI.'));
    showDialog('Папка проекта', ...children, form);
  }

  function showProfile() {
    if (state.busy || state.run || state.closing) return;
    if (!state.workspace) { showWorkspace(false, true); return; }
    const workspace = state.workspace;
    const form = el('form', 'dialog-form profile-form');
    const label = (name, field, note) => {
      const wrapper = el('label', '', name);
      wrapper.append(field);
      if (note) wrapper.append(hint(note));
      return wrapper;
    };
    const select = (values, selected) => {
      const field = el('select', 'field');
      for (const [value, name] of values) {
        const option = el('option', '', name); option.value = value; field.append(option);
      }
      field.value = selected;
      return field;
    };
    const provider = select(state.providers.map(p => [p.id, p.label + (!p.available ? ' · сейчас не найден' : '')]),
      state.provider?.id || 'demo');
    provider.id = 'profileProvider';
    const model = el('input', 'field');
    model.id = 'profileModel'; model.maxLength = 128;
    model.autocomplete = 'off'; model.spellcheck = false;
    model.value = state.model === 'default' ? '' : state.model;
    model.placeholder = 'Авто';
    const agents = select(Array.from({length: state.max}, (_,i) => [String(i+1), String(i+1)]), String(state.limit));
    agents.id = 'profileAgents';
    const launchFields = el('div', 'profile-launch');
    launchFields.append(label('Провайдер', provider), label('Идентификатор модели', model), label('Агенты', agents));
    provider.addEventListener('change', () => { model.value = ''; model.disabled = provider.value === 'demo'; });
    model.disabled = provider.value === 'demo';
    const pathField = (id, name, suffix) => {
      const p = state.providers.find(p => p.id === id);
      const field = el('input', 'field');
      field.id = 'profileCli' + suffix; field.maxLength = 4096;
      field.autocomplete = 'off'; field.spellcheck = false;
      field.placeholder = 'Пусто: выбрать автоматически';
      field.value = state.profile?.[id + '_path'] || '';
      const wrap = label(name + ': путь к CLI', field);
      const detection = el('small', 'profile-cli-state');
      detection.append(
        el('strong', '', (sourceNames[p?.source] || 'Автопоиск') + ' · ' + (p?.available ? 'найден' : 'недоступен')),
        el('span', p?.available ? 'mono' : '', p?.cli_path || p?.issue || 'Откройте «Подключения», чтобы обновить поиск.'),
      );
      wrap.append(detection);
      return [wrap, field];
    };
    const [codexLabel, codex] = pathField('codex','Codex','Codex');
    const [claudeLabel, claude] = pathField('claude','Claude Code','Claude');
    const save = button('Сохранить для проекта', 'primary'); save.type = 'submit'; save.id = 'saveProjectProfile';
    const choose = button('Другая папка', 'outline', () => showWorkspace(false, true), 'folder');
    const forget = button('Удалить профиль', 'outline', async () => {
      forget.disabled = true; save.disabled = true; choose.disabled = true;
      try {
        const data = await api('project/forget', { workspace });
        if (form.isConnected && !state.closing) { applyProject(data, true, true); showProfile(); feedback('Профиль удалён.'); }
      } catch (error) {
        if (form.isConnected) message('dialogError', error.message);
      } finally { forget.disabled = false; save.disabled = false; choose.disabled = false; }
    });
    forget.id = 'forgetProjectProfile'; forget.hidden = !state.profile;
    form.addEventListener('submit', async e => {
      e.preventDefault();
      save.disabled = true; forget.disabled = true; choose.disabled = true; message('dialogError');
      try {
        const data = await api('project/save', { workspace, provider:provider.value, model:model.value.trim(),
          max_agents:Number(agents.value), codex_path:codex.value, claude_path:claude.value });
        if (form.isConnected && !state.closing) {
          applyProject(data); showProfile(); feedback('Настройки проекта сохранены.');
        }
      } catch (error) {
        if (form.isConnected) message('dialogError', error.message);
      } finally { save.disabled = false; forget.disabled = false; choose.disabled = false; }
    });
    form.append(launchFields, codexLabel, claudeLabel,
      hint('Выбирайте только известный установленный файл. На Windows нужен codex.exe или claude.exe, не .cmd и не .ps1. Обнаружение проверяет путь, а не вход в аккаунт или модель.'),
      row(choose, forget, save));
    const fileNote = state.canBrowse ? '%LOCALAPPDATA%\\OrbitDesk\\profiles-v1.json' : '$XDG_CONFIG_HOME/OrbitDesk/profiles-v1.json (обычно ~/.config)';
    showDialog('Профиль проекта', el('p','mono profile-workspace',workspace),
      hint('Режим: только чтение. В ' + fileNote + ' сохраняются только папка, модель, лимит и настройки CLI. Не сохраняются запросы и ключи.'),
      ...(state.profilesIssue ? [hint(state.profilesIssue)] : []), form);
  }

  // Session snippets are local to this tab and the exact selected project.
  // Nothing is written to browser storage; only explicitly inserted text can
  // become part of a run. Keep unassigned snippets separate from all projects.
  const snippets = new Map();
  function showTemplates() {
    const project = state.workspace;
    const entries = snippets.get(project) || new Map();
    const list = el('div', 'choice-list');
    for (const [name, text] of entries) {
      const item = el('div', 'template-entry');
      const insert = choice(name, text.length > 110 ? text.slice(0, 110) + '…' : text, null, () => {
        const field = $('prompt');
        const addition = (field.value.trim() ? '\n\n' : '') + text;
        if (field.value.length + addition.length > field.maxLength) {
          message('dialogError', 'Сократите запрос перед вставкой шаблона.'); return;
        }
        field.setRangeText(addition, field.value.length, field.value.length, 'end');
        closeDialog(); field.focus(); if (!state.uncertainStart) message('notice');
      }, 'plus');
      const remove = button('', 'ghost round', () => {
        showDialog('Удалить шаблон?', el('p', '', name), row(
          button('Назад', 'outline', showTemplates),
          button('Удалить', 'outline danger', () => {
            entries.delete(name);
            if (!entries.size) snippets.delete(project);
            showTemplates();
          })));
      }, 'close');
      title(remove, 'Удалить шаблон «' + name + '»');
      item.append(insert, remove);
      list.append(item);
    }
    if (!entries.size) list.append(hint('Пока нет шаблонов. Добавьте текст, который часто используете.'));
    const add = button('Создать шаблон', 'primary', () => {
      const form = el('form', 'dialog-form');
      form.autocomplete = 'off';
      const name = el('input', 'field');
      name.id = 'templateName'; name.maxLength = 48; name.required = true;
      name.placeholder = 'Например, формат ревью';
      const text = el('textarea', 'field');
      text.id = 'templateText'; text.rows = 4; text.required = true; text.spellcheck = false;
      text.maxLength = $('prompt').maxLength;
      const nameLabel = el('label', '', 'Название');
      const textLabel = el('label', '', 'Что вставлять в запрос');
      nameLabel.append(name); textLabel.append(text);
      const save = button('Сохранить', 'primary'); save.type = 'submit';
      form.append(nameLabel, textLabel, hint('Только в этой вкладке до перезагрузки. Не добавляйте пароли или ключи.'),
        row(button('Назад', 'outline', showTemplates), save));
      form.addEventListener('submit', event => {
        event.preventDefault();
        const label = name.value.trim();
        const value = text.value.trim();
        if (!label || !value) {
          message('dialogError', 'Введите название и текст шаблона.');
          (!label ? name : text).focus(); return;
        }
        if (entries.has(label)) {
          message('dialogError', 'Это название уже занято. Выберите другое.');
          name.focus(); return;
        }
        entries.set(label, value); snippets.set(project, entries);
        showTemplates();
      });
      showDialog('Новый шаблон', form);
    }, 'plus');
    add.disabled = entries.size >= 8;
    showDialog('Мои шаблоны', el('p', 'mono', project || 'Без папки проекта'),
      hint('До 8 шаблонов на папку. Нажмите, чтобы добавить текст в конец запроса. Шаблоны исчезнут при перезагрузке вкладки.'),
      list, row(add));
  }

  function runInput() {
    return Object.freeze({
      prompt: $('prompt').value.trim(), provider: state.provider.id, model: state.model,
      workspace: demo() ? '' : state.workspace, mode: demo() ? 'demo' : 'read-only', max_agents: state.limit,
    });
  }
  function disclosure(name, value) {
    const details = el('details', 'original');
    const summary = el('summary');
    summary.append(icon('down'), el('span', '', name));
    details.append(summary, el('p', 'mono', value));
    return details;
  }
  // Preflight asks the *local* server to resolve the actual folder, binary
  // and skill names. No CLI is started before the second, explicit click.
  async function confirmLive() {
    const input = runInput();
    const waiting = el('p', '', 'Проверяю папку и CLI на этом компьютере…');
    const current = () => waiting.isConnected && $('dialog').open && !state.closing;
    showDialog('Проверка запуска', waiting, row(button('Назад', 'outline', closeDialog)));
    let preflight;
    try {
      preflight = await api('preflight', input);
      if (!current()) return;
      if (!preflight?.workspace || !preflight.cli_path || !Array.isArray(preflight.skills)) {
        throw new Error('Сервер не подтвердил папку или CLI. Запуск отменён.');
      }
    } catch (error) {
      if (!current()) return;
      showDialog('Проверка запуска', hint('CLI не запускался. Запрос не отправлен провайдеру.'),
        row(button('Назад', 'outline', closeDialog),
          button('Настроить CLI', 'outline', showProfile),
          button('Изменить папку', 'outline', () => showWorkspace(true), 'folder')));
      message('dialogError', error.message);
      return;
    }
    const calls = input.max_agents === 1 ? 2 : input.max_agents + 2;
    const scope = el('dl', 'scope');
    function fact(name, text, mono = false) {
      const pair = el('div');
      pair.append(el('dt', '', name), el('dd', mono ? 'mono' : '', text));
      scope.append(pair);
    }
    fact('Провайдер', providerName(input.provider) + ' · только чтение');
    fact('Модель', input.model === 'default' ? 'Авто · выбирает CLI' : input.model, input.model !== 'default');
    fact('Папка', preflight.workspace, true);
    fact('Программа', preflight.cli_path, true);
    if (state.provider?.cli_path === preflight.cli_path && sourceNames[state.provider.source]) {
      fact('Источник CLI', sourceNames[state.provider.source]);
      const record = validCheck(state.provider);
      if (record?.status === 'version') fact('Проверка CLI', 'Версия ' + record.version + ' · ' + time(record.when));
      else if (record) fact('Проверка CLI', record.issue || probeErrors[record.status] || 'Версия не подтверждена.');
    }
    fact('Нагрузка', (input.max_agents === 1 ? '1 агент' : 'До ' + input.max_agents + ' агентов') +
      ' · до ' + calls + ' вызовов CLI');
    const info = el('p', '', 'Провайдер может получить запрос, фрагменты файлов, ответы агентов и имена навыков. ' +
      'Вызов CLI может включать несколько платных запросов к модели.');
    const limits = input.provider === 'codex'
      ? 'Codex: режим read-only, без пользовательского config.toml и веб-поиска.'
      : 'Claude: только Read, Glob, Grep и Skill. Политики организации могут иметь приоритет.';
    const content = [scope];
    if (input.workspace !== preflight.workspace) {
      content.push(hint('Путь после проверки отличается от введённого. Убедитесь, что выше указана нужная папка.'));
    }
    content.push(info, disclosure('Текст запроса', input.prompt));
    if (preflight.skills.length) {
      content.push(disclosure('Имена навыков для CLI · ' + preflight.skills.length, preflight.skills.join(', ')));
    }
    content.push(hint(limits + ' Рабочая папка не ограничивает весь доступ CLI. Доверяйте только проверенным навыкам и проектам без секретов. ' +
      'Остановка не отменяет отправленные запросы.'));
    const launch = button('Запустить', 'primary', () => {
      if (state.busy || state.run || state.closing || !$('dialog').open || !launch.isConnected) return;
      launch.disabled = true;
      closeDialog();
      start({ ...input, preflight });
    }, 'arrow');
    launch.id = 'confirmStart';
    content.push(row(button('Назад', 'outline', closeDialog), launch));
    showDialog('Запустить агентов?', ...content);
  }
  function submit(event) {
    event.preventDefault();
    if (state.busy || state.uncertainStart || state.run || !state.provider?.available || state.connectionsBusy || state.checking || state.closing || $('dialog').open) return;
    if (!$('prompt').value.trim()) {
      message('notice', 'Опишите задачу для агентов.'); $('prompt').focus(); return;
    }
    message('notice');
    if (demo()) start(runInput());
    else if (!state.workspace) showWorkspace(true);
    else confirmLive();
  }
  function rememberDraft() {
    const text = $('prompt').value;
    state.draft = text.trim() ? text : null;
  }
  async function start(input) {
    if (state.busy || state.run || state.closing) return;
    state.busy = true; state.draft = null; updateComposer();
    try {
      const run = await api('runs', input);
      displayRun(run, true);
    } catch (error) {
      const uncertain = !error.status;
      message('notice', error.message + (uncertain
        ? ' Старт не подтверждён. Проверьте подключения перед повторным запуском.' : ''));
      // A lost response is not a rejected run. Reconcile via a GET only;
      // never replay an operation that could spend the user's allowance.
      if (error.status === 409 || uncertain) {
        try {
          const { latest } = await api('providers');
          const possible = uncertain && latest && latest.id !== state.latest?.id &&
            latest.provider === input.provider && latest.model === input.model && latest.prompt === input.prompt &&
            latest.workspace === (input.preflight?.workspace || '');
          if (latest && (!terminal.has(latest.status) || possible)) {
            if (!possible) rememberDraft();
            displayRun(latest, true);
            const note = uncertain ? 'Показан последний запуск сервера. Запрос повторно не отправлялся.' :
              'Уже идёт другой запуск. Ваш новый запрос не отправлен.';
            message('notice', note); feedback(note);
          }
        } catch {
          if (uncertain) {
            // Both the start response and the immediate reconciliation were
            // lost. Keep the draft editable but do not allow a blind replay.
            state.uncertainStart = true;
            state.retryBootstrap = window.setTimeout(() => loadProviders(), 2500);
          }
        }
      }
    } finally {
      state.busy = false; updateComposer();
    }
  }

  // Keep output as text, including any HTML from a CLI. Fenced code gets a
  // separate scroll region; links are intentionally never made executable.
  function displayOutput(node, raw, empty = 'Пока нет ответа.') {
    const source = String(raw || '');
    if (node._lastOutput === source && (source || node._empty === empty)) return;
    node._lastOutput = source;
    node._empty = empty;
    node.replaceChildren();
    if (!source) {
      node.append(el('span', 'empty', empty));
      return;
    }
    const fence = String.fromCharCode(96).repeat(3);
    const lines = source.split(/\r?\n/);
    let code = false;
    let buffer = [];
    function flush() {
      if (!buffer.length) return;
      const text = buffer.join('\n');
      node.append(code ? el('pre', '', text) : document.createTextNode(text));
      buffer = [];
    }
    for (const line of lines) {
      if (line.trimStart().startsWith(fence)) {
        flush(); code = !code;
      } else {
        buffer.push(line);
      }
    }
    flush();
    if (!node.childNodes.length) node.textContent = source;
  }
  const clock = new Intl.DateTimeFormat('ru-RU', {
    hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false,
  });
  const timestamp = n => Number.isSafeInteger(n) && n > 0 && n < 8640000000000000;
  const time = n => timestamp(n) ? clock.format(n) : '';
  const pad = n => String(n).padStart(2, '0');
  function duration(item, now) {
    if (!timestamp(item.started_at)) return '';
    const end = timestamp(item.finished_at) ? item.finished_at :
      terminal.has(item.status) ? item.updated_at : now;
    if (!timestamp(end)) return '';
    const seconds = Math.max(0, Math.floor((end - item.started_at) / 1000));
    return (seconds >= 3600 ? pad(Math.floor(seconds / 3600)) + ':' : '') +
      pad(Math.floor(seconds / 60) % 60) + ':' + pad(seconds % 60);
  }
  function tick() {
    if (!state.run || state.closing) return;
    // Freeze the estimate at the last successful observation when disconnected.
    const now = state.failures ? state.lastSeen : Date.now();
    setText($('elapsed'), duration(state.run, now) || '—');
    const cards = $('tasks').children;
    for (const [i, task] of state.run.tasks.entries()) {
      const field = cards[i]?._fields.elapsed;
      if (!field) continue;
      const elapsed = duration(task, now);
      field.hidden = !elapsed;
      setText(field, elapsed);
    }
  }
  function lastEvent(run) {
    const event = {
      queued: 'В очереди', planning: 'Планирование', workers: 'Работа агентов',
      synthesis: 'Сборка ответа', stopping: 'Запрошена остановка',
      cancelled: 'Остановка подтверждена', completed: 'Получен итог', failed: 'Завершено с ошибкой',
    };
    let label = event[run.phase] || taskStatus(run.status);
    if (run.phase === 'workers') {
      const changed = run.tasks.filter(t => timestamp(t.updated_at) && t.updated_at === run.updated_at);
      if (changed.length === 1) {
        label = 'Агент ' + pad(run.tasks.indexOf(changed[0]) + 1) + ' · ' + taskStatus(changed[0].status);
      }
    }
    return [time(run.updated_at), label].filter(Boolean).join(' · ');
  }
  function taskCard(index) {
    const node = el('details', 'task');
    const summary = el('summary');
    const name = el('span', 'task-title');
    const badge = el('span', 'status');
    const value = el('span');
    const elapsed = el('small', 'task-time');
    const meta = el('div', 'task-meta');
    const times = el('span');
    const brief = el('div', 'task-brief');
    const output = el('div', 'output');
    const copy = button('', 'ghost round', () => copyOutput(output._lastOutput, output), 'copy');
    title(copy, 'Скопировать ответ агента ' + (index + 1));
    badge.append(el('span', 'dot'), value, elapsed);
    summary.append(el('span', 'index', pad(index + 1)), name, badge, icon('down'));
    meta.append(times, copy);
    node.append(summary, meta, brief, output);
    node._fields = { name, badge, value, elapsed, times, copy, brief, output };
    return node;
  }
  function paintTasks(tasks) {
    const list = $('tasks');
    // Preserve open details, text selection and keyboard focus while polling.
    while (list.children.length > tasks.length) list.lastElementChild.remove();
    tasks.forEach((task, index) => {
      if (!list.children[index]) list.append(taskCard(index));
      const node = list.children[index];
      const { name, badge, value, times, copy, brief, output } = node._fields;
      setText(name, task.title);
      setText(value, taskStatus(task.status));
      if (badge.dataset.state !== task.status) {
        badge.dataset.state = task.status;
        if (task.status === 'failed') node.open = true;
      }
      const parts = [];
      if (time(task.started_at)) parts.push('Старт ' + time(task.started_at));
      if (time(task.finished_at)) parts.push('Завершение ' + time(task.finished_at));
      else if (time(task.updated_at)) parts.push('Событие ' + time(task.updated_at));
      setText(times, parts.join(' · ') || taskStatus(task.status));
      copy.hidden = !task.output;
      brief.hidden = !task.brief;
      setText(brief, task.brief ? 'Поручение: ' + task.brief : '');
      const empty = task.status === 'queued' ? 'Агент ещё не начал работу.' :
        task.status === 'stopping' ? 'Ждём подтверждения остановки.' :
        terminal.has(task.status) ? 'Ответ не получен.' :
        state.run.provider === 'demo' ? 'Демо готовит тестовый ответ.' :
        'Ответ появится после завершения вызова CLI. Промежуточные действия не передаются.';
      displayOutput(output, task.output, empty);
    });
  }
  function disconnected(error) {
    const stale = [403, 404].includes(error.status);
    state.failures++;
    html.dataset.offline = 'true';
    $('reconnect').hidden = false; $('reconnect').disabled = false;
    $('progress').hidden = true;
    $('cancel').hidden = stale;
    $('edit').hidden = !stale; $('reset').hidden = !stale;
    const heading = stale ? 'Статус недоступен' : 'Восстанавливаю связь';
    setText($('heading'), heading);
    setTitle(heading + ' · Orbit Desk');
    message('notice', (state.stopUnclear || state.run.status === 'stopping' ? 'Остановка не подтверждена. ' : '') +
      error.message + (stale ? ' Проверьте сессию Orbit Desk.' : ' Показаны последние известные данные.'));
    signal('offline');
    tick();
    if (!stale) schedulePoll(Math.min(15000, 1500 * 2 ** Math.min(4, state.failures - 1)));
  }
  function schedulePoll(delay = 660) {
    clearTimeout(state.polling);
    if (!active() || state.closing || state.stopping) return;
    const version = state.version;
    const id = state.run.id;
    state.polling = window.setTimeout(async () => {
      if (version !== state.version) return;
      $('reconnect').disabled = true;
      try {
        const run = await api('runs/' + encodeURIComponent(id));
        if (state.version !== version) return;
        if (run.id !== id) throw new Error('Сервер вернул другой запуск.');
        displayRun(run);
      } catch (error) {
        if (state.version !== version) return;
        disconnected(error);
      }
    }, delay);
  }
  function reconnect() {
    if (!active() || state.closing || state.stopping || $('reconnect').disabled) return;
    $('reconnect').disabled = true;
    ++state.version;
    schedulePoll(0);
  }
  function paintStopButton() {
    const pending = state.stopping || state.run?.status === 'stopping';
    $('cancel').disabled = pending;
    setText($('cancel').querySelector('span'), pending ? 'Останавливаю…' : 'Остановить');
  }
  function displayRun(run, first = false) {
    const done = terminal.has(run.status);
    const previous = state.run;
    const recovered = state.failures > 0;
    state.lastSeen = Date.now();
    state.failures = 0;
    delete html.dataset.offline;
    $('reconnect').hidden = true;
    if (first) {
      state.version++;
      clearTimeout(state.polling);
      clearInterval(state.elapsedTimer);
      state.stopping = false; state.stopUnclear = false;
      document.querySelector('#monitor .original').open = false;
      $('tasks').replaceChildren();
      $('compose').hidden = true; $('monitor').hidden = false;
      $('recent').hidden = true;
      setText($('reset').querySelector('span'), state.draft ? 'К черновику' : 'Новая задача');
      html.dataset.view = 'run';
      if (!done) state.elapsedTimer = window.setInterval(tick, 1000);
    }
    if (done) clearInterval(state.elapsedTimer);
    state.run = run;
    if (!state.latest || Number(run.id) >= Number(state.latest.id)) state.latest = run;
    $('recent').hidden = !done;
    if (first || recovered || state.stopUnclear) {
      if (done || run.status === 'stopping') state.stopUnclear = false;
      message('notice', state.stopUnclear ? 'Остановка не подтверждена. Запуск ещё активен. Попробуйте остановить снова.' : '');
    }
    const tasks = run.tasks;
    const finished = tasks.filter(task => task.status === 'completed').length;
    const workers = tasks.filter(task => task.status === 'running').length;
    const completeFraction = tasks.length ? finished / tasks.length : 0;
    const stage = !done && run.status === 'running' && run.phase === 'synthesis' ? 'synthesis' : run.status;
    const isDemo = run.provider === 'demo';
    const heading = stage === 'completed' && isDemo ? 'Демо завершено' :
      labels[stage] || 'Выполнение задачи';
    html.dataset.final = String(done);
    setText($('heading'), heading);
    setTitle(heading + ' · Orbit Desk', !first && done && previous?.id === run.id && !terminal.has(previous.status));
    if (first || recovered || previous?.phase !== run.phase || previous?.status !== run.status) {
      setText($('status'), heading);
    }
    if (first && !document.hidden && document.hasFocus()) $('heading').focus({ preventScroll: true });
    message('warning', run.warning);
    setText($('runContext'), isDemo ? 'Демо · без запросов к ИИ' :
      providerName(run.provider) + ' · ' + modelName(run.model) + ' · только чтение');
    setText($('runPrompt'), run.prompt);
    setText($('fullPrompt'), run.prompt);
    message('runProject', !isDemo && run.workspace ? 'Папка: ' + run.workspace : '');
    setText($('lastEvent'), lastEvent(run));
    $('cancel').hidden = done;
    paintStopButton();
    $('edit').hidden = !done;
    $('reset').hidden = !done;
    $('result').hidden = !run.summary;
    setText($('resultTitle'), run.status === 'failed' ? 'Что произошло' :
      run.status === 'cancelled' ? 'Остановка' : isDemo ? 'Отчёт о демо' : 'Результат');
    if (run.summary) displayOutput($('summary'), run.summary);
    $('runProgress').hidden = done && !tasks.length;
    $('progress').hidden = done || stage === 'stopping';
    setText($('progressLabel'), tasks.length ? 'Команда' : stage === 'stopping' ? 'Остановка' : 'Подготовка плана');
    setText($('progressValue'), tasks.length ? 'Готово: ' + finished + ' из ' + tasks.length : '');
    if (!tasks.length || stage === 'synthesis') $('progress').removeAttribute('value');
    else $('progress').value = completeFraction;
    paintTasks(tasks); tick();
    if (first || recovered || previous?.phase !== run.phase || previous?.status !== run.status ||
        previous?.tasks?.filter(task => task.status === 'completed').length !== finished ||
        previous?.tasks?.filter(task => task.status === 'running').length !== workers) {
      signal(stage === 'synthesis' ? 'summarizing' : run.status, workers, completeFraction, tasks.length, finished);
    }
    clearTimeout(state.polling);
    if (!done) schedulePoll(isDemo ? 350 : 1100);
  }
  async function composeAgain(edit, replaceDraft = false) {
    const run = state.run;
    if (!run || state.busy || state.closing) return;
    if (edit && !replaceDraft && state.draft && state.draft !== run.prompt) {
      const replace = button('Заменить', 'primary', () => {
        closeDialog(); composeAgain(true, true);
      });
      showDialog('Заменить черновик?', hint('В редакторе уже есть текст. Открыть вместо него запрос из журнала?'),
        row(button('Назад', 'outline', closeDialog), replace));
      return;
    }
    if (edit && run.provider !== 'demo') {
      // A report may come from a different folder. Restore its exact profile
      // before selecting its provider and do not replay paid requests.
      state.busy = true; updateComposer();
      $('edit').disabled = true; $('reset').disabled = true;
      try {
        const selected = await api('project', { workspace: run.workspace });
        if (state.closing || state.run !== run) return;
        if (selected.workspace !== run.workspace) throw new Error('Путь к проекту изменился.');
        applyProject(selected, false);
      } catch (error) {
        if (!state.closing) message('notice', 'Не удалось открыть прежний проект. ' + error.message);
        return;
      } finally {
        state.busy = false; updateComposer();
        $('edit').disabled = false; $('reset').disabled = false;
      }
    }
    state.version++;
    clearTimeout(state.polling);
    clearInterval(state.elapsedTimer);
    const restored = !edit && !!state.draft;
    let unavailable = false;
    if (edit && run) {
      const connected = state.providers.find(p => p.id === run.provider && p.available);
      if (connected) {
        state.provider = connected;
        state.model = run.model || 'default';
      } else {
        unavailable = true;
        state.provider = state.providers.find(p => p.id === 'demo' && p.available) || null;
        state.model = 'default';
      }
      if (run.provider !== 'demo') state.workspace = run.workspace || '';
      if (Number.isInteger(run.max_agents)) state.limit = Math.min(state.max, Math.max(1, run.max_agents));
      $('prompt').value = run.prompt;
    } else {
      $('prompt').value = state.draft || '';
    }
    if (state.failures && active()) state.latest = null;
    state.failures = 0; state.stopping = false; state.stopUnclear = false; state.draft = null;
    state.run = null;
    $('compose').hidden = false;
    $('monitor').hidden = true;
    html.dataset.view = 'compose';
    delete html.dataset.final;
    delete html.dataset.offline;
    message('warning', unavailable ? 'Предыдущий CLI недоступен. Выберите подключение перед запуском.' : '');
    message('notice');
    if (restored) feedback('Черновик восстановлен');
    setText($('heading'), 'Что поручим агентам?');
    setTitle('Orbit Desk · Команда агентов');
    updateComposer();
    signal('idle');
    window.scrollTo(0, 0);
    $('prompt').focus({ preventScroll: true });
  }
  async function cancelRun() {
    if (!active() || $('cancel').disabled || state.closing) return;
    state.stopping = true; state.stopUnclear = false;
    paintStopButton();
    $('reconnect').disabled = true;
    setText($('status'), 'Запрашиваю остановку');
    const version = ++state.version;
    const id = state.run.id;
    clearTimeout(state.polling);
    try {
      const run = await api('runs/' + encodeURIComponent(id) + '/cancel', {});
      if (state.version !== version) return;
      if (run.id !== id) throw new Error('Сервер вернул другой запуск.');
      state.stopping = false;
      state.stopUnclear = !terminal.has(run.status) && run.status !== 'stopping';
      message('notice');
      displayRun(run);
    } catch (error) {
      if (state.version !== version) return;
      state.stopping = false; state.stopUnclear = true;
      paintStopButton(); disconnected(error);
    }
  }
  async function quit() {
    if (state.closing) return;
    state.closing = true;
    clearTimeout(state.polling);
    clearTimeout(state.retryBootstrap);
    if (state.stopping) { state.stopping = false; state.stopUnclear = true; }
    ++state.version;
    $('dismiss').disabled = true;
    $('quitNow').disabled = true;
    try {
      await api('quit', {});
      closeDialog(); signal('idle');
      clearInterval(state.elapsedTimer);
      snippets.clear();
      state.run = null; state.latest = null; state.draft = null;
      $('prompt').value = '';
      $('tasks').replaceChildren(); $('summary').replaceChildren();
      $('summary')._lastOutput = '';
      for (const id of ['runContext', 'runProject', 'runPrompt', 'fullPrompt', 'pathLabel']) setText($(id), '');
      message('warning'); message('notice');
      html.dataset.view = 'closed';
      $('monitor').hidden = true; $('compose').hidden = true; $('closed').hidden = false;
      setText($('heading'), 'Orbit Desk закрыт');
      setTitle('Orbit Desk · Завершено');
      html.dataset.motion = 'off';
      window.dispatchEvent(new CustomEvent('orbit:motion', { detail: { enabled: false } }));
    } catch (error) {
      state.closing = false;
      message('dialogError', error.message);
      $('quitNow').disabled = false;
      $('dismiss').disabled = false;
      paintStopButton();
      schedulePoll();
    }
  }
  function confirmQuit() {
    const stop = button('Завершить', 'outline danger', quit, 'exit');
    stop.id = 'quitNow';
    const text = active() ? 'Сервер запросит остановку агентов. Ответы и шаблоны будут удалены. Уже отправленные запросы отменить нельзя.' :
      'Локальный сервер остановится. Результаты и шаблоны этой сессии не сохраняются после выхода.';
    showDialog('Выйти из Orbit Desk?', el('p', '', text),
      row(button('Назад', 'outline', closeDialog), stop));
  }
  async function copyOutput(text, output) {
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      feedback('Результат скопирован');
    } catch {
      if (!output.isConnected || output._lastOutput !== text) return;
      const range = document.createRange();
      range.selectNodeContents(output);
      const selection = window.getSelection();
      selection.removeAllRanges(); selection.addRange(range);
      feedback('Текст выделен. Нажмите Ctrl + C.');
    }
  }
  function saveReport() {
    const run = state.run;
    if (!run) return;
    const content = [
      'Orbit Desk · ' + providerName(run.provider) + (run.provider === 'demo' ? '' : ' · ' + modelName(run.model)),
      taskStatus(run.status), 'Длительность: ' + (duration(run, Date.now()) || '—'), '', 'Запрос', run.prompt, '',
      run.warning, 'Результат', run.summary,
    ];
    for (const task of run.tasks) {
      content.push('', [task.title, taskStatus(task.status), duration(task, Date.now())].filter(Boolean).join(' · '),
        task.output || 'Нет ответа.');
    }
    const file = new Blob(['\uFEFF', content.join('\n').replace(/\r?\n/g, '\r\n')], {
      type: 'text/plain;charset=utf-8',
    });
    const link = el('a');
    link.download = 'Orbit-Desk-' + new Date().toISOString().slice(0, 19).replace(/:/g, '-') + '.txt';
    const url = URL.createObjectURL(file);
    link.href = url; link.click();
    window.setTimeout(() => URL.revokeObjectURL(url), 10000);
  }

  // A single, low-cost highlight travels over the glass. No tracking or storage.
  const composer = $('composer');
  let shineFrame = 0;
  composer.addEventListener('pointermove', event => {
    if (reduced.matches || !state.motionEnabled || event.pointerType !== 'mouse' || shineFrame) return;
    shineFrame = requestAnimationFrame(() => {
      shineFrame = 0;
      const rect = composer.getBoundingClientRect();
      composer.style.setProperty('--light-x', Math.round(event.clientX - rect.left) + 'px');
      composer.style.setProperty('--light-y', Math.round(event.clientY - rect.top) + 'px');
    });
  });
  composer.addEventListener('pointerleave', () => {
    cancelAnimationFrame(shineFrame); shineFrame = 0;
    composer.style.removeProperty('--light-x'); composer.style.removeProperty('--light-y');
  });
  composer.addEventListener('submit', submit);
  $('prompt').addEventListener('keydown', event => {
    if (event.key === 'Enter' && (event.ctrlKey || event.metaKey) && !event.isComposing && !event.repeat) {
      event.preventDefault();
      if (!$('start').disabled) $('composer').requestSubmit();
    }
  });
  for (const sample of document.querySelectorAll('[data-example]')) {
    sample.addEventListener('click', () => {
      const field = $('prompt');
      const insert = examples[sample.dataset.example];
      const text = field.value.trim();
      const lastExample = Object.values(examples).includes(text);
      const next = text && !lastExample ? text + '\n\n' + insert : insert;
      if (next.length > field.maxLength) { feedback('Сначала сократите запрос.'); return; }
      if (!state.uncertainStart) message('notice');
      field.value = next; field.focus(); field.setSelectionRange(next.length, next.length);
    });
  }
  $('provider').addEventListener('click', showConnections);
  $('connections').addEventListener('click', showConnections);
  $('model').addEventListener('click', showModels);
  $('agents').addEventListener('click', showAgents);
  $('workspace').addEventListener('click', () => showWorkspace());
  $('projectProfile').addEventListener('click', showProfile);
  $('skills').addEventListener('click', showSkills);
  $('templates').addEventListener('click', showTemplates);
  $('reconnect').addEventListener('click', reconnect);
  $('dismiss').addEventListener('click', closeDialog);
  $('dialog').addEventListener('click', event => {
    if (event.target === $('dialog') && !state.closing) closeDialog();
  });
  $('dialog').addEventListener('cancel', event => { if (state.closing) event.preventDefault(); });
  $('dialog').addEventListener('close', () => {
    // Closing a review releases its references to local paths and prompt.
    // A close event may be delivered after a different modal already opened.
    if (!$('dialog').open) {
      $('dialogContent').replaceChildren();
      window.dispatchEvent(new CustomEvent('orbit:modal', { detail: { open: false } }));
    }
  });
  $('cancel').addEventListener('click', cancelRun);
  $('reset').addEventListener('click', () => composeAgain(false));
  $('edit').addEventListener('click', () => composeAgain(true));
  $('recent').addEventListener('click', showHistory);
  $('copy').addEventListener('click', () => copyOutput(state.run?.summary, $('summary')));
  $('save').addEventListener('click', saveReport);
  $('exit').addEventListener('click', confirmQuit);
  $('toggleMotion').addEventListener('click', () => {
    state.motionEnabled = !state.motionEnabled;
    updateMotion();
  });
  reduced.addEventListener('change', updateMotion);
  updateMotion();
  loadProviders(true);
})();
