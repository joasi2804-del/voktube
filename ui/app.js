'use strict';

/* =========================================================================
 * vokTube — front-end controller.
 * All storage and network work happens in Rust; this file renders state,
 * talks to Tauri commands and drives the official YouTube IFrame player.
 * ========================================================================= */

const invokeTauri =
  window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke
    ? window.__TAURI__.core.invoke.bind(window.__TAURI__.core)
    : null;

async function call(cmd, args = {}) {
  if (!invokeTauri) throw new Error('Tauri API недоступен');
  try {
    return await invokeTauri(cmd, args);
  } catch (err) {
    const message = typeof err === 'string' ? err : (err && err.message) || String(err);
    throw new Error(message);
  }
}

/* ------------------------------------------------------------------ utils */

const esc = (value) =>
  String(value == null ? '' : value).replace(/[&<>"']/g, (c) => ({
    '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;',
  }[c]));

const icon = (name, cls = '') => `<svg class="icon ${cls}"><use href="#i-${name}"/></svg>`;

const thumbFallback = (id) => `https://i.ytimg.com/vi/${encodeURIComponent(String(id || ''))}/mqdefault.jpg`;

const TOPICS = ['Rust', 'Lo-fi', 'Космос', 'История', 'Документалки', 'Путешествия'];

const VIDEO_FIELDS = ['id', 'title', 'channel', 'duration', 'thumbnail', 'views', 'published', 'description', 'channel_id'];

function videoFromRecord(rec) {
  const out = {};
  for (const key of VIDEO_FIELDS) out[key] = rec && rec[key] != null ? rec[key] : '';
  return out;
}

function metaLine(v) {
  return [v.channel, v.views, v.published].filter(Boolean).join(' · ');
}

function progressOf(item) {
  if (!item || !item.length || item.length <= 0) return null;
  if (item.finished || isNearEnd(item)) return 1;
  const p = Math.max(0, Math.min(1, (item.position || 0) / item.length));
  return p > 0.004 ? p : null;
}

function isNearEnd(item) {
  return !!item && item.length > 0 && (item.position || 0) >= item.length - 3;
}

function formatClock(totalSeconds) {
  const s = Math.max(0, Math.floor(totalSeconds || 0));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  return (h > 0 ? h + ':' + String(m).padStart(2, '0') : String(m)) + ':' + String(sec).padStart(2, '0');
}

/** Saved position for "continue watching" (from history), or null. */
function resumeInfoFor(id) {
  const h = (state.history || []).find((x) => x && x.id === id && x.title);
  if (!h) return null;
  const len = h.length || 0;
  const pos = h.position || 0;
  if (h.finished || len <= 0 || pos <= 3 || pos >= len - 3) return null;
  return { position: pos, length: len };
}

function formatWatched(ts) {
  if (!ts) return '';
  const d = new Date(ts * 1000);
  const now = new Date();
  const sameDay = (a, b) =>
    a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();
  const time = d.toLocaleTimeString('ru-RU', { hour: '2-digit', minute: '2-digit' });
  if (sameDay(d, now)) return `сегодня, ${time}`;
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (sameDay(d, yesterday)) return `вчера, ${time}`;
  return d.toLocaleDateString('ru-RU', { day: 'numeric', month: 'short' });
}

function firstLetter(name) {
  const s = String(name || '').trim();
  return (s ? Array.from(s)[0] : 'Y').toUpperCase();
}

function youtubeUrlToId(text) {
  const t = String(text || '').trim();
  if (!/youtube\.com|youtu\.be/i.test(t)) return null;
  const m = t.match(/(?:[?&]v=|youtu\.be\/|\/shorts\/|\/embed\/|\/live\/|\/v\/)([A-Za-z0-9_-]{11})/);
  return m ? m[1] : null;
}

async function copyText(text) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch (e) {
    try {
      const ta = document.createElement('textarea');
      ta.value = text;
      ta.style.position = 'fixed';
      ta.style.opacity = '0';
      document.body.appendChild(ta);
      ta.select();
      const ok = document.execCommand('copy');
      ta.remove();
      return ok;
    } catch (err) {
      return false;
    }
  }
}

/* ------------------------------------------------------------------ state */

const state = {
  view: { name: 'home' },
  viewToken: 0,
  backTo: null,
  renderedKey: '',
  libraryTab: 'later',

  history: [],
  watchLater: [],
  liked: [],
  queue: [],
  searches: [],
  settings: { theme: 'dark', autoplay: '1' },
  theater: false,
  appFullscreen: false,
  miniActive: false,
  miniOpen: false,
  playbackRate: 1,
  dbPath: '',

  auth: { configured: false, signed_in: false, client_id: '', has_secret: false, account: null },
  authBusy: false,
  authError: '',
  webSession: { signed_in: false, window_open: false },
  homeFeed: { items: [], continuation: null, loading: false, loadingMore: false, error: null, loaded: false },
  subscribed: null,
  subBusy: false,
  subs: { tab: 'feed', feed: [], feedLoading: false, feedError: null, channels: [], channelsLoading: false, channelsError: null, loaded: false },
  collection: { kind: '', id: '', title: '', subtitle: '', thumbnail: '', videos: [], loading: false, error: null },
  playlists: { items: [], loading: false, error: null, loaded: false },

  search: { query: '', items: [], continuation: null, loading: false, loadingMore: false, error: null },

  current: null,
  videoState: null,
  related: [],
  relatedLoading: false,
  relatedError: null,
  watchLoading: false,
  watchError: null,

  player: null,
  playerReady: false,
  ytApiPromise: null,
  tickTimer: null,
  lastSavedAt: 0,
  videoEnded: false,
};

let viewEl = null;
let inputEl = null;
let suggestEl = null;
let clearBtn = null;
let modalRoot = null;
let toastsEl = null;

/* ------------------------------------------------------------- data layer */

async function refreshData() {
  try {
    const [history, later, liked, queue, searches, settings, dbPath, authStatus, webSession] = await Promise.all([
      call('history_list').catch(() => []),
      call('watch_later_list').catch(() => []),
      call('liked_list').catch(() => []),
      call('queue_list').catch(() => []),
      call('searches_list').catch(() => []),
      call('settings_get').catch(() => ({})),
      call('data_path').catch(() => ''),
      call('auth_status').catch(() => null),
      call('yt_web_session').catch(() => null),
    ]);
    state.history = history || [];
    state.watchLater = later || [];
    state.liked = liked || [];
    state.queue = queue || [];
    state.searches = searches || [];
    state.settings = { theme: 'dark', autoplay: '1', ...(settings || {}) };
    state.theater = state.settings.theater === '1';
    const rateSetting = parseFloat(state.settings.playbackRate);
    state.playbackRate = Number.isFinite(rateSetting) && rateSetting >= 0.5 && rateSetting <= 2 ? rateSetting : 1;
    if (dbPath) state.dbPath = dbPath;
    if (authStatus) state.auth = authStatus;
    if (webSession) {
      const next = { signed_in: !!webSession.signed_in, window_open: !!webSession.window_open };
      if (next.signed_in !== state.webSession.signed_in) {
        state.homeFeed = freshHomeFeed();
        state.subs = freshSubs(state.subs.tab);
      }
      state.webSession = next;
    }
    applyTheme();
    updateQueueBadge();
    applyAuthUi();
  } catch (e) {
    /* the UI still works without local data */
  }
}

function applyAuthUi() {
  const signed = !!(state.auth && state.auth.signed_in);
  const account = state.auth && state.auth.account;
  const web = !!(state.webSession && state.webSession.signed_in);
  const avatar = document.getElementById('account-avatar');
  const name = document.getElementById('account-name');
  const sub = document.getElementById('account-sub');
  if (avatar) {
    if (signed && account && account.thumbnail) {
      avatar.innerHTML = `<img src="${esc(account.thumbnail)}" alt="" draggable="false" onerror="this.style.display='none'">`;
    } else if (signed || web) {
      avatar.innerHTML = icon('play');
    } else {
      avatar.innerHTML = icon('user');
    }
  }
  if (name) name.textContent = signed && account ? account.title : web ? 'YouTube' : 'Войти в Google';
  if (sub) sub.textContent = signed ? 'Аккаунт YouTube' : web ? 'Вы вошли в аккаунт' : 'Привязать аккаунт';
  document.querySelectorAll('[data-nav="subs"]').forEach((el) => { el.hidden = !(signed || web); });
}

function freshHomeFeed() {
  return { items: [], continuation: null, loading: false, loadingMore: false, error: null, loaded: false };
}

function freshSubs(tab = 'feed') {
  return { tab, feed: [], feedContinuation: null, feedLoading: false, feedLoadingMore: false, feedError: null, channels: [], channelsLoading: false, channelsError: null, loaded: false };
}

async function refreshWebSession() {
  try {
    const s = await call('yt_web_session');
    const next = { signed_in: !!(s && s.signed_in), window_open: !!(s && s.window_open) };
    if (next.signed_in !== state.webSession.signed_in) {
      state.homeFeed = freshHomeFeed();
      state.subs = freshSubs(state.subs.tab);
      applyAuthUi();
    }
    state.webSession = next;
  } catch (e) { /* keep previous state */ }
  return state.webSession;
}

async function loadHomeFeed(force = false) {
  const f = state.homeFeed;
  if (!state.webSession.signed_in) return;
  if (f.loading || f.loadingMore || (f.loaded && !force)) return;
  f.loading = true;
  f.error = null;
  if (state.view.name === 'home') render();
  try {
    const page = (await call('web_home_feed', { continuation: null })) || {};
    f.items = page.items || [];
    f.continuation = page.continuation || null;
    f.error = null;
    f.loaded = true;
  } catch (e) {
    f.error = errMessage(e);
    f.items = [];
    f.continuation = null;
    f.loaded = false;
    if (isSessionError(f.error)) offerSessionHelp();
  }
  f.loading = false;
  if (state.view.name === 'home') render();
}

async function loadMoreHomeFeed() {
  const f = state.homeFeed;
  if (!state.webSession.signed_in || !f.continuation || f.loading || f.loadingMore) return;
  f.loadingMore = true;
  if (state.view.name === 'home') render();
  try {
    const page = (await call('web_home_feed', { continuation: f.continuation })) || {};
    const seen = new Set(f.items.map((v) => v.id));
    f.items = f.items.concat((page.items || []).filter((v) => !seen.has(v.id)));
    f.continuation = page.continuation || null;
  } catch (e) {
    toast('Не удалось загрузить ленту: ' + errMessage(e), 'error');
  }
  f.loadingMore = false;
  if (state.view.name === 'home') render();
}

function applyTheme() {
  const theme = state.settings.theme === 'light' ? 'light' : 'dark';
  document.documentElement.dataset.theme = theme;
  applyAppearance();
  if (invokeTauri) call('set_window_theme', { theme }).catch(() => {});
}

function updateQueueBadge() {
  const badge = document.getElementById('nav-queue-count');
  if (badge) {
    badge.hidden = state.queue.length === 0;
    badge.textContent = String(state.queue.length);
  }
}

/* ------------------------------------------------------------- navigation */

function viewKey(view) {
  if (view.name === 'search') return 'search:' + state.search.query;
  if (view.name === 'watch') return 'watch:' + (state.current ? state.current.id : '');
  if (view.name === 'library') return 'library:' + state.libraryTab;
  if (view.name === 'subs') return 'subs:' + state.subs.tab;
  if (view.name === 'collection') return 'collection:' + state.collection.kind + ':' + state.collection.id;
  return view.name;
}

function navigate(view) {
  if (state.view.name === 'watch' && view.name !== 'watch') {
    flushProgress();
    destroyPlayer();
    const wasFullscreen = state.appFullscreen;
    state.appFullscreen = false;
    viewEl.style.overflow = '';
    const appEl = document.getElementById('app');
    if (appEl) appEl.classList.remove('local-fs');
    if (wasFullscreen) setWindowFullscreen(false);
    state.miniActive = false; // the mini window keeps playing on its own
  }
  state.backTo = null;
  state.viewToken++;
  state.view = view;
  if (view.name === 'library') {
    state.libraryTab = view.tab || state.libraryTab || 'later';
    if (state.libraryTab === 'playlists' && !state.auth.signed_in) state.libraryTab = 'later';
  }
  hideSuggest();
  updateNav();
  render();
  if (view.name === 'subs') loadSubs();
  if (view.name === 'library' && state.libraryTab === 'playlists') loadPlaylists();
  if (['home', 'library', 'queue'].includes(view.name)) {
    const target = state.view;
    refreshData().then(() => {
      if (state.view !== target) return;
      render();
      if (view.name === 'library' && state.libraryTab === 'playlists') loadPlaylists();
    });
  }
  if (view.name === 'home' || view.name === 'subs') {
    const target = state.view;
    refreshWebSession().then(() => {
      if (state.view !== target) return;
      updateNav();
      if (view.name === 'home') {
        loadHomeFeed();
      } else {
        render();
        loadSubs();
      }
    });
  }
}

function goBack() {
  const back = state.backTo && state.backTo.name !== 'watch' ? state.backTo : { name: 'home' };
  navigate(back);
}

function updateNav() {
  let active = '';
  const name = state.view.name;
  if (name === 'search') active = 'search';
  else if (name === 'subs') active = 'subs';
  else if (name === 'library') active = state.libraryTab;
  else if (['home', 'queue', 'settings'].includes(name)) active = name;
  document.querySelectorAll('.nav-item').forEach((btn) => {
    btn.classList.toggle('active', btn.dataset.nav === active);
  });
}

/* ---------------------------------------------------------------- rendering */

let coverActiveLayer = 'a';
let coverUrl = '';

/** vok Player style backdrop: the blurred, dimmed thumbnail of the video that
 *  is currently open in the watch view; plain graphite everywhere else. */
function updateCoverBackdrop() {
  const el = document.getElementById('cover-backdrop');
  if (!el) return;
  const v = state.view.name === 'watch' && state.current ? state.current : null;
  if (!v || !v.id) {
    el.classList.remove('visible');
    coverUrl = '';
    return;
  }
  const url = v.thumbnail || `https://i.ytimg.com/vi/${encodeURIComponent(v.id)}/hqdefault.jpg`;
  if (url === coverUrl && el.classList.contains('visible')) return;
  coverUrl = url;
  const fallback = `https://i.ytimg.com/vi/${encodeURIComponent(v.id)}/hqdefault.jpg`;
  const apply = (finalUrl) => {
    if (coverUrl !== url) return;
    const current = document.getElementById('cover-layer-' + coverActiveLayer);
    const nextName = coverActiveLayer === 'a' ? 'b' : 'a';
    const next = document.getElementById('cover-layer-' + nextName);
    if (!current || !next) return;
    next.style.backgroundImage = `url("${finalUrl}")`;
    requestAnimationFrame(() => {
      next.classList.add('in');
      current.classList.remove('in');
      coverActiveLayer = nextName;
      el.classList.add('visible');
    });
  };
  const preload = (candidate, then) => {
    const img = new Image();
    img.onload = () => then(candidate);
    img.onerror = () => {
      if (candidate !== fallback) preload(fallback, apply);
      else el.classList.remove('visible');
    };
    img.src = candidate;
  };
  preload(url, apply);
}

function render() {
  if (!viewEl) return;
  const key = viewKey(state.view);
  const prevKey = state.renderedKey;
  let html = '';
  switch (state.view.name) {
    case 'home': html = viewHome(); break;
    case 'search': html = viewSearch(); break;
    case 'watch': html = viewWatch(); break;
    case 'library': html = viewLibrary(); break;
    case 'queue': html = viewQueue(); break;
    case 'settings': html = viewSettings(); break;
    case 'subs': html = viewSubs(); break;
    case 'collection': html = viewCollection(); break;
    default: html = viewHome();
  }
  viewEl.innerHTML = html;
  if (state.view.name === 'watch' && state.theater) {
    viewEl.querySelectorAll('.watch').forEach((el) => el.classList.add('theater'));
  }
  if (state.view.name === 'watch' && state.appFullscreen) {
    viewEl.querySelectorAll('.watch').forEach((el) => el.classList.add('local-fullscreen'));
    viewEl.style.overflow = 'hidden';
    const appEl = document.getElementById('app');
    if (appEl) appEl.classList.add('local-fs');
  } else if (state.view.name !== 'watch') {
    viewEl.style.overflow = '';
    const appEl = document.getElementById('app');
    if (appEl) appEl.classList.remove('local-fs');
  }
  updateCoverBackdrop();
  state.renderedKey = key;
  if (key !== prevKey) viewEl.scrollTop = 0;

  const wantInput = state.view.name === 'search' ? state.search.query : '';
  if (document.activeElement !== inputEl && inputEl.value !== wantInput) inputEl.value = wantInput;
  updateClearButton();
  if (['settings', 'home', 'subs'].includes(state.view.name)) ensureWebSessionPolling();

  if (state.view.name === 'watch' && !state.watchLoading && !state.watchError) {
    renderRelated();
    renderQueueMini();
    updateWatchButtons();
  }
}

function skeletonGrid(count) {
  return `<div class="grid" aria-hidden="true">${Array.from({ length: count }, () =>
    `<div class="card"><div class="sk sk-thumb"></div><div class="sk sk-line title"></div><div class="sk sk-line short"></div></div>`
  ).join('')}</div>`;
}

function section(title, rightHtml, inner) {
  return `<section class="section">
    <div class="section-head"><h2 class="section-title">${esc(title)}</h2>${rightHtml || ''}</div>
    ${inner}
  </section>`;
}

function card(v, opts = {}) {
  const pct = opts.progress != null ? Math.max(0, Math.min(100, opts.progress * 100)) : null;
  const removeAction = opts.removeAction || '';
  const extra = opts.extra ? ` · ${esc(opts.extra)}` : '';
  return `<article class="card" tabindex="0" role="button" data-video-id="${esc(v.id)}" aria-label="${esc(v.title)}">
    <div class="thumb">
      <img src="${esc(v.thumbnail || thumbFallback(v.id))}" alt="" loading="lazy" draggable="false" onerror="this.onerror=null;this.src='${thumbFallback(v.id)}'">
      ${v.duration ? `<span class="badge-time">${esc(v.duration)}</span>` : ''}
      <div class="thumb-play"><span>${icon('play')}</span></div>
      ${pct != null ? `<div class="progress"><i style="width:${pct.toFixed(1)}%"></i></div>` : ''}
      ${removeAction ? `<button class="card-remove" type="button" data-action="${removeAction}" data-video-id="${esc(v.id)}" title="Убрать">${icon('x')}</button>` : ''}
    </div>
    <div class="card-body">
      <h3 class="card-title">${esc(v.title)}</h3>
      <div class="card-meta">${esc(metaLine(v))}${extra}</div>
    </div>
  </article>`;
}

function sideVideoHtml(v, opts = {}) {
  const action = opts.action ? ` data-action="${opts.action}"` : '';
  const rowId = opts.rowId != null ? ` data-row-id="${opts.rowId}"` : '';
  const removeAction = opts.removeAction || '';
  const removeRow = opts.rowId != null ? ` data-row-id="${opts.rowId}"` : '';
  const sub = [v.channel, v.views].filter(Boolean).join(' · ');
  const extra = opts.extra ? `<div class="side-extra">${esc(opts.extra)}</div>` : '';
  return `<article class="side-video" tabindex="0" role="button"${action}${rowId} data-video-id="${esc(v.id)}" aria-label="${esc(v.title)}">
    <div class="side-thumb">
      <img src="${esc(v.thumbnail || thumbFallback(v.id))}" alt="" loading="lazy" draggable="false" onerror="this.onerror=null;this.src='${thumbFallback(v.id)}'">
      ${v.duration ? `<span class="badge-time">${esc(v.duration)}</span>` : ''}
    </div>
    <div class="side-info">
      <div class="side-title">${esc(v.title)}</div>
      <div class="side-sub">${esc(sub)}</div>
      ${extra}
    </div>
    ${removeAction ? `<button class="side-remove" type="button" data-action="${removeAction}"${removeRow} title="Убрать">${icon('x')}</button>` : ''}
  </article>`;
}

function errMessage(error) {
  return (error && error.message) || String(error || 'Неизвестная ошибка');
}

function errorNotice(message, action) {
  return `<div class="notice error"><div class="notice-text">${esc(message)}</div><button class="btn ghost small" type="button" data-action="${action}">${icon('refresh')} Повторить</button></div>`;
}

function isSessionError(message) {
  return /Сессия YouTube|Войдите в аккаунт YouTube/.test(String(message || ''));
}

function sessionNoticeHtml(message, retryAction) {
  return `<div class="notice error">
    <div class="notice-text">${esc(message)}<br>Откройте окно YouTube и войдите в аккаунт (или просто откройте его — сессия может обновиться сама). После закрытия окна лента загрузится заново.</div>
    <div class="notice-actions">
      <button class="btn primary small" type="button" data-action="web-open">${icon('external')} Открыть YouTube</button>
      <button class="btn ghost small" type="button" data-action="${retryAction}">${icon('refresh')} Повторить</button>
    </div>
  </div>`;
}

let sessionHelpAttempted = false;
/** Session expired: open the YouTube window once so the user can sign in again
 *  (or let YouTube renew its own cookies); the feed reloads when it closes. */
async function offerSessionHelp() {
  if (sessionHelpAttempted) return;
  sessionHelpAttempted = true;
  try {
    const st = await call('yt_web_session');
    if (st && st.signed_in && !st.window_open) {
      await call('yt_web_open');
      state.webSession.window_open = true;
      toast('Сессия YouTube истекла — откройте окно YouTube: войдите в аккаунт или просто закройте окно, если вход ещё действует');
    }
  } catch (e) { /* ignore */ }
}

function channelsSkeleton(count) {
  return `<div class="grid grid-channels" aria-hidden="true">${Array.from({ length: count }, () =>
    `<div class="channel-card channel-card-skeleton"><div class="sk" style="width:56px;height:56px;border-radius:50%"></div><div style="flex:1"><div class="sk sk-line" style="width:70%"></div><div class="sk sk-line short"></div></div></div>`
  ).join('')}</div>`;
}

function channelCard(ch) {
  return `<article class="channel-card" tabindex="0" role="button" data-action="open-channel" data-channel-id="${esc(ch.channel_id)}" aria-label="${esc(ch.title)}">
    <img class="channel-avatar" src="${esc(ch.thumbnail || '')}" alt="" loading="lazy" draggable="false" onerror="this.style.visibility='hidden'">
    <div class="channel-info">
      <div class="channel-name">${esc(ch.title)}</div>
      <div class="channel-desc">${esc(ch.description || 'Канал YouTube')}</div>
    </div>
  </article>`;
}

function playlistCard(pl) {
  return `<article class="card" tabindex="0" role="button" data-action="open-playlist" data-playlist-id="${esc(pl.id)}" aria-label="${esc(pl.title)}">
    <div class="thumb playlist-thumb">
      ${pl.thumbnail ? `<img src="${esc(pl.thumbnail)}" alt="" loading="lazy" draggable="false" onerror="this.remove()">` : ''}
      <div class="thumb-play"><span>${icon('play')}</span></div>
      <div class="playlist-count">${icon('queue')} ${pl.item_count} видео</div>
    </div>
    <div class="card-body">
      <h3 class="card-title">${esc(pl.title)}</h3>
      <div class="card-meta">${esc(pl.channel_title || 'Плейлист YouTube')}</div>
    </div>
  </article>`;
}

function subscribeButtonHtml(v) {
  if (!state.auth.signed_in || !v.channel_id) return '';
  const subbed = state.subscribed === true;
  const cls = subbed ? 'ghost' : 'primary';
  return `<button class="btn small sub-btn ${cls}" id="btn-sub" type="button" data-action="toggle-sub" ${state.subBusy ? 'disabled' : ''}>${subbed ? icon('check') : icon('plus')}<span>${subbed ? 'Вы подписаны' : 'Подписаться'}</span></button>`;
}

function updateSubscribeButton() {
  const btn = document.getElementById('btn-sub');
  if (!btn) return;
  const subbed = state.subscribed === true;
  btn.className = 'btn small sub-btn ' + (subbed ? 'ghost' : 'primary');
  btn.disabled = state.subBusy === true;
  btn.innerHTML = `${subbed ? icon('check') : icon('plus')}<span>${subbed ? 'Вы подписаны' : 'Подписаться'}</span>`;
}

/* -------------------------------------------------------------- view: home */

function viewHome() {
  const later = state.watchLater.slice(0, 8);
  const web = !!state.webSession.signed_in;
  const sub = web ? 'Персональные рекомендации YouTube и ваша библиотека.' : 'Ваша библиотека.';
  const head = `<div class="view-head"><div><h1 class="view-title">Главная</h1><p class="view-sub">${esc(sub)}</p></div></div>`;

  if (!later.length && !state.searches.length && !web) {
    return head + `<div class="empty">
      <div class="empty-mark">${icon('play')}</div>
      <h2>Здесь появятся ваши видео</h2>
      <p>Найдите ролик через поиск вверху или вставьте ссылку YouTube — он откроется в плеере, а закладки и очередь сохранятся на этом компьютере.</p>
      <div class="chips">${TOPICS.map((t) => `<button class="chip" type="button" data-action="search-topic" data-query="${esc(t)}">${esc(t)}</button>`).join('')}</div>
    </div>`;
  }

  const parts = [head];
  if (web) {
    const f = state.homeFeed;
    let feedBody;
    if ((f.loading || !f.loaded) && !f.items.length && !f.error) {
      feedBody = skeletonGrid(8);
    } else if (f.error && !f.items.length) {
      feedBody = isSessionError(f.error) ? sessionNoticeHtml(f.error, 'retry-home-feed') : errorNotice(f.error, 'retry-home-feed');
    } else if (!f.items.length) {
      feedBody = `<div class="empty"><div class="empty-mark">${icon('play')}</div><h2>Рекомендаций пока нет</h2><p>Посмотрите несколько видео — YouTube начнёт предлагать подходящие ролики.</p></div>`;
    } else {
      const more = f.continuation
        ? `<button class="btn ghost wide" type="button" data-action="load-more-home" ${f.loadingMore ? 'disabled' : ''}>${f.loadingMore ? 'Загружаем…' : 'Загрузить ещё'}</button>`
        : '';
      feedBody = `<div class="grid">${f.items.map((v) => card(v)).join('')}</div>${more}`;
    }
    parts.push(section('Рекомендации для вас',
      `<button class="section-link" type="button" data-action="refresh-home-feed">${f.loading && f.items.length ? 'Обновляем…' : 'Обновить'}</button>`,
      feedBody));
  }
  if (later.length) {
    parts.push(section('Смотреть позже',
      `<button class="section-link" type="button" data-action="open-library" data-tab="later">Все (${state.watchLater.length})</button>`,
      `<div class="grid">${later.map((v) => card(v)).join('')}</div>`));
  }
  if (state.searches.length) {
    parts.push(section('Недавние запросы', '',
      `<div class="chips">${state.searches.slice(0, 10).map((q) => `<button class="chip" type="button" data-action="search-topic" data-query="${esc(q)}">${esc(q)}</button>`).join('')}</div>`));
  }
  return parts.join('');
}

/* ------------------------------------------------------------ view: search */

function viewSearch() {
  const s = state.search;
  const q = s.query;
  const head = `<div class="view-head"><div><h1 class="view-title">Поиск</h1><p class="view-sub">${q ? `Результаты по запросу «${esc(q)}»` : 'Введите запрос в строке поиска'}</p></div></div>`;
  if (!q) {
    return head + `<div class="empty"><div class="empty-mark">${icon('search')}</div><h2>Что будем смотреть?</h2><p>Введите название ролика, канала или тему. Можно также вставить ссылку YouTube — видео откроется сразу.</p><div class="chips">${TOPICS.map((t) => `<button class="chip" type="button" data-action="search-topic" data-query="${esc(t)}">${esc(t)}</button>`).join('')}</div></div>`;
  }
  if (s.loading) return head + skeletonGrid(8);
  if (s.error) {
    return head + `<div class="notice error"><div class="notice-text">Не удалось выполнить поиск: ${esc(s.error)}</div><button class="btn ghost small" type="button" data-action="retry-search">${icon('refresh')} Повторить</button></div>`;
  }
  if (!s.items.length) {
    return head + `<div class="empty"><div class="empty-mark">${icon('search')}</div><h2>Ничего не найдено</h2><p>Попробуйте изменить запрос или проверить раскладку клавиатуры.</p></div>`;
  }
  const more = s.continuation
    ? `<button class="btn ghost wide" type="button" data-action="load-more" ${s.loadingMore ? 'disabled' : ''}>${s.loadingMore ? 'Загружаем…' : 'Загрузить ещё'}</button>`
    : '';
  return head + `<div class="grid">${s.items.map((v) => card(v)).join('')}</div>${more}`;
}

/* ----------------------------------------------------------- view: library */

function viewLibrary() {
  const tab = state.libraryTab || 'later';
  const tabs = [
    ['later', 'Смотреть позже', state.watchLater.length],
    ['liked', 'Понравившиеся', state.liked.length],
    ['history', 'История', state.history.length],
  ];
  if (state.auth.signed_in) tabs.push(['playlists', 'Плейлисты', state.playlists.loaded ? state.playlists.items.length : '']);
  const isPlaylists = tab === 'playlists';
  const items = tab === 'later' ? state.watchLater : tab === 'liked' ? state.liked : state.history;
  const isHistory = tab === 'history';
  const tabsHtml = `<div class="tabs" role="tablist">${tabs.map(([id, label, count]) =>
    `<button class="tab ${tab === id ? 'active' : ''}" type="button" role="tab" aria-selected="${tab === id}" data-action="library-tab" data-tab="${id}">${label}<span class="num">${count}</span></button>`
  ).join('')}</div>`;
  const clearBtnHtml = isHistory && items.length
    ? `<button class="btn ghost small" type="button" data-action="clear-history">${icon('trash')} Очистить историю</button>`
    : '';
  const sub = isPlaylists ? 'Плейлисты вашего аккаунта YouTube.' : 'Всё хранится локально, в базе данных на этом компьютере.';
  const head = `<div class="view-head"><div><h1 class="view-title">Библиотека</h1><p class="view-sub">${sub}</p></div>${clearBtnHtml}</div>`;

  if (isPlaylists) {
    const p = state.playlists;
    if (p.loading && !p.items.length) return head + tabsHtml + skeletonGrid(6);
    if (p.error && !p.items.length) return head + tabsHtml + errorNotice(p.error, 'retry-playlists');
    if (!p.items.length) {
      return head + tabsHtml + `<div class="empty"><div class="empty-mark">${icon('queue')}</div><h2>Плейлистов нет</h2><p>Создайте плейлист на YouTube — он появится здесь вместе с видео.</p></div>`;
    }
    return head + tabsHtml + `<div class="grid">${p.items.map((pl) => playlistCard(pl)).join('')}</div>`;
  }

  if (!items.length) {
    const emptyTitle = isHistory ? 'История пуста' : tab === 'liked' ? 'Пока ничего не понравилось' : 'Список «Смотреть позже» пуст';
    const emptyText = isHistory
      ? 'Видео, которые вы открываете, появятся здесь вместе с позицией просмотра.'
      : 'Добавляйте видео из плеера — они сохранятся на этом компьютере.';
    return head + tabsHtml + `<div class="empty"><div class="empty-mark">${icon(isHistory ? 'history' : tab === 'liked' ? 'heart' : 'bookmark')}</div><h2>${emptyTitle}</h2><p>${emptyText}</p></div>`;
  }
  const removeAction = isHistory ? 'remove-history' : tab === 'liked' ? 'remove-liked' : 'remove-later';
  const grid = `<div class="grid">${items.map((v) => card(v, {
    progress: isHistory ? progressOf(v) : null,
    removeAction,
    extra: isHistory ? formatWatched(v.watched_at) : '',
  })).join('')}</div>`;
  return head + tabsHtml + grid;
}

/* ------------------------------------------------------------- view: queue */

function viewQueue() {
  const q = state.queue;
  const head = `<div class="view-head"><div><h1 class="view-title">Очередь</h1><p class="view-sub">${q.length ? 'Следующее видео запустится автоматически после окончания текущего.' : 'Видео, добавленные в очередь, будут воспроизводиться по порядку.'}</p></div>${q.length ? `<button class="btn ghost small" type="button" data-action="clear-queue">${icon('trash')} Очистить</button>` : ''}</div>`;
  if (!q.length) {
    return head + `<div class="empty"><div class="empty-mark">${icon('queue')}</div><h2>Очередь пуста</h2><p>Нажмите «В очередь» на странице видео — оно встанет следующим в списке.</p></div>`;
  }
  return head + `<div class="queue-list">${q.map((item, i) => {
    const r = resumeInfoFor(item.id);
    return `<article class="queue-item" tabindex="0" role="button" data-action="play-queue" data-row-id="${item.row_id}" data-video-id="${esc(item.id)}" aria-label="${esc(item.title)}">
      <div class="queue-index">${i + 1}</div>
      <div class="queue-thumb">
        <img src="${esc(item.thumbnail || thumbFallback(item.id))}" alt="" loading="lazy" draggable="false" onerror="this.onerror=null;this.src='${thumbFallback(item.id)}'">
        ${item.duration ? `<span class="badge-time">${esc(item.duration)}</span>` : ''}
      </div>
      <div class="queue-info">
        <div class="queue-title">${esc(item.title)}</div>
        <div class="queue-sub">${esc([item.channel, item.duration].filter(Boolean).join(' · '))}</div>
        ${r ? `<div class="queue-extra">${icon('play')} Продолжить с ${formatClock(r.position)}</div>` : ''}
      </div>
      <button class="queue-remove" type="button" data-action="queue-remove" data-row-id="${item.row_id}" title="Убрать из очереди">${icon('x')}</button>
    </article>`;
  }).join('')}</div>`;
}

/* ---------------------------------------------------------- view: settings */

function viewSettings() {
  const theme = state.settings.theme === 'light' ? 'light' : 'dark';
  const auto = state.settings.autoplay === '1';
  const accent = /^#[0-9a-f]{6}$/i.test(state.settings.accent || '') ? state.settings.accent : '';
  const transparency = clampInt(state.settings.transparency, 0, 100, 67);
  const bgMode = state.settings.bgMode === 'color' || state.settings.bgMode === 'image' ? state.settings.bgMode : 'default';
  const bgColor = /^#[0-9a-f]{6}$/i.test(state.settings.bgColor || '') ? state.settings.bgColor : '#161618';
  const bgImage = /^data:image\//.test(state.settings.bgImage || '') ? state.settings.bgImage : '';
  const sidebarWidth = clampInt(state.settings.sidebarWidth, 180, 300, 224);
  const density = ['compact', 'normal', 'roomy'].includes(state.settings.density) ? state.settings.density : 'normal';
  const uiScale = clampInt(state.settings.uiScale, 85, 125, 100);
  const ACCENTS = [
    { value: '', name: 'Стандартный', swatch: theme === 'light' ? '#6b6b6b' : '#8f8f8f' },
    { value: '#ff5b49', name: 'Янтарь', swatch: '#ff5b49' },
    { value: '#4f8cff', name: 'Синий', swatch: '#4f8cff' },
    { value: '#37c27a', name: 'Зелёный', swatch: '#37c27a' },
    { value: '#b46bff', name: 'Фиолетовый', swatch: '#b46bff' },
    { value: '#ff7a9c', name: 'Розовый', swatch: '#ff7a9c' },
  ];
  const swatches = ACCENTS.map((c) => `<button type="button" class="swatch${accent === c.value ? ' active' : ''}" style="--sw:${c.swatch}" title="${esc(c.name)}" aria-label="${esc(c.name)}" data-action="set-accent" data-value="${c.value}"></button>`).join('');
  const segBtn = (action, value, label, current) => `<button type="button" class="${current === value ? 'active' : ''}" data-action="${action}" data-value="${value}">${label}</button>`;
  const accentRows = `
      <div class="setting-row">
        <div><div class="setting-name">Акцентный цвет</div><div class="setting-hint">Цвет активных элементов, переключателей и индикаторов. «Стандартный» — как в выбранной теме.</div></div>
        <div class="colors">${swatches}<input class="color-input" type="color" value="${accent || '#8f8f8f'}" data-setting="accent" title="Свой цвет" aria-label="Свой акцентный цвет"></div>
      </div>
      <div class="setting-row">
        <div><div class="setting-name">Прозрачность стекла</div><div class="setting-hint">Сильнее — больше видно фон (рабочий стол или свой фон) сквозь панели. Для фоновой картинки от значения зависят и размытие (0–32 px), и приглушение яркости: размытие растёт — яркость фона снижается (до −35%), поэтому фон не засвечивается.</div></div>
        <div class="setting-controls"><input class="range" type="range" min="0" max="100" step="1" value="${transparency}" data-setting="transparency" aria-label="Прозрачность стекла"><span class="range-val">${transparency}%</span></div>
      </div>`;
  const bgPanel = `
    <section class="panel">
      <h2>Фон</h2>
      <div class="setting-row">
        <div><div class="setting-name">Фон приложения</div><div class="setting-hint">«Стандартный» — системный Acrylic (размытый рабочий стол) и стекло. «Цвет» или «Картинка» — свой фон под панелями.</div></div>
        <div class="segmented" role="group" aria-label="Фон">
          ${segBtn('set-bg-mode', 'default', 'Стандартный', bgMode)}${segBtn('set-bg-mode', 'color', 'Цвет', bgMode)}${segBtn('set-bg-mode', 'image', 'Картинка', bgMode)}
        </div>
      </div>${bgMode === 'color' ? `
      <div class="setting-row">
        <div><div class="setting-name">Цвет фона</div><div class="setting-hint">Однотонный фон под стеклянными панелями.</div></div>
        <input class="color-input" type="color" value="${bgColor}" data-setting="bgColor" aria-label="Цвет фона">
      </div>` : ''}${bgMode === 'image' ? `
      <div class="setting-row">
        <div><div class="setting-name">Картинка фона</div><div class="setting-hint">${bgImage ? 'Картинка сохранена — можно выбрать другую.' : 'Выберите изображение (JPG, PNG, WebP). Оно масштабируется до 1920 px и сохраняется в базе приложения.'}</div></div>
        <div class="setting-file">
          ${bgImage ? `<div class="bg-preview" style="background-image:url('${bgImage}')"></div>` : ''}
          <label class="btn ghost small file-btn">${bgImage ? 'Заменить…' : 'Выбрать файл…'}<input class="file-input" type="file" accept="image/*" data-role="bg-file"></label>
        </div>
      </div>` : ''}
    </section>`;
  const layoutPanel = `
    <section class="panel">
      <h2>Раскладка</h2>
      <div class="setting-row">
        <div><div class="setting-name">Ширина боковой панели</div><div class="setting-hint">От 180 до 300 px (в узком окне панель сворачивается в значки).</div></div>
        <div class="setting-controls"><input class="range" type="range" min="180" max="300" step="2" value="${sidebarWidth}" data-setting="sidebarWidth" aria-label="Ширина боковой панели"><span class="range-val">${sidebarWidth} px</span></div>
      </div>
      <div class="setting-row">
        <div><div class="setting-name">Плотность карточек</div><div class="setting-hint">Размер карточек видео в сетке: «Плотнее» — больше на экране.</div></div>
        <div class="segmented" role="group" aria-label="Плотность карточек">
          ${segBtn('set-density', 'compact', 'Плотнее', density)}${segBtn('set-density', 'normal', 'Обычно', density)}${segBtn('set-density', 'roomy', 'Крупнее', density)}
        </div>
      </div>
      <div class="setting-row">
        <div><div class="setting-name">Масштаб интерфейса</div><div class="setting-hint">Масштаб всего интерфейса приложения (85–125 %).</div></div>
        <div class="setting-controls"><input class="range" type="range" min="85" max="125" step="5" value="${uiScale}" data-setting="uiScale" aria-label="Масштаб интерфейса"><span class="range-val">${uiScale}%</span></div>
      </div>
      <div class="setting-row">
        <div><div class="setting-name">Сбросить оформление</div><div class="setting-hint">Вернуть тёмную тему, стандартный акцент, прозрачность, фон и раскладку.</div></div>
        <button class="btn ghost small" type="button" data-action="reset-appearance">Сбросить</button>
      </div>
    </section>`;
  return `<div class="view-head"><div><h1 class="view-title">Настройки</h1><p class="view-sub">Параметры интерфейса и воспроизведения.</p></div></div>
  <div class="settings">
    ${accountPanelHtml()}
    <section class="panel">
      <h2>Внешний вид</h2>
      <div class="setting-row">
        <div><div class="setting-name">Тема</div><div class="setting-hint">Оформление интерфейса приложения.</div></div>
        <div class="segmented" role="group" aria-label="Тема">
          <button type="button" class="${theme === 'dark' ? 'active' : ''}" data-action="set-theme" data-value="dark">Тёмная</button>
          <button type="button" class="${theme === 'light' ? 'active' : ''}" data-action="set-theme" data-value="light">Светлая</button>
        </div>
      </div>
      ${accentRows}
    </section>
    ${bgPanel}
    ${layoutPanel}
    <section class="panel">
      <h2>Воспроизведение</h2>
      <div class="setting-row">
        <div><div class="setting-name">Автовоспроизведение</div><div class="setting-hint">Когда видео закончится, запустить следующее из очереди. Если очередь пуста — первое похожее.</div></div>
        <button class="switch" type="button" role="switch" aria-checked="${auto}" aria-label="Автовоспроизведение" data-action="toggle-autoplay"></button>
      </div>
    </section>
    <section class="panel">
      <h2>О приложении</h2>
      <p class="about-line"><b>vokTube 0.5.1</b> — настольный плеер YouTube. Интерфейс и логика написаны на Rust (Tauri 2 + SQLite), поиск идёт через веб-эндпоинт YouTube, а воспроизведение — через официальный встроенный проигрыватель YouTube. Вход в Google необязателен: без него доступны поиск, история, «Смотреть позже», «Понравившиеся» и очередь; после быстрого входа появляются персональные рекомендации и подписки, а расширенная OAuth-привязка добавляет ваши плейлисты и кнопку «Подписаться».</p>
      <p class="about-line">База данных</p>
      <div class="about-path">${esc(state.dbPath || '—')}</div>
    </section>
  </div>`;
}

/* ---------------------------------------------------------- view: subs */

function viewSubs() {
  if (!state.auth.signed_in && !state.webSession.signed_in) {
    return `<div class="view-head"><div><h1 class="view-title">Подписки</h1></div></div>
      <div class="empty"><div class="empty-mark">${icon('user')}</div><h2>Войдите через Google</h2><p>Подключите аккаунт YouTube в настройках — здесь появятся ваши подписки и новые видео каналов.</p><button class="btn primary" type="button" data-action="open-account" style="margin-top:10px">Открыть настройки</button></div>`;
  }
  const s = state.subs;
  const account = state.auth.account;
  const subTitle = state.auth.signed_in && account
    ? `${account.title} · ваши каналы и их новые видео`
    : 'Каналы, на которые вы подписаны на YouTube';
  const head = `<div class="view-head"><div><h1 class="view-title">Подписки</h1><p class="view-sub">${esc(subTitle)}</p></div></div>`;
  const tabsHtml = `<div class="tabs" role="tablist">
      <button class="tab ${s.tab === 'feed' ? 'active' : ''}" type="button" role="tab" aria-selected="${s.tab === 'feed'}" data-action="subs-tab" data-tab="feed">Новинки</button>
      <button class="tab ${s.tab === 'channels' ? 'active' : ''}" type="button" role="tab" aria-selected="${s.tab === 'channels'}" data-action="subs-tab" data-tab="channels">Каналы<span class="num">${s.channels.length || ''}</span></button>
    </div>`;
  let body = '';
  if (s.tab === 'channels') {
    if (s.channelsLoading && !s.channels.length) body = channelsSkeleton(8);
    else if (s.channelsError && !s.channels.length) body = isSessionError(s.channelsError) ? sessionNoticeHtml(s.channelsError, 'retry-subs') : errorNotice(s.channelsError, 'retry-subs');
    else if (!s.channels.length) body = `<div class="empty"><div class="empty-mark">${icon('feed')}</div><h2>Подписок пока нет</h2><p>Подпишитесь на каналы на YouTube — они появятся здесь.</p></div>`;
    else body = `<div class="grid grid-channels">${s.channels.map((ch) => channelCard(ch)).join('')}</div>`;
  } else {
    if (s.feedLoading && !s.feed.length) body = skeletonGrid(8);
    else if (s.feedError && !s.feed.length) body = isSessionError(s.feedError) ? sessionNoticeHtml(s.feedError, 'retry-subs') : errorNotice(s.feedError, 'retry-subs');
    else if (!s.feed.length) body = `<div class="empty"><div class="empty-mark">${icon('play')}</div><h2>Новинок пока нет</h2><p>В ленте появятся свежие видео с каналов, на которые вы подписаны на YouTube.</p></div>`;
    else {
      const more = s.feedContinuation
        ? `<button class="btn ghost wide" type="button" data-action="load-more-subs" ${s.feedLoadingMore ? 'disabled' : ''}>${s.feedLoadingMore ? 'Загружаем…' : 'Загрузить ещё'}</button>`
        : '';
      body = `<div class="grid">${s.feed.map((v) => card(v)).join('')}</div>${more}`;
    }
  }
  return head + tabsHtml + body;
}

/* ----------------------------------------------------- view: collection */

function viewCollection() {
  const c = state.collection;
  const back = `<button class="back-link" type="button" data-action="back">${icon('chevron-left')} Назад</button>`;
  if (c.loading) {
    return `<div class="watch">${back}<div class="collection-head"><div class="sk" style="width:64px;height:64px;border-radius:50%"></div><div style="flex:1"><div class="sk sk-line title" style="width:280px"></div><div class="sk sk-line short"></div></div></div></div>${skeletonGrid(8)}`;
  }
  if (c.error) {
    return `<div class="watch">${back}<div class="notice error"><div class="notice-text">Не удалось загрузить: ${esc(c.error)}</div><button class="btn ghost small" type="button" data-action="retry-collection">${icon('refresh')} Повторить</button></div></div>`;
  }
  const avatarCls = c.kind === 'channel' ? 'collection-avatar round' : 'collection-avatar';
  const kindLine = c.kind === 'channel' ? 'Последние видео канала' : 'Плейлист YouTube';
  return `<div class="watch">${back}
    <div class="collection-head">
      ${c.thumbnail ? `<img class="${avatarCls}" src="${esc(c.thumbnail)}" alt="" draggable="false" onerror="this.style.visibility='hidden'">` : `<span class="${avatarCls} fallback">${icon('play')}</span>`}
      <div style="min-width:0"><h1 class="view-title">${esc(c.title)}</h1><p class="view-sub">${esc([c.subtitle, kindLine].filter(Boolean).join(' · '))}</p></div>
    </div>
    ${c.videos.length ? `<div class="grid">${c.videos.map((v) => card(v)).join('')}</div>` : `<div class="empty"><div class="empty-mark">${icon('play')}</div><h2>Здесь пока нет видео</h2><p>Похоже, на канале или в плейлисте нет доступных роликов.</p></div>`}
  </div>`;
}

/* --------------------------------------------------- Google account UI */

function oauthBlockHtml() {
  const a = state.auth || {};
  const account = a.account;
  const busy = state.authBusy;
  const errorHtml = state.authError ? `<div class="notice error" style="margin-top:12px;margin-bottom:0"><div class="notice-text">${esc(state.authError)}</div></div>` : '';

  if (a.signed_in && account) {
    return `<div class="account-row">
        <div class="account-big">
          ${account.thumbnail ? `<img class="account-big-avatar" src="${esc(account.thumbnail)}" alt="" draggable="false" onerror="this.style.visibility='hidden'">` : `<span class="account-big-avatar fallback">${icon('user')}</span>`}
          <div><div class="account-big-name">${esc(account.title)}</div><div class="setting-hint">Подключено через OAuth: подписки, лента новинок, плейлисты и подписка на каналы внутри vokTube.</div></div>
        </div>
        <div class="account-buttons">
          <button class="btn primary small" type="button" data-action="open-subs">${icon('feed')} Подписки</button>
          <button class="btn ghost small" type="button" data-action="google-sign-out" ${busy ? 'disabled' : ''}>${busy ? 'Отключаем…' : 'Отключить OAuth'}</button>
        </div>
      </div>
      ${errorHtml}`;
  }

  const clientForm = `<div class="client-form">
      <label class="field"><span class="field-label">Client ID</span><input id="gclient-id" class="field-input" type="text" spellcheck="false" autocomplete="off" placeholder="1234567890-xxxx.apps.googleusercontent.com" value="${esc(a.client_id || '')}"></label>
      <label class="field"><span class="field-label">Client secret</span><input id="gclient-secret" class="field-input" type="password" spellcheck="false" autocomplete="off" placeholder="${a.has_secret ? 'Секрет сохранён — оставьте поле пустым' : 'GOCSPX-…'}"></label>
    </div>`;
  const guide = `<details class="setup-guide" ${a.configured ? '' : 'open'}>
      <summary>Как получить Client ID и Client secret</summary>
      <ol class="setup-steps">
        <li>Откройте <button class="link-btn" type="button" data-action="open-gcp">Google Cloud Console</button> и создайте проект (например, «vokTube»).</li>
        <li>В разделе «APIs &amp; Services → Library» включите <b>YouTube Data API v3</b>.</li>
        <li>В «Google Auth Platform» (OAuth consent screen) выберите тип <b>External</b>, заполните название и email, добавьте свой Google-аккаунт в <b>Test users</b>, а в <b>Data access (Scopes)</b> добавьте <code>youtube.readonly</code> и <code>youtube.force-ssl</code>.</li>
        <li>В «Clients» создайте клиент типа <b>Desktop app</b> и скопируйте его Client ID и Client secret сюда.</li>
        <li>Нажмите «Войти через Google» — откроется системный браузер. Если появится предупреждение «Google не подтвердил приложение», выберите «Дополнительно → Перейти к vokTube» и разрешите доступ.</li>
      </ol>
      <p class="setup-note">Пароль Google вводится только на сайте Google в браузере, приложение его не видит. В режиме «Testing» Google ограничивает refresh-токен 7 днями — тогда просто войдите снова.</p>
    </details>`;

  if (a.configured) {
    return `<p class="about-line">Официальный вход через Google OAuth в системном браузере: открывает в vokTube раздел «Подписки», ленту новинок и ваши плейлисты, а также кнопку «Подписаться» на странице видео.</p>
      <div class="account-buttons" style="margin-bottom:10px">
        <button class="btn primary" type="button" data-action="google-sign-in" ${busy ? 'disabled' : ''}>${busy ? 'Ожидание входа в браузере…' : 'Войти через Google'}</button>
      </div>
      ${busy ? `<p class="setting-hint">Завершите вход в открывшемся окне браузера. После разрешения доступа это окно обновится автоматически.</p>` : ''}
      <details class="setup-guide">
        <summary>Изменить Client ID / Client secret</summary>
        ${clientForm}
        <div class="account-buttons"><button class="btn ghost small" type="button" data-action="google-save-client" ${busy ? 'disabled' : ''}>Сохранить клиент</button></div>
      </details>
      ${guide}
      ${errorHtml}`;
  }

  return `<p class="about-line">Официальный вход через Google OAuth в системном браузере: открывает в vokTube раздел «Подписки», ленту новинок и ваши плейлисты, а также кнопку «Подписаться» на странице видео.</p>
    ${clientForm}
    <div class="account-buttons">
      <button class="btn primary" type="button" data-action="google-save-and-sign-in" ${busy ? 'disabled' : ''}>${busy ? 'Ожидание входа в браузере…' : 'Сохранить и войти через Google'}</button>
    </div>
    ${busy ? `<p class="setting-hint" style="margin-top:10px">Завершите вход в открывшемся окне браузера. После разрешения доступа это окно обновится автоматически.</p>` : ''}
    ${guide}
    ${errorHtml}`;
}

/* -------------------------------------------- simple YouTube sign-in UI */

function webSessionBlockHtml() {
  const ws = state.webSession || { signed_in: false, window_open: false };
  if (ws.signed_in) {
    return `<div class="web-session">
      <div class="web-session-row">
        <div class="account-big">
          <span class="account-big-avatar fallback">${icon('play')}</span>
          <div><div class="account-big-name">Вы вошли в аккаунт YouTube</div><div class="setting-hint">Сессия сохранена в профиле приложения. Рекомендации подтягиваются на «Главную», лента подписок — в раздел «Подписки», а в окне YouTube доступно всё остальное: история, «Смотреть позже» и плейлисты.</div></div>
        </div>
        <div class="account-buttons">
          <button class="btn primary small" type="button" data-action="web-open">${icon('external')} Открыть YouTube</button>
          <button class="btn ghost small" type="button" data-action="web-sign-out" id="web-sign-out-btn">Выйти</button>
        </div>
      </div>
    </div>`;
  }
  return `<div class="web-session">
    <p class="about-line" style="margin-bottom:12px">Самый простой способ: войдите в аккаунт YouTube прямо в приложении — откроется отдельное окно с настоящим youtube.com, где вы войдёте как в обычном браузере. Ничего настраивать в Google Cloud не нужно. Сессия сохранится между запусками, и окно YouTube будет открываться уже под вашим аккаунтом.</p>
    <div class="account-buttons">
      <button class="btn primary" type="button" data-action="web-open">${icon('play')} Войти в аккаунт YouTube</button>
      ${ws.window_open ? `<span class="setting-hint">Окно YouTube открыто — войдите в нём. Статус обновится автоматически.</span>` : ''}
    </div>
  </div>`;
}

function accountPanelHtml() {
  const oauthSigned = !!(state.auth && state.auth.signed_in);
  return `<section class="panel" id="account-panel">
    <h2>Аккаунт YouTube</h2>
    <h3 class="account-subtitle">Быстрый вход — без настройки OAuth</h3>
    <div id="web-session-block">${webSessionBlockHtml()}</div>
    <details class="setup-guide" ${oauthSigned ? 'open' : ''}>
      <summary>Расширенная привязка: подписки и плейлисты внутри vokTube (Google OAuth)</summary>
      <div class="oauth-block">${oauthBlockHtml()}</div>
    </details>
  </section>`;
}

let webSessionTimer = null;

function updateWebSessionBlock() {
  const el = document.getElementById('web-session-block');
  if (el) el.innerHTML = webSessionBlockHtml();
  applyAuthUi();
}

function ensureWebSessionPolling() {
  if (webSessionTimer) return;
  webSessionTimer = setInterval(async () => {
    const view = state.view.name;
    if (view !== 'settings' && view !== 'home' && view !== 'subs') return;
    try {
      const s = await call('yt_web_session');
      const signedIn = !!(s && s.signed_in);
      const open = !!(s && s.window_open);
      const wasOpen = state.webSession.window_open;
      const signInChanged = signedIn !== state.webSession.signed_in;
      const changed = signInChanged || open !== wasOpen;
      state.webSession = { signed_in: signedIn, window_open: open };
      if (signInChanged) {
        state.homeFeed = freshHomeFeed();
        state.subs = freshSubs(state.subs.tab);
        updateNav();
        applyAuthUi();
      }
      const closed = wasOpen && !open;
      if (changed && view === 'settings') updateWebSessionBlock();
      if (view === 'home' && (signInChanged || closed)) {
        render();
        if (state.webSession.signed_in) loadHomeFeed(true);
      }
      if (view === 'subs' && (signInChanged || closed)) {
        render();
        loadSubs(true);
      }
    } catch (e) { /* keep polling quiet */ }
  }, 2500);
}

async function openYouTubeWindow() {
  try {
    await call('yt_web_open');
    state.webSession.window_open = true;
    updateWebSessionBlock();
  } catch (e) {
    toast(errMessage(e), 'error');
  }
}

async function signOutYouTubeWeb() {
  const btn = document.getElementById('web-sign-out-btn');
  if (btn) { btn.disabled = true; btn.textContent = 'Выходим…'; }
  try {
    const s = await call('yt_web_sign_out');
    state.webSession = { signed_in: !!(s && s.signed_in), window_open: !!(s && s.window_open) };
    state.homeFeed = freshHomeFeed();
    state.subs = freshSubs(state.subs.tab);
    updateWebSessionBlock();
    updateNav();
    if (state.view.name === 'home' || state.view.name === 'subs') render();
    toast('Вы вышли из аккаунта YouTube в приложении');
  } catch (e) {
    toast(errMessage(e), 'error');
    updateWebSessionBlock();
  }
}

/* ---------------------------------------------- account data loaders */

function resetAccountCaches() {
  state.subs = { tab: 'feed', feed: [], feedLoading: false, feedError: null, channels: [], channelsLoading: false, channelsError: null, loaded: false };
  state.playlists = { items: [], loading: false, error: null, loaded: false };
  state.collection = { kind: '', id: '', title: '', subtitle: '', thumbnail: '', videos: [], loading: false, error: null };
  state.subscribed = null;
}

async function loadSubs(force = false) {
  if (!state.auth.signed_in && !state.webSession.signed_in) return;
  const s = state.subs;
  if ((!force && s.loaded) || s.channelsLoading || s.feedLoading) return;
  s.channelsLoading = true;
  s.feedLoading = true;
  s.channelsError = null;
  s.feedError = null;
  if (state.view.name === 'subs') render();
  const results = state.auth.signed_in
    ? await Promise.allSettled([call('yt_subscriptions'), call('yt_feed')])
    : await Promise.allSettled([
        call('web_subscription_channels'),
        call('web_subscriptions_feed', { continuation: null }),
      ]);
  const [ch, fd] = results;
  s.channelsLoading = false;
  s.feedLoading = false;
  s.feedLoadingMore = false;
  if (ch.status === 'fulfilled') { s.channels = ch.value || []; s.channelsError = null; } else { s.channelsError = errMessage(ch.reason); }
  if (fd.status === 'fulfilled') {
    if (state.auth.signed_in) {
      s.feed = fd.value || [];
      s.feedContinuation = null;
    } else {
      const page = fd.value || {};
      s.feed = page.items || [];
      s.feedContinuation = page.continuation || null;
    }
    s.feedError = null;
  } else {
    s.feedError = errMessage(fd.reason);
  }
  s.loaded = true;
  if (isSessionError(s.feedError) || isSessionError(s.channelsError)) offerSessionHelp();
  if (state.view.name === 'subs') render();
}

async function loadMoreSubsFeed() {
  const s = state.subs;
  if (state.auth.signed_in || !state.webSession.signed_in || !s.feedContinuation || s.feedLoading || s.feedLoadingMore) return;
  s.feedLoadingMore = true;
  if (state.view.name === 'subs') render();
  try {
    const page = (await call('web_subscriptions_feed', { continuation: s.feedContinuation })) || {};
    const seen = new Set(s.feed.map((v) => v.id));
    s.feed = s.feed.concat((page.items || []).filter((v) => !seen.has(v.id)));
    s.feedContinuation = page.continuation || null;
  } catch (e) {
    toast('Не удалось загрузить ленту подписок: ' + errMessage(e), 'error');
  }
  s.feedLoadingMore = false;
  if (state.view.name === 'subs') render();
}

async function loadPlaylists(force = false) {
  if (!state.auth.signed_in) return;
  const p = state.playlists;
  if (!force && (p.loaded || p.loading)) return;
  p.loading = true;
  p.error = null;
  if (state.view.name === 'library' && state.libraryTab === 'playlists') render();
  try {
    p.items = await call('yt_playlists');
    p.error = null;
    p.loaded = true;
  } catch (e) {
    p.error = errMessage(e);
    p.items = [];
  }
  p.loading = false;
  if (state.view.name === 'library' && state.libraryTab === 'playlists') render();
}

function retryCollection() {
  const c = state.collection;
  if (c.kind === 'channel' && c.id) openChannel(c.id);
  else if (c.kind === 'playlist' && c.id) openPlaylist(c.id);
}

async function openChannel(channelId) {
  if (!channelId) return;
  if (state.view.name !== 'collection') state.backTo = state.view;
  const token = ++state.viewToken;
  state.collection = { kind: 'channel', id: channelId, title: '', subtitle: '', thumbnail: '', videos: [], loading: true, error: null };
  state.view = { name: 'collection' };
  hideSuggest();
  updateNav();
  render();
  try {
    const page = state.auth.signed_in
      ? await call('yt_channel', { channelId })
      : await call('web_channel_videos', { channelId });
    if (token !== state.viewToken) return;
    state.collection = { ...state.collection, ...(page || {}), loading: false, error: null };
  } catch (e) {
    if (token !== state.viewToken) return;
    state.collection = { ...state.collection, loading: false, error: errMessage(e) };
  }
  if (token === state.viewToken) render();
}

async function openPlaylist(playlistId) {
  if (!playlistId) return;
  if (state.view.name !== 'collection') state.backTo = state.view;
  const token = ++state.viewToken;
  state.collection = { kind: 'playlist', id: playlistId, title: '', subtitle: '', thumbnail: '', videos: [], loading: true, error: null };
  state.view = { name: 'collection' };
  hideSuggest();
  updateNav();
  render();
  try {
    const page = await call('yt_playlist', { playlistId });
    if (token !== state.viewToken) return;
    state.collection = { ...state.collection, ...(page || {}), loading: false, error: null };
  } catch (e) {
    if (token !== state.viewToken) return;
    state.collection = { ...state.collection, loading: false, error: errMessage(e) };
  }
  if (token === state.viewToken) render();
}

async function toggleSubscription() {
  const v = state.current;
  if (!v || !v.channel_id || state.subBusy) return;
  state.subBusy = true;
  updateSubscribeButton();
  try {
    const nowSubscribed = await call('yt_toggle_subscription', { channelId: v.channel_id });
    state.subscribed = !!nowSubscribed;
    state.subs.loaded = false;
    toast(nowSubscribed ? 'Вы подписались на канал' : 'Подписка отменена');
  } catch (e) {
    toast(errMessage(e), 'error');
  }
  state.subBusy = false;
  updateSubscribeButton();
}

/* ----------------------------------------------------- Google auth flow */

async function saveClient(signInAfter) {
  const idEl = document.getElementById('gclient-id');
  const secretEl = document.getElementById('gclient-secret');
  const clientId = idEl ? idEl.value.trim() : '';
  const clientSecret = secretEl ? secretEl.value.trim() : '';
  if (!clientId) { toast('Укажите Client ID', 'error'); if (idEl) idEl.focus(); return; }
  if (!clientSecret && !(state.auth && state.auth.has_secret)) { toast('Укажите Client secret', 'error'); if (secretEl) secretEl.focus(); return; }
  try {
    const status = await call('auth_set_client', { clientId, clientSecret: clientSecret || null });
    state.auth = status;
    state.authError = '';
    applyAuthUi();
    if (signInAfter) { await startGoogleSignIn(); return; }
    toast('OAuth-клиент сохранён');
    if (state.view.name === 'settings') render();
  } catch (e) {
    state.authError = errMessage(e);
    toast(errMessage(e), 'error');
    if (state.view.name === 'settings') render();
  }
}

async function startGoogleSignIn() {
  if (state.authBusy) return;
  state.authBusy = true;
  state.authError = '';
  if (state.view.name === 'settings') render();
  try {
    const status = await call('auth_sign_in');
    state.auth = status || state.auth;
    applyAuthUi();
    resetAccountCaches();
    toast(status && status.account ? `Google-аккаунт привязан: ${status.account.title}` : 'Вход выполнен');
  } catch (e) {
    state.authError = errMessage(e);
  }
  state.authBusy = false;
  if (state.view.name === 'settings') render();
  refreshData();
}

async function signOutGoogle() {
  if (state.authBusy) return;
  state.authBusy = true;
  if (state.view.name === 'settings') render();
  try {
    const status = await call('auth_sign_out');
    state.auth = status || { ...state.auth, signed_in: false, account: null };
    state.authError = '';
    resetAccountCaches();
    applyAuthUi();
    state.authBusy = false;
    toast('Выход выполнен');
    if (['subs', 'collection'].includes(state.view.name) || (state.view.name === 'library' && state.libraryTab === 'playlists')) {
      navigate({ name: 'home' });
    } else if (state.view.name === 'settings') {
      render();
    }
  } catch (e) {
    state.authBusy = false;
    state.authError = errMessage(e);
    if (state.view.name === 'settings') render();
    toast(errMessage(e), 'error');
  }
}

async function openExternalUrl(url) {
  try { await call('open_external', { url }); } catch (e) { toast(errMessage(e), 'error'); }
}

/* ------------------------------------------------------------- view: watch */

function viewWatch() {
  if (state.watchError) {
    return `<div class="watch">
      <button class="back-link" type="button" data-action="back">${icon('chevron-left')} Назад</button>
      <div class="notice error"><div class="notice-text">Не удалось открыть видео: ${esc(state.watchError)}</div><button class="btn ghost small" type="button" data-action="back">Назад</button></div>
    </div>`;
  }
  const v = state.current;
  if (!v || state.watchLoading) {
    return `<div class="watch"><div class="player sk"></div><div class="sk sk-line title" style="height:22px;width:58%;margin-top:20px"></div><div class="sk sk-line short" style="width:30%"></div></div>`;
  }
  const vs = state.videoState || {};
  const likeActive = !!vs.liked;
  const laterActive = !!vs.watch_later;
  const subLine = [v.views, v.published].filter(Boolean).join(' · ') || 'Видео YouTube';
  return `<div class="watch">
    <div class="watch-backdrop" aria-hidden="true"><div class="watch-backdrop-layer" style="background-image:url('${esc(v.thumbnail || '')}')"></div><div class="watch-backdrop-veil"></div></div>
    <button class="back-link" type="button" data-action="back">${icon('chevron-left')} Назад</button>
    <div class="watch-grid">
      <div class="watch-main">
        <div class="player" id="player-shell">
          <div class="player-frame" id="player-frame"></div>
          <div class="player-overlay" id="player-overlay"><div class="spinner"></div><span>Загрузка плеера…</span></div>
          <button class="local-fs-exit" id="local-fs-exit" type="button" data-action="toggle-fullscreen" title="Выйти из полноэкранного режима (Esc)" ${state.appFullscreen ? '' : 'hidden'}>${icon('x')}<span>Свернуть</span></button>
          <button class="player-fs-btn" id="player-fs-btn" type="button" data-action="toggle-fullscreen" title="${state.appFullscreen ? 'Свернуть (Esc)' : 'Во весь экран (F)'}" aria-label="Во весь экран">${icon('expand')}</button>
          ${state.miniActive ? `<div class="mini-inplayer"><div class="mini-inplayer-title">Видео играет в мини-плеере</div><div class="mini-inplayer-sub">Окно «vokTube — мини-плеер» остаётся поверх других окон. Закройте его или нажмите «Вернуть в окно».</div><button class="btn primary small" type="button" data-action="mini-return">${icon('pip')} Вернуть в окно</button></div>` : (state.videoEnded && !state.player ? `<div class="mini-inplayer"><div class="mini-inplayer-title">Видео закончилось</div><div class="mini-inplayer-sub">Автовоспроизведение выключено.</div><button class="btn ghost small" type="button" data-action="retry-player">${icon('refresh')} Смотреть снова</button></div>` : '')}
        </div>
        <h1 class="watch-title">${esc(v.title)}</h1>
        <div class="watch-meta">
          <div class="channel-chip">
            <span class="avatar">${esc(firstLetter(v.channel || v.title))}</span>
            <div>
              <div class="ch-name">${esc(v.channel || 'YouTube')}</div>
              <div class="ch-sub">${esc(subLine)}</div>
            </div>
            ${subscribeButtonHtml(v)}
          </div>
          <div class="watch-actions">
            <button class="action ${likeActive ? 'active' : ''}" id="btn-like" type="button" data-action="like" title="Нравится">${icon('heart')}<span>Нравится</span></button>
            <button class="action ${laterActive ? 'active' : ''}" id="btn-later" type="button" data-action="later" title="Смотреть позже">${icon('bookmark')}<span>${laterActive ? 'В списке' : 'Смотреть позже'}</span></button>
            <button class="action" type="button" data-action="add-queue" title="В очередь">${icon('plus')}<span>В очередь</span></button>
            <button class="action${state.theater ? ' active' : ''}" id="btn-theater" type="button" data-action="toggle-theater" title="Режим кинотеатра (T)">${icon('theater')}<span>Кинотеатр</span></button>
            <button class="action${state.appFullscreen ? ' active' : ''}" id="btn-fullscreen" type="button" data-action="toggle-fullscreen" title="Во весь экран приложения (F)">${icon('expand')}<span>${state.appFullscreen ? 'Свернуть' : 'Во весь экран'}</span></button>
            <button class="action${state.miniActive ? ' active' : ''}" id="btn-mini" type="button" data-action="mini-player" title="Мини-плеер — отдельное окно поверх других окон">${icon('pip')}<span>${state.miniActive ? 'Закрыть мини' : 'Мини-плеер'}</span></button>
            <select class="action rate-select" id="playback-rate" data-role="playback-rate" title="Скорость воспроизведения" aria-label="Скорость воспроизведения">${[0.5, 0.75, 1, 1.25, 1.5, 1.75, 2].map((r) => `<option value="${r}"${Math.abs(r - state.playbackRate) < 0.01 ? ' selected' : ''}>${r}×</option>`).join('')}</select>
            <button class="action icon-only" type="button" data-action="copy" title="Скопировать ссылку">${icon('link')}</button>
            <button class="action icon-only" type="button" data-action="external" title="Открыть на YouTube">${icon('external')}</button>
          </div>
        </div>
        ${v.description ? `<details class="desc"><summary>Описание</summary><div class="desc-body">${esc(v.description)}</div></details>` : ''}
      </div>
      <aside class="watch-side">
        <section class="side-block">
          <div class="side-head"><h2>Очередь</h2><span class="count" id="queue-count"></span></div>
          <div id="queue-mini"></div>
        </section>
        <section class="side-block">
          <div class="side-head"><h2>Похожие</h2></div>
          <div id="related-list" class="related"></div>
        </section>
      </aside>
    </div>
  </div>`;
}

function renderRelated() {
  const el = document.getElementById('related-list');
  if (!el) return;
  if (state.relatedLoading) {
    el.innerHTML = Array.from({ length: 6 }, () => `<div class="sk-side"><div class="sk sk-thumb-sm"></div><div class="sk-lines"><div class="sk sk-line"></div><div class="sk sk-line short"></div></div></div>`).join('');
    return;
  }
  if (state.relatedError) {
    el.innerHTML = `<div class="side-empty">Не удалось загрузить похожие: ${esc(state.relatedError)}<br><button class="btn ghost small" type="button" data-action="reload-related">${icon('refresh')} Повторить</button></div>`;
    return;
  }
  if (!state.related.length) {
    el.innerHTML = `<div class="side-empty">Похожих видео не нашлось.</div>`;
    return;
  }
  el.innerHTML = state.related.map((v) => sideVideoHtml(v)).join('');
}

function renderQueueMini() {
  const el = document.getElementById('queue-mini');
  const countEl = document.getElementById('queue-count');
  if (countEl) countEl.textContent = state.queue.length ? `В очереди: ${state.queue.length}` : '';
  if (!el) return;
  if (!state.queue.length) {
    el.innerHTML = `<div class="side-empty">Очередь пуста. Нажмите «В очередь», чтобы добавить следующее видео.</div>`;
    return;
  }
  el.innerHTML = state.queue.slice(0, 4).map((item) => {
    const r = resumeInfoFor(item.id);
    return sideVideoHtml(item, {
      action: 'play-queue', rowId: item.row_id, removeAction: 'queue-remove',
      extra: r ? `Продолжить с ${formatClock(r.position)}` : '',
    });
  }).join('') + (state.queue.length > 4 ? `<div class="side-empty">И ещё ${state.queue.length - 4} в очереди…</div>` : '');
}

function updateWatchButtons() {
  const vs = state.videoState || {};
  const like = document.getElementById('btn-like');
  if (like) like.classList.toggle('active', !!vs.liked);
  const later = document.getElementById('btn-later');
  if (later) {
    later.classList.toggle('active', !!vs.watch_later);
    const span = later.querySelector('span');
    if (span) span.textContent = vs.watch_later ? 'В списке' : 'Смотреть позже';
  }
}

/* ------------------------------------------------------------------ player */

function ensureYouTubeApi() {
  if (window.YT && window.YT.Player) return Promise.resolve();
  if (state.ytApiPromise) return state.ytApiPromise;
  state.ytApiPromise = new Promise((resolve, reject) => {
    let settled = false;
    const finish = (ok) => {
      if (settled) return;
      settled = true;
      if (ok) resolve();
      else reject(new Error('Не удалось загрузить API проигрывателя'));
    };
    window.onYouTubeIframeAPIReady = () => {
      if (window.YT && window.YT.Player) finish(true);
    };
    const script = document.createElement('script');
    script.src = 'https://www.youtube.com/iframe_api';
    script.async = true;
    script.onerror = () => finish(false);
    document.head.appendChild(script);
    const started = Date.now();
    const poll = setInterval(() => {
      if (window.YT && window.YT.Player) {
        clearInterval(poll);
        finish(true);
      } else if (Date.now() - started > 15000) {
        clearInterval(poll);
        finish(false);
      }
    }, 150);
  });
  state.ytApiPromise.catch(() => { state.ytApiPromise = null; });
  return state.ytApiPromise;
}

function setOverlay(html) {
  const el = document.getElementById('player-overlay');
  if (!el) return;
  if (!html) {
    el.hidden = true;
    el.innerHTML = '';
    return;
  }
  el.hidden = false;
  el.innerHTML = html;
}

function overlaySpinner(text) {
  return `<div class="spinner"></div><span>${esc(text)}</span>`;
}

function showPlayerError(message) {
  stopTick();
  state.videoEnded = false;
  setOverlay(`<span>${esc(message)}</span>
    <div class="overlay-actions">
      <button class="btn primary small" type="button" data-action="retry-player">${icon('refresh')} Повторить</button>
      <button class="btn ghost small" type="button" data-action="external">${icon('external')} Открыть на YouTube</button>
    </div>`);
}

function destroyPlayer() {
  stopTick();
  if (state.player) {
    try { state.player.destroy(); } catch (e) { /* ignore */ }
  }
  state.player = null;
  state.playerReady = false;
  const host = document.getElementById('player-frame');
  if (host) host.innerHTML = '';
}

function mountPlayer(video, startSeconds) {
  const host = document.getElementById('player-frame');
  if (!host) return;
  destroyPlayer();
  host.innerHTML = '';
  const div = document.createElement('div');
  div.id = 'yt-player';
  host.appendChild(div);
  setOverlay(overlaySpinner('Загрузка плеера…'));

  ensureYouTubeApi().then(() => {
    if (state.view.name !== 'watch' || !state.current || state.current.id !== video.id) return;
    if (!document.getElementById('yt-player')) return;
    try {
      state.player = new window.YT.Player('yt-player', {
        videoId: video.id,
        playerVars: {
          autoplay: 1,
          controls: 1,
          rel: 0,
          modestbranding: 1,
          playsinline: 1,
          fs: 0,
          iv_load_policy: 3,
          hl: 'ru',
          enablejsapi: 1,
          origin: window.location.origin,
          start: Math.max(0, Math.floor(startSeconds || 0)),
        },
        events: {
          onReady: onPlayerReady,
          onStateChange: onPlayerStateChange,
          onError: onPlayerError,
        },
      });
    } catch (e) {
      showPlayerError('Не удалось создать плеер. Попробуйте ещё раз.');
    }
  }).catch(() => {
    if (state.current && state.current.id === video.id) {
      showPlayerError('Не удалось загрузить проигрыватель YouTube. Проверьте подключение к интернету.');
    }
  });
}

function onPlayerReady() {
  state.playerReady = true;
  state.lastSavedAt = Date.now();
  setOverlay('');
  try { state.player.playVideo(); } catch (e) { /* autoplay may be blocked */ }
  applyPlaybackRate();
  startTick();
}

function onPlayerStateChange(e) {
  const S = window.YT.PlayerState;
  if (e.data === S.PLAYING) {
    state.videoEnded = false;
    setOverlay('');
    applyPlaybackRate();
    startTick();
  } else if (e.data === S.PAUSED) {
    stopTick();
    flushProgress();
  } else if (e.data === S.ENDED) {
    state.videoEnded = true;
    stopTick();
    onVideoEnded();
  }
}

function onPlayerError(e) {
  const code = e && e.data;
  let message = 'Ошибка воспроизведения.';
  if (code === 100) message = 'Видео удалено или недоступно.';
  else if (code === 101 || code === 150) message = 'Владелец запретил встраивание этого видео. Его можно открыть на YouTube.';
  else if (code === 2) message = 'Некорректная ссылка на видео.';
  else if (code === 5) message = 'Плеер не смог воспроизвести это видео. Попробуйте ещё раз.';
  showPlayerError(message);
}

function startTick() {
  stopTick();
  state.tickTimer = setInterval(() => {
    if (!state.player || !state.playerReady) return;
    try {
      const pos = state.player.getCurrentTime() || 0;
      const len = state.player.getDuration() || 0;
      const now = Date.now();
      if (now - state.lastSavedAt >= 5000) {
        state.lastSavedAt = now;
        saveProgress(pos, len);
      }
      syncRateFromPlayer();
    } catch (e) { /* player not ready */ }
  }, 1000);
}

function stopTick() {
  if (state.tickTimer) {
    clearInterval(state.tickTimer);
    state.tickTimer = null;
  }
}

function rememberProgress(videoId, pos, len) {
  const h = (state.history || []).find((x) => x && x.id === videoId);
  if (!h) return;
  h.position = pos;
  h.length = len || h.length || 0;
  h.finished = h.length > 0 && pos >= h.length - 1;
}

function saveProgress(pos, len) {
  const v = state.current;
  if (!v) return;
  call('history_progress', { videoId: v.id, position: pos || 0, length: len || 0 }).catch(() => {});
  rememberProgress(v.id, pos || 0, len || 0);
}

function flushProgress() {
  // A finished video is already stored at its end position; never let a late
  // "getCurrentTime()" call overwrite it with an earlier timestamp.
  if (state.videoEnded) return;
  if (state.player && state.playerReady) {
    try {
      saveProgress(state.player.getCurrentTime() || 0, state.player.getDuration() || 0);
    } catch (e) { /* ignore */ }
  }
}

/** What to play after the video ended (autoplay): next queue item or a related video. */
async function advanceAfterVideoEnded(v) {
  if (state.settings.autoplay !== '1') return;
  const stillHere = () => state.view.name === 'watch' && state.current && state.current.id === v.id;

  if (state.queue.length) {
    const next = state.queue[0];
    try {
      state.queue = await call('queue_remove', { rowId: next.row_id });
      updateQueueBadge();
    } catch (e) { /* ignore */ }
    if (!stillHere()) return;
    openVideo(videoFromRecord(next));
    return;
  }
  const related = (state.related || []).find((x) => x.id !== v.id);
  if (related && stillHere()) openVideo(related);
}

async function onVideoEnded() {
  const v = state.current;
  if (!v) return;
  try {
    const len = state.player ? state.player.getDuration() || 0 : 0;
    const pos = len > 0 ? len : state.player ? state.player.getCurrentTime() || 0 : 0;
    await call('history_progress', { videoId: v.id, position: pos, length: len });
    rememberProgress(v.id, pos, len);
  } catch (e) { /* ignore */ }
  await advanceAfterVideoEnded(v);
}

/* -------------------------------------------------------------- open video */

async function openVideo(input) {
  const initial = typeof input === 'string' ? { id: input } : { ...input };
  const targetId = initial.id;
  if (!targetId) return;

  // Opening a video in the main window takes playback back from the mini window.
  if (state.miniOpen) {
    state.miniOpen = false;
    state.miniActive = false;
    try { await call('mini_close'); } catch (e) { /* ignore */ }
  }

  const wasWatch = state.view.name === 'watch';
  if (wasWatch) {
    flushProgress();
    stopTick();
    destroyPlayer();
  } else {
    state.backTo = state.view;
  }

  const token = ++state.viewToken;
  let video = videoFromRecord(initial);
  if (!video.id) video.id = targetId;

  state.current = video;
  state.videoState = null;
  state.subscribed = null;
  state.subBusy = false;
  const wasFullscreenReset = state.appFullscreen;
  state.appFullscreen = false;
  viewEl.style.overflow = '';
  const appElReset = document.getElementById('app');
  if (appElReset) appElReset.classList.remove('local-fs');
  if (wasFullscreenReset) setWindowFullscreen(false);
  state.videoEnded = false;
  state.related = [];
  state.relatedLoading = true;
  state.relatedError = null;
  state.watchError = null;
  state.watchLoading = true;
  state.view = { name: 'watch' };
  hideSuggest();
  updateNav();
  render();

  if (!video.title) {
    try {
      const meta = await call('fetch_video', { id: targetId });
      if (token !== state.viewToken) return;
      video = videoFromRecord(meta);
      video.id = targetId;
      state.current = video;
    } catch (e) {
      if (token !== state.viewToken) return;
      state.watchLoading = false;
      state.watchError = e.message || String(e);
      render();
      return;
    }
  }

  let vs = { watch_later: false, liked: false, position: 0, length: 0, finished: false };
  try {
    const [saved] = await Promise.all([
      call('video_state', { videoId: targetId }),
      call('history_touch', { video }).catch(() => {}),
    ]);
    if (token !== state.viewToken) return;
    vs = saved || vs;
  } catch (e) {
    if (token !== state.viewToken) return;
  }
  state.videoState = vs;
  state.watchLoading = false;
  render();

  const nearEnd = vs.length > 0 && vs.position >= vs.length - 3;
  const startSeconds = !vs.finished && !nearEnd && vs.position > 3 ? vs.position : 0;
  mountPlayer(video, startSeconds);
  loadRelated(token, targetId);
  if (state.auth.signed_in && video.channel_id) {
    call('yt_is_subscribed', { channelId: video.channel_id })
      .then((sub) => {
        if (token === state.viewToken && state.current && state.current.id === video.id) {
          state.subscribed = !!sub;
          updateSubscribeButton();
        }
      })
      .catch(() => {});
  }
}

function openVideoById(id) {
  const known = findVideo(id);
  openVideo(known || { id });
}

function findVideo(id) {
  const pools = [state.related, state.search.items, state.history, state.watchLater, state.liked, state.queue, state.current ? [state.current] : []];
  for (const pool of pools) {
    const hit = (pool || []).find((v) => v && v.id === id && v.title);
    if (hit) return videoFromRecord(hit);
  }
  return null;
}

async function loadRelated(token, videoId) {
  state.relatedLoading = true;
  state.relatedError = null;
  renderRelated();
  try {
    const items = await call('fetch_related', { videoId });
    if (token !== state.viewToken || !state.current || state.current.id !== videoId) return;
    state.related = items || [];
    state.relatedLoading = false;
  } catch (e) {
    if (token !== state.viewToken) return;
    state.related = [];
    state.relatedLoading = false;
    state.relatedError = e.message || String(e);
  }
  renderRelated();
}

/* ------------------------------------------------------------------ search */

async function runSearch(query) {
  const q = String(query || '').trim();
  if (!q) return;
  const videoId = youtubeUrlToId(q);
  if (videoId) {
    inputEl.value = '';
    updateClearButton();
    hideSuggest();
    openVideo({ id: videoId });
    return;
  }

  if (state.view.name === 'watch') {
    flushProgress();
    destroyPlayer();
  }
  state.backTo = null;
  state.search = { query: q, items: [], continuation: null, loading: true, loadingMore: false, error: null };
  inputEl.value = q;
  updateClearButton();
  hideSuggest();
  state.viewToken++;
  state.view = { name: 'search' };
  updateNav();
  render();
  const token = state.viewToken;
  try {
    const page = await call('search_videos', { query: q, continuation: null });
    if (token !== state.viewToken) return;
    state.search.items = page.items || [];
    state.search.continuation = page.continuation || null;
    state.search.loading = false;
    call('searches_list').then((list) => { state.searches = list || []; }).catch(() => {});
    render();
  } catch (e) {
    if (token !== state.viewToken) return;
    state.search.loading = false;
    state.search.error = e.message || String(e);
    render();
  }
}

async function loadMore() {
  const s = state.search;
  if (s.loadingMore || !s.continuation) return;
  const token = state.viewToken;
  s.loadingMore = true;
  render();
  try {
    const page = await call('search_videos', { query: s.query, continuation: s.continuation });
    if (token !== state.viewToken) return;
    const seen = new Set(s.items.map((v) => v.id));
    s.items = s.items.concat((page.items || []).filter((v) => !seen.has(v.id)));
    s.continuation = page.continuation || null;
    s.loadingMore = false;
    render();
  } catch (e) {
    if (token !== state.viewToken) return;
    s.loadingMore = false;
    toast('Не удалось загрузить ещё: ' + (e.message || e), 'error');
    render();
  }
}

/* ------------------------------------------------------ library mutations */

async function toggleLike() {
  const v = state.current;
  if (!v) return;
  try {
    const on = await call('toggle_liked', { video: v });
    state.videoState = { ...(state.videoState || {}), liked: on };
    updateWatchButtons();
    toast(on ? 'Добавлено в «Понравившиеся»' : 'Убрано из «Понравившихся»');
    refreshData();
  } catch (e) {
    toast('Ошибка: ' + (e.message || e), 'error');
  }
}

async function toggleLater() {
  const v = state.current;
  if (!v) return;
  try {
    const on = await call('toggle_watch_later', { video: v });
    state.videoState = { ...(state.videoState || {}), watch_later: on };
    updateWatchButtons();
    toast(on ? 'Добавлено в «Смотреть позже»' : 'Убрано из «Смотреть позже»');
    refreshData();
  } catch (e) {
    toast('Ошибка: ' + (e.message || e), 'error');
  }
}

async function addCurrentToQueue() {
  const v = state.current;
  if (!v) return;
  try {
    state.queue = await call('queue_add', { video: v });
    updateQueueBadge();
    renderQueueMini();
    toast('Добавлено в очередь');
  } catch (e) {
    toast('Не удалось добавить в очередь: ' + (e.message || e), 'error');
  }
}

async function removeQueueRow(rowId) {
  try {
    state.queue = await call('queue_remove', { rowId });
    updateQueueBadge();
    renderQueueMini();
    if (state.view.name === 'queue') render();
  } catch (e) {
    toast('Не удалось убрать: ' + (e.message || e), 'error');
  }
}

async function playQueueRow(rowId) {
  const item = state.queue.find((q) => q.row_id === rowId);
  if (!item) return;
  try {
    state.queue = await call('queue_remove', { rowId });
    updateQueueBadge();
  } catch (e) { /* ignore */ }
  const r = resumeInfoFor(item.id);
  openVideo(videoFromRecord(item));
  if (r) toast(`Продолжаем с ${formatClock(r.position)}`);
}

async function copyCurrentLink() {
  const v = state.current;
  if (!v) return;
  const ok = await copyText(`https://www.youtube.com/watch?v=${v.id}`);
  toast(ok ? 'Ссылка скопирована' : 'Не удалось скопировать ссылку', ok ? 'info' : 'error');
}

function toggleTheater() {
  if (state.view.name !== 'watch') return;
  state.theater = !state.theater;
  viewEl.querySelectorAll('.watch').forEach((el) => el.classList.toggle('theater', state.theater));
  const btn = document.getElementById('btn-theater');
  if (btn) btn.classList.toggle('active', state.theater);
  call('setting_set', { key: 'theater', value: state.theater ? '1' : '0' }).catch(() => {});
}

/** Window-level fullscreen toggle: in player fullscreen the app window must cover
 *  the whole monitor so the Windows taskbar disappears; our own layout stays. */
function setWindowFullscreen(on) {
  try {
    const tauriWindow = window.__TAURI__ && window.__TAURI__.window;
    if (!tauriWindow) return;
    const p = tauriWindow.getCurrentWindow().setFullscreen(!!on);
    if (p && p.catch) p.catch(() => {});
  } catch (e) { /* window API unavailable */ }
}

/** Fullscreen player: the player fills the app window; the window itself goes
 *  borderless fullscreen on the monitor (taskbar hidden), video stays 16:9. */
function toggleLocalFullscreen() {
  if (state.view.name !== 'watch') return;
  state.appFullscreen = !state.appFullscreen;
  viewEl.querySelectorAll('.watch').forEach((el) => el.classList.toggle('local-fullscreen', state.appFullscreen));
  const btn = document.getElementById('btn-fullscreen');
  if (btn) {
    btn.classList.toggle('active', state.appFullscreen);
    const span = btn.querySelector('span');
    if (span) span.textContent = state.appFullscreen ? 'Свернуть' : 'Во весь экран';
  }
  const exit = document.getElementById('local-fs-exit');
  if (exit) exit.hidden = !state.appFullscreen;
  const fsBtn = document.getElementById('player-fs-btn');
  if (fsBtn) {
    fsBtn.title = state.appFullscreen ? 'Свернуть (Esc)' : 'Во весь экран (F)';
    fsBtn.setAttribute('aria-label', state.appFullscreen ? 'Свернуть' : 'Во весь экран');
  }
  viewEl.style.overflow = state.appFullscreen ? 'hidden' : '';
  const appEl = document.getElementById('app');
  if (appEl) appEl.classList.toggle('local-fs', state.appFullscreen);
  setWindowFullscreen(state.appFullscreen);
}

/* ----------------------------------------------------- playback speed & keys */

const PLAYBACK_RATES = [0.5, 0.75, 1, 1.25, 1.5, 1.75, 2];

function applyPlaybackRate() {
  if (!state.player || !state.playerReady) return;
  try { state.player.setPlaybackRate(state.playbackRate || 1); } catch (e) { /* ignore */ }
}

function setPlaybackRateUI(rate) {
  const r = PLAYBACK_RATES.includes(rate) ? rate : 1;
  state.playbackRate = r;
  applyPlaybackRate();
  call('setting_set', { key: 'playbackRate', value: String(r) }).catch(() => {});
  const sel = document.getElementById('playback-rate');
  if (sel && Math.abs(parseFloat(sel.value) - r) > 0.001) sel.value = String(r);
  toast(`Скорость ${r}×`);
}

function syncRateFromPlayer() {
  if (!state.player || !state.playerReady) return;
  try {
    const r = state.player.getPlaybackRate();
    if (typeof r === 'number' && r > 0 && Math.abs(r - state.playbackRate) > 0.01 && PLAYBACK_RATES.includes(r)) {
      state.playbackRate = r;
      const sel = document.getElementById('playback-rate');
      if (sel) sel.value = String(r);
    }
  } catch (e) { /* ignore */ }
}

function playerKeyGuard(e) {
  const t = e.target;
  if (!t || !t.tagName) return { typing: false, control: false };
  const typing = t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable;
  const control = !!(t.closest && t.closest('button, a, select, [role="button"], [contenteditable="true"]'));
  return { typing, control };
}

function togglePlayPause() {
  if (!state.player || !state.playerReady) return;
  try {
    const S = window.YT.PlayerState;
    if (state.player.getPlayerState() === S.PLAYING) state.player.pauseVideo();
    else state.player.playVideo();
  } catch (e) { /* ignore */ }
}

function seekPlayerBy(delta) {
  if (!state.player || !state.playerReady) return;
  try {
    const cur = state.player.getCurrentTime() || 0;
    const len = state.player.getDuration() || 0;
    const target = Math.max(0, Math.min(len > 0 ? len - 1 : 1e9, cur + delta));
    state.player.seekTo(target, true);
    toast(`${delta > 0 ? '+5 с' : '−5 с'} · ${formatClock(target)}`);
  } catch (e) { /* ignore */ }
}

function togglePlayerMute() {
  if (!state.player || !state.playerReady) return;
  try {
    if (state.player.isMuted()) state.player.unMute(); else state.player.mute();
    toast(state.player.isMuted() ? 'Звук выключен' : 'Звук включён');
  } catch (e) { /* ignore */ }
}

function changePlayerVolume(delta) {
  if (!state.player || !state.playerReady) return;
  try {
    if (state.player.isMuted()) state.player.unMute();
    const cur = state.player.getVolume();
    const next = Math.max(0, Math.min(100, Math.round((cur || 0) + delta)));
    state.player.setVolume(next);
    toast(`Громкость ${next}%`);
  } catch (e) { /* ignore */ }
}

/* ---------------------------------------------------------------- mini player */

async function openMiniPlayer() {
  if (state.view.name !== 'watch' || !state.current) return;
  if (state.miniOpen) {
    call('mini_open', {
      videoId: state.current.id,
      title: state.current.title || '',
      start: state.videoState && state.videoState.position ? state.videoState.position : 0,
      rate: state.playbackRate || 1,
    }).catch(() => {});
    return;
  }
  if (!state.player || !state.playerReady) { toast('Плеер ещё загружается…'); return; }
  if (state.appFullscreen) toggleLocalFullscreen();
  const v = state.current;
  let pos = 0;
  let len = 0;
  try { pos = state.player.getCurrentTime() || 0; len = state.player.getDuration() || 0; } catch (e) { /* ignore */ }
  // Save the position first: the mini window continues exactly from here.
  try { await call('history_progress', { videoId: v.id, position: pos, length: len }); } catch (e) { /* ignore */ }
  rememberProgress(v.id, pos, len);
  stopTick();
  destroyPlayer();
  state.miniOpen = true;
  state.miniActive = true;
  render();
  try {
    await call('mini_open', { videoId: v.id, title: v.title || '', start: pos, rate: state.playbackRate || 1 });
  } catch (e) {
    state.miniOpen = false;
    state.miniActive = false;
    render();
    toast('Не удалось открыть мини-плеер: ' + (e.message || e), 'error');
    openVideo(v);
  }
}

function toggleMiniPlayer() {
  if (state.miniActive) { requestMiniClose(); return; }
  openMiniPlayer();
}

/** Asks the mini window to close; the main window resumes playback on `mini-closed`. */
function requestMiniClose() {
  if (!state.miniOpen) return;
  call('mini_close').catch(() => {});
}

async function onMiniClosed() {
  if (!state.miniOpen) return;
  state.miniOpen = false;
  const wasActive = state.miniActive;
  state.miniActive = false;
  if (!wasActive) {
    // The main window navigated away while the mini player was running:
    // just refresh history/queue data ("continue from" marks).
    try {
      await refreshData();
      if (['queue', 'library', 'home'].includes(state.view.name)) render();
    } catch (e) { /* ignore */ }
    return;
  }
  if (state.view.name !== 'watch' || !state.current) { render(); return; }
  const v = state.current;
  let vs = { position: 0, length: 0, finished: false };
  try { vs = (await call('video_state', { videoId: v.id })) || vs; } catch (e) { /* ignore */ }
  state.videoState = vs;
  const finished = !!vs.finished || (vs.length > 0 && vs.position >= vs.length - 3);
  if (finished) {
    state.videoEnded = true;
    render();
    if (state.settings.autoplay === '1') await advanceAfterVideoEnded(v);
    return;
  }
  // Back to the main window: re-open at the position saved by the mini player.
  openVideo({ ...v });
}

async function openCurrentExternal() {
  const v = state.current;
  if (!v) return;
  try {
    await call('open_external', { url: `https://www.youtube.com/watch?v=${v.id}` });
  } catch (e) {
    toast(e.message || String(e), 'error');
  }
}

async function setTheme(value) {
  const theme = value === 'light' ? 'light' : 'dark';
  state.settings.theme = theme;
  applyTheme();
  try { await call('setting_set', { key: 'theme', value: theme }); } catch (e) { /* ignore */ }
  render();
}

async function toggleAutoplay() {
  const next = state.settings.autoplay === '1' ? '0' : '1';
  state.settings.autoplay = next;
  try { await call('setting_set', { key: 'autoplay', value: next }); } catch (e) { /* ignore */ }
  render();
}

/* ----------------------------------------------------- customization (0.4) */

function clampInt(value, min, max, fallback) {
  const n = parseInt(value, 10);
  if (!Number.isFinite(n)) return fallback;
  return Math.max(min, Math.min(max, n));
}

function hexToRgb(hex) {
  const m = /^#?([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(String(hex || ''));
  if (!m) return null;
  return [parseInt(m[1], 16), parseInt(m[2], 16), parseInt(m[3], 16)];
}

function mixHex(a, b, t) {
  const A = hexToRgb(a);
  const B = hexToRgb(b);
  if (!A || !B) return a;
  const c = A.map((v, i) => Math.round(v + (B[i] - v) * t));
  return '#' + c.map((v) => v.toString(16).padStart(2, '0')).join('');
}

/** Applies accent, glass transparency, own background, sidebar width, card
 *  density and UI scale from state.settings. Pure DOM/CSS — no re-render. */
function applyAppearance() {
  const root = document.documentElement;
  const s = state.settings || {};
  const light = root.dataset.theme === 'light';

  // accent colour (empty = theme default)
  const accent = /^#[0-9a-f]{6}$/i.test(s.accent || '') ? s.accent : '';
  const accentVars = ['--accent', '--accent-solid', '--accent-solid-hover', '--accent-soft', '--accent-border'];
  if (accent) {
    const rgb = hexToRgb(accent);
    root.style.setProperty('--accent', accent);
    root.style.setProperty('--accent-solid', mixHex(accent, '#000000', 0.16));
    root.style.setProperty('--accent-solid-hover', mixHex(accent, '#ffffff', 0.14));
    root.style.setProperty('--accent-soft', `rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, ${light ? 0.13 : 0.16})`);
    root.style.setProperty('--accent-border', `rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, 0.46)`);
  } else {
    accentVars.forEach((v) => root.style.removeProperty(v));
  }

  // glass transparency: 0..100 -> --t .60..1.05 (higher = more see-through)
  const tr = clampInt(s.transparency, 0, 100, 67);
  root.style.setProperty('--t', (0.6 + (tr / 100) * 0.45).toFixed(3));

  // own background (colour or image) behind the glass
  const bgEl = document.getElementById('custom-bg');
  const mode = s.bgMode === 'color' || s.bgMode === 'image' ? s.bgMode : 'default';
  const img = /^data:image\//.test(s.bgImage || '') ? s.bgImage : '';
  const color = /^#[0-9a-f]{6}$/i.test(s.bgColor || '') ? s.bgColor : '#161618';
  let active = false;
  if (bgEl) {
    if (mode === 'image' && img) {
      // The photo is blurred, and the blur radius follows the glass
      // transparency: the clearer the glass, the stronger the blur.
      bgEl.style.backgroundColor = 'transparent';
      bgEl.style.setProperty('--bg-image', 'url("' + img + '")');
      bgEl.style.setProperty('--bg-blur', (tr * 0.32).toFixed(1) + 'px');
      // Compensate the glow of a blurred photo: the blurrier it gets, the more
      // its brightness is pulled down (100% -> -35%, 67% -> -23%, 0% -> 0%),
      // so the background does not get brighter as the blur grows.
      bgEl.style.setProperty('--bg-dim', (1 - (tr / 100) * 0.35).toFixed(3));
      active = true;
    } else if (mode === 'color') {
      bgEl.style.removeProperty('--bg-image');
      bgEl.style.removeProperty('--bg-blur');
      bgEl.style.removeProperty('--bg-dim');
      bgEl.style.backgroundColor = color;
      active = true;
    } else {
      bgEl.style.removeProperty('--bg-image');
      bgEl.style.removeProperty('--bg-blur');
      bgEl.style.removeProperty('--bg-dim');
      bgEl.style.backgroundColor = 'transparent';
    }
  }
  root.classList.toggle('has-custom-bg', active);

  // layout: sidebar width, card density, whole-UI zoom
  root.style.setProperty('--sb-w', clampInt(s.sidebarWidth, 180, 300, 224) + 'px');
  root.dataset.density = ['compact', 'normal', 'roomy'].includes(s.density) ? s.density : 'normal';
  try {
    const wv = window.__TAURI__ && window.__TAURI__.webview;
    if (wv && wv.getCurrentWebview) {
      const cur = wv.getCurrentWebview();
      if (cur && cur.setZoom) {
        const p = cur.setZoom(clampInt(s.uiScale, 85, 125, 100) / 100);
        if (p && p.catch) p.catch(() => {});
      }
    }
  } catch (e) { /* zoom is optional */ }
}

const settingSaveTimers = {};
/** Saves a setting from a live control (slider/colour picker) with debounce. */
function saveSetting(key, value) {
  state.settings[key] = value;
  clearTimeout(settingSaveTimers[key]);
  settingSaveTimers[key] = setTimeout(() => {
    call('setting_set', { key, value }).catch(() => {});
  }, 200);
}

async function saveSettingNow(key, value) {
  state.settings[key] = value;
  try { await call('setting_set', { key, value }); } catch (e) { /* ignore */ }
}

function handleSettingInput(el) {
  const key = el.dataset.setting;
  if (!key) return;
  let value = el.value;
  if (key === 'transparency') value = String(clampInt(value, 0, 100, 67));
  else if (key === 'sidebarWidth') value = String(clampInt(value, 180, 300, 224));
  else if (key === 'uiScale') value = String(clampInt(value, 85, 125, 100));
  else if (key === 'accent') value = /^#[0-9a-f]{6}$/i.test(value) ? value : '';
  else if (key === 'bgColor') value = /^#[0-9a-f]{6}$/i.test(value) ? value : '#161618';
  else return;
  saveSetting(key, value);
  applyAppearance();
  const row = el.closest('.setting-row');
  const val = row && row.querySelector('.range-val');
  if (val) val.textContent = key === 'sidebarWidth' ? value + ' px' : value + '%';
}

async function setAccent(value) {
  const hex = /^#[0-9a-f]{6}$/i.test(value || '') ? value : '';
  await saveSettingNow('accent', hex);
  applyAppearance();
  render();
}

async function setBgMode(mode) {
  const m = mode === 'color' || mode === 'image' ? mode : 'default';
  await saveSettingNow('bgMode', m);
  applyAppearance();
  render();
}

async function setDensity(value) {
  const d = ['compact', 'normal', 'roomy'].includes(value) ? value : 'normal';
  await saveSettingNow('density', d);
  applyAppearance();
  render();
}

/** Reads an image file, downscales it to <= 1920 px and returns a JPEG data URL. */
function imageToDataUrl(file) {
  return new Promise((resolve, reject) => {
    const url = URL.createObjectURL(file);
    const img = new Image();
    img.onload = () => {
      try {
        const max = 1920;
        const scale = Math.min(1, max / Math.max(img.naturalWidth || img.width, img.naturalHeight || img.height));
        const w = Math.max(1, Math.round((img.naturalWidth || img.width) * scale));
        const h = Math.max(1, Math.round((img.naturalHeight || img.height) * scale));
        const canvas = document.createElement('canvas');
        canvas.width = w;
        canvas.height = h;
        const ctx = canvas.getContext('2d');
        ctx.fillStyle = '#111112';
        ctx.fillRect(0, 0, w, h);
        ctx.drawImage(img, 0, 0, w, h);
        URL.revokeObjectURL(url);
        resolve(canvas.toDataURL('image/jpeg', 0.82));
      } catch (e) {
        URL.revokeObjectURL(url);
        reject(e);
      }
    };
    img.onerror = () => { URL.revokeObjectURL(url); reject(new Error('image')); };
    img.src = url;
  });
}

async function onBackgroundFile(file) {
  if (!file) return;
  if (!/^image\//.test(file.type || '')) { toast('Нужен файл изображения (JPG, PNG, WebP)', 'error'); return; }
  try {
    toast('Готовим фон…');
    const dataUrl = await imageToDataUrl(file);
    state.settings.bgImage = dataUrl;
    state.settings.bgMode = 'image';
    applyAppearance();
    await saveSettingNow('bgImage', dataUrl);
    await saveSettingNow('bgMode', 'image');
    render();
    toast('Фон обновлён');
  } catch (e) {
    toast('Не удалось загрузить изображение', 'error');
  }
}

async function resetAppearance() {
  const defaults = {
    theme: 'dark', accent: '', transparency: '67', bgMode: 'default', bgColor: '#161618',
    bgImage: '', sidebarWidth: '224', density: 'normal', uiScale: '100',
  };
  for (const key of Object.keys(defaults)) {
    const value = defaults[key];
    state.settings[key] = value;
    try { await call('setting_set', { key, value }); } catch (e) { /* ignore */ }
  }
  applyTheme();
  render();
  toast('Оформление сброшено');
}

async function clearHistoryWithConfirm() {
  const ok = await confirmDialog({
    title: 'Очистить историю?',
    text: 'Все записи о просмотре и сохранённые позиции будут удалены. Закладки и очередь останутся.',
    confirmLabel: 'Очистить',
  });
  if (!ok) return;
  try {
    await call('history_clear');
    await refreshData();
    if (state.view.name === 'library' || state.view.name === 'home') render();
    toast('История очищена');
  } catch (e) {
    toast('Не удалось очистить историю: ' + (e.message || e), 'error');
  }
}

async function clearQueueWithConfirm() {
  const ok = await confirmDialog({
    title: 'Очистить очередь?',
    text: 'Все добавленные в очередь видео будут убраны. Текущее видео продолжит играть.',
    confirmLabel: 'Очистить',
  });
  if (!ok) return;
  try {
    await call('queue_clear');
    state.queue = [];
    updateQueueBadge();
    render();
    toast('Очередь очищена');
  } catch (e) {
    toast('Не удалось очистить очередь: ' + (e.message || e), 'error');
  }
}

/* ------------------------------------------------------------------ actions */

async function handleAction(action, el) {
  const rowId = el && el.dataset.rowId != null ? Number(el.dataset.rowId) : null;
  const videoId = el && el.dataset.videoId;
  switch (action) {
    case 'back': goBack(); break;
    case 'like': toggleLike(); break;
    case 'later': toggleLater(); break;
    case 'add-queue': addCurrentToQueue(); break;
    case 'copy': copyCurrentLink(); break;
    case 'external': openCurrentExternal(); break;
    case 'mini-player': toggleMiniPlayer(); break;
    case 'mini-return': requestMiniClose(); break;
    case 'retry-player': if (state.current) openVideo(state.current); break;
    case 'reload-related': if (state.current) loadRelated(state.viewToken, state.current.id); break;

    case 'remove-history':
      try {
        await call('history_remove', { videoId });
        await refreshData();
        if (state.view.name === 'library') render();
        toast('Удалено из истории');
      } catch (e) { toast('Ошибка: ' + (e.message || e), 'error'); }
      break;
    case 'remove-later': {
      try {
        const v = findVideo(videoId);
        if (v) await call('toggle_watch_later', { video: v });
        await refreshData();
        if (state.view.name === 'library') render();
        toast('Убрано из «Смотреть позже»');
      } catch (e) { toast('Ошибка: ' + (e.message || e), 'error'); }
      break;
    }
    case 'remove-liked': {
      try {
        const v = findVideo(videoId);
        if (v) await call('toggle_liked', { video: v });
        await refreshData();
        if (state.view.name === 'library') render();
        toast('Убрано из «Понравившихся»');
      } catch (e) { toast('Ошибка: ' + (e.message || e), 'error'); }
      break;
    }
    case 'clear-history': clearHistoryWithConfirm(); break;
    case 'clear-queue': clearQueueWithConfirm(); break;
    case 'library-tab': navigate({ name: 'library', tab: el.dataset.tab }); break;
    case 'open-library': navigate({ name: 'library', tab: el.dataset.tab }); break;
    case 'search-topic': runSearch(el.dataset.query); break;
    case 'retry-search': runSearch(state.search.query); break;
    case 'load-more': loadMore(); break;
    case 'play-queue': if (rowId != null) playQueueRow(rowId); break;
    case 'queue-remove': if (rowId != null) removeQueueRow(rowId); break;
    case 'set-theme': setTheme(el.dataset.value); break;
    case 'set-accent': setAccent(el.dataset.value || ''); break;
    case 'set-bg-mode': setBgMode(el.dataset.value); break;
    case 'set-density': setDensity(el.dataset.value); break;
    case 'reset-appearance': resetAppearance(); break;
    case 'toggle-autoplay': toggleAutoplay(); break;
    case 'subs-tab': state.subs.tab = el.dataset.tab === 'channels' ? 'channels' : 'feed'; render(); break;
    case 'retry-subs': loadSubs(true); break;
    case 'retry-playlists': loadPlaylists(true); break;
    case 'open-channel': openChannel(el.dataset.channelId); break;
    case 'open-playlist': openPlaylist(el.dataset.playlistId); break;
    case 'retry-collection': retryCollection(); break;
    case 'toggle-sub': toggleSubscription(); break;
    case 'open-account': navigate({ name: 'settings' }); break;
    case 'open-subs': navigate({ name: 'subs' }); break;
    case 'google-save-and-sign-in': saveClient(true); break;
    case 'google-save-client': saveClient(false); break;
    case 'google-sign-in': startGoogleSignIn(); break;
    case 'google-sign-out': signOutGoogle(); break;
    case 'open-gcp': openExternalUrl('https://console.cloud.google.com/'); break;
    case 'web-open': openYouTubeWindow(); break;
    case 'web-sign-out': signOutYouTubeWeb(); break;
    case 'refresh-home-feed': loadHomeFeed(true); break;
    case 'retry-home-feed': loadHomeFeed(true); break;
    case 'load-more-home': loadMoreHomeFeed(); break;
    case 'load-more-subs': loadMoreSubsFeed(); break;
    case 'toggle-theater': toggleTheater(); break;
    case 'toggle-fullscreen': toggleLocalFullscreen(); break;
    default: break;
  }
}

/* ------------------------------------------------------ search suggestions */

function updateClearButton() {
  if (clearBtn) clearBtn.hidden = !inputEl.value;
}

function showSuggest() {
  if (!suggestEl) return;
  const q = inputEl.value.trim().toLowerCase();
  const recents = state.searches.filter((s) => !q || s.toLowerCase().includes(q)).slice(0, 8);
  if (!recents.length) { hideSuggest(); return; }
  suggestEl.innerHTML = `<div class="suggest-head"><span>Недавние запросы</span><button type="button" data-suggest="clear">Очистить</button></div>` +
    recents.map((s) => `<div class="suggest-item" data-suggest-query="${esc(s)}">${icon('history')}<span class="suggest-query">${esc(s)}</span><button class="suggest-remove" type="button" data-suggest-remove="${esc(s)}" title="Убрать">${icon('x')}</button></div>`).join('');
  suggestEl.hidden = false;
}

function hideSuggest() {
  if (suggestEl) {
    suggestEl.hidden = true;
    suggestEl.innerHTML = '';
  }
}

function focusSearch() {
  if (!inputEl) return;
  inputEl.focus();
  inputEl.select();
  showSuggest();
}

/* ------------------------------------------------------------------- modal */

function confirmDialog({ title, text, confirmLabel = 'Очистить', danger = true }) {
  return new Promise((resolve) => {
    if (!modalRoot) { resolve(false); return; }
    modalRoot.innerHTML = `<div class="modal-backdrop">
      <div class="modal" role="dialog" aria-modal="true" aria-label="${esc(title)}">
        <h2>${esc(title)}</h2>
        <p>${esc(text)}</p>
        <div class="modal-actions">
          <button class="btn ghost" type="button" data-modal="cancel">Отмена</button>
          <button class="btn ${danger ? 'danger' : 'primary'}" type="button" data-modal="ok">${esc(confirmLabel)}</button>
        </div>
      </div>
    </div>`;
    const done = (value) => {
      modalRoot.innerHTML = '';
      resolve(value);
    };
    modalRoot.querySelector('[data-modal="cancel"]').addEventListener('click', () => done(false));
    modalRoot.querySelector('[data-modal="ok"]').addEventListener('click', () => done(true));
    modalRoot.querySelector('.modal-backdrop').addEventListener('click', (e) => {
      if (e.target === modalRoot.querySelector('.modal-backdrop')) done(false);
    });
    const okBtn = modalRoot.querySelector('[data-modal="ok"]');
    if (okBtn) okBtn.focus();
  });
}

/* ------------------------------------------------------------------ toasts */

function toast(message, type = 'info') {
  if (!toastsEl) return;
  const el = document.createElement('div');
  el.className = 'toast' + (type === 'error' ? ' error' : '');
  el.textContent = message;
  toastsEl.appendChild(el);
  setTimeout(() => {
    el.classList.add('out');
    setTimeout(() => el.remove(), 260);
  }, 2700);
}

/* ------------------------------------------------------------------ events */

function bindTitlebar() {
  const tauriWindow = window.__TAURI__ && window.__TAURI__.window;
  if (!tauriWindow) return;
  const appWindow = tauriWindow.getCurrentWindow();
  const minBtn = document.getElementById('win-min');
  const maxBtn = document.getElementById('win-max');
  const closeBtn = document.getElementById('win-close');
  if (minBtn) minBtn.addEventListener('click', () => appWindow.minimize());
  if (maxBtn) maxBtn.addEventListener('click', () => appWindow.toggleMaximize());
  if (closeBtn) closeBtn.addEventListener('click', () => appWindow.close());
  const sync = async () => {
    try {
      const maximized = await appWindow.isMaximized();
      const appEl = document.getElementById('app');
      if (appEl) appEl.classList.toggle('maximized', maximized);
      if (maxBtn) {
        maxBtn.title = maximized ? 'Восстановить' : 'Развернуть';
        const use = maxBtn.querySelector('use');
        if (use) use.setAttribute('href', maximized ? '#i-restore' : '#i-maximize');
      }
    } catch (e) { /* ignore */ }
  };
  window.addEventListener('resize', sync);
  sync();
}

function bindEvents() {
  /* navigation */
  document.querySelectorAll('.nav-item').forEach((btn) => {
    btn.addEventListener('click', () => {
      const nav = btn.dataset.nav;
      if (nav === 'home') navigate({ name: 'home' });
      else if (nav === 'search') {
        if (state.search.query) navigate({ name: 'search' });
        setTimeout(focusSearch, 0);
      } else if (nav === 'later' || nav === 'liked' || nav === 'history') navigate({ name: 'library', tab: nav });
      else if (nav === 'queue') navigate({ name: 'queue' });
      else if (nav === 'subs') navigate({ name: 'subs' });
      else if (nav === 'settings') navigate({ name: 'settings' });
    });
  });

  const accountChip = document.getElementById('account-chip');
  if (accountChip) accountChip.addEventListener('click', () => navigate({ name: 'settings' }));

  /* search form */
  const form = document.getElementById('search-form');
  form.addEventListener('submit', (e) => {
    e.preventDefault();
    runSearch(inputEl.value);
  });
  inputEl.addEventListener('input', () => {
    updateClearButton();
    showSuggest();
  });
  inputEl.addEventListener('focus', showSuggest);
  inputEl.addEventListener('blur', () => {
    setTimeout(() => { if (document.activeElement !== inputEl) hideSuggest(); }, 140);
  });
  clearBtn.addEventListener('click', () => {
    inputEl.value = '';
    updateClearButton();
    hideSuggest();
    inputEl.focus();
  });

  /* suggestion panel */
  suggestEl.addEventListener('pointerdown', async (e) => {
    e.preventDefault();
    const remove = e.target.closest('[data-suggest-remove]');
    if (remove) {
      const q = remove.getAttribute('data-suggest-remove');
      try {
        await call('search_remove', { query: q });
        state.searches = state.searches.filter((x) => x !== q);
        showSuggest();
      } catch (err) { /* ignore */ }
      return;
    }
    const clear = e.target.closest('[data-suggest="clear"]');
    if (clear) {
      try {
        await call('searches_clear');
        state.searches = [];
        hideSuggest();
      } catch (err) { /* ignore */ }
      return;
    }
    const item = e.target.closest('[data-suggest-query]');
    if (item) runSearch(item.getAttribute('data-suggest-query'));
  });

  document.addEventListener('pointerdown', (e) => {
    if (!e.target.closest || !e.target.closest('.searchbox')) hideSuggest();
  });

  /* delegated clicks inside the main view */
  viewEl.addEventListener('click', (e) => {
    const actionEl = e.target.closest('[data-action]');
    if (actionEl) {
      e.preventDefault();
      handleAction(actionEl.dataset.action, actionEl);
      return;
    }
    if (e.target.closest('button')) return;
    const target = e.target.closest('[data-video-id]');
    if (target) openVideoById(target.dataset.videoId);
  });

  /* appearance controls in the settings view (sliders, colour pickers, file) */
  viewEl.addEventListener('input', (e) => {
    const el = e.target.closest('[data-setting]');
    if (el) handleSettingInput(el);
  });
  viewEl.addEventListener('change', (e) => {
    const rateEl = e.target.closest('[data-role="playback-rate"]');
    if (rateEl) { setPlaybackRateUI(parseFloat(rateEl.value)); return; }
    const fileEl = e.target.closest('[data-role="bg-file"]');
    if (fileEl) {
      const f = fileEl.files && fileEl.files[0];
      if (f) onBackgroundFile(f);
      return;
    }
    const el = e.target.closest('[data-setting]');
    if (el) {
      handleSettingInput(el);
      if (el.dataset.setting === 'accent') render();
    }
  });

  /* infinite scroll: load the next page when the end of the list is near */
  let scrollTick = false;
  viewEl.addEventListener('scroll', () => {
    if (scrollTick) return;
    scrollTick = true;
    requestAnimationFrame(() => {
      scrollTick = false;
      if (viewEl.scrollTop + viewEl.clientHeight < viewEl.scrollHeight - 600) return;
      if (state.view.name === 'home' && state.webSession.signed_in) {
        const f = state.homeFeed;
        if (f.loaded && f.continuation && !f.loading && !f.loadingMore) loadMoreHomeFeed();
      } else if (state.view.name === 'subs' && state.subs.tab === 'feed') {
        const s = state.subs;
        if (s.feedContinuation && !s.feedLoading && !s.feedLoadingMore) loadMoreSubsFeed();
      } else if (state.view.name === 'search') {
        const s = state.search;
        if (s.items.length && s.continuation && !s.loading && !s.loadingMore) loadMore();
      }
    });
  });

  viewEl.addEventListener('keydown', (e) => {
    if (e.key !== 'Enter' && e.key !== ' ') return;
    const el = e.target.closest('.card, .side-video, .queue-item, .channel-card');
    if (!el || e.target !== el) return;
    e.preventDefault();
    if (el.dataset.action) handleAction(el.dataset.action, el);
    else if (el.dataset.videoId) openVideoById(el.dataset.videoId);
  });

  /* global keys */
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      if (state.appFullscreen && state.view.name === 'watch') {
        toggleLocalFullscreen();
        return;
      }
      if (modalRoot && modalRoot.firstElementChild) {
        const cancel = modalRoot.querySelector('[data-modal="cancel"]');
        if (cancel) cancel.click();
        return;
      }
      if (suggestEl && !suggestEl.hidden) hideSuggest();
      return;
    }
    if ((e.ctrlKey || e.metaKey) && (e.key === 'k' || e.key === 'K')) {
      e.preventDefault();
      focusSearch();
      return;
    }
    if (e.key === '/' && !e.ctrlKey && !e.metaKey && !e.altKey) {
      const t = e.target;
      const typing = t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable);
      if (!typing) {
        e.preventDefault();
        focusSearch();
      }
    }
    if ((e.code === 'KeyT' || e.key === 't' || e.key === 'T' || e.key === 'е' || e.key === 'Е') && !e.ctrlKey && !e.metaKey && !e.altKey) {
      const target = e.target;
      const typing = target && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.isContentEditable);
      if (!typing && state.view.name === 'watch') {
        e.preventDefault();
        toggleTheater();
      }
    }
    if ((e.code === 'KeyF' || e.key === 'f' || e.key === 'F' || e.key === 'а' || e.key === 'А' || e.key === 'F11') && !e.ctrlKey && !e.metaKey && !e.altKey) {
      const target = e.target;
      const typing = target && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.isContentEditable);
      if (!typing && state.view.name === 'watch') {
        e.preventDefault();
        toggleLocalFullscreen();
      }
    }
    if (state.view.name === 'watch' && !e.ctrlKey && !e.metaKey && !e.altKey) {
      const g = playerKeyGuard(e);
      if (!g.typing) {
        if (e.code === 'Space' || e.key === ' ') {
          if (!g.control) { e.preventDefault(); togglePlayPause(); }
        } else if (e.key === 'ArrowLeft' && !g.control) {
          e.preventDefault();
          seekPlayerBy(-5);
        } else if (e.key === 'ArrowRight' && !g.control) {
          e.preventDefault();
          seekPlayerBy(5);
        } else if (e.code === 'KeyM' || e.key === 'm' || e.key === 'M' || e.key === 'ь' || e.key === 'Ь') {
          e.preventDefault();
          togglePlayerMute();
        } else if (e.code === 'Equal' || e.code === 'NumpadAdd' || e.key === '+' || e.key === '=') {
          e.preventDefault();
          changePlayerVolume(5);
        } else if (e.code === 'Minus' || e.code === 'NumpadSubtract' || e.key === '-' || e.key === '_') {
          e.preventDefault();
          changePlayerVolume(-5);
        }
      }
    }
  });

  window.addEventListener('beforeunload', () => flushProgress());
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) flushProgress();
  });
}

/* -------------------------------------------------------------------- boot */

async function init() {
  viewEl = document.getElementById('view');
  inputEl = document.getElementById('search-input');
  suggestEl = document.getElementById('suggest');
  clearBtn = document.getElementById('search-clear');
  modalRoot = document.getElementById('modal-root');
  toastsEl = document.getElementById('toasts');
  applyTheme();
  bindTitlebar();
  bindEvents();
  const tauriEvents = window.__TAURI__ && window.__TAURI__.event;
  if (tauriEvents && tauriEvents.listen) {
    tauriEvents.listen('mini-closed', () => { onMiniClosed(); }).catch(() => {});
  }
  await refreshData();
  updateNav();
  render();
  loadHomeFeed();
  try {
    const startup = await call('startup_video');
    if (startup) openVideo({ id: startup });
  } catch (e) { /* ignore */ }
}

if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', init);
else init();
