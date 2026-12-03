'use strict';

const $ = (sel, root = document) => root.querySelector(sel);
const $$ = (sel, root = document) => Array.from(root.querySelectorAll(sel));
const api = {
  async invoke(channel, payload) {
    try {
      const data = await window.__TAURI__.core.invoke('api', { channel, payload: payload ?? null });
      return { ok: true, data };
    } catch (error) {
      return { ok: false, error: String(error) };
    }
  },
  on(channel, callback) {
    let unlisten = () => {};
    window.__TAURI__.event.listen(channel, (event) => callback(event.payload)).then((fn) => {
      unlisten = fn;
    });
    return () => unlisten();
  },
  platform: 'win32'
};

const STATUS_TEXT = {
  stopped: 'Отключено',
  starting: 'Подключение…',
  running: 'Подключено',
  stopping: 'Отключение…'
};

const THEME_ACCENTS = {
  classic: 'violet',
  autumn: 'orange',
  winter: 'cyan',
  newyear: 'gold',
  halloween: 'violet',
  spring: 'pink',
  summer: 'cyan',
  valentine: 'pink'
};

const THEME_LABELS = {
  classic: 'Ночь',
  autumn: 'Осень',
  winter: 'Зима',
  newyear: 'Новый год',
  halloween: 'Хэллоуин',
  spring: 'Весна',
  summer: 'Лето',
  valentine: '14 февраля'
};

let state = null;
let traffic = { up: 0, down: 0 };
let pings = {};
let pingAllBusy = false;
let lastPingAt = 0;
let probeMs = null;
let currentView = 'home';
let coreBusy = false;
let logsOpen = false;
let confirmResolver = null;
let switching = false;
let subBusy = new Set();
let accentBefore = 'violet';

const FX = {
  canvas: null,
  ctx: null,
  theme: 'classic',
  enabled: false,
  key: '',
  raf: 0,
  parts: [],
  w: 0,
  h: 0,
  dpr: 1,
  last: 0
};

// ---------------------------------------------------------------------------
// IPC helpers
// ---------------------------------------------------------------------------

async function call(channel, payload) {
  const res = await api.invoke(channel, payload);
  if (!res || res.ok !== true) throw new Error((res && res.error) || 'Неизвестная ошибка');
  return res.data;
}

// ---------------------------------------------------------------------------
// DOM helpers
// ---------------------------------------------------------------------------

function el(tag, cls, text) {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (text !== undefined) node.textContent = text;
  return node;
}

function iconEl(name, cls = 'icon') {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('class', cls);
  const use = document.createElementNS('http://www.w3.org/2000/svg', 'use');
  use.setAttribute('href', `#i-${name}`);
  svg.appendChild(use);
  return svg;
}

function initialsFor(name) {
  const base = String(name || '')
    .split(/[·•|—–]/)[0]
    .replace(/[^\p{L}\p{N} ]/gu, ' ')
    .trim();
  const words = base.split(/\s+/).filter(Boolean);
  if (!words.length) return 'AP';
  if (words[0].length >= 2) return words[0].slice(0, 2).toUpperCase();
  if (words.length > 1) return (words[0][0] + words[1][0]).toUpperCase();
  return words[0][0].toUpperCase();
}

function gradientFor(name) {
  let h = 0;
  for (const ch of String(name || 'APFK')) h = (h * 31 + ch.codePointAt(0)) % 360;
  return `linear-gradient(135deg, hsl(${h} 68% 52%), hsl(${(h + 46) % 360} 76% 56%))`;
}

function makeAvatar(name, cls = 'avatar') {
  const node = el('div', cls, initialsFor(name));
  if (name) node.style.background = gradientFor(name);
  return node;
}

function paintAvatar(node, name) {
  node.textContent = initialsFor(name);
  node.style.background = name ? gradientFor(name) : '';
}

function plural(n, one, few, many) {
  const n10 = n % 10;
  const n100 = n % 100;
  if (n10 === 1 && n100 !== 11) return one;
  if (n10 >= 2 && n10 <= 4 && (n100 < 10 || n100 >= 20)) return few;
  return many;
}

function fmtBytes(n) {
  const v = Number(n) || 0;
  if (v < 1024) return `${Math.round(v)} Б`;
  const units = ['КБ', 'МБ', 'ГБ', 'ТБ'];
  let value = v / 1024;
  let i = 0;
  while (value >= 1024 && i < units.length - 1) {
    value /= 1024;
    i++;
  }
  return `${value >= 100 ? Math.round(value) : value.toFixed(1)} ${units[i]}`;
}

function fmtDuration(ms) {
  const total = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  return [h, m, s].map((x) => String(x).padStart(2, '0')).join(':');
}

function fmtDate(ts) {
  try {
    return new Date(ts).toLocaleString('ru-RU', {
      day: '2-digit',
      month: '2-digit',
      year: 'numeric',
      hour: '2-digit',
      minute: '2-digit'
    });
  } catch {
    return '—';
  }
}

function fmtTime(ts) {
  try {
    return new Date(ts).toLocaleTimeString('ru-RU', { hour: '2-digit', minute: '2-digit', second: '2-digit' });
  } catch {
    return '';
  }
}

// ---------------------------------------------------------------------------
// Toasts / modals
// ---------------------------------------------------------------------------

function toast(text, kind = 'info') {
  const box = $('#toasts');
  const node = el('div', `toast ${kind}`);
  const iconName = kind === 'ok' ? 'check' : kind === 'err' ? 'alert' : 'globe';
  node.append(iconEl(iconName), el('div', 'toast-text', text));
  box.appendChild(node);
  setTimeout(() => {
    node.classList.add('hide');
    setTimeout(() => node.remove(), 220);
  }, 3800);
  while (box.children.length > 4) box.firstElementChild.remove();
}

function openModal(id) {
  const layer = document.getElementById(id);
  if (!layer) return;
  layer.classList.remove('hidden');
  if (id === 'modalProfile') {
    setTimeout(() => {
      const active = $('.tab.active');
      if (active && active.dataset.ptab === 'link') $('#linkInput').focus();
    }, 60);
  }
  if (id === 'modalSub') setTimeout(() => $('#subUrl').focus(), 60);
}

function closeModal(id) {
  const layer = document.getElementById(id);
  if (!layer) return;
  layer.classList.add('hidden');
  if (id === 'modalLogs') logsOpen = false;
}

function askConfirm(title, text, okLabel = 'Удалить') {
  $('#confirmTitle').textContent = title;
  $('#confirmText').textContent = text;
  $('#confirmOk').textContent = okLabel;
  openModal('modalConfirm');
  return new Promise((resolve) => {
    confirmResolver = resolve;
  });
}

function settleConfirm(value) {
  const resolver = confirmResolver;
  confirmResolver = null;
  closeModal('modalConfirm');
  if (resolver) resolver(value);
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

function renderAll() {
  if (!state) return;
  renderStatus();
  renderHome();
  renderProfiles();
  renderSubs();
  renderSettings();
  renderTraffic();
  tick();
}

function activeProfile() {
  return state ? state.profiles.find((p) => p.id === state.activeId) || null : null;
}

function renderStatus() {
  const status = state.status;
  const text = STATUS_TEXT[status] || '—';
  $('#statusText').textContent = text;
  $('#titlebarStatus').textContent = text;
  $('#statusPill').className = `status-pill ${status === 'running' ? 'on' : status === 'starting' || status === 'stopping' ? 'busy' : ''}`;
  $('#titlebarStatus').className = `titlebar-status ${status === 'running' ? 'on' : status === 'starting' || status === 'stopping' ? 'busy' : ''}`;
  const card = $('.connect-card');
  card.classList.toggle('connected', status === 'running');
  card.classList.toggle('starting', status === 'starting' || status === 'stopping');
  $('#powerBtn').disabled = status === 'starting' || status === 'stopping';
  $('#powerBtn').title =
    status === 'running' ? 'Отключиться' : status === 'starting' ? 'Подключение…' : 'Подключиться';

  const core = state.core || { present: false };
  const pill = $('#railCore');
  pill.classList.toggle('ok', !!core.present);
  pill.classList.toggle('missing', !core.present);
  $('#railVersion').textContent = `v${state.version || '1.0.0'}`;
}

function renderHome() {
  const profile = activeProfile();
  paintAvatar($('#heroAvatar'), profile ? profile.name : '');
  $('#heroName').textContent = profile ? profile.name : 'Сервер не выбран';
  $('#heroMeta').textContent = profile
    ? `${String(profile.protocol).toUpperCase()} · ${profile.host}:${profile.port}`
    : 'Добавьте сервер или импортируйте подписку';
  $('#heroAddBtn').classList.toggle('hidden', !!profile);
  $('#heroAddBtn').tabIndex = profile ? -1 : 0;

  const ping = probeMs != null ? probeMs : profile ? pings[profile.id] : null;
  const pingNode = $('#sessionPing');
  if (typeof ping === 'number') {
    pingNode.textContent = `${ping} мс`;
    pingNode.className = ping < 300 ? 'good' : ping > 800 ? 'bad' : '';
  } else if (ping === 'pending') {
    pingNode.textContent = '…';
    pingNode.className = '';
  } else {
    pingNode.textContent = '—';
    pingNode.className = '';
  }

  const core = state.core || { present: false, path: '' };
  const coreNode = $('#sessionCore');
  coreNode.textContent = core.present ? 'xray.exe готов' : 'не найдено';
  coreNode.className = core.present ? 'good' : 'bad';

  $('#sessionProxy').textContent = `127.0.0.1:${state.settings.socksPort}`;
  $('#sessionMode').textContent =
    state.status === 'running' ? (state.proxyOn ? 'Системный прокси' : 'Локальный прокси') : '—';

  const box = $('#recentList');
  box.replaceChildren();
  if (!state.profiles.length) {
    box.appendChild(el('div', 'recent-empty', 'Список пуст. Добавьте первый сервер во вкладке «Серверы».'));
    return;
  }
  const list = [...state.profiles]
    .sort((a, b) => (a.id === state.activeId ? -1 : b.id === state.activeId ? 1 : 0))
    .slice(0, 6);
  for (const p of list) {
    const btn = el('button', `recent-item ${p.id === state.activeId ? 'active' : ''}`);
    btn.type = 'button';
    btn.appendChild(makeAvatar(p.name));
    const main = el('div', '');
    main.appendChild(el('div', 'r-name', p.name));
    main.appendChild(el('div', 'r-meta', `${p.host}:${p.port}`));
    btn.appendChild(main);
    const pingValue = pings[p.id];
    const badge = el('span', 'r-ping', typeof pingValue === 'number' ? `${pingValue} мс` : pingValue === 'pending' ? '…' : '—');
    btn.appendChild(badge);
    btn.addEventListener('click', () => selectServer(p.id));
    box.appendChild(btn);
  }
}

function renderProfiles() {
  if (!state) return;
  const n = state.profiles.length;
  $('#profilesSubtitle').textContent = `${n} ${plural(n, 'профиль', 'профиля', 'профилей')}`;
  const active = activeProfile();
  $('#activeHint').textContent = active ? `Активный: ${active.name}` : 'Активный сервер: —';

  const box = $('#profilesList');
  box.replaceChildren();
  const query = $('#profileSearch').value.trim().toLowerCase();
  const list = state.profiles.filter(
    (p) => !query || p.name.toLowerCase().includes(query) || p.host.toLowerCase().includes(query)
  );

  if (!n) {
    box.appendChild(
      emptyState('server', 'Серверов пока нет', 'Добавьте ссылку VLESS, VMess, Trojan или Shadowsocks либо импортируйте подписку.', 'Добавить сервер', () => openModal('modalProfile'))
    );
    return;
  }
  if (!list.length) {
    box.appendChild(emptyState('search', 'Ничего не найдено', 'Попробуйте изменить запрос или добавьте новый сервер.'));
    return;
  }

  for (const p of list) {
    box.appendChild(profileRow(p, active && active.id === p.id));
  }
}

function profileRow(p, isActive) {
  const row = el('div', `profile-row ${isActive ? 'active' : ''}`);
  row.tabIndex = 0;
  row.appendChild(makeAvatar(p.name));

  const main = el('div', 'p-main');
  const name = el('div', 'p-name');
  name.appendChild(el('span', '', p.name));
  if (isActive) name.appendChild(el('span', 'active-mark', 'активен'));
  main.appendChild(name);

  const meta = el('div', 'p-meta');
  meta.appendChild(el('span', `p-proto ${p.protocol}`, p.protocol));
  meta.appendChild(el('span', 'dot'));
  meta.appendChild(el('span', '', `${p.host}:${p.port}`));
  main.appendChild(meta);
  row.appendChild(main);

  const pingValue = pings[p.id];
  let pingText = '—';
  let pingCls = 'ping-pill';
  if (pingValue === 'pending') {
    pingText = '…';
    pingCls += ' pending';
  } else if (typeof pingValue === 'number') {
    pingText = `${pingValue} мс`;
    if (pingValue < 300) pingCls += ' good';
    else if (pingValue > 800) pingCls += ' bad';
  }
  row.appendChild(el('span', pingCls, pingText));

  const actions = el('div', 'p-actions');
  const pingBtn = el('button', 'btn-icon');
  pingBtn.type = 'button';
  pingBtn.title = 'Проверить пинг';
  pingBtn.appendChild(iconEl('signal'));
  pingBtn.addEventListener('click', (e) => {
    e.stopPropagation();
    pingOne(p);
  });
  const delBtn = el('button', 'btn-icon');
  delBtn.type = 'button';
  delBtn.title = 'Удалить';
  delBtn.appendChild(iconEl('trash'));
  delBtn.addEventListener('click', (e) => {
    e.stopPropagation();
    deleteProfile(p);
  });
  actions.append(pingBtn, delBtn);
  row.appendChild(actions);

  row.addEventListener('click', () => selectServer(p.id));
  row.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      selectServer(p.id);
    }
  });
  return row;
}

function emptyState(icon, title, text, btnLabel, onClick) {
  const wrap = el('div', 'empty');
  wrap.appendChild(iconEl(icon));
  wrap.appendChild(el('b', '', title));
  wrap.appendChild(el('span', '', text));
  if (btnLabel) {
    const btn = el('button', 'btn primary');
    btn.type = 'button';
    btn.append(iconEl('plus'), document.createTextNode(btnLabel));
    btn.addEventListener('click', onClick);
    wrap.appendChild(btn);
  }
  return wrap;
}

function renderSubs() {
  if (!state) return;
  const n = state.subscriptions.length;
  $('#subsSubtitle').textContent = `${n} ${plural(n, 'подписка', 'подписки', 'подписок')}`;
  const box = $('#subsList');
  box.replaceChildren();
  if (!n) {
    box.appendChild(
      emptyState('layers', 'Подписок нет', 'Укажите ссылку на подписку — APFK загрузит серверы и сохранит их для обновления.', 'Добавить подписку', () => openModal('modalSub'))
    );
    return;
  }
  for (const s of state.subscriptions) {
    const card = el('div', 'sub-card');
    const head = el('div', 'sub-head');
    head.appendChild(el('div', 'sub-name', s.name));
    const count = el('span', 'ping-pill good', `${s.count || 0}`);
    count.title = `${s.count || 0} ${plural(s.count || 0, 'сервер', 'сервера', 'серверов')} в подписке`;
    head.appendChild(count);
    card.appendChild(head);
    card.appendChild(el('div', 'sub-url', s.url));
    const meta = el('div', 'sub-meta');
    meta.appendChild(el('span', '', `Обновлено: ${fmtDate(s.updatedAt)}`));
    card.appendChild(meta);

    const actions = el('div', 'sub-actions');
    const refresh = el('button', 'btn ghost small');
    refresh.type = 'button';
    if (subBusy.has(s.id)) {
      refresh.disabled = true;
      refresh.textContent = 'Обновление…';
    } else {
      refresh.append(iconEl('refresh'), document.createTextNode('Обновить'));
    }
    refresh.addEventListener('click', () => refreshSub(s));
    const del = el('button', 'btn ghost small');
    del.type = 'button';
    del.append(iconEl('trash'), document.createTextNode('Удалить'));
    del.addEventListener('click', () => deleteSub(s));
    actions.append(refresh, del);
    card.appendChild(actions);
    box.appendChild(card);
  }
}

function renderSettings() {
  if (!state) return;
  const s = state.settings;
  $$('[data-setting]').forEach((input) => {
    input.checked = !!s[input.dataset.setting];
  });
  if (document.activeElement !== $('#socksPort')) $('#socksPort').value = s.socksPort;
  if (document.activeElement !== $('#httpPort')) $('#httpPort').value = s.httpPort;

  const core = state.core || { present: false, path: '' };
  const dot = $('#coreDot');
  dot.className = `core-dot ${core.present ? 'ok' : 'bad'}`;
  $('#coreState').textContent = core.present ? 'Ядро найдено' : 'Ядро не найдено';
  $('#corePath').textContent = core.path || 'Скачайте ядро или укажите путь к xray.exe';
  $('#corePath').title = core.path || '';
  $('#downloadCoreBtn').disabled = coreBusy;
  $('#appVersion').textContent = state.version || '1.0.0';

  $$('.accent-btn').forEach((b) => b.classList.toggle('active', b.dataset.accent === (s.accent || 'violet')));
  const theme = s.theme || 'classic';
  $('#themeCurrent').textContent = THEME_LABELS[theme] || 'Ночь';
  $$('.theme-btn').forEach((b) => b.classList.toggle('active', b.dataset.theme === theme));
}

function renderTraffic() {
  $('#trafficUp').textContent = fmtBytes(state && state.status === 'running' ? traffic.up : 0);
  $('#trafficDown').textContent = fmtBytes(state && state.status === 'running' ? traffic.down : 0);
}

function tick() {
  if (!state) return;
  const started = state.status === 'running' && state.since ? state.since : null;
  $('#timer').textContent = started ? fmtDuration(Date.now() - started) : '00:00:00';
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

async function toggleConnection() {
  if (!state || switching) return;
  if (state.status === 'running') {
    try {
      await call('xray:stop');
      toast('Соединение закрыто', 'info');
    } catch (err) {
      toast(err.message, 'err');
    }
    return;
  }
  if (state.status === 'starting' || state.status === 'stopping') return;

  if (!state.profiles.length || !state.activeId) {
    toast('Сначала добавьте и выберите сервер', 'err');
    switchView('profiles');
    openModal('modalProfile');
    return;
  }
  if (!state.core.present) {
    toast('Ядро Xray не найдено — скачайте его в настройках', 'err');
    switchView('settings');
    return;
  }

  try {
    await call('xray:start');
    probeMs = null;
    toast(`Подключено · ${activeProfile() ? activeProfile().name : ''}`, 'ok');
  } catch (err) {
    toast(err.message, 'err');
  }
}

async function selectServer(id) {
  if (!state || switching) return;
  if (state.activeId === id) return;
  const target = state.profiles.find((p) => p.id === id);
  if (!target) return;
  const wasRunning = state.status === 'running';
  switching = true;
  try {
    if (wasRunning) await call('xray:stop');
    await call('profile:set-active', { id });
    probeMs = null;
    if (wasRunning) {
      await call('xray:start');
      toast(`Переключено · ${target.name}`, 'ok');
    }
  } catch (err) {
    toast(err.message, 'err');
  } finally {
    switching = false;
  }
}

async function pingOne(profile) {
  pings[profile.id] = 'pending';
  renderProfiles();
  renderHome();
  try {
    const ms = await call('profile:ping', { id: profile.id });
    pings[profile.id] = ms == null ? null : ms;
  } catch {
    pings[profile.id] = null;
  }
  renderProfiles();
  renderHome();
}

async function pingAll(silent = false) {
  if (!state || !state.profiles.length || pingAllBusy) return;
  pingAllBusy = true;
  lastPingAt = Date.now();
  for (const p of state.profiles) pings[p.id] = 'pending';
  renderProfiles();
  renderHome();
  try {
    const result = await call('profiles:ping-all');
    pings = { ...pings, ...result };
    if (!silent) toast('Пинг обновлён', 'ok');
  } catch (err) {
    if (!silent) toast(err.message, 'err');
  } finally {
    pingAllBusy = false;
    renderProfiles();
    renderHome();
  }
}

function maybePingAll() {
  if (!state || state.profiles.length > 40) return;
  if (Date.now() - lastPingAt > 20000) pingAll(true);
}

async function deleteProfile(profile) {
  const ok = await askConfirm(
    'Удалить сервер?',
    `«${profile.name}» будет удалён из списка. Это действие нельзя отменить.`,
    'Удалить'
  );
  if (!ok) return;
  try {
    if (state.status === 'running' && state.activeId === profile.id) {
      await call('xray:stop');
    }
    await call('profile:delete', { id: profile.id });
    delete pings[profile.id];
    toast('Сервер удалён', 'info');
  } catch (err) {
    toast(err.message, 'err');
  }
}

async function probeLatency() {
  if (!state || state.status !== 'running') {
    toast('Сначала подключитесь к серверу', 'err');
    return;
  }
  const btn = $('#probeBtn');
  btn.disabled = true;
  try {
    const ms = await call('xray:probe');
    probeMs = typeof ms === 'number' ? ms : null;
    renderHome();
    if (probeMs != null) toast(`Задержка через прокси: ${probeMs} мс`, 'ok');
    else toast('Прокси не ответил на проверку', 'err');
  } catch (err) {
    toast(err.message, 'err');
  } finally {
    btn.disabled = false;
  }
}

// ---------------------------------------------------------------------------
// Profile / subscription dialogs
// ---------------------------------------------------------------------------

async function submitProfile() {
  const tab = $('.tab.active');
  const mode = tab ? tab.dataset.ptab : 'link';
  const btn = $('#profileSubmit');
  btn.disabled = true;
  try {
    if (mode === 'link') {
      const link = $('#linkInput').value.trim();
      const name = $('#linkName').value.trim();
      if (!link) throw new Error('Вставьте ссылку на сервер');
      const profile = await call('profile:add', { link, name });
      if (state.status !== 'running') {
        await call('profile:set-active', { id: profile.id });
      }
      toast(`Сервер добавлен · ${profile.name}`, 'ok');
      $('#linkInput').value = '';
      $('#linkName').value = '';
      $('#linkHint').textContent = '';
      closeModal('modalProfile');
      switchView('profiles');
      setTimeout(() => maybePingAll(), 300);
    } else {
      const text = $('#bulkInput').value.trim();
      if (!text) throw new Error('Вставьте хотя бы одну ссылку');
      const res = await call('profile:add-batch', { text });
      toast(`Добавлено ${res.added} из ${res.total}`, res.added ? 'ok' : 'err');
      $('#bulkInput').value = '';
      closeModal('modalProfile');
      switchView('profiles');
      if (res.added) setTimeout(() => maybePingAll(), 300);
    }
  } catch (err) {
    toast(err.message, 'err');
  } finally {
    btn.disabled = false;
  }
}

async function submitSub() {
  const url = $('#subUrl').value.trim();
  const name = $('#subName').value.trim();
  const btn = $('#subSubmit');
  if (!url) {
    toast('Укажите ссылку на подписку', 'err');
    return;
  }
  btn.disabled = true;
  btn.textContent = 'Загрузка…';
  try {
    const res = await call('sub:add', { url, name });
    toast(`Подписка загружена: ${res.added} ${plural(res.added, 'сервер', 'сервера', 'серверов')}`, 'ok');
    $('#subUrl').value = '';
    $('#subName').value = '';
    closeModal('modalSub');
    switchView('subs');
    setTimeout(() => maybePingAll(), 400);
  } catch (err) {
    toast(err.message, 'err');
  } finally {
    btn.disabled = false;
    btn.textContent = 'Загрузить';
  }
}

async function refreshSub(sub) {
  if (subBusy.has(sub.id)) return;
  subBusy.add(sub.id);
  renderSubs();
  const wasRunning = state.status === 'running';
  try {
    if (wasRunning) await call('xray:stop');
    const res = await call('sub:refresh', { id: sub.id });
    toast(
      `«${sub.name}» обновлена: ${res.added} ${plural(res.added, 'сервер', 'сервера', 'серверов')}` +
        (wasRunning ? '. Подключитесь заново' : ''),
      'ok'
    );
  } catch (err) {
    toast(err.message, 'err');
  } finally {
    subBusy.delete(sub.id);
    renderSubs();
    renderProfiles();
    renderHome();
  }
}

async function deleteSub(sub) {
  const ok = await askConfirm(
    'Удалить подписку?',
    `«${sub.name}» и все её серверы (${sub.count || 0}) будут удалены.`,
    'Удалить'
  );
  if (!ok) return;
  try {
    const active = activeProfile();
    if (state.status === 'running' && active && active.subId === sub.id) {
      await call('xray:stop');
    }
    await call('sub:delete', { id: sub.id });
    toast('Подписка удалена', 'info');
  } catch (err) {
    toast(err.message, 'err');
  }
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

async function saveSetting(key, value) {
  try {
    await call('settings:save', { [key]: value });
  } catch (err) {
    toast(err.message, 'err');
    renderSettings();
  }
}

async function savePorts() {
  const socksPort = Number($('#socksPort').value);
  const httpPort = Number($('#httpPort').value);
  try {
    await call('settings:save', { socksPort, httpPort });
    toast('Порты сохранены. Переподключитесь для применения.', 'ok');
  } catch (err) {
    toast(err.message, 'err');
    renderSettings();
  }
}

function applyAccent(name) {
  document.body.dataset.accent = name;
  $$('.accent-btn').forEach((b) => b.classList.toggle('active', b.dataset.accent === name));
}

function applyTheme(name) {
  const theme = THEME_ACCENTS[name] ? name : 'classic';
  document.body.dataset.theme = theme;
  $$('.theme-btn').forEach((b) => b.classList.toggle('active', b.dataset.theme === theme));
  const label = $('#themeCurrent');
  if (label) label.textContent = THEME_LABELS[theme] || 'Ночь';
}

function syncAppearance() {
  if (!state) return;
  const settings = state.settings;
  applyTheme(settings.theme || 'classic');
  applyAccent(settings.accent || 'violet');
  setFx(settings.theme || 'classic', settings.themeFx !== false);
}

// ---------------------------------------------------------------------------
// Background effects (canvas particles)
// ---------------------------------------------------------------------------

function fxRand(a, b) {
  return a + Math.random() * (b - a);
}

function fxPick(list) {
  return list[Math.floor(Math.random() * list.length)];
}

function initFxCanvas() {
  FX.canvas = document.getElementById('fx');
  if (!FX.canvas) return;
  FX.ctx = FX.canvas.getContext('2d');
  let resizeTimer = 0;
  window.addEventListener('resize', () => {
    clearTimeout(resizeTimer);
    resizeTimer = setTimeout(() => {
      if (FX.enabled) restartFx();
    }, 160);
  });
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) stopFxLoop();
    else if (FX.enabled) startFxLoop();
  });
}

function resizeFx() {
  FX.dpr = Math.min(window.devicePixelRatio || 1, 2);
  FX.w = window.innerWidth;
  FX.h = window.innerHeight;
  FX.canvas.width = Math.max(1, Math.round(FX.w * FX.dpr));
  FX.canvas.height = Math.max(1, Math.round(FX.h * FX.dpr));
  FX.canvas.style.width = `${FX.w}px`;
  FX.canvas.style.height = `${FX.h}px`;
  FX.ctx.setTransform(FX.dpr, 0, 0, FX.dpr, 0, 0);
}

function setFx(theme, enabled) {
  const active = !!enabled && theme !== 'classic';
  const key = `${theme}|${active ? 1 : 0}`;
  if (FX.key === key) return;
  FX.key = key;
  FX.theme = theme;
  FX.enabled = active;
  stopFxLoop();
  if (!FX.ctx) return;
  FX.ctx.clearRect(0, 0, FX.w || FX.canvas.width, FX.h || FX.canvas.height);
  if (!active) return;
  restartFx();
}

function restartFx() {
  resizeFx();
  seedFx();
  startFxLoop();
}

function stopFxLoop() {
  if (FX.raf) cancelAnimationFrame(FX.raf);
  FX.raf = 0;
  FX.last = 0;
}

function startFxLoop() {
  if (!FX.enabled || FX.raf || document.hidden) return;
  FX.last = 0;
  FX.raf = requestAnimationFrame(stepFx);
}

function makeFxParticle(mode, initial) {
  const W = FX.w || window.innerWidth;
  const H = FX.h || window.innerHeight;
  const x = Math.random() * W;
  const y = initial ? Math.random() * H : -12;

  if (mode === 'winter' || mode === 'newyear') {
    return {
      mode,
      kind: 'snow',
      x,
      y: initial ? y : -12,
      r: fxRand(0.8, 2.4),
      vy: fxRand(16, 42),
      sway: fxRand(6, 20),
      phase: fxRand(0, Math.PI * 2),
      a: fxRand(0.18, 0.55),
      color:
        mode === 'newyear'
          ? Math.random() < 0.22
            ? '#fde68a'
            : '#e0f2fe'
          : Math.random() < 0.3
            ? '#bae6fd'
            : '#f8fafc'
    };
  }

  if (mode === 'autumn') {
    return {
      mode,
      kind: 'leaf',
      x,
      y,
      size: fxRand(3, 7),
      vy: fxRand(18, 38),
      sway: fxRand(12, 34),
      phase: fxRand(0, Math.PI * 2),
      rot: fxRand(0, Math.PI * 2),
      vr: fxRand(-1.6, 1.6),
      a: fxRand(0.2, 0.55),
      color: fxPick(['#b45309', '#d97706', '#f59e0b', '#dc2626', '#a16207'])
    };
  }

  if (mode === 'spring') {
    return {
      mode,
      kind: 'petal',
      x,
      y,
      size: fxRand(2.5, 5.5),
      vy: fxRand(12, 30),
      sway: fxRand(10, 30),
      phase: fxRand(0, Math.PI * 2),
      rot: fxRand(0, Math.PI * 2),
      vr: fxRand(-2, 2),
      a: fxRand(0.18, 0.5),
      color: fxPick(['#f9a8d4', '#fbcfe8', '#fecdd3', '#fda4af', '#fef3c7'])
    };
  }

  if (mode === 'summer') {
    return {
      mode,
      kind: 'firefly',
      x,
      y: Math.random() * H,
      size: fxRand(1.1, 2.4),
      vx: fxRand(-7, 7),
      vy: fxRand(-6, 6),
      phase: fxRand(0, Math.PI * 2),
      a: fxRand(0.25, 0.7),
      color: fxPick(['#fde68a', '#a7f3d0', '#fef08a'])
    };
  }

  if (mode === 'valentine') {
    return {
      mode,
      kind: 'heart',
      x,
      y: initial ? y : H + 12,
      size: fxRand(3, 6),
      vy: -fxRand(10, 24),
      sway: fxRand(8, 24),
      phase: fxRand(0, Math.PI * 2),
      a: fxRand(0.18, 0.5),
      color: fxPick(['#fb7185', '#f472b6', '#fda4af'])
    };
  }

  if (mode === 'halloween') {
    return {
      mode,
      kind: 'ember',
      x,
      y: initial ? y : H + 10,
      size: fxRand(0.8, 2),
      vy: -fxRand(10, 26),
      sway: fxRand(5, 18),
      phase: fxRand(0, Math.PI * 2),
      a: fxRand(0.2, 0.7),
      color: fxPick(['#fb923c', '#f97316', '#fde047'])
    };
  }

  return null;
}

function makeFxBat(initial) {
  const dir = Math.random() < 0.5 ? -1 : 1;
  return {
    mode: 'halloween',
    kind: 'bat',
    x: initial ? Math.random() * FX.w : dir > 0 ? -40 : FX.w + 40,
    y: 40 + Math.random() * Math.max(80, FX.h * 0.55),
    size: fxRand(5, 9),
    vx: fxRand(14, 30) * dir,
    phase: fxRand(0, Math.PI * 2),
    a: fxRand(0.2, 0.45)
  };
}

function seedFx() {
  FX.parts = [];
  const mode = FX.theme;
  const counts = {
    winter: 75,
    newyear: 65,
    autumn: 42,
    spring: 45,
    summer: 40,
    valentine: 30,
    halloween: 38
  };
  const count = counts[mode] || 0;
  for (let i = 0; i < count; i++) {
    const p = makeFxParticle(mode, true);
    if (p) FX.parts.push(p);
  }
  if (mode === 'halloween') {
    for (let i = 0; i < 4; i++) FX.parts.push(makeFxBat(true));
  }
}

function resetFxParticle(p) {
  const fresh = makeFxParticle(p.mode, false);
  if (fresh) Object.assign(p, fresh);
}

function stepFx(ts) {
  if (!FX.enabled) {
    FX.raf = 0;
    return;
  }
  const ctx = FX.ctx;
  if (!FX.last) FX.last = ts;
  const dt = Math.min(0.05, (ts - FX.last) / 1000);
  FX.last = ts;
  const t = ts / 1000;

  ctx.clearRect(0, 0, FX.w, FX.h);
  for (const p of FX.parts) {
    const sway = Math.sin(t * 0.8 + p.phase);
    if (p.kind === 'snow') {
      p.y += p.vy * dt;
      p.x += sway * p.sway * dt;
      if (p.y > FX.h + 12) resetFxParticle(p);
      if (p.x < -10) p.x = FX.w + 10;
      if (p.x > FX.w + 10) p.x = -10;
    } else if (p.kind === 'leaf' || p.kind === 'petal') {
      p.y += p.vy * dt;
      p.x += sway * p.sway * dt;
      p.rot += p.vr * dt;
      if (p.y > FX.h + 16) resetFxParticle(p);
      if (p.x < -12) p.x = FX.w + 12;
      if (p.x > FX.w + 12) p.x = -12;
    } else if (p.kind === 'firefly') {
      p.x += (p.vx + sway * 4) * dt;
      p.y += (p.vy + Math.cos(t * 0.5 + p.phase) * 3) * dt;
      if (p.x < -10) p.x = FX.w + 10;
      if (p.x > FX.w + 10) p.x = -10;
      if (p.y < -10) p.y = FX.h + 10;
      if (p.y > FX.h + 10) p.y = -10;
    } else if (p.kind === 'heart' || p.kind === 'ember') {
      p.y += p.vy * dt;
      p.x += sway * p.sway * dt;
      if (p.y < -16) resetFxParticle(p);
      if (p.x < -12) p.x = FX.w + 12;
      if (p.x > FX.w + 12) p.x = -12;
    } else if (p.kind === 'bat') {
      p.x += p.vx * dt;
      p.y += Math.sin(t * 0.9 + p.phase) * 6 * dt;
      if (p.x < -60) p.x = FX.w + 60;
      else if (p.x > FX.w + 60) p.x = -60;
    }
    drawFxParticle(ctx, p, t);
  }
  FX.raf = requestAnimationFrame(stepFx);
}

function drawFxParticle(ctx, p, t) {
  const twinkle = 0.72 + 0.28 * Math.sin(t * 2.1 + p.phase);
  ctx.save();
  ctx.globalAlpha = Math.max(0, Math.min(1, p.a * twinkle));

  if (p.kind === 'snow') {
    ctx.fillStyle = p.color;
    ctx.beginPath();
    ctx.arc(p.x, p.y, p.r, 0, Math.PI * 2);
    ctx.fill();
  } else if (p.kind === 'leaf' || p.kind === 'petal') {
    ctx.translate(p.x, p.y);
    ctx.rotate(p.rot);
    ctx.fillStyle = p.color;
    ctx.beginPath();
    ctx.ellipse(0, 0, p.size, p.size * 0.42, 0, 0, Math.PI * 2);
    ctx.fill();
    if (p.kind === 'leaf') {
      ctx.globalAlpha *= 0.5;
      ctx.strokeStyle = '#3f2a12';
      ctx.lineWidth = 0.7;
      ctx.beginPath();
      ctx.moveTo(p.size * 0.7, 0);
      ctx.lineTo(p.size * 1.25, 0);
      ctx.stroke();
    }
  } else if (p.kind === 'heart') {
    const s = p.size / 3.2;
    ctx.translate(p.x, p.y);
    ctx.rotate(Math.sin(t * 0.8 + p.phase) * 0.25);
    ctx.scale(s, s);
    ctx.fillStyle = p.color;
    ctx.beginPath();
    ctx.moveTo(0, 1.8);
    ctx.bezierCurveTo(-3.2, -0.6, -3.2, -3.6, -1.3, -3.6);
    ctx.bezierCurveTo(-0.5, -3.6, -0.1, -3.1, 0, -2.6);
    ctx.bezierCurveTo(0.1, -3.1, 0.5, -3.6, 1.3, -3.6);
    ctx.bezierCurveTo(3.2, -3.6, 3.2, -0.6, 0, 1.8);
    ctx.closePath();
    ctx.fill();
  } else if (p.kind === 'ember' || p.kind === 'firefly') {
    const base = ctx.globalAlpha;
    ctx.fillStyle = p.color;
    ctx.globalAlpha = base * 0.16;
    ctx.beginPath();
    ctx.arc(p.x, p.y, p.size * 3.2, 0, Math.PI * 2);
    ctx.fill();
    ctx.globalAlpha = base;
    ctx.beginPath();
    ctx.arc(p.x, p.y, p.size, 0, Math.PI * 2);
    ctx.fill();
  } else if (p.kind === 'bat') {
    const flap = Math.sin(t * 8 + p.phase);
    ctx.translate(p.x, p.y);
    ctx.scale(p.size / 10, p.size / 10);
    ctx.fillStyle = '#d8b4fe';
    ctx.beginPath();
    ctx.moveTo(0, 0);
    ctx.quadraticCurveTo(-4, -3 - flap * 2.5, -9, -1.5);
    ctx.quadraticCurveTo(-6, 0.5, -4, 2.5);
    ctx.quadraticCurveTo(-2, 0.5, 0, 1.5);
    ctx.quadraticCurveTo(2, 0.5, 4, 2.5);
    ctx.quadraticCurveTo(6, 0.5, 9, -1.5);
    ctx.quadraticCurveTo(4, -3 - flap * 2.5, 0, 0);
    ctx.closePath();
    ctx.fill();
  }

  ctx.restore();
}

async function downloadCore() {
  if (coreBusy) return;
  if (state && state.status === 'running') {
    toast('Отключитесь перед обновлением ядра', 'err');
    return;
  }
  coreBusy = true;
  $('#coreProgress').classList.remove('hidden');
  $('#coreBar').style.width = '0%';
  $('#coreProgressText').textContent = '0%';
  renderSettings();
  try {
    await call('core:download');
    toast('Ядро Xray установлено', 'ok');
  } catch (err) {
    toast(err.message, 'err');
  } finally {
    coreBusy = false;
    $('#coreProgress').classList.add('hidden');
    renderSettings();
  }
}

async function locateCore() {
  try {
    const res = await call('core:locate');
    if (res && res.canceled) return;
    toast('Путь к ядру сохранён', 'ok');
  } catch (err) {
    toast(err.message, 'err');
  }
}

// ---------------------------------------------------------------------------
// Logs
// ---------------------------------------------------------------------------

function appendLogLine(line) {
  const view = $('#logView');
  const nearBottom = view.scrollHeight - view.scrollTop - view.clientHeight < 60;
  const row = el('div');
  row.appendChild(el('span', 'l-time', `${fmtTime(line.t)}  `));
  row.appendChild(el('span', `l-${line.level || 'out'}`, line.text));
  view.appendChild(row);
  while (view.children.length > 500) view.firstElementChild.remove();
  if (nearBottom) view.scrollTop = view.scrollHeight;
}

function renderLogs(lines) {
  const view = $('#logView');
  view.replaceChildren();
  for (const line of lines) {
    const row = el('div');
    row.appendChild(el('span', 'l-time', `${fmtTime(line.t)}  `));
    row.appendChild(el('span', `l-${line.level || 'out'}`, line.text));
    view.appendChild(row);
  }
  view.scrollTop = view.scrollHeight;
}

async function openLogs() {
  try {
    const lines = await call('xray:logs');
    renderLogs(lines);
    logsOpen = true;
    openModal('modalLogs');
    setTimeout(() => {
      const view = $('#logView');
      view.scrollTop = view.scrollHeight;
    }, 50);
  } catch (err) {
    toast(err.message, 'err');
  }
}

async function sendReport(kind) {
  try {
    const res = await call('support:report', { kind });
    try {
      await call('clipboard:write', res.report);
    } catch {
      /* clipboard is optional */
    }
    await call('app:open-external', res.url);
    toast(
      kind === 'feature'
        ? 'Откроется GitHub. Опишите идею и нажмите Submit.'
        : 'Диагностика скопирована. Проверьте issue на GitHub и нажмите Submit.',
      'ok'
    );
  } catch (err) {
    toast(err.message, 'err');
  }
}

// ---------------------------------------------------------------------------
// Navigation
// ---------------------------------------------------------------------------

function switchView(view) {
  currentView = view;
  $$('.rail-btn').forEach((b) => b.classList.toggle('active', b.dataset.view === view));
  $$('.view').forEach((v) => v.classList.toggle('active', v.id === `view-${view}`));
  if (view === 'profiles') {
    renderProfiles();
    maybePingAll();
  }
  if (view === 'settings') renderSettings();
  if (view === 'home') renderHome();
}

// ---------------------------------------------------------------------------
// Bindings
// ---------------------------------------------------------------------------

function bindUI() {
  $$('.rail-btn').forEach((btn) => btn.addEventListener('click', () => switchView(btn.dataset.view)));
  $$('[data-goto]').forEach((btn) => btn.addEventListener('click', () => switchView(btn.dataset.goto)));

  $('#winMin').addEventListener('click', () => call('window:minimize').catch(() => {}));
  $('#winMax').addEventListener('click', () => call('window:maximize').catch(() => {}));
  $('#winClose').addEventListener('click', () => call('window:close').catch(() => {}));
  $('.titlebar-drag').addEventListener('dblclick', () => call('window:maximize').catch(() => {}));

  $('#powerBtn').addEventListener('click', toggleConnection);
  $('#probeBtn').addEventListener('click', probeLatency);

  $('#addProfileBtn').addEventListener('click', () => openModal('modalProfile'));
  $('#heroAddBtn').addEventListener('click', () => openModal('modalProfile'));
  $('#addSubBtn').addEventListener('click', () => openModal('modalSub'));
  $('#pingAllBtn').addEventListener('click', () => pingAll(false));

  $('#profileSearch').addEventListener('input', renderProfiles);

  $$('[data-close]').forEach((node) => {
    node.addEventListener('click', () => {
      const id = node.dataset.close;
      if (id === 'modalConfirm') {
        settleConfirm(false);
        return;
      }
      closeModal(id);
    });
  });

  $$('.tab').forEach((tab) => {
    tab.addEventListener('click', () => {
      $$('.tab').forEach((t) => t.classList.toggle('active', t === tab));
      $$('[data-ppane]').forEach((pane) => pane.classList.toggle('hidden', pane.dataset.ppane !== tab.dataset.ptab));
    });
  });

  $('#pasteLinkBtn').addEventListener('click', async () => {
    try {
      const text = await call('clipboard:read');
      if (!text) {
        toast('Буфер обмена пуст', 'err');
        return;
      }
      $('#linkInput').value = text.trim();
      const proto = /^(\w+):\/\//.exec(text.trim());
      $('#linkHint').textContent = proto ? proto[1].toUpperCase() : '';
    } catch (err) {
      toast(err.message, 'err');
    }
  });

  $('#profileSubmit').addEventListener('click', submitProfile);
  $('#subSubmit').addEventListener('click', submitSub);

  ['#linkInput', '#bulkInput', '#subUrl'].forEach((sel) => {
    $(sel).addEventListener('keydown', (e) => {
      if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
        e.preventDefault();
        if (sel === '#subUrl') submitSub();
        else submitProfile();
      }
    });
  });

  $$('[data-setting]').forEach((input) => {
    input.addEventListener('change', () => saveSetting(input.dataset.setting, input.checked));
  });

  $('#savePortsBtn').addEventListener('click', savePorts);
  $('#downloadCoreBtn').addEventListener('click', downloadCore);
  $('#locateCoreBtn').addEventListener('click', locateCore);

  $$('.accent-btn').forEach((btn) => {
    btn.addEventListener('click', async () => {
      accentBefore = state ? state.settings.accent || 'violet' : 'violet';
      const accent = btn.dataset.accent;
      applyAccent(accent);
      try {
        await call('settings:save', { accent });
      } catch (err) {
        applyAccent(accentBefore);
        toast(err.message, 'err');
      }
    });
  });

  $$('.theme-btn').forEach((btn) => {
    btn.addEventListener('click', async () => {
      if (!state) return;
      const theme = btn.dataset.theme;
      const prevTheme = state.settings.theme || 'classic';
      const prevAccent = state.settings.accent || 'violet';
      const accent = THEME_ACCENTS[theme] || 'violet';
      applyTheme(theme);
      applyAccent(accent);
      setFx(theme, state.settings.themeFx !== false);
      try {
        await call('settings:save', { theme, accent });
      } catch (err) {
        applyTheme(prevTheme);
        applyAccent(prevAccent);
        setFx(prevTheme, state.settings.themeFx !== false);
        toast(err.message, 'err');
      }
    });
  });

  $('#openLogsBtn').addEventListener('click', openLogs);
  $('#openLogsBtnHome').addEventListener('click', openLogs);
  $('#reportBugBtn').addEventListener('click', () => sendReport('bug'));
  $('#reportBugBtnLogs').addEventListener('click', () => sendReport('bug'));
  $('#featureBtn').addEventListener('click', () => sendReport('feature'));
  $('#copyLogsBtn').addEventListener('click', async () => {
    try {
      const text = Array.from($('#logView').children)
        .map((row) => row.textContent)
        .join('\n');
      await call('clipboard:write', text);
      toast('Лог скопирован', 'ok');
    } catch (err) {
      toast(err.message, 'err');
    }
  });
  $('#clearLogsBtn').addEventListener('click', async () => {
    try {
      await call('xray:clear-logs');
      renderLogs([]);
    } catch (err) {
      toast(err.message, 'err');
    }
  });
  $('#resetProxyBtn').addEventListener('click', async () => {
    try {
      await call('proxy:disable');
      toast('Системный прокси выключен', 'info');
    } catch (err) {
      toast(err.message, 'err');
    }
  });
  $('#githubBtn').addEventListener('click', () => {
    call('app:open-external', 'https://github.com/XTLS/Xray-core').catch((err) => toast(err.message, 'err'));
  });

  $('#confirmOk').addEventListener('click', () => settleConfirm(true));
  $('#confirmCancel').addEventListener('click', () => settleConfirm(false));

  document.addEventListener('keydown', (e) => {
    if (e.key !== 'Escape') return;
    if (confirmResolver) {
      settleConfirm(false);
      return;
    }
    for (const id of ['modalProfile', 'modalSub', 'modalLogs']) {
      const layer = document.getElementById(id);
      if (layer && !layer.classList.contains('hidden')) {
        closeModal(id);
        return;
      }
    }
  });
}

// ---------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------

function bindEvents() {
  api.on('state:changed', (next) => {
    const prev = state;
    state = next;
    syncAppearance();
    if (prev && prev.status === 'running' && next.status === 'stopped' && next.error) {
      toast(next.error, 'err');
    }
    if (prev && prev.status === 'running' && next.status !== 'running') {
      probeMs = null;
    }
    if (prev && prev.status !== 'running' && next.status === 'running') {
      setTimeout(async () => {
        if (!state || state.status !== 'running') return;
        try {
          const ms = await call('xray:probe');
          if (typeof ms === 'number') {
            probeMs = ms;
            renderHome();
          }
        } catch {
          /* silent */
        }
      }, 1000);
    }
    renderAll();
  });

  api.on('xray:traffic', (value) => {
    traffic = value || { up: 0, down: 0 };
    if (state && state.status === 'running') renderTraffic();
  });

  api.on('xray:log', (line) => {
    if (logsOpen) appendLogLine(line);
  });

  api.on('core:progress', (p) => {
    if (!p) return;
    const bar = $('#coreBar');
    const text = $('#coreProgressText');
    if (!bar || !text) return;
    if (p.stage === 'meta') {
      bar.style.width = '4%';
      text.textContent = '…';
    } else if (p.stage === 'extract') {
      bar.style.width = '100%';
      text.textContent = 'распаковка';
    } else if (p.stage === 'done') {
      bar.style.width = '100%';
      text.textContent = 'готово';
      toast('Ядро Xray установлено', 'ok');
    } else {
      bar.style.width = `${p.percent || 0}%`;
      text.textContent = `${p.percent || 0}%`;
    }
  });

  api.on('ui:open-logs', openLogs);
  api.on('window:maximized', () => {});
}

// ---------------------------------------------------------------------------
// Boot
// ---------------------------------------------------------------------------

(async function init() {
  bindUI();
  bindEvents();
  initFxCanvas();
  try {
    state = await call('state:get');
  } catch (err) {
    toast(err.message, 'err');
    return;
  }
  syncAppearance();
  renderAll();
  setInterval(tick, 500);
})();
