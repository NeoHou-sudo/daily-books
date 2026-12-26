// 设置：Z-Library、大模型、邮箱与 Magic Email、下载与格式、推荐参数、
// 阅读与 TTS、WebDAV 备份、本地备份、数据导入导出。
import {
  escapeHtml,
  safeUrl,
  toast,
  confirmDialog,
  loadingHtml,
  emptyHtml,
  errorHtml,
  spinnerHtml,
  formatBytes,
  formatDateTime,
} from '../lib/ui.js';

const SECTION_DEFS = [
  { id: 'reader', icon: '📖', nav: '阅读与听书', title: '阅读与听书', desc: '阅读主题 / 正文字号 / 行距，以及听书（TTS）音色、语速与自动下一章', group: 'reader' },
  { id: 'shelf-view', icon: '📚', nav: '书架样式', title: '书架样式', desc: '书架页的展示方式：iBooks 仿真书架或列表', group: 'reader' },
  { id: 'zlib', icon: '📚', nav: 'Z-Library', title: 'Z-Library 账号与入口', desc: '登录账号、查看每日下载额度、刷新入口地址与搜索测试', group: 'content' },
  { id: 'llm', icon: '🧠', nav: '大模型', title: '大模型', desc: '管理用于补充推荐理由的大模型服务商（OpenAI 兼容 / Anthropic）', group: 'content' },
  { id: 'mail', icon: '✉️', nav: '邮箱', title: '邮箱与 Magic Email', desc: '配置 SMTP / IMAP 邮箱账号，向 Z-Library 发送 Magic Email 获取最新入口', group: 'content' },
  { id: 'download', icon: '⬇️', nav: '下载格式', title: '下载与格式', desc: '设置默认下载目录、格式优先级与启用状态', group: 'data' },
  { id: 'recommend', icon: '🎯', nav: '推荐设置', title: '推荐参数', desc: '每日书单本数、探索比例与不感兴趣后的自动补位', group: 'data' },
  { id: 'taste-profile', icon: '🧬', nav: '口味画像', title: '口味画像', desc: '按标签维度汇总的口味偏好，来自历史「喜欢 / 不感兴趣」反馈', group: 'data' },
  { id: 'feed-layout', icon: '🧭', nav: '推荐页布局', title: '推荐页布局', desc: '推荐图书页的展示方式：瀑布流（错落封面）或经典对称卡片', group: 'data' },
  { id: 'data', icon: '📦', nav: '导入导出', title: '数据导入导出', desc: '导入书库快照 JSON，或导出完整离线数据包', group: 'data' },
  { id: 'local', icon: '🗂️', nav: '本地备份', title: '本地备份', desc: '立即备份、查看备份列表、恢复与清理过期备份', group: 'data' },
  { id: 'webdav', icon: '☁️', nav: 'WebDAV', title: 'WebDAV 备份', desc: '配置 WebDAV 远端、测试连接、上传与下载备份', group: 'data' },
];

/** 设置页四个分组：首页只渲染 4 个入口卡片，点击进入对应二级页。 */
const SETTINGS_GROUPS = [
  {
    id: 'reader',
    icon: '📖',
    title: '阅读体验',
    desc: '主题、字号、行距与书架样式，以及听书（TTS）设置。',
    sections: ['reader', 'shelf-view'],
  },
  {
    id: 'content',
    icon: '🔑',
    title: '内容与账号',
    desc: 'Z-Library 与邮箱账号、大模型服务商，以及线上书库、目录与书源入口。',
    sections: ['zlib', 'llm', 'mail'],
  },
  {
    id: 'data',
    icon: '🗄️',
    title: '数据',
    desc: '本机数据与导入导出、推荐设置、口味与反馈、备份与 WebDAV。',
    sections: ['download', 'recommend', 'taste-profile', 'feed-layout', 'data', 'local', 'webdav'],
  },
  {
    id: 'about',
    icon: 'ℹ️',
    title: '关于',
    desc: '版本号与项目仓库。',
    sections: [],
  },
];

const SECTION_BY_ID = Object.fromEntries(SECTION_DEFS.map((s) => [s.id, s]));

/** 二级子视图：复用现有页面模块（书库目录 / 书源管理），与四个分组页互不干扰。 */
const SUB_VIEW_DEFS = [
  { id: 'catalog', title: '书库目录', group: 'content', file: 'pages/catalog.js' },
  { id: 'sources', title: '书源管理', group: 'content', file: 'pages/sources.js' },
];

/** 各分组二级页需要真正渲染的分区：首页渲染四个入口卡片，其余分组页不渲染。 */
function sectionsOfGroup(groupId, groupIndex) {
  const group = SETTINGS_GROUPS[groupIndex];
  if (!group) return [];
  if (groupId === 'about') return [];
  return (group.sections || []).map((id) => SECTION_BY_ID[id]).filter(Boolean);
}

function groupTitleOf(groupId) {
  const group = SETTINGS_GROUPS.find((g) => g.id === groupId);
  return group ? group.title : '设置';
}

const FORMAT_META = {
  epub: '通用电子书格式，兼容性最好',
  azw3: 'Kindle 新版格式，排版精良',
  mobi: 'Kindle 旧版格式',
  pdf: '固定版式文档，扫描书常用',
  fb2: 'FictionBook，俄语书源常见',
  rtf: '富文本格式',
  docx: 'Word 文档',
  txt: '纯文本，体积最小',
};

const KNOWN_FORMATS = ['epub', 'azw3', 'mobi', 'pdf', 'fb2', 'rtf', 'docx', 'txt'];

/** 「关于」页的项目仓库地址。 */
const REPO_URL = 'https://github.com/NeoHou-sudo/daily-books';

function noticeHtml(msg) {
  if (!msg || !msg.text) return '';
  const type = ['success', 'error', 'info'].includes(msg.type) ? msg.type : 'info';
  return `<div class="inline-msg ${type}" role="${type === 'error' ? 'alert' : 'status'}">${escapeHtml(msg.text)}</div>`;
}

function compactDate() {
  const d = new Date();
  const p = (n) => String(n).padStart(2, '0');
  return `${d.getFullYear()}${p(d.getMonth() + 1)}${p(d.getDate())}`;
}

function fileBaseName(path) {
  return String(path || '').split(/[\\/]/).pop() || String(path || '');
}

export async function render(container, ctx) {
  const { call } = ctx;
  let alive = true;

  // ---------- 路由：#/settings（首页 4 个分组入口）→ 二级页 #/settings/<group> / #/settings?tab=<子视图> ----------
  // 文档根（index.html 所在目录）路径基准，避免 pages/settings.js 内的相对路径变成 pages/pages/…
  const base = (globalThis.document?.baseURI || '')
    .replace(/\?[^#]*/, '')
    .replace(/#.*$/, '')
    .replace(/[^/]*$/, '');
  const SUB_VIEWS = SUB_VIEW_DEFS.map((v) => ({ ...v, file: `${base}${v.file}` }));

  const hash = String(ctx.params?.get ? ctx.params.get('tab') || '' : ctx.params?.tab || '');
  const groupIndex = SETTINGS_GROUPS.findIndex((g) => g.id === hash);
  const subView = SUB_VIEWS.find((v) => v.id === hash);

  if (subView) {
    // 子视图：把现有页面模块渲染进容器，顶部提供返回设置首页的入口
    container.innerHTML = `
      <section class="page" aria-label="${escapeHtml(subView.title)}">
        <header class="page-head">
          <div class="page-head-main">
            <h1 class="page-title">${escapeHtml(subView.title)}</h1>
            <p class="page-sub">后台设置 · ${escapeHtml(groupTitleOf(subView.group))} · ${escapeHtml(subView.title)}（二级视图）</p>
          </div>
          <div class="page-actions">
            <button type="button" class="btn btn-primary" data-back-settings>返回设置首页</button>
          </div>
        </header>
        <div class="loading-state"><span class="loading-inline"><span class="spinner" aria-hidden="true"></span><span>正在打开「${escapeHtml(subView.title)}」…</span></span></div>
      </section>`;
    const backBtn = container.querySelector('[data-back-settings]');
    if (backBtn) backBtn.addEventListener('click', () => ctx.navigate('#/settings'));
    const host = container.querySelector('.loading-state');
    try {
      const mod = await import(subView.file);
      const pageRender = mod?.render || mod?.default?.render;
      if (typeof pageRender !== 'function') throw new Error('页面模块未提供 render');
      host.replaceWith(Object.assign(document.createElement('div'), { id: 'settings-subview' }));
      const el = document.getElementById('settings-subview');
      await pageRender(el, ctx);
    } catch (err) {
      console.error('[settings] 子视图加载失败', subView.file, err);
      host.innerHTML = errorHtml(err?.message || '子页面加载失败', { retryText: '重试' });
      const retry = host.querySelector('[data-retry]');
      if (retry) retry.addEventListener('click', () => ctx.navigate(`#/settings?tab=${subView.id}`));
    }
    return () => {
      alive = false;
    };
  }

  const activeGroup = SETTINGS_GROUPS[groupIndex] || SETTINGS_GROUPS[0];
  const activeGroupIndex = groupIndex < 0 ? 0 : groupIndex;
  const groupSections = sectionsOfGroup(activeGroup.id, activeGroupIndex);
  const isHome = groupIndex < 0;

  // ---------- 页面外壳 ----------
  const navHtml = SETTINGS_GROUPS.map(
    (g, i) => `<button type="button" class="chip${i === activeGroupIndex ? ' active' : ''}" data-group="${g.id}">${g.icon} ${escapeHtml(g.title)}</button>`,
  ).join('');

  const groupEntryHtml = SETTINGS_GROUPS.map(
    (g) => `
      <section class="card settings-section settings-group-entry" data-group-entry="${g.id}">
        <div class="section-head">
          <div class="section-icon" aria-hidden="true">${g.icon}</div>
          <div class="section-head-main">
            <h2 class="section-title">${escapeHtml(g.title)}</h2>
            <p class="section-desc">${escapeHtml(g.desc)}</p>
          </div>
          <div class="section-head-actions">
            <button type="button" class="btn btn-primary" data-group-enter="${g.id}">进入</button>
          </div>
        </div>
      </section>`,
  ).join('');

  const sectionsHtml = groupSections.map(
    (s) => `
      <section class="card settings-section" id="settings-${s.id}" data-section="${s.id}">
        <div class="section-head">
          <div class="section-icon" aria-hidden="true">${s.icon}</div>
          <div class="section-head-main">
            <h2 class="section-title">${escapeHtml(s.title)}</h2>
            <p class="section-desc">${escapeHtml(s.desc)}</p>
          </div>
        </div>
        <div class="section-body" id="body-${s.id}">
          <div class="loading-state"><span class="loading-inline"><span class="spinner" aria-hidden="true"></span><span>读取中…</span></span></div>
        </div>
      </section>`,
  ).join('');

  // 「关于」分组页正文：版本号（来自 app.info）与项目仓库链接
  const aboutHtml = `
    <div class="kv-grid">
      <div class="kv-item">
        <div class="kv-label">当前版本</div>
        <div class="kv-value"><span id="settings-about-version">读取中…</span></div>
      </div>
      <div class="kv-item">
        <div class="kv-label">应用名称</div>
        <div class="kv-value" id="settings-about-name">每日书单 Daily Books</div>
      </div>
    </div>
    <div class="sub-block">
      <div class="sub-title">项目仓库</div>
      <div class="row">
        <a class="link-pill primary" href="${escapeHtml(REPO_URL)}" target="_blank" rel="noopener noreferrer">在 GitHub 查看仓库<span class="ext-arrow" aria-hidden="true">↗</span></a>
      </div>
      <div class="field-hint">本应用为本地优先的离线阅读工具，账号密码、API Key 与邮箱授权码只保存在本机加密存储中。</div>
    </div>`;

  container.innerHTML = `
    <section class="page" aria-label="${isHome ? '设置' : escapeHtml(activeGroup.title)}">
      <header class="page-head">
        <div class="page-head-main">
          <h1 class="page-title">${isHome ? '设置' : escapeHtml(activeGroup.title)}</h1>
          <p class="page-sub">${isHome
            ? '按分组进入设置：阅读体验 / 内容与账号 / 数据 / 关于 · 所有修改保存后即时生效'
            : `后台设置 · ${escapeHtml(activeGroup.title)} · 所有修改保存后即时生效`}</p>
        </div>
        <div class="page-actions">
          ${isHome ? '' : '<button type="button" class="btn" data-back-settings>返回设置首页</button>'}
          ${isHome ? '' : `<button type="button" class="btn" data-subtab="catalog">书库目录</button>`}
          ${isHome ? '' : '<button type="button" class="btn" data-subtab="sources">书源管理</button>'}
        </div>
      </header>
      <nav class="settings-nav" aria-label="设置分组">${navHtml}</nav>
      ${isHome ? groupEntryHtml : sectionsHtml}
      ${activeGroup.id === 'about' ? `<section class="card settings-section" id="settings-about" data-section="about"><div class="section-body" id="body-about">${aboutHtml}</div></section>` : ''}
    </section>`;

  const navEl = container.querySelector('.settings-nav');
  if (navEl) {
    navEl.addEventListener('click', (ev) => {
      const btn = ev.target.closest('[data-group]');
      if (!btn) return;
      const target = container.querySelector(`[data-group-entry="${btn.dataset.group}"]`);
      if (!target) {
        ctx.navigate(`#/settings/${btn.dataset.group}`);
        return;
      }
      target.scrollIntoView({ behavior: 'smooth', block: 'start' });
    });
  }

  // 首页：点卡片或「进入」按钮进入对应分组二级页
  container.querySelectorAll('[data-group-enter]').forEach((btn) => {
    btn.addEventListener('click', () => ctx.navigate(`#/settings/${btn.dataset.groupEnter}`));
  });
  container.querySelectorAll('[data-group-entry]').forEach((card) => {
    card.addEventListener('click', (ev) => {
      if (ev.target.closest('[data-group-enter]')) return;
      ctx.navigate(`#/settings/${card.dataset.groupEntry}`);
    });
  });

  container.querySelectorAll('[data-subtab]').forEach((btn) => {
    btn.addEventListener('click', () => ctx.navigate(`#/settings?tab=${btn.dataset.subtab}`));
  });

  const backBtn = container.querySelector('[data-back-settings]');
  if (backBtn) backBtn.addEventListener('click', () => ctx.navigate('#/settings'));

  const body = (id) => container.querySelector(`#body-${id}`);

  // ====================================================================
  // 全局设置读取
  // ====================================================================
  let settings = null;
  let settingsLoading = true;
  let settingsError = '';

  async function loadSettings() {
    settingsLoading = true;
    settingsError = '';
    initDownloadFromSettings();
    initRecommendFromSettings();
    initReaderFromSettings();
    await initLayoutFromSettings();
    renderDownload();
    renderRecommend();
    renderReader();
    renderLayout();
    renderShelfView();
    const res = await call('settings.get');
    if (!alive) return;
    settingsLoading = false;
    if (!res.ok || !res.settings) {
      settingsError = res.error || '读取设置失败';
      renderDownload();
      renderRecommend();
      renderReader();
      renderLayout();
      renderShelfView();
      return;
    }
    settings = res.settings;
    initDownloadFromSettings();
    initRecommendFromSettings();
    initReaderFromSettings();
    await initLayoutFromSettings();
    renderDownload();
    renderRecommend();
    renderReader();
    renderLayout();
    renderShelfView();
    renderLocal();
  }

  // ====================================================================
  // (a) Z-Library
  // ====================================================================
  let zlibStatus = null;
  let zlibQuota = null;
  let zlibLoading = true;
  let zlibError = '';
  let zlibMsg = null;
  let zlibBusy = '';
  let zlibCandidates = [];
  const zlibSearch = { keyword: '', loading: false, cards: [], error: '', searched: false };

  async function loadZlib() {
    zlibLoading = true;
    zlibError = '';
    renderZlib();
    const [stRes, qRes] = await Promise.all([call('zlib.status'), call('zlib.quota')]);
    if (!alive) return;
    zlibLoading = false;
    if (!stRes.ok) {
      zlibError = stRes.error || '读取 Z-Library 状态失败';
      renderZlib();
      return;
    }
    zlibStatus = stRes;
    zlibQuota = qRes.ok ? qRes : (stRes.quota || null);
    renderZlib();
  }

  function zlibSearchResultHtml() {
    if (zlibSearch.loading) return loadingHtml('正在搜索 Z-Library…');
    if (zlibSearch.error) return `<div class="inline-msg error">${escapeHtml(zlibSearch.error)}</div>`;
    if (!zlibSearch.searched) return '<div class="muted">输入关键词后点击「搜索测试」，结果会显示在这里。</div>';
    if (!zlibSearch.cards.length) return '<div class="muted">没有找到相关书籍，换一个关键词试试。</div>';
    return `<div class="list-rows">${zlibSearch.cards
      .map((c) => {
        const href = safeUrl(c.url);
        return `
        <div class="list-row">
          <div class="list-row-main">
            <div class="list-row-title">${escapeHtml(c.title || '未命名')}<span class="muted" style="font-weight:400">${escapeHtml(c.author || '')}</span></div>
            <div class="list-row-sub">${[c.year, c.language, c.extension ? String(c.extension).toUpperCase() : '', c.filesize, Number(c.rating) ? `评分 ${Number(c.rating).toFixed(1)}` : '']
              .filter(Boolean)
              .map((x) => escapeHtml(String(x)))
              .join(' · ')}</div>
          </div>
          <div class="list-row-actions">
            ${href ? `<a class="link-pill primary" href="${escapeHtml(href)}" target="_blank" rel="noopener noreferrer">打开<span class="ext-arrow" aria-hidden="true">↗</span></a>` : ''}
          </div>
        </div>`;
      })
      .join('')}</div>`;
  }

  function renderZlib() {
    const root = body('zlib');
    if (!root) return;
    if (zlibLoading) {
      root.innerHTML = loadingHtml('正在读取 Z-Library 状态…');
      return;
    }
    if (zlibError) {
      root.innerHTML = errorHtml(zlibError, { retryText: '重试' });
      const btn = root.querySelector('[data-retry]');
      if (btn) btn.addEventListener('click', loadZlib);
      return;
    }
    const st = zlibStatus || {};
    const q = zlibQuota || st.quota || {};
    const configured = !!st.configured;
    const limit = Number(q.limit) || 0;
    const used = Number(q.used) || 0;
    const remaining = q.remaining !== undefined ? Number(q.remaining) : Math.max(0, limit - used);
    const pct = limit > 0 ? Math.min(100, Math.round((used / limit) * 100)) : 0;
    const sourceLabels = { mirror: '镜像站探测', eapi: 'EAPI', mail: 'Magic Email 回信', config: '手动配置', seed: '内置种子' };
    const sourceLabel = sourceLabels[st.address_source] || st.address_source || '未知';
    const address = st.address || '';
    const busy = !!zlibBusy;

    root.innerHTML = `
      <div class="kv-grid">
        <div class="kv-item">
          <div class="kv-label">账号状态</div>
          <div class="kv-value">${configured ? '<span class="pill-status on">已登录</span>' : '<span class="pill-status off">未登录</span>'}${configured && st.email ? `<span>${escapeHtml(st.email)}</span>` : ''}</div>
        </div>
        <div class="kv-item">
          <div class="kv-label">当前入口</div>
          <div class="kv-value mono break-all">${escapeHtml(address || '尚未获取')}</div>
        </div>
        <div class="kv-item">
          <div class="kv-label">入口来源</div>
          <div class="kv-value">${escapeHtml(sourceLabel)}</div>
        </div>
        <div class="kv-item">
          <div class="kv-label">今日下载额度</div>
          <div class="kv-value">${configured && limit > 0 ? `已用 ${used} / ${limit} · 剩余 ${remaining}` : (configured ? '未获取' : '登录后可用')}</div>
        </div>
      </div>
      ${configured && limit > 0
        ? `<div class="quota-line">
            <div class="progress" title="已用 ${used} / ${limit}"><div class="progress-bar" style="width:${pct}%"></div></div>
            <span class="muted">${escapeHtml(q.reset_text || '')}${q.checked_at ? ` · 更新于 ${escapeHtml(formatDateTime(q.checked_at))}` : ''}</span>
          </div>`
        : ''}
      ${noticeHtml(zlibMsg)}
      ${zlibCandidates.length
        ? `<div class="inline-msg info">候选入口：${zlibCandidates.map((c) => `<span class="mono">${escapeHtml(c)}</span>`).join(' · ')}</div>`
        : ''}

      <div class="sub-block">
        <div class="sub-title">账号登录</div>
        <form id="zlib-login-form" class="form-grid" autocomplete="off">
          <div class="field">
            <label for="zlib-email">Z-Library 邮箱</label>
            <input class="input" id="zlib-email" type="email" value="${escapeHtml(configured ? (st.email || '') : '')}" placeholder="you@example.com" autocomplete="username" />
          </div>
          <div class="field">
            <label for="zlib-password">密码</label>
            <input class="input" id="zlib-password" type="password" placeholder="${configured ? '重新登录时输入密码' : '请输入密码'}" autocomplete="current-password" />
          </div>
          <div class="form-actions field full">
            <button type="submit" class="btn btn-primary" ${busy ? 'disabled' : ''}>${zlibBusy === 'login' ? spinnerHtml('登录中…') : (configured ? '重新登录' : '登录')}</button>
            ${configured ? `<button type="button" class="btn" id="zlib-logout" ${busy ? 'disabled' : ''}>${zlibBusy === 'logout' ? spinnerHtml('退出中…') : '退出登录'}</button>` : ''}
            <button type="button" class="btn" id="zlib-refresh-addr" ${busy ? 'disabled' : ''}>${zlibBusy === 'addr' ? spinnerHtml('探测中…') : '刷新入口地址'}</button>
            <button type="button" class="btn btn-ghost" id="zlib-refresh-quota" ${busy ? 'disabled' : ''}>${zlibBusy === 'quota' ? spinnerHtml('刷新中…') : '刷新额度'}</button>
          </div>
        </form>
        <div class="field-hint" style="margin-top:8px">密码只保存在本机加密存储中，不会出现在设置或备份明文中。刷新入口会依次探测镜像并更新上面的地址。</div>
      </div>

      <div class="sub-block">
        <div class="sub-title">搜索测试</div>
        <form id="zlib-search-form" class="input-group">
          <input class="input" id="zlib-search-keyword" placeholder="输入书名 / 作者关键词，测试 Z-Library 搜索…" value="${escapeHtml(zlibSearch.keyword)}" />
          <button type="submit" class="btn" ${zlibSearch.loading ? 'disabled' : ''}>${zlibSearch.loading ? spinnerHtml('搜索中…') : '搜索测试'}</button>
        </form>
        <div class="test-result" id="zlib-search-result">${zlibSearchResultHtml()}</div>
      </div>`;

    const loginForm = root.querySelector('#zlib-login-form');
    if (loginForm) {
      loginForm.addEventListener('submit', async (ev) => {
        ev.preventDefault();
        if (zlibBusy) return;
        const email = (root.querySelector('#zlib-email')?.value || '').trim();
        const password = root.querySelector('#zlib-password')?.value || '';
        if (!email) {
          toast('请输入 Z-Library 邮箱', 'error');
          root.querySelector('#zlib-email')?.focus();
          return;
        }
        if (!password) {
          toast('请输入密码', 'error');
          root.querySelector('#zlib-password')?.focus();
          return;
        }
        zlibBusy = 'login';
        zlibMsg = null;
        renderZlib();
        const res = await call('zlib.login', { email, password });
        if (!alive) return;
        zlibBusy = '';
        if (!res.ok) {
          zlibMsg = { type: 'error', text: res.error || '登录失败' };
          toast(res.error || '登录失败', 'error');
          renderZlib();
          return;
        }
        zlibCandidates = [];
        zlibMsg = { type: 'success', text: `已登录：${res.email || email} · 入口 ${res.address || ''}` };
        toast('Z-Library 登录成功', 'success');
        await loadZlib();
      });
    }

    const logoutBtn = root.querySelector('#zlib-logout');
    if (logoutBtn) {
      logoutBtn.addEventListener('click', async () => {
        if (zlibBusy) return;
        const ok = await confirmDialog('退出后将无法使用 Z-Library 搜索与下载，确定退出登录吗？', {
          title: '退出 Z-Library',
          confirmText: '退出登录',
	  danger: true,
        });
        if (!ok || !alive) return;
        zlibBusy = 'logout';
        renderZlib();
        const res = await call('zlib.logout');
        if (!alive) return;
        zlibBusy = '';
        if (!res.ok) {
          zlibMsg = { type: 'error', text: res.error || '退出失败' };
          toast(res.error || '退出失败', 'error');
          renderZlib();
          return;
        }
        zlibCandidates = [];
        zlibSearch.cards = [];
        zlibSearch.searched = false;
        zlibSearch.error = '';
        zlibMsg = { type: 'success', text: '已退出 Z-Library 账号' };
        toast('已退出 Z-Library 账号', 'success');
        await loadZlib();
      });
    }

    const addrBtn = root.querySelector('#zlib-refresh-addr');
    if (addrBtn) {
      addrBtn.addEventListener('click', async () => {
        if (zlibBusy) return;
        zlibBusy = 'addr';
        zlibMsg = null;
        renderZlib();
        const res = await call('zlib.address.refresh', { method: 'auto' });
        if (!alive) return;
        zlibBusy = '';
        if (!res.ok) {
          zlibMsg = { type: 'error', text: res.error || '刷新入口失败' };
          toast(res.error || '刷新入口失败', 'error');
          renderZlib();
          return;
        }
        zlibCandidates = Array.isArray(res.candidates) ? res.candidates : [];
        const srcLabel = sourceLabels[res.source] || res.source || '';
        zlibMsg = { type: 'success', text: `入口已更新为 ${res.address}${srcLabel ? `（来源：${srcLabel}）` : ''}` };
        toast('Z-Library 入口已更新', 'success');
        await loadZlib();
      });
    }

    const quotaBtn = root.querySelector('#zlib-refresh-quota');
    if (quotaBtn) {
      quotaBtn.addEventListener('click', async () => {
        if (zlibBusy) return;
        zlibBusy = 'quota';
        renderZlib();
        const res = await call('zlib.quota');
        if (!alive) return;
        zlibBusy = '';
        if (!res.ok) {
          zlibMsg = { type: 'error', text: res.error || '刷新额度失败' };
          toast(res.error || '刷新额度失败', 'error');
          renderZlib();
          return;
        }
        zlibQuota = res;
        zlibMsg = { type: 'success', text: `额度已刷新：已用 ${res.used} / ${res.limit}，剩余 ${res.remaining}` };
        toast('下载额度已刷新', 'success');
        renderZlib();
      });
    }

    const searchForm = root.querySelector('#zlib-search-form');
    if (searchForm) {
      searchForm.addEventListener('submit', async (ev) => {
        ev.preventDefault();
        if (zlibSearch.loading) return;
        const keyword = (root.querySelector('#zlib-search-keyword')?.value || '').trim();
        if (!keyword) {
          toast('请输入搜索关键词', 'error');
          root.querySelector('#zlib-search-keyword')?.focus();
          return;
        }
        zlibSearch.keyword = keyword;
        zlibSearch.loading = true;
        zlibSearch.searched = false;
        zlibSearch.error = '';
        zlibSearch.cards = [];
        renderZlib();
        const res = await call('zlib.search', { keyword });
        if (!alive) return;
        zlibSearch.loading = false;
        zlibSearch.searched = true;
        if (!res.ok) {
          zlibSearch.error = res.error || '搜索失败';
          toast(res.error || '搜索失败', 'error');
        } else {
          zlibSearch.cards = Array.isArray(res.cards) ? res.cards : [];
        }
        renderZlib();
      });
    }
  }

  // ====================================================================
  // (b) 大模型
  // ====================================================================
  let llmProviders = [];
  let llmLoading = true;
  let llmError = '';
  let llmMsg = null;
  let llmEditing = null;
  let llmTestingId = '';
  let llmTestResults = {};
  let llmSaving = false;

  async function loadLlm() {
    llmLoading = true;
    llmError = '';
    renderLlm();
    const res = await call('llm.providers');
    if (!alive) return;
    llmLoading = false;
    if (!res.ok) {
      llmError = res.error || '读取服务商列表失败';
      renderLlm();
      return;
    }
    llmProviders = Array.isArray(res.providers) ? res.providers : [];
    renderLlm();
  }

  function llmEditingHtml() {
    const e = llmEditing;
    if (!e) return '';
    const isEdit = e.mode === 'edit';
    const keyPlaceholder = isEdit && e.has_key
      ? `已保存（${e.key_mask || '••••'}），留空保留原 Key`
      : 'sk-…（本地服务可留空）';
    return `
      <form id="llm-form" class="inline-form" autocomplete="off">
        <div class="inline-form-head">
          <span>${isEdit ? `编辑服务商：${escapeHtml(e.name || '')}` : '新增服务商'}</span>
        </div>
        <div class="form-grid">
          <div class="field">
            <label for="llm-name">名称</label>
            <input class="input" id="llm-name" value="${escapeHtml(e.name || '')}" placeholder="例如：DeepSeek / 本地 Ollama" />
          </div>
          <div class="field">
            <label for="llm-kind">接口类型</label>
            <select class="select" id="llm-kind">
              <option value="openai" ${e.kind === 'openai' ? 'selected' : ''}>OpenAI 兼容（/chat/completions）</option>
              <option value="anthropic" ${e.kind === 'anthropic' ? 'selected' : ''}>Anthropic（/v1/messages）</option>
            </select>
          </div>
          <div class="field">
            <label for="llm-base-url">接口地址 base_url</label>
            <input class="input" id="llm-base-url" value="${escapeHtml(e.base_url || '')}" placeholder="https://api.deepseek.com/v1" />
          </div>
          <div class="field">
            <label for="llm-model">模型名 model</label>
            <input class="input" id="llm-model" value="${escapeHtml(e.model || '')}" placeholder="deepseek-chat" />
          </div>
          <div class="field">
            <label for="llm-api-key">API Key</label>
            <input class="input" id="llm-api-key" type="password" value="${escapeHtml(e.api_key || '')}" placeholder="${escapeHtml(keyPlaceholder)}" autocomplete="new-password" />
            <div class="field-hint">${isEdit ? '留空表示保留原来的 Key；填写新值会覆盖。' : 'Key 加密保存在本机，不会明文显示。'}</div>
          </div>
          <div class="field">
            <label>启用状态</label>
            <label class="check-row" style="height:35px"><input type="checkbox" id="llm-enabled" ${e.enabled ? 'checked' : ''} /> 保存后立即启用该服务商</label>
            <div class="field-hint">启用后，会用它为今日书单补充推荐理由。</div>
          </div>
        </div>
        ${e.error ? `<div class="inline-msg error" style="margin-top:12px">${escapeHtml(e.error)}</div>` : ''}
        <div class="form-actions">
          <button type="submit" class="btn btn-primary" ${llmSaving ? 'disabled' : ''}>${llmSaving ? spinnerHtml('保存中…') : '保存服务商'}</button>
          <button type="button" class="btn" data-llm-cancel ${llmSaving ? 'disabled' : ''}>取消</button>
        </div>
      </form>`;
  }

  function renderLlm() {
    const root = body('llm');
    if (!root) return;
    if (llmLoading) {
      root.innerHTML = loadingHtml('正在读取大模型服务商…');
      return;
    }
    if (llmError) {
      root.innerHTML = errorHtml(llmError, { retryText: '重试' });
      const btn = root.querySelector('[data-retry]');
      if (btn) btn.addEventListener('click', loadLlm);
      return;
    }
    const enabledCount = llmProviders.filter((p) => p.enabled).length;
    const rows = llmProviders
      .map((p) => {
        const kindLabel = p.kind === 'anthropic' ? 'Anthropic' : 'OpenAI 兼容';
        const testing = llmTestingId === p.id;
        const testRes = llmTestResults[p.id];
        const testHtml = testing
          ? `<div class="test-result"><span class="loading-inline"><span class="spinner" aria-hidden="true"></span><span>正在连接 ${escapeHtml(p.model || '模型')}…</span></span></div>`
          : testRes
            ? `<div class="test-result"><div class="inline-msg ${testRes.ok ? 'success' : 'error'}">${escapeHtml(testRes.text)}</div></div>`
            : '';
        return `
          <div class="list-row">
            <div class="list-row-main">
              <div class="list-row-title">
                ${escapeHtml(p.name || '未命名服务商')}
                <span class="badge neutral">${escapeHtml(kindLabel)}</span>
                ${p.enabled ? '<span class="pill-status on">已启用</span>' : '<span class="pill-status off">已停用</span>'}
                ${p.has_key ? `<span class="tag">Key ${escapeHtml(p.key_mask || '已保存')}</span>` : '<span class="tag">未设置 Key</span>'}
              </div>
              <div class="list-row-sub">模型 <span class="mono">${escapeHtml(p.model || '—')}</span> · <span class="mono break-all">${escapeHtml(p.base_url || '—')}</span></div>
              ${testHtml}
            </div>
            <div class="list-row-actions">
              <button type="button" class="btn btn-sm" data-llm-test="${escapeHtml(String(p.id))}" ${testing || !!llmTestingId ? 'disabled' : ''}>${testing ? spinnerHtml('测试中…') : '测试'}</button>
              <button type="button" class="btn btn-sm" data-llm-toggle="${escapeHtml(String(p.id))}" data-next="${p.enabled ? '0' : '1'}" ${llmSaving ? 'disabled' : ''}>${p.enabled ? '停用' : '启用'}</button>
              <button type="button" class="btn btn-sm" data-llm-edit="${escapeHtml(String(p.id))}" ${llmSaving ? 'disabled' : ''}>编辑</button>
              <button type="button" class="btn btn-sm btn-danger" data-llm-delete="${escapeHtml(String(p.id))}" ${llmSaving ? 'disabled' : ''}>删除</button>
            </div>
          </div>`;
      })
      .join('');

    root.innerHTML = `
      <div class="row row-between" style="margin-bottom:10px">
        <span class="muted">共 ${llmProviders.length} 个服务商，已启用 ${enabledCount} 个。启用的服务商会用于补充今日书单的推荐理由。</span>
        <button type="button" class="btn btn-sm btn-primary" data-llm-add ${llmSaving ? 'disabled' : ''}>＋ 新增服务商</button>
      </div>
      ${llmProviders.length
        ? `<div class="list-rows">${rows}</div>`
        : emptyHtml({
            icon: '🧠',
            title: '还没有配置大模型服务商',
            desc: '添加 OpenAI 兼容或 Anthropic 服务商后，可用它补充推荐理由。也可以配置本地 Ollama，无需 API Key。',
            actionHtml: '<button type="button" class="btn btn-primary" data-llm-add>＋ 新增服务商</button>',
          })}
      ${llmEditingHtml()}
      ${noticeHtml(llmMsg)}`;

    root.onclick = async (ev) => {
      const addBtn = ev.target.closest('[data-llm-add]');
      if (addBtn) {
        if (llmSaving) return;
        llmEditing = {
          mode: 'new', id: '', name: '', kind: 'openai', base_url: '', model: '',
          enabled: llmProviders.filter((p) => p.enabled).length === 0, api_key: '', has_key: false, key_mask: '', error: '',
        };
        renderLlm();
        root.querySelector('#llm-name')?.focus();
        return;
      }
      const cancelBtn = ev.target.closest('[data-llm-cancel]');
      if (cancelBtn) {
        llmEditing = null;
        llmMsg = null;
        renderLlm();
        return;
      }
      const testBtn = ev.target.closest('[data-llm-test]');
      if (testBtn) {
        const attrId = testBtn.dataset.llmTest;
        const provider = llmProviders.find((x) => String(x.id) === String(attrId));
        const id = provider ? provider.id : attrId;
        if (llmTestingId) return;
        llmTestingId = attrId;
        delete llmTestResults[attrId];
        renderLlm();
        const res = await call('llm.provider.test', { id });
        if (!alive) return;
        llmTestingId = '';
        if (res.ok) {
          llmTestResults[attrId] = { ok: true, text: `测试通过 · 模型 ${res.model || '—'} · 耗时 ${res.elapsed ?? '—'}s · 回复：${res.reply || ''}` };
          toast('大模型连接测试通过', 'success');
        } else {
          llmTestResults[attrId] = { ok: false, text: `测试失败：${res.error || '未知错误'}` };
          toast(res.error || '连接测试失败', 'error');
        }
        renderLlm();
        return;
      }
      const toggleBtn = ev.target.closest('[data-llm-toggle]');
      if (toggleBtn) {
        if (llmSaving) return;
        const id = toggleBtn.dataset.llmToggle;
        const enabled = toggleBtn.dataset.next === '1';
        llmSaving = true;
        renderLlm();
        const res = await call('llm.provider.toggle', { id, enabled });
        if (!alive) return;
        llmSaving = false;
        if (!res.ok) {
          toast(res.error || '切换状态失败', 'error');
          renderLlm();
          return;
        }
        toast(enabled ? '服务商已启用' : '服务商已停用', 'success');
        await loadLlm();
        return;
      }
      const editBtn = ev.target.closest('[data-llm-edit]');
      if (editBtn) {
        if (llmSaving) return;
        const p = llmProviders.find((x) => String(x.id) === String(editBtn.dataset.llmEdit));
        if (!p) return;
        llmEditing = {
          mode: 'edit', id: p.id, name: p.name || '', kind: p.kind || 'openai', base_url: p.base_url || '',
          model: p.model || '', enabled: !!p.enabled, api_key: '', has_key: !!p.has_key, key_mask: p.key_mask || '', error: '',
        };
        renderLlm();
        root.querySelector('#llm-name')?.focus();
        return;
      }
      const delBtn = ev.target.closest('[data-llm-delete]');
      if (delBtn) {
        if (llmSaving) return;
        const p = llmProviders.find((x) => String(x.id) === String(delBtn.dataset.llmDelete));
        if (!p) return;
        const ok = await confirmDialog(`确定删除服务商「${p.name || p.id}」吗？删除后其 API Key 也会一并移除。`, {
          title: '删除大模型服务商', confirmText: '删除', danger: true,
        });
        if (!ok || !alive) return;
        llmSaving = true;
        renderLlm();
        const res = await call('llm.provider.delete', { id: p.id });
        if (!alive) return;
        llmSaving = false;
        if (!res.ok) {
          toast(res.error || '删除失败', 'error');
          renderLlm();
          return;
        }
        if (String(llmEditing?.id) === String(p.id)) llmEditing = null;
        delete llmTestResults[p.id];
        toast('服务商已删除', 'success');
        await loadLlm();
      }
    };

    root.onsubmit = async (ev) => {
      if (ev.target.id !== 'llm-form') return;
      ev.preventDefault();
      if (llmSaving || !llmEditing) return;
      const e = llmEditing;
      e.name = (root.querySelector('#llm-name')?.value || '').trim();
      e.kind = root.querySelector('#llm-kind')?.value || 'openai';
      e.base_url = (root.querySelector('#llm-base-url')?.value || '').trim();
      e.model = (root.querySelector('#llm-model')?.value || '').trim();
      e.api_key = root.querySelector('#llm-api-key')?.value || '';
      e.enabled = !!root.querySelector('#llm-enabled')?.checked;
      e.error = '';
      if (!e.name) { e.error = '请填写服务商名称'; renderLlm(); return; }
      if (!e.base_url) { e.error = '请填写接口地址 base_url'; renderLlm(); return; }
      if (!/^https?:\/\//i.test(e.base_url)) { e.error = '接口地址需以 http:// 或 https:// 开头'; renderLlm(); return; }
      if (!e.model) { e.error = '请填写模型名称 model'; renderLlm(); return; }
      llmSaving = true;
      renderLlm();
      const payload = { name: e.name, kind: e.kind, base_url: e.base_url, model: e.model, api_key: e.api_key, enabled: e.enabled };
      if (e.mode === 'edit') payload.id = e.id;
      const res = await call('llm.provider.save', payload);
      if (!alive) return;
      llmSaving = false;
      if (!res.ok) {
        llmEditing = { ...e, error: res.error || '保存失败' };
        renderLlm();
        return;
      }
      llmEditing = null;
      llmMsg = { type: 'success', text: `服务商已保存${res.id ? `（ID: ${res.id}）` : ''}` };
      toast('大模型服务商已保存', 'success');
      await loadLlm();
    };
  }

  // ====================================================================
  // (c) 邮箱与 Magic Email
  // ====================================================================
  let mailAccounts = [];
  let mailLoading = true;
  let mailError = '';
  let mailMsg = null;
  let mailEditing = null;
  let mailTestingId = '';
  let mailMagicId = '';
  let mailResults = {};
  let mailSaving = false;

  async function loadMail() {
    mailLoading = true;
    mailError = '';
    renderMail();
    const res = await call('mail.accounts');
    if (!alive) return;
    mailLoading = false;
    if (!res.ok) {
      mailError = res.error || '读取邮箱账号失败';
      renderMail();
      return;
    }
    mailAccounts = Array.isArray(res.accounts) ? res.accounts : [];
    renderMail();
  }

  function mailEditingHtml() {
    const e = mailEditing;
    if (!e) return '';
    const isEdit = e.mode === 'edit';
    return `
      <form id="mail-form" class="inline-form" autocomplete="off">
        <div class="inline-form-head"><span>${isEdit ? `编辑邮箱账号：${escapeHtml(e.name || '')}` : '新增邮箱账号'}</span></div>
        <div class="form-grid">
          <div class="field">
            <label for="mail-name">账号名称</label>
            <input class="input" id="mail-name" value="${escapeHtml(e.name || '')}" placeholder="例如：QQ 邮箱" />
          </div>
          <div class="field">
            <label for="mail-email">邮箱地址</label>
            <input class="input" id="mail-email" type="email" value="${escapeHtml(e.email || '')}" placeholder="you@example.com" />
          </div>
          <div class="field">
            <label for="mail-smtp-host">SMTP 服务器</label>
            <input class="input" id="mail-smtp-host" value="${escapeHtml(e.smtp_host || '')}" placeholder="smtp.qq.com" />
          </div>
          <div class="field">
            <label for="mail-smtp-port">SMTP 端口</label>
            <input class="input" id="mail-smtp-port" type="number" min="1" max="65535" value="${escapeHtml(String(e.smtp_port ?? 465))}" />
          </div>
          <div class="field">
            <label for="mail-imap-host">IMAP 服务器</label>
            <input class="input" id="mail-imap-host" value="${escapeHtml(e.imap_host || '')}" placeholder="imap.qq.com" />
          </div>
          <div class="field">
            <label for="mail-imap-port">IMAP 端口</label>
            <input class="input" id="mail-imap-port" type="number" min="1" max="65535" value="${escapeHtml(String(e.imap_port ?? 993))}" />
          </div>
          <div class="field">
            <label for="mail-password">授权码 / 密码</label>
            <input class="input" id="mail-password" type="password" value="${escapeHtml(e.password || '')}" placeholder="${isEdit && e.has_password ? '已保存（留空保留原授权码）' : '邮箱授权码或应用专用密码'}" autocomplete="new-password" />
            <div class="field-hint">${isEdit ? '留空表示保留原来的授权码；填写新值会覆盖。' : 'QQ / 网易等邮箱通常需要填写「授权码」而不是登录密码。'}</div>
          </div>
          <div class="field">
            <label>加密连接</label>
            <label class="check-row" style="height:35px"><input type="checkbox" id="mail-ssl" ${e.use_ssl !== false ? 'checked' : ''} /> 使用 SSL / TLS（通常端口 465 / 993）</label>
          </div>
        </div>
        ${e.error ? `<div class="inline-msg error" style="margin-top:12px">${escapeHtml(e.error)}</div>` : ''}
        <div class="form-actions">
          <button type="submit" class="btn btn-primary" ${mailSaving ? 'disabled' : ''}>${mailSaving ? spinnerHtml('保存中…') : '保存账号'}</button>
          <button type="button" class="btn" data-mail-cancel ${mailSaving ? 'disabled' : ''}>取消</button>
        </div>
      </form>`;
  }

  function renderMail() {
    const root = body('mail');
    if (!root) return;
    if (mailLoading) {
      root.innerHTML = loadingHtml('正在读取邮箱账号…');
      return;
    }
    if (mailError) {
      root.innerHTML = errorHtml(mailError, { retryText: '重试' });
      const btn = root.querySelector('[data-retry]');
      if (btn) btn.addEventListener('click', loadMail);
      return;
    }
    const rows = mailAccounts
      .map((a) => {
        const idKey = String(a.id);
        const testing = mailTestingId === idKey;
        const magicBusy = mailMagicId === idKey;
        const r = mailResults[idKey] || {};
        const resultBits = [];
        if (testing) resultBits.push('<div class="test-result"><span class="loading-inline"><span class="spinner" aria-hidden="true"></span><span>正在测试 SMTP / IMAP 连接…</span></span></div>');
        else if (r.test) resultBits.push(`<div class="test-result"><div class="inline-msg ${r.test.ok ? 'success' : 'error'}">${escapeHtml(r.test.text)}</div></div>`);
        if (magicBusy) resultBits.push('<div class="test-result"><span class="loading-inline"><span class="spinner" aria-hidden="true"></span><span>正在发送 Magic Email 并等待回信（约 10–30 秒）…</span></span></div>');
        else if (r.magic) resultBits.push(`<div class="test-result"><div class="inline-msg ${r.magic.ok ? 'success' : 'error'}">${escapeHtml(r.magic.text)}</div></div>`);
        return `
          <div class="list-row">
            <div class="list-row-main">
              <div class="list-row-title">
                ${escapeHtml(a.name || '未命名邮箱')}
                ${a.has_password ? '<span class="pill-status on">授权码已保存</span>' : '<span class="pill-status warn">未保存授权码</span>'}
                ${a.use_ssl ? '<span class="tag">SSL</span>' : '<span class="tag">明文连接</span>'}
              </div>
              <div class="list-row-sub">
                ${escapeHtml(a.email || '—')} · SMTP <span class="mono">${escapeHtml(a.smtp_host || '—')}:${escapeHtml(String(a.smtp_port ?? ''))}</span> · IMAP <span class="mono">${escapeHtml(a.imap_host || '—')}:${escapeHtml(String(a.imap_port ?? ''))}</span>
              </div>
              ${resultBits.join('')}
            </div>
            <div class="list-row-actions">
              <button type="button" class="btn btn-sm" data-mail-test="${escapeHtml(idKey)}" ${testing || magicBusy || mailSaving ? 'disabled' : ''}>${testing ? spinnerHtml('测试中…') : '测试连接'}</button>
              <button type="button" class="btn btn-sm btn-primary" data-mail-magic="${escapeHtml(idKey)}" ${testing || magicBusy || mailSaving ? 'disabled' : ''}>${magicBusy ? spinnerHtml('获取中…') : '获取入口'}</button>
              <button type="button" class="btn btn-sm" data-mail-edit="${escapeHtml(idKey)}" ${mailSaving ? 'disabled' : ''}>编辑</button>
              <button type="button" class="btn btn-sm btn-danger" data-mail-delete="${escapeHtml(idKey)}" ${mailSaving ? 'disabled' : ''}>删除</button>
            </div>
          </div>`;
      })
      .join('');

    root.innerHTML = `
      <div class="row row-between" style="margin-bottom:10px">
        <span class="muted">共 ${mailAccounts.length} 个邮箱账号。配置邮箱后可通过 Magic Email 自动获取 Z-Library 最新入口地址。</span>
        <button type="button" class="btn btn-sm btn-primary" data-mail-add ${mailSaving ? 'disabled' : ''}>＋ 新增邮箱账号</button>
      </div>
      ${mailAccounts.length
        ? `<div class="list-rows">${rows}</div>`
        : emptyHtml({
            icon: '✉️',
            title: '还没有配置邮箱账号',
            desc: '添加一个支持 SMTP / IMAP 的邮箱，就可以向 blackbox@z-library.so 发送 Magic Email 获取入口。',
            actionHtml: '<button type="button" class="btn btn-primary" data-mail-add>＋ 新增邮箱账号</button>',
          })}
      ${mailEditingHtml()}
      ${noticeHtml(mailMsg)}`;

    root.onclick = async (ev) => {
      const addBtn = ev.target.closest('[data-mail-add]');
      if (addBtn) {
        if (mailSaving) return;
        mailEditing = {
          mode: 'new', id: '', name: '', email: '', smtp_host: '', smtp_port: 465, imap_host: '', imap_port: 993,
          password: '', use_ssl: true, has_password: false, error: '',
        };
        renderMail();
        root.querySelector('#mail-name')?.focus();
        return;
      }
      const cancelBtn = ev.target.closest('[data-mail-cancel]');
      if (cancelBtn) {
        mailEditing = null;
        mailMsg = null;
        renderMail();
        return;
      }
      const testBtn = ev.target.closest('[data-mail-test]');
      if (testBtn) {
        const id = testBtn.dataset.mailTest;
        if (mailTestingId || mailMagicId) return;
        const acc = mailAccounts.find((a) => String(a.id) === String(id));
        mailTestingId = id;
        mailResults[id] = { ...(mailResults[id] || {}), test: null };
        renderMail();
        const res = await call('mail.test', { id: acc ? acc.id : id });
        if (!alive) return;
        mailTestingId = '';
        if (res.ok) {
          mailResults[id] = { ...(mailResults[id] || {}), test: { ok: true, text: 'SMTP ✓ · IMAP ✓ 连接正常' } };
          toast('邮箱连接测试通过', 'success');
        } else {
          const detail = `SMTP ${res.smtp ? '✓' : '✗'} · IMAP ${res.imap ? '✓' : '✗'}${res.error ? ` · ${res.error}` : ''}`;
          mailResults[id] = { ...(mailResults[id] || {}), test: { ok: false, text: `连接失败：${detail}` } };
          toast(res.error || '邮箱连接测试失败', 'error');
        }
        renderMail();
        return;
      }
      const magicBtn = ev.target.closest('[data-mail-magic]');
      if (magicBtn) {
        const id = magicBtn.dataset.mailMagic;
        if (mailTestingId || mailMagicId) return;
        const acc = mailAccounts.find((a) => String(a.id) === String(id));
        const ok = await confirmDialog(
          `将通过「${acc?.email || '该邮箱'}」向 blackbox@z-library.so 发送 Magic Email，并等待回信以获取最新入口地址（可能需要几十秒）。确定继续吗？`,
          { title: '获取 Z-Library 入口', confirmText: '发送并等待', danger: false },
        );
        if (!ok || !alive) return;
        mailMagicId = id;
        mailResults[id] = { ...(mailResults[id] || {}), magic: null };
        renderMail();
        const res = await call('mail.magic', { id: acc ? acc.id : id, wait_seconds: 30 });
        if (!alive) return;
        mailMagicId = '';
        if (res.ok) {
          mailResults[id] = {
            ...(mailResults[id] || {}),
            magic: { ok: true, text: `${res.message || '已收到回信'}（耗时 ${res.elapsed ?? '—'}s）· 入口：${res.address || ''}` },
          };
          toast(`已获取入口：${res.address || ''}`, 'success');
          loadZlib();
        } else {
          mailResults[id] = { ...(mailResults[id] || {}), magic: { ok: false, text: `获取入口失败：${res.error || '未知错误'}` } };
          toast(res.error || '获取入口失败', 'error');
        }
        renderMail();
        return;
      }
      const editBtn = ev.target.closest('[data-mail-edit]');
      if (editBtn) {
        if (mailSaving) return;
        const a = mailAccounts.find((x) => String(x.id) === String(editBtn.dataset.mailEdit));
        if (!a) return;
        mailEditing = {
          mode: 'edit', id: a.id, name: a.name || '', email: a.email || '', smtp_host: a.smtp_host || '',
          smtp_port: a.smtp_port ?? 465, imap_host: a.imap_host || '', imap_port: a.imap_port ?? 993,
          password: '', use_ssl: a.use_ssl !== false, has_password: !!a.has_password, error: '',
        };
        renderMail();
        root.querySelector('#mail-name')?.focus();
        return;
      }
      const delBtn = ev.target.closest('[data-mail-delete]');
      if (delBtn) {
        if (mailSaving) return;
        const a = mailAccounts.find((x) => String(x.id) === String(delBtn.dataset.mailDelete));
        if (!a) return;
        const ok = await confirmDialog(`确定删除邮箱账号「${a.name || a.email}」吗？其授权码也会一并移除。`, {
          title: '删除邮箱账号', confirmText: '删除', danger: true,
        });
        if (!ok || !alive) return;
        mailSaving = true;
        renderMail();
        const res = await call('mail.account.delete', { id: a.id });
        if (!alive) return;
        mailSaving = false;
        if (!res.ok) {
          toast(res.error || '删除失败', 'error');
          renderMail();
          return;
        }
        if (String(mailEditing?.id) === String(a.id)) mailEditing = null;
        delete mailResults[String(a.id)];
        toast('邮箱账号已删除', 'success');
        await loadMail();
      }
    };

    root.onsubmit = async (ev) => {
      if (ev.target.id !== 'mail-form') return;
      ev.preventDefault();
      if (mailSaving || !mailEditing) return;
      const e = mailEditing;
      e.name = (root.querySelector('#mail-name')?.value || '').trim();
      e.email = (root.querySelector('#mail-email')?.value || '').trim();
      e.smtp_host = (root.querySelector('#mail-smtp-host')?.value || '').trim();
      e.smtp_port = Number(root.querySelector('#mail-smtp-port')?.value);
      e.imap_host = (root.querySelector('#mail-imap-host')?.value || '').trim();
      e.imap_port = Number(root.querySelector('#mail-imap-port')?.value);
      e.password = root.querySelector('#mail-password')?.value || '';
      e.use_ssl = !!root.querySelector('#mail-ssl')?.checked;
      e.error = '';
      if (!e.name) { e.error = '请填写账号名称'; renderMail(); return; }
      if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(e.email)) { e.error = '请输入正确的邮箱地址'; renderMail(); return; }
      if (!e.smtp_host) { e.error = '请填写 SMTP 服务器地址'; renderMail(); return; }
      if (!Number.isInteger(e.smtp_port) || e.smtp_port < 1 || e.smtp_port > 65535) { e.error = 'SMTP 端口应为 1–65535 的整数'; renderMail(); return; }
      if (!e.imap_host) { e.error = '请填写 IMAP 服务器地址'; renderMail(); return; }
      if (!Number.isInteger(e.imap_port) || e.imap_port < 1 || e.imap_port > 65535) { e.error = 'IMAP 端口应为 1–65535 的整数'; renderMail(); return; }
      mailSaving = true;
      renderMail();
      const payload = {
        name: e.name, email: e.email, smtp_host: e.smtp_host, smtp_port: e.smtp_port,
        imap_host: e.imap_host, imap_port: e.imap_port, password: e.password, use_ssl: e.use_ssl,
      };
      if (e.mode === 'edit') payload.id = e.id;
      const res = await call('mail.account.save', payload);
      if (!alive) return;
      mailSaving = false;
      if (!res.ok) {
        mailEditing = { ...e, error: res.error || '保存失败' };
        renderMail();
        return;
      }
      mailEditing = null;
      mailMsg = { type: 'success', text: `邮箱账号已保存${res.id ? `（ID: ${res.id}）` : ''}` };
      toast('邮箱账号已保存', 'success');
      await loadMail();
    };
  }

  // ====================================================================
  // (d) 下载与格式
  // ====================================================================
  let dlDir = '';
  let dlPriority = [...KNOWN_FORMATS];
  let dlDisabled = new Set();
  let dlMsg = null;
  let dlSaving = false;

  function initDownloadFromSettings() {
    if (!settings) return;
    dlDir = String(settings.download_dir || '');
    const prio = Array.isArray(settings.format_priority) ? settings.format_priority : [];
    const merged = [...prio, ...KNOWN_FORMATS]
      .map((x) => String(x ?? '').trim().toLowerCase().replace(/^\./, ''))
      .filter(Boolean);
    dlPriority = [...new Set(merged)];
    dlDisabled = new Set(
      (Array.isArray(settings.format_disabled) ? settings.format_disabled : [])
        .map((x) => String(x ?? '').trim().toLowerCase().replace(/^\./, ''))
        .filter(Boolean),
    );
  }

  function renderDownload() {
    const root = body('download');
    if (!root) return;
    if (settingsLoading) {
      root.innerHTML = loadingHtml('正在读取下载设置…');
      return;
    }
    if (settingsError) {
      root.innerHTML = errorHtml(settingsError, { retryText: '重试' });
      const btn = root.querySelector('[data-retry]');
      if (btn) btn.addEventListener('click', loadSettings);
      return;
    }
    if (!settings) {
      root.innerHTML = loadingHtml('正在读取下载设置…');
      return;
    }
    const rows = dlPriority
      .map((ext, idx) => {
        const on = !dlDisabled.has(ext);
        const desc = FORMAT_META[ext] || '其他格式';
        return `
          <div class="priority-item${on ? '' : ' disabled'}" data-priority-ext="${escapeHtml(ext)}">
            <span class="priority-index">${idx + 1}</span>
            <label class="check-row" style="flex:0 0 auto">
              <input type="checkbox" data-format-toggle="${escapeHtml(ext)}" ${on ? 'checked' : ''} aria-label="启用 ${escapeHtml(ext.toUpperCase())} 格式" />
            </label>
            <span class="priority-name">${escapeHtml(ext.toUpperCase())}</span>
            <span class="priority-desc">${escapeHtml(on ? desc : `${desc} · 已跳过`)}</span>
            <span class="priority-moves">
              <button type="button" class="icon-btn" data-format-up="${escapeHtml(ext)}" ${idx === 0 || dlSaving ? 'disabled' : ''} title="上移" aria-label="上移 ${escapeHtml(ext.toUpperCase())}">↑</button>
              <button type="button" class="icon-btn" data-format-down="${escapeHtml(ext)}" ${idx === dlPriority.length - 1 || dlSaving ? 'disabled' : ''} title="下移" aria-label="下移 ${escapeHtml(ext.toUpperCase())}">↓</button>
            </span>
          </div>`;
      })
      .join('');
    const enabledCount = dlPriority.filter((x) => !dlDisabled.has(x)).length;

    root.innerHTML = `
      <div class="field">
        <label for="dl-dir">默认下载目录</label>
        <input class="input" id="dl-dir" value="${escapeHtml(dlDir)}" placeholder="留空使用系统默认下载目录（例如 ~/Downloads）" ${dlSaving ? 'disabled' : ''} />
        <div class="field-hint">下载成功的电子书会保存到这里，建议填写绝对路径（例如 /Users/you/Books 或 D:\\\\Books）。</div>
      </div>

      <div class="sub-block">
        <div class="sub-title">
          <span>格式优先级</span>
          <span class="muted" style="font-weight:400">已启用 ${enabledCount} / ${dlPriority.length} 种 · 排在前面的优先下载，取消勾选表示跳过</span>
        </div>
        <div class="priority-list" id="dl-priority-list">${rows}</div>
      </div>

      ${noticeHtml(dlMsg)}
      <div class="form-actions">
        <button type="button" class="btn btn-primary" id="dl-save" ${dlSaving ? 'disabled' : ''}>${dlSaving ? spinnerHtml('保存中…') : '保存下载设置'}</button>
        <button type="button" class="btn btn-ghost" id="dl-reset" ${dlSaving ? 'disabled' : ''}>还原为已保存设置</button>
      </div>`;

    const dirInput = root.querySelector('#dl-dir');
    if (dirInput) {
      dirInput.addEventListener('input', () => {
        dlDir = dirInput.value;
      });
    }

    const listEl = root.querySelector('#dl-priority-list');
    if (listEl) {
      listEl.addEventListener('click', (ev) => {
        if (dlSaving) return;
        const up = ev.target.closest('[data-format-up]');
        if (up) {
          const ext = up.dataset.formatUp;
          const i = dlPriority.indexOf(ext);
          if (i > 0) {
            [dlPriority[i - 1], dlPriority[i]] = [dlPriority[i], dlPriority[i - 1]];
            renderDownload();
          }
          return;
        }
        const down = ev.target.closest('[data-format-down]');
        if (down) {
          const ext = down.dataset.formatDown;
          const i = dlPriority.indexOf(ext);
          if (i >= 0 && i < dlPriority.length - 1) {
            [dlPriority[i + 1], dlPriority[i]] = [dlPriority[i], dlPriority[i + 1]];
            renderDownload();
          }
        }
      });
      listEl.addEventListener('change', (ev) => {
        const cb = ev.target.closest('[data-format-toggle]');
        if (!cb || dlSaving) return;
        const ext = cb.dataset.formatToggle;
        if (cb.checked) dlDisabled.delete(ext);
        else dlDisabled.add(ext);
        renderDownload();
      });
    }

    const saveBtn = root.querySelector('#dl-save');
    if (saveBtn) {
      saveBtn.addEventListener('click', async () => {
        if (dlSaving) return;
        const enabled = dlPriority.filter((x) => !dlDisabled.has(x));
        if (!enabled.length) {
          dlMsg = { type: 'error', text: '至少需要保留一种可用的下载格式。' };
          toast('至少保留一种可用下载格式', 'error');
          renderDownload();
          return;
        }
        dlSaving = true;
        dlMsg = null;
        renderDownload();
        const res = await call('settings.update', {
          download_dir: dlDir.trim(),
          format_priority: dlPriority.slice(),
          format_disabled: [...dlDisabled],
        });
        if (!alive) return;
        dlSaving = false;
        if (!res.ok) {
          dlMsg = { type: 'error', text: res.error || '保存失败' };
          toast(res.error || '保存下载设置失败', 'error');
          renderDownload();
          return;
        }
        settings = { ...settings, ...(res.settings || {}) };
        initDownloadFromSettings();
        dlMsg = { type: 'success', text: `下载设置已保存：${enabled.length} 种格式可用，目录${dlDir.trim() ? ` ${dlDir.trim()}` : '为系统默认'}。` };
        toast('下载设置已保存', 'success');
        renderDownload();
      });
    }

    const resetBtn = root.querySelector('#dl-reset');
    if (resetBtn) {
      resetBtn.addEventListener('click', () => {
        if (dlSaving) return;
        initDownloadFromSettings();
        dlMsg = null;
        renderDownload();
        toast('已还原为上次保存的下载设置', 'info');
      });
    }
  }

  // ====================================================================
  // (e) 推荐参数
  // ====================================================================
  let recCount = 5;
  let recExplore = 0.2;
  let recAuto = true;
  let recMsg = null;
  let recSaving = false;

  function initRecommendFromSettings() {
    if (!settings) return;
    const c = Number(settings.book_count);
    recCount = Number.isFinite(c) && c > 0 ? Math.round(c) : 5;
    const ex = Number(settings.explore_ratio);
    recExplore = Number.isFinite(ex) ? Math.max(0, Math.min(0.5, ex)) : 0.2;
    recAuto = settings.auto_refill !== false;
  }

  function renderRecommend() {
    const root = body('recommend');
    if (!root) return;
    if (settingsLoading) {
      root.innerHTML = loadingHtml('正在读取推荐参数…');
      return;
    }
    if (settingsError) {
      root.innerHTML = errorHtml(settingsError, { retryText: '重试' });
      const btn = root.querySelector('[data-retry]');
      if (btn) btn.addEventListener('click', loadSettings);
      return;
    }
    if (!settings) {
      root.innerHTML = loadingHtml('正在读取推荐参数…');
      return;
    }
    const explorePct = Math.round(recExplore * 100);
    root.innerHTML = `
      <div class="form-grid cols-3">
        <div class="field">
          <label for="rec-count">每日书单本数</label>
          <input class="input" id="rec-count" type="number" min="1" max="50" step="1" value="${escapeHtml(String(recCount))}" ${recSaving ? 'disabled' : ''} />
          <div class="field-hint">范围 1–50 本；今日书单默认展示这么多本。</div>
        </div>
        <div class="field">
          <label for="rec-explore">探索比例</label>
          <div class="range-row">
            <input id="rec-explore" type="range" min="0" max="0.5" step="0.05" value="${escapeHtml(String(recExplore))}" ${recSaving ? 'disabled' : ''} />
            <span class="range-value" id="rec-explore-val">${explorePct}%</span>
          </div>
          <div class="field-hint">给低权重、少反馈家族保留的探索位比例（0%–50%）。</div>
        </div>
        <div class="field">
          <label>自动补位</label>
          <label class="check-row" style="height:35px">
            <input type="checkbox" id="rec-auto" ${recAuto ? 'checked' : ''} ${recSaving ? 'disabled' : ''} />
            剔除「不感兴趣」后自动补入新书
          </label>
          <div class="field-hint">关闭后，标记不感兴趣只移除本书、不补新书（今日书单页会同步提示）。</div>
        </div>
      </div>
      ${noticeHtml(recMsg)}
      <div class="form-actions">
        <button type="button" class="btn btn-primary" id="rec-save" ${recSaving ? 'disabled' : ''}>${recSaving ? spinnerHtml('保存中…') : '保存推荐参数'}</button>
        <button type="button" class="btn btn-ghost" id="rec-reset" ${recSaving ? 'disabled' : ''}>还原为已保存设置</button>
      </div>`;

    const range = root.querySelector('#rec-explore');
    const rangeVal = root.querySelector('#rec-explore-val');
    if (range && rangeVal) {
      range.addEventListener('input', () => {
        recExplore = Number(range.value);
        rangeVal.textContent = `${Math.round(recExplore * 100)}%`;
      });
    }
    const countInput = root.querySelector('#rec-count');
    if (countInput) countInput.addEventListener('input', () => { recCount = Number(countInput.value); });
    const autoInput = root.querySelector('#rec-auto');
    if (autoInput) autoInput.addEventListener('change', () => { recAuto = autoInput.checked; });

    const saveBtn = root.querySelector('#rec-save');
    if (saveBtn) {
      saveBtn.addEventListener('click', async () => {
        if (recSaving) return;
        const count = Number(root.querySelector('#rec-count')?.value);
        const explore = Number(root.querySelector('#rec-explore')?.value);
        const auto = !!root.querySelector('#rec-auto')?.checked;
        recCount = count;
        recExplore = explore;
        recAuto = auto;
        if (!Number.isInteger(count) || count < 1 || count > 50) {
          recMsg = { type: 'error', text: '每日本数应为 1–50 的整数。' };
          toast('每日本数应为 1–50 的整数', 'error');
          renderRecommend();
          return;
        }
        if (!Number.isFinite(explore) || explore < 0 || explore > 0.5) {
          recMsg = { type: 'error', text: '探索比例应在 0%–50% 之间。' };
          toast('探索比例应在 0%–50% 之间', 'error');
          renderRecommend();
          return;
        }
        recSaving = true;
        recMsg = null;
        renderRecommend();
        const res = await call('settings.update', { book_count: count, explore_ratio: explore, auto_refill: auto });
        if (!alive) return;
        recSaving = false;
        if (!res.ok) {
          recMsg = { type: 'error', text: res.error || '保存失败' };
          toast(res.error || '保存推荐参数失败', 'error');
          renderRecommend();
          return;
        }
        settings = { ...settings, ...(res.settings || {}) };
        initRecommendFromSettings();
        recMsg = {
          type: 'success',
          text: `推荐参数已保存：每日 ${recCount} 本 · 探索比例 ${Math.round(recExplore * 100)}% · 自动补位${recAuto ? '开' : '关'}。`,
        };
        toast('推荐参数已保存', 'success');
        renderRecommend();
      });
    }
    const resetBtn = root.querySelector('#rec-reset');
    if (resetBtn) {
      resetBtn.addEventListener('click', () => {
        if (recSaving) return;
        initRecommendFromSettings();
        recMsg = null;
        renderRecommend();
        toast('已还原为上次保存的推荐参数', 'info');
      });
    }
  }

  // ====================================================================
  // (e2) 推荐页布局（feed_layout）
  // ====================================================================
  async function initLayoutFromSettings() {
    if (settings && settings.feed_layout) {
      feedLayout = settings.feed_layout === 'cards' ? 'cards' : 'waterfall';
      if (settings.shelf_view === 'list') shelfView = 'list';
      else if (settings.shelf_view === 'ibooks') shelfView = 'ibooks';
    }
  }
  let feedLayout = 'waterfall';
  let shelfView = 'ibooks';
  let layoutSaving = false;
  let layoutMsg = null;

  function renderLayout() {
    const root = body('feed-layout');
    if (!root) return;
    if (settingsLoading) {
      root.innerHTML = loadingHtml('正在读取布局设置…');
      return;
    }
    if (settingsError) {
      root.innerHTML = errorHtml(settingsError, { retryText: '重试' });
      const btn = root.querySelector('[data-retry]');
      if (btn) btn.addEventListener('click', loadSettings);
      return;
    }
    if (!settings) {
      root.innerHTML = loadingHtml('正在读取布局设置…');
      return;
    }
    const options = [
      { value: 'waterfall', title: '瀑布流', desc: '封面错落排列，2:3 / 3:4 / 4:5 三种比例，信息密度更高', icon: '▤' },
      { value: 'cards', title: '经典卡片', desc: '对称两列卡片，封面顶部对齐，浏览更规整', icon: '▦' },
    ];
    root.innerHTML = `
      <div class="form-grid cols-2">
        ${options
          .map(
            (o) => `
          <div class="field layout-option${feedLayout === o.value ? ' active' : ''}" data-layout="${o.value}">
            <label class="check-row">
              <input type="radio" name="feed-layout" value="${o.value}" ${feedLayout === o.value ? 'checked' : ''} ${layoutSaving ? 'disabled' : ''} />
              <span class="layout-option-body">
                <span class="layout-option-title">${o.icon} ${escapeHtml(o.title)}</span>
                <span class="field-hint">${escapeHtml(o.desc)}</span>
              </span>
            </label>
          </div>`,
          )
          .join('')}
      </div>
      ${noticeHtml(layoutMsg)}
      <div class="form-actions">
        <button type="button" class="btn btn-primary" id="layout-save" ${layoutSaving ? 'disabled' : ''}>${layoutSaving ? spinnerHtml('保存中…') : '保存推荐页布局'}</button>
      </div>`;
    const saveBtn = root.querySelector('#layout-save');
    if (saveBtn) {
      saveBtn.addEventListener('click', async () => {
        if (layoutSaving) return;
        const picked = root.querySelector('input[name="feed-layout"]:checked');
        const value = picked ? picked.value : 'waterfall';
        layoutSaving = true;
        layoutMsg = null;
        renderLayout();
        const res = await call('settings.update', { feed_layout: value });
        if (!alive) return;
        layoutSaving = false;
        if (!res.ok) {
          layoutMsg = { type: 'error', text: res.error || '保存失败' };
          toast(res.error || '保存推荐页布局失败', 'error');
          renderLayout();
          return;
        }
        settings = { ...settings, ...(res.settings || {}) };
        feedLayout = value;
        layoutMsg = { type: 'success', text: `推荐页布局已保存为「${value === 'cards' ? '经典卡片' : '瀑布流'}」。` };
        toast('推荐页布局已保存', 'success');
        renderLayout();
      });
    }
  }

  // ====================================================================
  // (e3) 书架视图（shelf_view）
  // ====================================================================
  let shelfViewSaving = false;
  let shelfViewMsg = null;

  function renderShelfView() {
    const root = body('shelf-view');
    if (!root) return;
    if (settingsLoading) {
      root.innerHTML = loadingHtml('正在读取书架设置…');
      return;
    }
    if (settingsError) {
      root.innerHTML = errorHtml(settingsError, { retryText: '重试' });
      const btn = root.querySelector('[data-retry]');
      if (btn) btn.addEventListener('click', loadSettings);
      return;
    }
    if (!settings) {
      root.innerHTML = loadingHtml('正在读取书架设置…');
      return;
    }
    const options = [
      { value: 'ibooks', title: 'iBooks 仿真书架', desc: '木质隔板 + 3D 封面，封面 2:3，按排陈列', icon: '📚' },
      { value: 'list', title: '列表', desc: '一行一本，信息完整，方便批量处理', icon: '☰' },
    ];
    root.innerHTML = `
      <div class="form-grid cols-2">
        ${options
          .map(
            (o) => `
          <div class="field layout-option${shelfView === o.value ? ' active' : ''}" data-shelfview="${o.value}">
            <label class="check-row">
              <input type="radio" name="shelf-view" value="${o.value}" ${shelfView === o.value ? 'checked' : ''} ${shelfViewSaving ? 'disabled' : ''} />
              <span class="layout-option-body">
                <span class="layout-option-title">${o.icon} ${escapeHtml(o.title)}</span>
                <span class="field-hint">${escapeHtml(o.desc)}</span>
              </span>
            </label>
          </div>`,
          )
          .join('')}
      </div>
      ${noticeHtml(shelfViewMsg)}
      <div class="form-actions">
        <button type="button" class="btn btn-primary" id="shelfview-save" ${shelfViewSaving ? 'disabled' : ''}>${shelfViewSaving ? spinnerHtml('保存中…') : '保存书架视图'}</button>
      </div>`;
    const saveBtn = root.querySelector('#shelfview-save');
    if (saveBtn) {
      saveBtn.addEventListener('click', async () => {
        if (shelfViewSaving) return;
        const picked = root.querySelector('input[name="shelf-view"]:checked');
        const value = picked ? picked.value : 'ibooks';
        shelfViewSaving = true;
        shelfViewMsg = null;
        renderShelfView();
        const res = await call('settings.update', { shelf_view: value });
        if (!alive) return;
        shelfViewSaving = false;
        if (!res.ok) {
          shelfViewMsg = { type: 'error', text: res.error || '保存失败' };
          toast(res.error || '保存书架视图失败', 'error');
          renderShelfView();
          return;
        }
        settings = { ...settings, ...(res.settings || {}) };
        shelfView = value;
        shelfViewMsg = { type: 'success', text: `书架视图已保存为「${value === 'list' ? '列表' : 'iBooks 仿真书架'}」。` };
        toast('书架视图已保存', 'success');
        renderShelfView();
      });
    }
  }

  // ====================================================================
  // (e4) 口味画像（taste.profile）
  // ====================================================================
  let tasteProfile = null;
  let tasteLoading = true;
  let tasteError = '';
  let tasteFeedback = [];
  let tasteBias = null;

  const TASTE_DIM_LABELS = {
    genre: '题材',
    tone: '语气',
    pace: '节奏',
    era: '时代',
    audience: '受众',
    theme: '主题',
  };

  function renderTaste() {
    const root = body('taste-profile');
    if (!root) return;
    if (tasteLoading) {
      root.innerHTML = loadingHtml('正在读取口味画像…');
      return;
    }
    if (tasteError) {
      root.innerHTML = errorHtml(tasteError, { retryText: '重试' });
      const btn = root.querySelector('[data-retry]');
      if (btn) btn.addEventListener('click', loadTaste);
      return;
    }
    if (!tasteProfile || !tasteProfile.dimensions) {
      root.innerHTML = loadingHtml('正在读取口味画像…');
      return;
    }
    const summary = tasteProfile.summary || {};
    const summaryHtml = `
      <div class="kv-grid" style="margin-bottom:14px">
        <div class="kv-item"><div class="kv-label">反馈总数</div><div class="kv-value">${Number(summary.feedback_total) || 0} 条</div></div>
        <div class="kv-item"><div class="kv-label">喜欢</div><div class="kv-value" style="color:var(--ok,#3d7a4f)">${Number(summary.liked) || 0} 本</div></div>
        <div class="kv-item"><div class="kv-label">不感兴趣</div><div class="kv-value" style="color:var(--danger,#b3402e)">${Number(summary.disliked) || 0} 本</div></div>
        <div class="kv-item"><div class="kv-label">有反馈的家族</div><div class="kv-value">${Number(summary.families) || 0} 个</div></div>
      </div>`;
    const dimsHtml = (tasteProfile.dimensions || [])
      .map((dim) => {
        const label = TASTE_DIM_LABELS[dim.dimension] || dim.dimension;
        const rows = (dim.tags || [])
          .map((t) => {
            const pct = Math.max(0, Math.min(100, Math.round((Number(t.bias) || 0) * 100)));
            const tone = pct >= 60 ? 'ok' : pct <= 40 ? 'danger' : '';
            return `
              <div class="taste-dim-row">
                <span class="taste-dim-tag">${escapeHtml(t.tag)}</span>
                <div class="progress thin" title="偏好强度 ${pct}%"><div class="progress-bar" style="width:${pct}%;${tone === 'danger' ? 'background:var(--danger,#b3402e)' : ''}"></div></div>
                <span class="taste-dim-val">${pct}%</span>
              </div>`;
          })
          .join('');
        return `
          <div class="taste-dim-block">
            <div class="taste-dim-title">${escapeHtml(label)}</div>
            ${rows || '<div class="muted">该维度还没有反馈</div>'}
          </div>`;
      })
      .join('');
    const biasEntries = Object.entries(tasteBias?.family_bias || {}).sort((a, b) => b[1] - a[1]);
    const biasHtml = biasEntries.length
      ? biasEntries
          .map(([fam, value]) => {
            const v = Number(value) || 1;
            const pct = Math.max(6, Math.min(100, Math.round((v / 1.5) * 100)));
            return `
              <div class="taste-family-row">
                <div class="taste-family-head"><span>${escapeHtml(fam)}</span><b>×${v.toFixed(2)}</b></div>
                <div class="progress thin" title="家族权重 ×${v.toFixed(2)}（基准 ×1.00）"><div class="progress-bar" style="width:${pct}%"></div></div>
              </div>`;
          })
          .join('')
      : '<div class="muted">还没有家族反馈，给推荐页的书点「喜欢 / 不感兴趣」即可积累。</div>';
    root.innerHTML = `
      ${summaryHtml}
      ${dimsHtml || '<div class="muted">还没有口味画像数据。</div>'}
      <div class="sub-block">
        <div class="sub-title">家族权重（影响推荐与补位）</div>
        <div class="taste-families">${biasHtml}</div>
      </div>
      <div class="sub-block">
        <div class="sub-title">反馈明细</div>
        ${
          tasteFeedback.length
            ? tasteFeedback
                .slice(0, 12)
                .map(
                  (f) => `
              <div class="list-row">
                <div class="list-row-main">
                  <div class="list-row-title">${escapeHtml(f.title)}</div>
                  <div class="list-row-sub">${escapeHtml(f.family || '未分家族')} · ${escapeHtml(formatDateTime(f.created_at))}</div>
                </div>
                <div class="list-row-actions">
                  <span class="tag ${f.verdict === 'like' ? 'ok' : 'danger'}">${f.verdict === 'like' ? '喜欢' : '不感兴趣'}</span>
                  <button type="button" class="btn btn-sm" data-remove-feedback="${escapeHtml(f.title_key)}">移除</button>
                </div>
              </div>`,
                )
                .join('')
            : '<div class="muted">暂无反馈记录。</div>'
        }
      </div>
      <div class="form-actions">
        <button type="button" class="btn" data-refresh-taste>刷新画像</button>
        <button type="button" class="btn btn-danger" data-reset-taste>清空全部反馈</button>
      </div>`;
    const refreshBtn = root.querySelector('[data-refresh-taste]');
    if (refreshBtn) refreshBtn.addEventListener('click', loadTaste);
    const resetBtn = root.querySelector('[data-reset-taste]');
    if (resetBtn) {
      resetBtn.addEventListener('click', async () => {
        const ok = await ctx.confirmDialog('确定清空全部口味反馈吗？清空后推荐会回到无偏置状态。');
        if (!ok || !alive) return;
        const res = await call('taste.reset');
        if (!res || !res.ok) {
          toast((res && res.error) || '清空反馈失败', 'error');
          return;
        }
        toast('已清空口味反馈', 'success');
        loadTaste();
      });
    }
    root.querySelectorAll('[data-remove-feedback]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        const key = btn.getAttribute('data-remove-feedback');
        const res = await call('feedback.remove', { title_key: key });
        if (!res || !res.ok) {
          toast((res && res.error) || '移除失败', 'error');
          return;
        }
        toast('已移除该反馈', 'success');
        loadTaste();
      });
    });
  }

  async function loadTaste() {
    tasteLoading = true;
    tasteError = '';
    renderTaste();
    const [profileRes, fbRes, biasRes] = await Promise.all([
      call('taste.profile', {}),
      call('feedback.list', {}),
      call('feedback.bias', {}),
    ]);
    if (!alive) return;
    tasteLoading = false;
    if (!profileRes || !profileRes.ok) {
      tasteError = (profileRes && profileRes.error) || '读取口味画像失败';
    } else {
      tasteProfile = profileRes;
    }
    tasteFeedback = fbRes && fbRes.ok && Array.isArray(fbRes.items) ? fbRes.items : [];
    tasteBias = biasRes && biasRes.ok ? biasRes : null;
    renderTaste();
  }

  // ====================================================================
  // (f) 阅读与 TTS
  // ====================================================================
  let ttsVoices = [];
  let voicesLoading = true;
  let voicesError = '';
  let readerState = null;
  let readerMsg = null;
  let readerSaving = false;

  async function loadVoices() {
    voicesLoading = true;
    voicesError = '';
    renderReader();
    const res = await call('tts.voices');
    if (!alive) return;
    voicesLoading = false;
    if (res.ok) {
      ttsVoices = Array.isArray(res.voices) ? res.voices : [];
      voicesError = '';
    } else {
      ttsVoices = [];
      voicesError = res.error || '读取语音列表失败';
    }
    renderReader();
  }

  function initReaderFromSettings() {
    if (!settings) return;
    readerState = {
      theme: settings.reader_theme || 'warm',
      fontSize: Number.isFinite(Number(settings.reader_font_size)) ? Number(settings.reader_font_size) : 18,
      lineHeight: Number.isFinite(Number(settings.reader_line_height)) ? Number(settings.reader_line_height) : 1.8,
      ttsEnabled: settings.tts_enabled === true,
      voice: String(settings.tts_voice || ''),
      rate: Number.isFinite(Number(settings.tts_rate)) ? Number(settings.tts_rate) : 180,
      autoNext: settings.tts_auto_next !== false,
    };
  }

  function renderReader() {
    const root = body('reader');
    if (!root) return;
    if (settingsLoading || voicesLoading) {
      root.innerHTML = loadingHtml(settingsLoading ? '正在读取阅读与听书设置…' : '正在读取系统语音列表…');
      return;
    }
    if (settingsError) {
      root.innerHTML = errorHtml(settingsError, { retryText: '重试' });
      const btn = root.querySelector('[data-retry]');
      if (btn) btn.addEventListener('click', loadSettings);
      return;
    }
    if (!readerState) {
      if (settings) initReaderFromSettings();
      root.innerHTML = loadingHtml('正在读取阅读与听书设置…');
      return;
    }
    const s = readerState;
    const themes = [
      ['warm', '暖黄纸张（推荐）'],
      ['sepia', '羊皮纸'],
      ['light', '浅色'],
      ['dark', '夜读深色'],
    ];
    const voiceOptions = [
      `<option value="" ${s.voice === '' ? 'selected' : ''}>跟随系统默认</option>`,
      ...(s.voice && !ttsVoices.some((v) => v.id === s.voice)
        ? [`<option value="${escapeHtml(s.voice)}" selected>${escapeHtml(s.voice)}（当前配置）</option>`]
        : []),
      ...ttsVoices.map(
        (v) => `<option value="${escapeHtml(v.id)}" ${v.id === s.voice ? 'selected' : ''}>${escapeHtml(v.name || v.id)}${v.lang ? ` · ${escapeHtml(v.lang)}` : ''}</option>`,
      ),
    ].join('');

    root.innerHTML = `
      <div class="sub-title">阅读外观</div>
      <div class="form-grid cols-3">
        <div class="field">
          <label for="rd-theme">阅读主题</label>
          <select class="select" id="rd-theme" ${readerSaving ? 'disabled' : ''}>
            ${themes.map(([val, label]) => `<option value="${val}" ${s.theme === val ? 'selected' : ''}>${escapeHtml(label)}</option>`).join('')}
          </select>
        </div>
        <div class="field">
          <label for="rd-font-size">正文字号（px）</label>
          <input class="input" id="rd-font-size" type="number" min="12" max="40" step="1" value="${escapeHtml(String(s.fontSize))}" ${readerSaving ? 'disabled' : ''} />
          <div class="field-hint">12–40 px。</div>
        </div>
        <div class="field">
          <label for="rd-line-height">行距</label>
          <input class="input" id="rd-line-height" type="number" min="1.2" max="3" step="0.1" value="${escapeHtml(String(s.lineHeight))}" ${readerSaving ? 'disabled' : ''} />
          <div class="field-hint">1.2–3.0 倍。</div>
        </div>
      </div>
      <div class="field-hint" style="margin-top:6px">以上设置会应用到阅读器（TXT / EPUB / PDF 与在线章节）。</div>

      <div class="divider dashed"></div>

      <div class="sub-title">听书（TTS）</div>
      <div class="form-grid">
        <div class="field full">
          <label class="check-row">
            <input type="checkbox" id="rd-tts-enabled" ${s.ttsEnabled ? 'checked' : ''} ${readerSaving ? 'disabled' : ''} />
            启用听书（在阅读器中显示 TTS 朗读工具条）
          </label>
        </div>
        <div class="field">
          <label for="rd-tts-voice">朗读音色</label>
          <select class="select" id="rd-tts-voice" ${readerSaving ? 'disabled' : ''}>${voiceOptions}</select>
          <div class="field-hint">列表来自当前系统的 TTS 引擎；选择「跟随系统默认」由系统决定音色。</div>
        </div>
        <div class="field">
          <label for="rd-tts-rate">语速（词 / 分钟）</label>
          <input class="input" id="rd-tts-rate" type="number" min="80" max="400" step="10" value="${escapeHtml(String(s.rate))}" ${readerSaving ? 'disabled' : ''} />
          <div class="field-hint">80–400，默认 180；数值越大朗读越快。</div>
        </div>
        <div class="field full">
          <label class="check-row">
            <input type="checkbox" id="rd-tts-auto-next" ${s.autoNext ? 'checked' : ''} ${readerSaving ? 'disabled' : ''} />
            一章读完后自动朗读下一章（在线书源会自动续读下一章）
          </label>
        </div>
      </div>
      ${voicesError ? `<div class="inline-msg error">语音列表加载失败：${escapeHtml(voicesError)} <button type="button" class="btn btn-sm" data-retry-voices>重试</button></div>` : ''}
      ${noticeHtml(readerMsg)}
      <div class="form-actions">
        <button type="button" class="btn btn-primary" id="rd-save" ${readerSaving ? 'disabled' : ''}>${readerSaving ? spinnerHtml('保存中…') : '保存阅读与听书设置'}</button>
        <button type="button" class="btn btn-ghost" id="rd-reset" ${readerSaving ? 'disabled' : ''}>还原为已保存设置</button>
      </div>`;

    const retryVoices = root.querySelector('[data-retry-voices]');
    if (retryVoices) retryVoices.addEventListener('click', loadVoices);

    const saveBtn = root.querySelector('#rd-save');
    if (saveBtn) {
      saveBtn.addEventListener('click', async () => {
        if (readerSaving) return;
        const next = {
          theme: root.querySelector('#rd-theme')?.value || 'warm',
          fontSize: Number(root.querySelector('#rd-font-size')?.value),
          lineHeight: Number(root.querySelector('#rd-line-height')?.value),
          ttsEnabled: !!root.querySelector('#rd-tts-enabled')?.checked,
          voice: root.querySelector('#rd-tts-voice')?.value || '',
          rate: Number(root.querySelector('#rd-tts-rate')?.value),
          autoNext: !!root.querySelector('#rd-tts-auto-next')?.checked,
        };
        readerState = next;
        if (!Number.isFinite(next.fontSize) || next.fontSize < 12 || next.fontSize > 40) {
          readerMsg = { type: 'error', text: '正文字号应在 12–40 px 之间。' };
          toast('正文字号应在 12–40 px 之间', 'error');
          renderReader();
          return;
        }
        if (!Number.isFinite(next.lineHeight) || next.lineHeight < 1.2 || next.lineHeight > 3.0) {
          readerMsg = { type: 'error', text: '行距应在 1.2–3.0 之间。' };
          toast('行距应在 1.2–3.0 之间', 'error');
          renderReader();
          return;
        }
        if (!Number.isFinite(next.rate) || next.rate < 80 || next.rate > 400) {
          readerMsg = { type: 'error', text: '语速应在 80–400 词/分钟之间。' };
          toast('语速应在 80–400 词/分钟之间', 'error');
          renderReader();
          return;
        }
        readerSaving = true;
        readerMsg = null;
        renderReader();
        const res = await call('settings.update', {
          reader_theme: next.theme,
          reader_font_size: next.fontSize,
          reader_line_height: next.lineHeight,
          tts_enabled: next.ttsEnabled,
          tts_voice: next.voice,
          tts_rate: next.rate,
          tts_auto_next: next.autoNext,
        });
        if (!alive) return;
        readerSaving = false;
        if (!res.ok) {
          readerMsg = { type: 'error', text: res.error || '保存失败' };
          toast(res.error || '保存阅读与听书设置失败', 'error');
          renderReader();
          return;
        }
        settings = { ...settings, ...(res.settings || {}) };
        initReaderFromSettings();
        readerMsg = {
          type: 'success',
          text: `阅读与听书设置已保存：主题 ${readerState.theme} · 字号 ${readerState.fontSize}px · 行距 ${readerState.lineHeight} · 听书${readerState.ttsEnabled ? '已启用' : '未启用'}。`,
        };
        toast('阅读与听书设置已保存', 'success');
        renderReader();
      });
    }
    const resetBtn = root.querySelector('#rd-reset');
    if (resetBtn) {
      resetBtn.addEventListener('click', () => {
        if (readerSaving) return;
        initReaderFromSettings();
        readerMsg = null;
        renderReader();
        toast('已还原为上次保存的阅读与听书设置', 'info');
      });
    }
  }

  // ====================================================================
  // (g) WebDAV 备份
  // ====================================================================
  let webdavConfig = null;
  let webdavFiles = [];
  let webdavLoading = true;
  let webdavError = '';
  let webdavFilesError = '';
  let webdavMsg = null;
  let webdavBusy = '';
  let webdavForm = { url: '', username: '', password: '', dir: '/daily-books/', auto_sync: false, sync_mode: 'upload' };

  function initWebdavForm() {
    const cfg = webdavConfig || {};
    webdavForm = {
      url: String(cfg.url || ''),
      username: String(cfg.username || ''),
      password: '',
      dir: String(cfg.dir || '/daily-books/'),
      auto_sync: !!cfg.auto_sync,
      sync_mode: cfg.sync_mode === 'sync' ? 'sync' : 'upload',
    };
  }

  function syncWebdavFormFromDom() {
    const root = body('webdav');
    if (!root) return;
    const urlEl = root.querySelector('#wd-url');
    if (!urlEl) return;
    webdavForm = {
      url: urlEl.value.trim(),
      username: (root.querySelector('#wd-username')?.value || '').trim(),
      password: root.querySelector('#wd-password')?.value || '',
      dir: (root.querySelector('#wd-dir')?.value || '').trim() || '/daily-books/',
      auto_sync: !!root.querySelector('#wd-auto-sync')?.checked,
      sync_mode: root.querySelector('#wd-sync-mode')?.value === 'sync' ? 'sync' : 'upload',
    };
  }

  async function fetchWebdavFiles() {
    const res = await call('backup.webdav.list');
    if (!alive) return;
    if (res.ok) {
      webdavFiles = Array.isArray(res.files) ? res.files : [];
      webdavFilesError = '';
    } else {
      webdavFiles = [];
      webdavFilesError = res.error || '读取远端备份列表失败';
    }
  }

  async function loadWebdav() {
    webdavLoading = true;
    webdavError = '';
    renderWebdav();
    const [gRes, lRes] = await Promise.all([call('backup.webdav.get'), call('backup.webdav.list')]);
    if (!alive) return;
    webdavLoading = false;
    if (!gRes.ok) {
      webdavError = gRes.error || '读取 WebDAV 配置失败';
      renderWebdav();
      return;
    }
    webdavConfig = gRes.config || {};
    initWebdavForm();
    if (lRes.ok) {
      webdavFiles = Array.isArray(lRes.files) ? lRes.files : [];
      webdavFilesError = '';
    } else {
      webdavFiles = [];
      webdavFilesError = lRes.error || '读取远端备份列表失败';
    }
    renderWebdav();
  }

  async function runWebdavDownload(remoteName) {
    if (webdavBusy) return;
    syncWebdavFormFromDom();
    const msg = remoteName
      ? `将下载远端备份「${remoteName}」并合并导入到当前数据（按更新时间保留较新记录），确定继续吗？`
      : '将下载远端最新备份并合并导入到当前数据（按更新时间保留较新记录），确定继续吗？';
    const ok = await confirmDialog(msg, { title: '从 WebDAV 恢复', confirmText: '下载并导入', danger: true });
    if (!ok || !alive) return;
    webdavBusy = 'download';
    webdavMsg = null;
    renderWebdav();
    const res = await call('backup.webdav.download', remoteName ? { remote_name: remoteName } : {});
    if (!alive) return;
    webdavBusy = '';
    if (!res.ok) {
      webdavMsg = { type: 'error', text: res.error || '下载失败' };
      toast(res.error || '从 WebDAV 下载失败', 'error');
      renderWebdav();
      return;
    }
    const r = res.restored || {};
    webdavMsg = {
      type: 'success',
      text: `已下载 ${res.file?.name || '备份'} 并导入：书架 ${r.bookshelf ?? '—'} 条 · 进度 ${r.progress ?? '—'} 条 · 书源 ${r.sources ?? '—'} 个 · 本地库副本已写入数据目录。`,
    };
    toast('已从 WebDAV 备份恢复', 'success');
    renderWebdav();
  }

  function renderWebdav() {
    const root = body('webdav');
    if (!root) return;
    if (webdavLoading) {
      root.innerHTML = loadingHtml('正在读取 WebDAV 配置…');
      return;
    }
    if (webdavError) {
      root.innerHTML = errorHtml(webdavError, { retryText: '重试' });
      const btn = root.querySelector('[data-retry]');
      if (btn) btn.addEventListener('click', loadWebdav);
      return;
    }
    const cfg = webdavConfig || {};
    const busy = webdavBusy;
    const hasPw = !!cfg.has_password;
    const filesHtml = webdavFilesError
      ? `<div class="inline-msg error">远端文件列表加载失败：${escapeHtml(webdavFilesError)} <button type="button" class="btn btn-sm" data-wd-refresh>重试</button></div>`
      : webdavFiles.length
        ? `<div class="list-rows">${webdavFiles
            .map((f) => `
              <div class="list-row">
                <div class="list-row-main">
                  <div class="list-row-title mono break-all">${escapeHtml(f.name || '未命名备份')}</div>
                  <div class="list-row-sub">${escapeHtml(formatBytes(f.size))} · ${escapeHtml(formatDateTime(f.modified))}</div>
                </div>
                <div class="list-row-actions">
                  <button type="button" class="btn btn-sm" data-wd-file="${escapeHtml(f.name || '')}" ${busy ? 'disabled' : ''} ${busy === 'download' ? 'disabled' : ''}>下载并恢复</button>
                </div>
              </div>`)
            .join('')}</div>`
        : '<div class="muted" style="padding:6px 0">远端暂无备份文件，可以点击「立即上传备份」创建第一份。</div>';

    root.innerHTML = `
      <form id="wd-form" class="form-grid" autocomplete="off">
        <div class="field full">
          <label for="wd-url">WebDAV 地址</label>
          <input class="input" id="wd-url" value="${escapeHtml(webdavForm.url)}" placeholder="https://dav.example.com/remote.php/dav/files/you" ${busy ? 'disabled' : ''} />
          <div class="field-hint">支持 Nextcloud / 坚果云 / 群晖等 WebDAV 服务（http / https）。</div>
        </div>
        <div class="field">
          <label for="wd-username">用户名</label>
          <input class="input" id="wd-username" value="${escapeHtml(webdavForm.username)}" placeholder="用户名" autocomplete="username" ${busy ? 'disabled' : ''} />
        </div>
        <div class="field">
          <label for="wd-password">密码 / 应用密码</label>
          <input class="input" id="wd-password" type="password" value="${escapeHtml(webdavForm.password)}" placeholder="${hasPw ? '已保存（留空则保持不变）' : '请输入密码'}" autocomplete="new-password" ${busy ? 'disabled' : ''} />
          <div class="field-hint">${hasPw ? '密码已加密保存；留空不会覆盖原密码。' : '还没有保存密码。'}</div>
        </div>
        <div class="field">
          <label for="wd-dir">远端目录</label>
          <input class="input" id="wd-dir" value="${escapeHtml(webdavForm.dir)}" placeholder="/daily-books/" ${busy ? 'disabled' : ''} />
          <div class="field-hint">上传前会自动创建不存在的目录。</div>
        </div>
        <div class="field">
          <label for="wd-sync-mode">同步模式</label>
          <select class="select" id="wd-sync-mode" ${busy ? 'disabled' : ''}>
            <option value="upload" ${webdavForm.sync_mode === 'upload' ? 'selected' : ''}>仅上传备份（upload）</option>
            <option value="sync" ${webdavForm.sync_mode === 'sync' ? 'selected' : ''}>上传并合并较新记录（sync）</option>
          </select>
          <div class="field-hint">密码只保存在本机加密存储中，不会写入明文备份。</div>
        </div>
        <div class="field full">
          <label class="check-row">
            <input type="checkbox" id="wd-auto-sync" ${webdavForm.auto_sync ? 'checked' : ''} ${busy ? 'disabled' : ''} />
            启动 / 退出时自动同步（auto_sync）
          </label>
        </div>
        <div class="form-actions field full">
          <button type="submit" class="btn btn-primary" ${busy ? 'disabled' : ''}>${busy === 'save' ? spinnerHtml('保存中…') : '保存 WebDAV 配置'}</button>
        </div>
      </form>

      <div class="divider"></div>

      <div class="sub-title">备份操作 <span class="muted" style="font-weight:400">上传前会先创建一份本地备份</span></div>
      <div class="row">
        <button type="button" class="btn" data-wd-test ${busy ? 'disabled' : ''}>${busy === 'test' ? spinnerHtml('测试中…') : '测试连接'}</button>
        <button type="button" class="btn" data-wd-upload ${busy ? 'disabled' : ''}>${busy === 'upload' ? spinnerHtml('上传中…') : '立即上传备份'}</button>
        <button type="button" class="btn" data-wd-download ${busy ? 'disabled' : ''}>${busy === 'download' ? spinnerHtml('下载中…') : '下载最新备份'}</button>
        <button type="button" class="btn btn-ghost" data-wd-refresh ${busy ? 'disabled' : ''}>${busy === 'list' ? spinnerHtml('刷新中…') : '刷新文件列表'}</button>
      </div>
      ${noticeHtml(webdavMsg)}

      <div class="sub-block">
        <div class="sub-title">远端备份文件 <span class="muted" style="font-weight:400">${webdavFiles.length} 个</span></div>
        ${filesHtml}
      </div>`;

    root.onclick = async (ev) => {
      if (webdavBusy) return;
      if (ev.target.closest('[data-wd-test]')) {
        syncWebdavFormFromDom();
        webdavBusy = 'test';
        webdavMsg = null;
        renderWebdav();
        const res = await call('backup.webdav.test');
        if (!alive) return;
        webdavBusy = '';
        if (res.ok) {
          webdavMsg = { type: 'success', text: res.message || '连接成功' };
          toast('WebDAV 连接测试通过', 'success');
        } else {
          webdavMsg = { type: 'error', text: res.error || '连接测试失败' };
          toast(res.error || 'WebDAV 连接测试失败', 'error');
        }
        renderWebdav();
        return;
      }
      if (ev.target.closest('[data-wd-upload]')) {
        const ok = await confirmDialog('将先创建一份本地备份，然后上传到 WebDAV 远端目录。确定继续吗？', {
          title: '上传备份到 WebDAV', confirmText: '上传', danger: false,
        });
        if (!ok || !alive) return;
        syncWebdavFormFromDom();
        webdavBusy = 'upload';
        webdavMsg = null;
        renderWebdav();
        const res = await call('backup.webdav.upload', { manual: true });
        if (!alive) return;
        if (res.ok) {
          webdavMsg = { type: 'success', text: `已上传备份：${res.remote_path || ''}（${formatBytes(res.file?.size)}）` };
          toast('备份已上传到 WebDAV', 'success');
          await fetchWebdavFiles();
        } else {
          webdavMsg = { type: 'error', text: res.error || '上传失败' };
          toast(res.error || '上传备份失败', 'error');
        }
        webdavBusy = '';
        renderWebdav();
        return;
      }
      if (ev.target.closest('[data-wd-download]')) {
        await runWebdavDownload('');
        return;
      }
      const fileBtn = ev.target.closest('[data-wd-file]');
      if (fileBtn) {
        await runWebdavDownload(fileBtn.dataset.wdFile || '');
        return;
      }
      if (ev.target.closest('[data-wd-refresh]')) {
        syncWebdavFormFromDom();
        webdavBusy = 'list';
        renderWebdav();
        await fetchWebdavFiles();
        if (!alive) return;
        webdavBusy = '';
        renderWebdav();
      }
    };

    root.onsubmit = async (ev) => {
      if (ev.target.id !== 'wd-form') return;
      ev.preventDefault();
      if (webdavBusy) return;
      webdavForm = {
        url: (root.querySelector('#wd-url')?.value || '').trim(),
        username: (root.querySelector('#wd-username')?.value || '').trim(),
        password: root.querySelector('#wd-password')?.value || '',
        dir: (root.querySelector('#wd-dir')?.value || '').trim() || '/daily-books/',
        auto_sync: !!root.querySelector('#wd-auto-sync')?.checked,
        sync_mode: root.querySelector('#wd-sync-mode')?.value === 'sync' ? 'sync' : 'upload',
      };
      if (!webdavForm.url) {
        webdavMsg = { type: 'error', text: '请填写 WebDAV 地址。' };
        toast('请填写 WebDAV 地址', 'error');
        renderWebdav();
        return;
      }
      if (!/^https?:\/\//i.test(webdavForm.url)) {
        webdavMsg = { type: 'error', text: 'WebDAV 地址需以 http:// 或 https:// 开头。' };
        toast('WebDAV 地址格式不正确', 'error');
        renderWebdav();
        return;
      }
      webdavBusy = 'save';
      webdavMsg = null;
      renderWebdav();
      const res = await call('backup.webdav.set', {
        url: webdavForm.url,
        username: webdavForm.username,
        password: webdavForm.password,
        dir: webdavForm.dir,
        auto_sync: webdavForm.auto_sync,
        sync_mode: webdavForm.sync_mode,
      });
      if (!alive) return;
      webdavBusy = '';
      if (!res.ok) {
        webdavMsg = { type: 'error', text: res.error || '保存失败' };
        toast(res.error || '保存 WebDAV 配置失败', 'error');
        renderWebdav();
        return;
      }
      webdavConfig = res.config || { ...(webdavConfig || {}), url: webdavForm.url, username: webdavForm.username, dir: webdavForm.dir, auto_sync: webdavForm.auto_sync, sync_mode: webdavForm.sync_mode };
      webdavMsg = { type: 'success', text: `WebDAV 配置已保存${webdavForm.password ? '（密码已更新）' : ''}。` };
      toast('WebDAV 配置已保存', 'success');
      await loadWebdav();
    };
  }

  // ====================================================================
  // (h) 本地备份
  // ====================================================================
  let localFiles = [];
  let localLoading = true;
  let localError = '';
  let localMsg = null;
  let localBusy = '';

  async function fetchLocalFiles() {
    const res = await call('backup.local.list');
    if (!alive) return;
    if (res.ok) {
      localFiles = Array.isArray(res.files) ? res.files : [];
      localError = '';
    } else {
      localFiles = [];
      localError = res.error || '读取本地备份失败';
    }
  }

  async function loadLocal() {
    localLoading = true;
    localError = '';
    renderLocal();
    await fetchLocalFiles();
    if (!alive) return;
    localLoading = false;
    renderLocal();
  }

  function renderLocal() {
    const root = body('local');
    if (!root) return;
    if (localLoading) {
      root.innerHTML = loadingHtml('正在读取本地备份列表…');
      return;
    }
    if (localError && !localFiles.length) {
      root.innerHTML = errorHtml(localError, { retryText: '重试' });
      const btn = root.querySelector('[data-retry]');
      if (btn) btn.addEventListener('click', loadLocal);
      return;
    }
    const keepDays = Number(settings?.backup_keep_days) || 7;
    const cutoff = Date.now() / 1000 - keepDays * 86400;
    const busy = localBusy;
    const rows = localFiles
      .map((f) => {
        const isManual = f.kind === 'manual';
        const overdue = !isManual && Number(f.created_at) < cutoff;
        const restoring = busy === `restore:${f.path}`;
        return `
          <div class="list-row">
            <div class="list-row-main">
              <div class="list-row-title">
                ${isManual ? '<span class="badge">手动备份</span>' : '<span class="badge neutral">自动备份</span>'}
                <span>${escapeHtml(fileBaseName(f.path))}</span>
                ${overdue ? '<span class="tag danger">超过保留期</span>' : ''}
              </div>
              <div class="list-row-sub mono break-all">${escapeHtml(f.path || '')}</div>
              <div class="list-row-sub">${escapeHtml(formatBytes(f.size))} · 创建于 ${escapeHtml(formatDateTime(f.created_at))}</div>
            </div>
            <div class="list-row-actions">
              <button type="button" class="btn btn-sm" data-lb-restore="${escapeHtml(f.path || '')}" ${busy ? 'disabled' : ''}>${restoring ? spinnerHtml('恢复中…') : '恢复'}</button>
            </div>
          </div>`;
      })
      .join('');

    root.innerHTML = `
      <div class="row row-between" style="margin-bottom:10px">
        <span class="muted">自动备份保留最近 ${keepDays} 天（每日一份），手动备份不会被自动清理；备份文件位于数据目录的 backups/ 文件夹。</span>
        <div class="row">
          <button type="button" class="btn btn-primary btn-sm" data-lb-create ${busy ? 'disabled' : ''}>${busy === 'create' ? spinnerHtml('备份中…') : '立即备份'}</button>
          <button type="button" class="btn btn-sm" data-lb-prune ${busy ? 'disabled' : ''}>${busy === 'prune' ? spinnerHtml('清理中…') : '清理过期备份'}</button>
          <button type="button" class="btn btn-sm btn-ghost" data-lb-refresh ${busy ? 'disabled' : ''}>${busy === 'refresh' ? spinnerHtml('刷新中…') : '刷新列表'}</button>
        </div>
      </div>
      ${localError && localFiles.length ? `<div class="inline-msg error">刷新列表失败：${escapeHtml(localError)}</div>` : ''}
      ${noticeHtml(localMsg)}
      <div class="sub-block" style="margin-top:10px">
        ${localFiles.length
          ? `<div class="list-rows">${rows}</div>`
          : emptyHtml({
              icon: '🗂️',
              title: '还没有本地备份',
              desc: '点击「立即备份」创建第一份备份，包含书架、阅读进度、反馈、书源、设置与书库数据。',
              actionHtml: `<button type="button" class="btn btn-primary" data-lb-create ${busy ? 'disabled' : ''}>立即备份</button>`,
            })}
      </div>`;

    root.onclick = async (ev) => {
      if (localBusy) return;
      if (ev.target.closest('[data-lb-create]')) {
        localBusy = 'create';
        localMsg = null;
        renderLocal();
        const res = await call('backup.local.create', { manual: true });
        if (!alive) return;
        if (res.ok) {
          localMsg = { type: 'success', text: `已创建手动备份：${res.file?.path || ''}（${formatBytes(res.file?.size)}）` };
          toast('本地备份已创建', 'success');
          await fetchLocalFiles();
        } else {
          localMsg = { type: 'error', text: res.error || '创建备份失败' };
          toast(res.error || '创建本地备份失败', 'error');
        }
        localBusy = '';
        renderLocal();
        return;
      }
      if (ev.target.closest('[data-lb-prune]')) {
        const keepDays = Number(settings?.backup_keep_days) || 7;
        const oldAuto = localFiles.filter((f) => f.kind !== 'manual' && Number(f.created_at) < Date.now() / 1000 - keepDays * 86400).length;
        const ok = await confirmDialog(
          `将清理超过 ${keepDays} 天的自动备份${oldAuto ? `（当前列表中有 ${oldAuto} 个）` : ''}，手动备份不会被清理。确定继续吗？`,
          { title: '清理过期备份', confirmText: '清理', danger: true },
        );
        if (!ok || !alive) return;
        localBusy = 'prune';
        localMsg = null;
        renderLocal();
        const res = await call('backup.local.prune', { keep_days: keepDays });
        if (!alive) return;
        if (res.ok) {
          localMsg = { type: 'success', text: `已清理 ${Number(res.removed) || 0} 个超过 ${keepDays} 天的自动备份。` };
          toast(`已清理 ${Number(res.removed) || 0} 个过期备份`, 'success');
          await fetchLocalFiles();
        } else {
          localMsg = { type: 'error', text: res.error || '清理失败' };
          toast(res.error || '清理过期备份失败', 'error');
        }
        localBusy = '';
        renderLocal();
        return;
      }
      if (ev.target.closest('[data-lb-refresh]')) {
        localBusy = 'refresh';
        localMsg = null;
        renderLocal();
        await fetchLocalFiles();
        if (!alive) return;
        localBusy = '';
        renderLocal();
        return;
      }
      const restoreBtn = ev.target.closest('[data-lb-restore]');
      if (restoreBtn) {
        const path = restoreBtn.dataset.lbRestore || '';
        const ok = await confirmDialog(
          '恢复备份会用备份中的数据覆盖当前书库、书架、进度、反馈、书源与设置，确定继续吗？\n（原数据库副本会写入数据目录 restored-daily-books.db）',
          { title: '恢复本地备份', confirmText: '恢复备份', danger: true },
        );
        if (!ok || !alive) return;
        localBusy = `restore:${path}`;
        localMsg = null;
        renderLocal();
        const res = await call('backup.local.restore', { path });
        if (!alive) return;
        localBusy = '';
        if (res.ok) {
          const r = res.restored || {};
          localMsg = {
            type: 'success',
            text: `已从备份恢复：书架 ${r.bookshelf ?? '—'} 条 · 进度 ${r.progress ?? '—'} 条 · 反馈 ${r.feedback ?? '—'} 条 · 书源 ${r.sources ?? '—'} 个；数据库副本：${r.db_copy || '已写入数据目录'}。`,
          };
          toast('已从本地备份恢复', 'success');
        } else {
          localMsg = { type: 'error', text: res.error || '恢复失败' };
          toast(res.error || '恢复本地备份失败', 'error');
        }
        renderLocal();
      }
    };
  }

  // ====================================================================
  // (i) 数据导入导出
  // ====================================================================
  let dataMsg = null;
  let dataBusy = '';
  let snapshotFileName = '';

  function readFileText(file) {
    if (file && typeof file.text === 'function') return file.text();
    return new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result || ''));
      reader.onerror = () => reject(reader.error || new Error('读取文件失败'));
      reader.readAsText(file);
    });
  }

  async function handleSnapshotFile(file) {
    if (!file || dataBusy) return;
    snapshotFileName = file.name || 'snapshot.json';
    dataBusy = 'import';
    dataMsg = { type: 'info', text: `正在读取 ${snapshotFileName}…` };
    renderData();
    let text;
    try {
      text = await readFileText(file);
    } catch (err) {
      if (!alive) return;
      dataBusy = '';
      dataMsg = { type: 'error', text: `读取文件失败：${err?.message || err}` };
      toast('读取快照文件失败', 'error');
      renderData();
      return;
    }
    if (!alive) return;
    let parsed;
    try {
      parsed = JSON.parse(text);
    } catch (err) {
      dataBusy = '';
      dataMsg = { type: 'error', text: `JSON 解析失败：${err.message}` };
      toast('快照文件不是合法的 JSON', 'error');
      renderData();
      return;
    }
    let payload = null;
    if (Array.isArray(parsed)) payload = { library: parsed };
    else if (parsed && Array.isArray(parsed.library)) payload = { library: parsed.library };
    else if (parsed && parsed.snapshot && Array.isArray(parsed.snapshot.library)) payload = { library: parsed.snapshot.library };
    else if (parsed && Array.isArray(parsed.catalog)) payload = { library: parsed.catalog };
    if (!payload) {
      dataBusy = '';
      dataMsg = { type: 'error', text: '文件里没有找到 library 或 catalog 数组，无法导入。' };
      toast('快照格式不正确', 'error');
      renderData();
      return;
    }
    const res = await call('catalog.import', payload);
    if (!alive) return;
    dataBusy = '';
    if (!res.ok) {
      dataMsg = { type: 'error', text: res.error || '导入失败' };
      toast(res.error || '导入书库快照失败', 'error');
      renderData();
      return;
    }
    const imported = Number(res.imported) || 0;
    const skipped = Number(res.skipped) || 0;
    dataMsg = {
      type: 'success',
      text: `已从 ${snapshotFileName} 导入书库：新增 ${imported} 本${skipped ? `，跳过 ${skipped} 本（重复或缺少书名）` : ''}。`,
    };
    toast(`书库快照导入完成：新增 ${imported} 本`, 'success');
    renderData();
  }

  async function handleExportBundle() {
    if (dataBusy) return;
    dataBusy = 'export';
    dataMsg = null;
    renderData();
    const res = await call('export.bundle');
    if (!alive) return;
    dataBusy = '';
    if (!res.ok) {
      dataMsg = { type: 'error', text: res.error || '导出失败' };
      toast(res.error || '导出离线数据包失败', 'error');
      renderData();
      return;
    }
    let bundle = res.bundle;
    if (!bundle) {
      const copy = { ...res };
      delete copy.ok;
      delete copy.filename;
      bundle = copy;
    }
    const filename = res.filename || `daily-books-bundle-${compactDate()}.json`;
    try {
      const text = JSON.stringify(bundle, null, 2);
      const blob = new Blob([text], { type: 'application/json' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = filename;
      a.style.display = 'none';
      document.body.appendChild(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 2000);
      const bits = [];
      if (Array.isArray(bundle.catalog)) bits.push(`书库 ${bundle.catalog.length} 本`);
      if (Array.isArray(bundle.bookshelf)) bits.push(`书架 ${bundle.bookshelf.length} 本`);
      if (Array.isArray(bundle.sources)) bits.push(`书源 ${bundle.sources.length} 个`);
      dataMsg = {
        type: 'success',
        text: `已导出 ${filename}${bits.length ? `（${bits.join(' · ')}）` : ''}，文件已开始下载，请查看浏览器的下载目录。`,
      };
      toast('离线数据包已导出', 'success');
    } catch (err) {
      dataMsg = { type: 'error', text: `生成下载文件失败：${err?.message || err}` };
      toast('导出失败', 'error');
    }
    renderData();
  }

  function renderData() {
    const root = body('data');
    if (!root) return;
    const busy = dataBusy;
    root.innerHTML = `
      <div class="import-export-grid">
        <div class="drop-card">
          <div class="drop-card-title">📥 导入书库快照 JSON</div>
          <div class="drop-card-desc">选择书库快照文件（JSON），读取其中的 <code>library</code> 数组并合并进书库。已有的书会按「标题 + 作者」去重跳过。</div>
          <div class="row">
            <input type="file" id="snapshot-file" accept=".json,application/json" hidden />
            <button type="button" class="btn" data-snap-pick ${busy ? 'disabled' : ''}>${busy === 'import' ? spinnerHtml('导入中…') : '选择 JSON 文件…'}</button>
            <span class="muted break-all" id="snapshot-filename">${snapshotFileName ? escapeHtml(snapshotFileName) : '尚未选择文件'}</span>
          </div>
          <div class="field-hint">支持格式：<code>{"library":[...]}</code>、纯数组 <code>[...]</code>、<code>{"snapshot":{"library":[...]}}</code> 或 <code>{"catalog":[...]}</code>。</div>
        </div>
        <div class="drop-card">
          <div class="drop-card-title">📤 导出离线数据包</div>
          <div class="drop-card-desc">生成兼容 v2 的 <code>daily-books-bundle-v1</code> JSON 文件（含设置、书库、书架、书源、反馈与今日书单），可归档或用于安卓端导入。</div>
          <div class="row">
            <button type="button" class="btn btn-primary" data-export-bundle ${busy ? 'disabled' : ''}>${busy === 'export' ? spinnerHtml('导出中…') : '导出离线数据包'}</button>
          </div>
          <div class="field-hint">数据包只包含非机密项，Z-Library 密码、API Key、邮箱授权码与 WebDAV 密码不会导出。</div>
        </div>
      </div>
      ${noticeHtml(dataMsg)}`;

    root.onclick = (ev) => {
      if (ev.target.closest('[data-snap-pick]')) {
        root.querySelector('#snapshot-file')?.click();
        return;
      }
      if (ev.target.closest('[data-export-bundle]')) {
        handleExportBundle();
      }
    };
    root.onchange = (ev) => {
      if (ev.target.id === 'snapshot-file') {
        const input = ev.target;
        const file = input.files && input.files[0];
        input.value = '';
        if (file) handleSnapshotFile(file);
      }
    };
  }

  // ====================================================================
  // 启动
  // ====================================================================
  /** 「关于」分组页：读取版本号与应用名称（app.info）。 */
  async function loadAbout() {
    const verEl = container.querySelector('#settings-about-version');
    const nameEl = container.querySelector('#settings-about-name');
    if (!verEl) return;
    try {
      const res = await call('app.info');
      if (!alive) return;
      if (res && res.ok) {
        verEl.textContent = `v${res.version || '?'}`;
        if (nameEl && res.name) nameEl.textContent = res.name;
      } else {
        verEl.textContent = res?.error || '读取失败';
      }
    } catch (err) {
      if (!alive) return;
      verEl.textContent = err?.message || '读取失败';
    }
  }

  async function init() {
    renderData();
    renderLayout();
    renderShelfView();
    loadTaste();
    loadZlib();
    loadLlm();
    loadMail();
    loadWebdav();
    loadLocal();
    if (activeGroup.id === 'about') loadAbout();
    const pSettings = loadSettings();
    const pVoices = loadVoices();
    await Promise.all([pSettings, pVoices]);
  }

  await init();

  return () => {
    alive = false;
  };
}

export default { render };
