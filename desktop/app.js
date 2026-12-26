// 桌面端应用外壳：一级视图（推荐图书 / 书架 / 后台设置）常驻 DOM 切换 + 阅读器全屏覆盖层。
// 旧 hash 路由做重定向：#/books→#/recommend、#/bookshelf→#/shelf、
// #/catalog→#/settings?tab=catalog、#/sources→#/settings?tab=sources。
import { call, isMockMode } from './lib/api.js';
import { toast, confirmDialog, escapeHtml } from './lib/ui.js';

// 一级视图：首次创建后常驻 DOM（hidden 切换），切换不重建、不丢滚动位置
const MAIN_VIEWS = {
  recommend: { title: '推荐图书', file: './pages/feed.js' },
  shelf: { title: '书架', file: './pages/shelf.js' },
  settings: { title: '后台设置', file: './pages/settings.js' },
};

// 覆盖层（全屏，不占一级导航）
const OVERLAY_VIEWS = {
  reader: { title: '阅读器', file: './pages/reader.js' },
};

const DEFAULT_VIEW = 'recommend';

// 旧路由重定向
const LEGACY_REDIRECTS = {
  books: 'recommend',
  bookshelf: 'shelf',
  catalog: 'settings?tab=catalog',
  sources: 'settings?tab=sources',
};

const sharedState = {
  openBook: null,
  lastRoute: null,
};

const view = document.getElementById('view');
const nav = document.getElementById('main-nav');

let overlayCleanup = null;
let seq = 0;
let currentHash = '';

function parseHash(rawHash) {
  const hash = String(rawHash || '').replace(/^#\/?/, '');
  const [pathPart, queryPart = ''] = hash.split('?');
  const segments = (pathPart || '').split('/').filter(Boolean);
  const name = (segments[0] || '').trim().toLowerCase();
  // 子路径（如 #/settings/reader）归入查询参数，便于常驻视图按「参数变化」重渲染；
  // 同时与已有的 ?tab=<子视图>（#/settings?tab=catalog）合并，互不覆盖。
  const query = new URLSearchParams(queryPart);
  if (segments.length > 1) {
    const sub = segments.slice(1).join('/').toLowerCase();
    if (!query.has('tab')) query.set('tab', sub);
  }
  return { name, query };
}

function setActiveNav(name) {
  if (!nav) return;
  for (const item of nav.querySelectorAll('[data-view]')) {
    const active = item.dataset.view === name;
    item.classList.toggle('active', active);
    if (active) item.setAttribute('aria-current', 'page');
    else item.removeAttribute('aria-current');
  }
}

function navigate(hash) {
  const target = String(hash || `#/${DEFAULT_VIEW}`);
  if (location.hash === target) {
    applyRoute({ force: true });
  } else {
    location.hash = target;
  }
}

const ctx = {
  call,
  toast: (message, type = 'info') => toast(message, type),
  confirmDialog: (message, options) => confirmDialog(message, options),
  navigate,
  state: sharedState,
};

function showViewError(message, retry) {
  if (!view) return;
  view.innerHTML = `
    <section class="page">
      <div class="empty error-state">
        <div class="empty-icon" aria-hidden="true">⚠️</div>
        <div class="empty-title">页面加载出错</div>
        <div class="empty-desc">${escapeHtml(message || '未知错误')}</div>
        ${retry ? '<div class="empty-action"><button type="button" class="btn btn-primary" data-retry>重新加载</button></div>' : ''}
      </div>
    </section>`;
  const btn = view.querySelector('[data-retry]');
  if (btn) btn.addEventListener('click', retry);
}

async function ensureMainView(name, query) {
  const def = MAIN_VIEWS[name];
  const hostId = `main-view-${name}`;
  let host = document.getElementById(hostId);
  if (host) {
    // 常驻视图：查询参数变化（如 #/settings?tab=catalog 切换二级子视图）时重新渲染该视图
    if (host._renderedQuery && host._renderedQuery.toString() !== query.toString()) {
      const render = await loadPageRender(def.file);
      if (render) {
        if (typeof host._cleanup === 'function') {
          try {
            host._cleanup();
          } catch (err) {
            console.warn('[app] 视图清理失败', err);
          }
          host._cleanup = null;
        }
        host.innerHTML = '';
        try {
          const result = await render(host, {
            ...ctx,
            route: name,
            params: query,
            query,
          });
          if (typeof result === 'function') host._cleanup = result;
        } catch (err) {
          console.error('[app] 视图重渲染失败', def.file, err);
        }
      }
    }
    host._renderedQuery = query;
    host.hidden = false;
    return host;
  }
  host = document.createElement('div');
  host.id = hostId;
  host.className = 'main-view';
  view.appendChild(host);

  const def2 = def;
  const render = await loadPageRender(def2.file);
  if (!render) {
    host.innerHTML = `<div class="empty"><div class="empty-icon">🧩</div><div class="empty-title">「${escapeHtml(def2.title)}」页面尚未实现</div></div>`;
    return host;
  }
  const pageCtx = {
    ...ctx,
    route: name,
    params: query,
    query,
  };
  try {
    const result = await render(host, pageCtx);
    if (typeof result === 'function') {
      host._cleanup = result;
    }
  } catch (err) {
    console.error('[app] 视图渲染失败', def2.file, err);
    host.innerHTML = `
      <div class="empty error-state">
        <div class="empty-icon">⚠️</div>
        <div class="empty-title">页面加载出错</div>
        <div class="empty-desc">${escapeHtml(err?.message || String(err))}</div>
      </div>`;
  }
  host._renderedQuery = query;
  return host;
}

async function loadPageRender(file) {
  try {
    const mod = await import(file);
    return mod?.render || mod?.default?.render || (typeof mod?.default === 'function' ? mod.default : null);
  } catch (err) {
    console.error('[app] 页面模块加载失败', file, err);
    return null;
  }
}

function hideAllMainViews() {
  for (const el of view.querySelectorAll('.main-view')) {
    el.hidden = true;
  }
}

function renderOverlay(name, query) {
  const def = OVERLAY_VIEWS[name];
  if (!def) return null;
  if (overlayCleanup) {
    try {
      overlayCleanup();
    } catch (err) {
      console.warn('[app] 覆盖层清理失败', err);
    }
    overlayCleanup = null;
  }
  const host = document.createElement('div');
  host.id = `overlay-view-${name}`;
  host.className = 'overlay-view';
  view.innerHTML = '';
  view.appendChild(host);
  const render = loadPageRender(def.file);
  render.then(async (r) => {
    if (!r) {
      host.innerHTML = `<div class="empty"><div class="empty-icon">🧩</div><div class="empty-title">「${escapeHtml(def.title)}」页面尚未实现</div></div>`;
      return;
    }
    const pageCtx = {
      ...ctx,
      route: name,
      params: query,
      query,
      onCleanup(fn) {
        overlayCleanup = fn;
      },
    };
    try {
      const result = await r(host, pageCtx);
      if (typeof result === 'function') overlayCleanup = result;
    } catch (err) {
      console.error('[app] 覆盖层渲染失败', def.file, err);
      host.innerHTML = `
        <div class="empty error-state">
          <div class="empty-icon">⚠️</div>
          <div class="empty-title">页面加载出错</div>
          <div class="empty-desc">${escapeHtml(err?.message || String(err))}</div>
        </div>`;
    }
  });
  return host;
}

async function applyRoute({ force = false } = {}) {
  if (!view) return;
  const raw = parseHash(location.hash);
  let { name, query } = raw;

  // 旧路由重定向
  if (LEGACY_REDIRECTS[name] && !OVERLAY_VIEWS[name]) {
    const target = LEGACY_REDIRECTS[name];
    history.replaceState(null, '', `#/${target}`);
    return applyRoute({ force: true });
  }

  if (!name) {
    history.replaceState(null, '', `#/${DEFAULT_VIEW}`);
    return applyRoute({ force: true });
  }

  if (!force && location.hash === currentHash) return;
  currentHash = location.hash;
  const mySeq = ++seq;

  const isOverlay = !!OVERLAY_VIEWS[name];
  const mainName = isOverlay ? sharedState.lastRoute || DEFAULT_VIEW : name;

  if (isOverlay) {
    // 阅读器：全屏覆盖层，隐藏一级视图，返回时恢复原视图与其滚动位置
    hideAllMainViews();
    document.title = `阅读器 · 每日书单`;
    setActiveNav(mainName);
    renderOverlay(name, query);
    return;
  }

  if (!MAIN_VIEWS[mainName]) {
    document.title = '页面不存在 · 每日书单';
    view.innerHTML = `
      <section class="page">
        <div class="empty">
          <div class="empty-icon" aria-hidden="true">🔍</div>
          <div class="empty-title">页面不存在（404）</div>
          <div class="empty-desc">没有找到「#/${escapeHtml(name)}」对应的视图。</div>
          <div class="empty-action"><button type="button" class="btn btn-primary" data-home>回到推荐图书</button></div>
        </div>
      </section>`;
    const btn = view.querySelector('[data-home]');
    if (btn) btn.addEventListener('click', () => navigate(`#/${DEFAULT_VIEW}`));
    return;
  }

  setActiveNav(mainName);
  document.title = `${MAIN_VIEWS[mainName].title} · 每日书单`;
  sharedState.lastRoute = mainName;
  hideAllMainViews();

  const host = await ensureMainView(mainName, query);
  if (mySeq !== seq) return;
  // 切回已创建的常驻视图：直接显示，滚动位置保持不变
  host.hidden = false;
}

async function loadAppMeta() {
  const metaEl = document.getElementById('app-meta');
  const badgeEl = document.getElementById('mode-badge');
  let info = null;
  try {
    const res = await call('app.info');
    if (res && res.ok) info = res;
  } catch (err) {
    console.warn('[app] app.info 失败', err);
  }
  const name = info?.name || '每日书单 Daily Books';
  const version = info?.version || '3.1.0';
  const year = new Date().getFullYear();
  if (metaEl) metaEl.textContent = `© ${year} ${name} · v${version}`;
  if (badgeEl) badgeEl.hidden = !isMockMode();
}

function boot() {
  if (!location.hash || location.hash === '#' || location.hash === '#/') {
    history.replaceState(null, '', `#/${DEFAULT_VIEW}`);
  }
  window.addEventListener('hashchange', () => applyRoute());
  loadAppMeta();
  applyRoute({ force: true });
}

boot();
