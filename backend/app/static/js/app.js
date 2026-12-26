/* Daily Books · 公共工具 + 今日书单（前台主页面）
 * 纯原生 JS，无外部依赖；所有网络请求都经过 api()，统一处理 401 / 错误形状。
 */
(function () {
  'use strict';

  const THEME_KEY = 'db-theme';
  const MAX_DOWNLOAD = 10;

  const $ = (selector, root) => (root || document).querySelector(selector);
  const $$ = (selector, root) => Array.prototype.slice.call((root || document).querySelectorAll(selector));

  /* ---------------------------------------------------------------- 基础工具 */

  function esc(value) {
    return String(value === null || value === undefined ? '' : value)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  class ApiError extends Error {
    constructor(status, message) {
      super(message);
      this.name = 'ApiError';
      this.status = status;
    }
  }

  function sleep(ms) {
    return new Promise(resolve => setTimeout(resolve, ms));
  }

  function toastHost() {
    let host = $('#toast-host');
    if (!host) {
      host = document.createElement('div');
      host.id = 'toast-host';
      host.className = 'toast-host';
      host.setAttribute('role', 'status');
      host.setAttribute('aria-live', 'polite');
      document.body.appendChild(host);
    }
    return host;
  }

  function toast(message, kind) {
    if (!message) return;
    const host = toastHost();
    const node = document.createElement('div');
    node.className = 'toast' + (kind ? ' toast-' + kind : '');
    node.textContent = String(message);
    host.appendChild(node);
    setTimeout(() => node.classList.add('toast-out'), 3200);
    setTimeout(() => {
      if (node.parentNode) node.parentNode.removeChild(node);
    }, 3700);
  }

  function goLogin() {
    const here = location.pathname + location.search + location.hash;
    const next = here && here.indexOf('/admin') !== 0 ? here : '/';
    location.href = '/admin?next=' + encodeURIComponent(next);
  }

  /**
   * 统一请求入口。
   * - 401：默认跳转 /admin 登录（redirectOn401:false 时交给页面处理）
   * - {ok:false,error}：抛出 ApiError，并按需 toast
   * - 网络断开：抛出 ApiError(0)，不白屏
   */
  async function api(path, options) {
    const opts = Object.assign(
      { method: 'GET', quiet: false, redirectOn401: true, timeout: 0 },
      options || {}
    );
    const init = {
      method: opts.method,
      headers: { Accept: 'application/json' },
      credentials: 'same-origin',
      cache: 'no-store'
    };
    if (opts.formData) {
      init.body = opts.formData;
    } else if (opts.body !== undefined && opts.body !== null) {
      init.headers['Content-Type'] = 'application/json';
      init.body = typeof opts.body === 'string' ? opts.body : JSON.stringify(opts.body);
    }

    let timer = null;
    if (opts.timeout) {
      const controller = new AbortController();
      init.signal = controller.signal;
      timer = setTimeout(() => controller.abort(), opts.timeout);
    }

    let response;
    try {
      response = await fetch(path, init);
    } catch (error) {
      const aborted = error && error.name === 'AbortError';
      const apiError = new ApiError(0, aborted ? '请求超时，请稍后重试' : '连不上服务，请确认程序还在运行后重试');
      if (!opts.quiet) toast(apiError.message, 'error');
      throw apiError;
    } finally {
      if (timer) clearTimeout(timer);
    }

    let data = null;
    try {
      data = await response.json();
    } catch (error) {
      data = null;
    }

    if (response.status === 401) {
      const apiError = new ApiError(401, (data && (data.error || data.detail)) || '未登录');
      apiError.data = data;
      if (opts.redirectOn401) {
        goLogin();
        throw apiError;
      }
      if (!opts.quiet) toast(apiError.message, 'error');
      throw apiError;
    }

    if (!response.ok || data === null || (data && data.ok === false)) {
      const message = (data && (data.error || data.detail)) ||
        ('请求失败（HTTP ' + response.status + '）');
      const apiError = new ApiError(response.status, message);
      apiError.data = data;
      if (!opts.quiet) toast(message, 'error');
      throw apiError;
    }

    return data;
  }

  /* ---------------------------------------------------------------- 格式化 */

  function fmtNum(value) {
    const number = Number(value);
    return Number.isFinite(number) ? number.toLocaleString('zh-CN') : '';
  }

  function fmtRating(value) {
    const number = Number(value);
    return Number.isFinite(number) && number > 0 ? '★ ' + number.toFixed(1) : '';
  }

  // 多来源评分分级：>=8.5 强调、7.0~8.5 次要、<7.0 灰
  function ratingTier(score) {
    if (score >= 8.5) return 'high';
    if (score >= 7.0) return 'mid';
    return 'low';
  }

  // 单个来源 chip 的显示文本：scale 非 10 用原始分（如 Z-Library 4.2/5），
  // 否则用归一后的 0~10 分（如 豆瓣 9.0 / 起点 8.7）。
  function ratingText(item) {
    const label = String(item.label || item.source || '');
    const score = Number(item.score);
    const scale = Number(item.scale);
    const raw = Number(item.raw);
    if (Number.isFinite(scale) && scale > 0 && scale !== 10 &&
        Number.isFinite(raw) && raw > 0) {
      return label + ' ' + raw + '/' + scale;
    }
    if (Number.isFinite(score) && score > 0) {
      return label + ' ' + score.toFixed(1);
    }
    return label;
  }

  // 渲染「多来源评分」chips；没有 ratings（或空数组）退回原 book.rating 单值显示。
  // 最多展示 3 个来源，多的折叠成 +N。所有输出经 esc() 转义。
  function fmtRatings(book) {
    const list = Array.isArray(book && book.ratings) ? book.ratings : [];
    if (!list.length) {
      const rating = fmtRating(book && book.rating);
      const votes = Number(book && book.votes) > 0 ? fmtNum(book.votes) + ' 人评价' : '';
      if (!rating) return '';
      return '<span class="rating">' + esc(rating) + (votes ? ' · ' + esc(votes) : '') + '</span>';
    }
    const SHOWN = 3;
    const visible = list.slice(0, SHOWN);
    const extra = list.length - visible.length;
    const bits = visible.map(function (item) {
      if (!item) return '';
      const label = String(item.label || item.source || '');
      if (!label) return '';
      const score = Number(item.score);
      const votes = Number(item.votes);
      const tier = ratingTier(score);
      const title = votes > 0 ? ' title="' + esc(fmtNum(votes) + ' 人评价') + '"' : '';
      const cls = 'rating-chip ' + tier;
      const text = esc(ratingText(item));
      if (item.url) {
        return '<a class="' + cls + '" href="' + esc(item.url) + '" target="_blank" rel="noopener"' + title + '>' + text + '</a>';
      }
      return '<span class="' + cls + '"' + title + '>' + text + '</span>';
    }).filter(Boolean);
    if (extra > 0) {
      bits.push('<span class="rating-chip more" title="' + esc('还有 ' + extra + ' 个来源') + '">+' + extra + '</span>');
    }
    return bits.length ? '<span class="ratings">' + bits.join('') + '</span>' : '';
  }

  function fmtSize(value) {
    if (value === null || value === undefined || value === '') return '';
    if (typeof value === 'string' && !/^\d+$/.test(value.trim())) return value.trim();
    const bytes = Number(value);
    if (!Number.isFinite(bytes) || bytes <= 0) return '';
    if (bytes >= 1024 * 1024 * 1024) return (bytes / 1024 / 1024 / 1024).toFixed(1) + ' GB';
    if (bytes >= 1024 * 1024) return (bytes / 1024 / 1024).toFixed(1) + ' MB';
    if (bytes >= 1024) return Math.round(bytes / 1024) + ' KB';
    return bytes + ' B';
  }

  function fmtDay(value) {
    if (!value) return '';
    const matched = /^(\d{4})-(\d{2})-(\d{2})$/.exec(String(value));
    if (!matched) return String(value);
    const date = new Date(Number(matched[1]), Number(matched[2]) - 1, Number(matched[3]));
    const week = ['周日', '周一', '周二', '周三', '周四', '周五', '周六'][date.getDay()];
    return matched[1] + ' 年 ' + Number(matched[2]) + ' 月 ' + Number(matched[3]) + ' 日 · ' + week;
  }

  function fmtTime(value) {
    if (value === null || value === undefined || value === '') return '';
    const date = typeof value === 'number' ? new Date(value * 1000) : new Date(value);
    if (Number.isNaN(date.getTime())) return String(value);
    const pad = number => String(number).padStart(2, '0');
    return date.getFullYear() + '-' + pad(date.getMonth() + 1) + '-' + pad(date.getDate()) +
      ' ' + pad(date.getHours()) + ':' + pad(date.getMinutes());
  }

  function fmtElapsed(seconds) {
    const total = Math.max(0, Math.round(Number(seconds) || 0));
    if (total < 60) return total + ' 秒';
    return Math.floor(total / 60) + ' 分 ' + (total % 60) + ' 秒';
  }

  /* ---------------------------------------------------------------- 主题与导航 */

  function applyTheme(theme) {
    const value = theme === 'dark' || theme === 'light' ? theme : 'warm';
    document.documentElement.dataset.theme = value;
    try {
      localStorage.setItem(THEME_KEY, value);
    } catch (error) {
      /* 隐私模式下 localStorage 可能不可用，忽略即可 */
    }
  }

  async function loadTheme() {
    try {
      const cached = localStorage.getItem(THEME_KEY);
      if (cached) applyTheme(cached);
    } catch (error) {
      /* 忽略 */
    }
    try {
      const data = await api('/api/settings', { quiet: true, redirectOn401: false });
      const settings = data && data.settings ? data.settings : data;
      if (settings && settings.theme) applyTheme(settings.theme);
    } catch (error) {
      /* 未登录或设置读不到时保持暖纸色 */
    }
  }

  function markNav() {
    const path = location.pathname;
    const key = path === '/' ? 'today' : (path.indexOf('/catalog') === 0 ? 'catalog' : (path.indexOf('/admin') === 0 ? 'admin' : ''));
    $$('[data-nav]').forEach(link => {
      const on = link.getAttribute('data-nav') === key;
      link.classList.toggle('is-active', on);
      if (on) link.setAttribute('aria-current', 'page');
      else link.removeAttribute('aria-current');
    });
  }

  /* ---------------------------------------------------------------- 今日书单 */

  function initIndex() {
    const area = $('#list-area');
    if (!area) return;

    const pick = {
      busy: false,
      busyLabel: '',
      jobId: '',
      titles: [],
      rows: new Map(),
      failures: 0
    };
    const marks = new Map();  // 书名 -> like / dislike，用于刷新后回显

    function say(message, kind) {
      const node = $('#pick-summary');
      if (!node) return;
      node.textContent = message || '';
      node.className = 'pick-summary' + (kind ? ' is-' + kind : '');
    }

    function setStatus(row, message, kind) {
      if (!row) return;
      const node = $('.status', row);
      if (!node) return;
      node.textContent = message || '';
      node.className = 'status' + (kind ? ' is-' + kind : '');
    }

    function clearStatuses() {
      pick.rows.forEach(row => {
        setStatus(row, '', '');
        row.classList.remove('is-done', 'is-failed');
        row.removeAttribute('title');
      });
    }

    function syncPick() {
      const rows = Array.from(pick.rows.values());
      const boxes = [];
      rows.forEach(row => {
        const box = $('.pick-box', row);
        if (!box) return;
        box.disabled = pick.busy;
        boxes.push(box);
        row.classList.toggle('is-picked', !!box.checked);
      });
      const checked = boxes.filter(box => box.checked);
      const all = $('#pick-all');
      if (all) {
        all.checked = boxes.length > 0 && checked.length === boxes.length;
        all.indeterminate = checked.length > 0 && checked.length < boxes.length;
        all.disabled = pick.busy || boxes.length === 0;
      }
      const invert = $('#pick-invert');
      if (invert) invert.disabled = pick.busy || boxes.length === 0;
      const count = $('#pick-count');
      if (count) count.textContent = '已选 ' + checked.length + ' 本';
      const action = $('#pick-download');
      if (action) {
        action.disabled = pick.busy || checked.length === 0;
        action.textContent = pick.busy ? (pick.busyLabel || '处理中…') : '下载选中';
      }
      return checked;
    }

    function emptyCard() {
      return '<div class="card empty">' +
        '<p class="empty-title">今天的书单还是空的</p>' +
        '<p class="empty-text">先去后台导入线上书库，再回来看看今天推荐什么。</p>' +
        '<p class="empty-actions"><a class="btn btn-primary" href="/admin">去后台导入线上书库</a></p>' +
        '</div>';
    }

    function loginCard() {
      return '<div class="card empty">' +
        '<p class="empty-title">需要先登录</p>' +
        '<p class="empty-text">今日书单需要登录后台才能查看，登录后会回到这一页。</p>' +
        '<p class="empty-actions"><a class="btn btn-primary" href="/admin?next=' +
        encodeURIComponent('/') + '">去后台登录</a></p>' +
        '</div>';
    }

    function errorCard(message) {
      return '<div class="card empty is-error">' +
        '<p class="empty-title">书单读取失败</p>' +
        '<p class="empty-text">' + esc(message) + '</p>' +
        '<p class="empty-actions">' +
        '<button class="btn" type="button" id="retry-books">重试</button>' +
        '<a class="btn btn-ghost" href="/admin">去后台看看</a>' +
        '</p></div>';
    }

    function bookRow(book, index) {
      const title = String(book.title || '未命名');
      const url = book.zlib_url || '';
      const source = book.source_label || book.source || '';
      const ratingsHtml = fmtRatings(book);

      const metaBits = [];
      if (ratingsHtml) metaBits.push(ratingsHtml);
      if (book.author) metaBits.push('<span>' + esc(book.author) + '</span>');
      if (book.category) metaBits.push('<span class="badge badge-cat">' + esc(book.category) + '</span>');
      const metaLine = metaBits.length
        ? '<p class="meta">' + metaBits.join('<span class="sep">·</span>') + '</p>'
        : '';
      const metaExtra = book.meta && String(book.meta) !== String(book.author || '')
        ? '<p class="meta meta-dim">' + esc(book.meta) + '</p>'
        : '';
      const summary = String(book.summary || '').trim();
      const reviews = (Array.isArray(book.reviews) ? book.reviews : []).filter(function (r) {
        return r && String(r.content || '').trim();
      }).slice(0, 3);
      // 有真实豆瓣简介/短评时，不再显示「豆瓣 9.1 分…口碑新书」这种模板废话；
      // 没有简介的书（豆瓣查不到）才用模板 why 兜底；大模型写的 why 保留。
      const hasRealContent = !!(summary || reviews.length);
      const showWhy = !!book.why && !(hasRealContent && book.why_source === 'template');
      const why = showWhy ? '<p class="why">' + esc(book.why) + '</p>' : '';
      let contentHtml = '';
      if (summary) {
        contentHtml += '<div class="book-desc">' +
          '<span class="desc-label">' + esc(book.summary_source || '豆瓣简介') + '</span>' +
          '<p class="book-summary">' + esc(summary) + '</p></div>';
      }
      if (reviews.length) {
        const reviewHtml = reviews.map(function (r) {
          const votes = parseInt(r.votes || 0, 10) || 0;
          const head = '<span class="review-author">' + esc(r.author || '豆瓣读者') + '</span>' +
            (r.rating ? '<span class="review-rating">' + esc(r.rating) + '</span>' : '') +
            (votes ? '<span class="review-votes">' + votes + ' 人觉得有用</span>' : '') +
            (r.url ? '<a class="review-src" href="' + esc(r.url) + '" target="_blank" rel="noopener">原文</a>' : '');
          return '<div class="review"><div class="review-head">' + head + '</div>' +
            '<p class="review-text">' + esc(String(r.content || '')) + '</p></div>';
        }).join('');
        contentHtml += '<div class="book-reviews"><span class="reviews-label">豆瓣高赞短评</span>' + reviewHtml + '</div>';
      }
      const tagBits = (Array.isArray(book.tags) ? book.tags : []).map(function (t) {
        const label = t && t.tag ? String(t.tag) : '';
        if (!label) return '';
        const dim = t && t.dim ? String(t.dim) : '';
        return '<span class="book-tag' + (dim ? ' dim-' + esc(dim) : '') + '">' + esc(label) + '</span>';
      }).filter(Boolean);
      const tagLine = tagBits.length ? '<div class="book-tags">' + tagBits.join('') + '</div>' : '';

      const buyLinks = (Array.isArray(book.buy_links) ? book.buy_links : []).filter(link => link && link.url);
      const buyBits = [];
      if (url) {
        buyBits.push('<a class="zl" href="' + esc(url) + '" target="_blank" rel="noopener">Z-Library 直达</a>');
      }
      if (buyLinks.length) {
        buyBits.push('<span class="lab">购买搜索：</span>' + buyLinks.map(link =>
          '<a href="' + esc(link.url) + '" target="_blank" rel="noopener">' + esc(link.name || '搜索') + '</a>'
        ).join(' '));
      }
      const buy = buyBits.length ? '<p class="buy">' + buyBits.join(' ') + '</p>' : '';

      const titleHtml = url
        ? '<a href="' + esc(url) + '" target="_blank" rel="noopener">' + esc(title) + '</a>'
        : esc(title);

      return '<li class="book" data-title="' + esc(title) + '">' +
        '<label class="pick"><input class="pick-box" type="checkbox" data-title="' + esc(title) +
        '" aria-label="选择《' + esc(title) + '》"></label>' +
        '<div class="rank">' + String(index + 1).padStart(2, '0') + '</div>' +
        '<div class="body">' +
        '<div class="titleline"><h2 class="book-title">' + titleHtml + '</h2>' +
        (source ? '<span class="badge badge-source">' + esc(source) + '</span>' : '') +
        '<span class="status" role="status"></span></div>' +
        metaLine + tagLine + metaExtra + why + contentHtml + buy +
        '</div>' +
        '<div class="feedback" aria-label="口味反馈">' +
        '<button class="fb-btn" type="button" data-verdict="like" data-title="' + esc(title) +
        '" data-family="' + esc(book.family || book.category || '') + '" title="喜欢这本书，下次多推同类">' +
        '<span class="fb-ico" aria-hidden="true">👍</span><span>喜欢</span></button>' +
        '<button class="fb-btn" type="button" data-verdict="dislike" data-title="' + esc(title) +
        '" data-family="' + esc(book.family || book.category || '') + '" title="不感兴趣，下次不再推荐这本">' +
        '<span class="fb-ico" aria-hidden="true">🚫</span><span>不感兴趣</span></button>' +
        '</div></li>';
    }

    function allMarkedCard() {
      return '<div class="card empty">' +
        '<p class="empty-title">今天的书都标记完了</p>' +
        '<p class="empty-text">标记会直接影响明天的推荐；也可以去书库目录里自己挑几本。</p>' +
        '<p class="empty-actions">' +
        '<a class="btn btn-primary" href="/catalog">去书库目录看看</a>' +
        '<a class="btn btn-ghost" href="/admin#settings">看看口味反馈</a>' +
        '</p></div>';
    }

    function renderBooks(data) {
      const books = Array.isArray(data.books) ? data.books : [];
      const title = $('#day-title');
      const sub = $('#day-sub');
      document.title = '今日书单' + (data.day ? ' · ' + data.day : '');
      if (title) title.textContent = fmtDay(data.day) || '今天';
      if (sub) sub.textContent = books.length ? ('共 ' + books.length + ' 本，勾选后可以批量下载到本机。') : '';

      pick.rows = new Map();
      renderListTags(books);
      if (!books.length) {
        area.innerHTML = emptyCard();
        syncPick();
        return;
      }

      area.innerHTML = '<ul class="book-list" id="books">' + books.map(bookRow).join('') + '</ul>';
      $$('#books > li').forEach(row => {
        pick.rows.set(row.getAttribute('data-title') || '', row);
      });
      syncPick();
      applyMarks();
      loadFeedback();
    }

    /* -------------------------------------------------------- 口味反馈 */

    function applyMarks() {
      if (!marks.size) return;
      pick.rows.forEach((row, title) => {
        const verdict = marks.get(title);
        if (!verdict) return;
        $$('.fb-btn', row).forEach(button => {
          button.classList.toggle('is-active', button.getAttribute('data-verdict') === verdict);
        });
      });
    }

    async function loadFeedback() {
      try {
        const data = await api('/api/feedback', { quiet: true, redirectOn401: false });
        const items = Array.isArray(data.items) ? data.items : (Array.isArray(data) ? data : []);
        items.forEach(item => {
          if (item && item.title && item.verdict) marks.set(String(item.title), String(item.verdict));
        });
        applyMarks();
      } catch (error) {
        /* 反馈读不到不影响书单本身 */
      }
    }

    function collapseRow(row) {
      const title = row.getAttribute('data-title') || '';
      const box = $('.pick-box', row);
      if (box) box.checked = false;
      pick.rows.delete(title);
      row.classList.add('is-leaving');
      const sub = $('#day-sub');
      if (sub) {
        sub.textContent = pick.rows.size
          ? ('共 ' + pick.rows.size + ' 本，勾选后可以批量下载到本机。')
          : '';
      }
      syncPick();
      setTimeout(() => {
        if (row.parentNode) row.parentNode.removeChild(row);
        if (!pick.rows.size) area.innerHTML = allMarkedCard();
      }, 380);
    }

    async function sendFeedback(button, row) {
      if (button.disabled) return;
      const title = button.getAttribute('data-title') || '';
      const verdict = button.getAttribute('data-verdict') || '';
      const family = button.getAttribute('data-family') || '';
      if (!title || (verdict !== 'like' && verdict !== 'dislike')) return;

      const buttons = $$('.feedback .fb-btn', row);
      buttons.forEach(item => { item.disabled = true; });
      try {
        await api('/api/feedback', {
          method: 'POST',
          body: { title: title, verdict: verdict, family: family },
          quiet: true
        });
        marks.set(title, verdict);
        buttons.forEach(item => {
          item.classList.toggle('is-active', item.getAttribute('data-verdict') === verdict);
        });
        if (verdict === 'like') {
          toast('已记录：喜欢《' + title + '》', 'ok');
        } else {
          toast('已记录，下次不会再推荐这本', 'ok');
          collapseRow(row);
        }
      } catch (error) {
        if (error.status === 401) toast('需要先在后台登录。', 'warn');
        else toast('反馈没有保存：' + error.message, 'error');
      } finally {
        buttons.forEach(item => { item.disabled = false; });
      }
    }

    async function loadBooks() {
      area.innerHTML = '<div class="card loading"><span class="spinner" aria-hidden="true"></span>正在读取今天的书单…</div>';
      try {
        const data = await api('/api/books/today', { quiet: true, redirectOn401: false });
        renderBooks(data || {});
      } catch (error) {
        if (error.status === 401) {
          // 未登录：直接去后台登录，登录后回到这一页
          goLogin();
          area.innerHTML = loginCard();
          return;
        }
        area.innerHTML = errorCard(error.message);
        const retry = $('#retry-books');
        if (retry) retry.addEventListener('click', loadBooks);
      }
    }

    async function loadQuota() {
      const note = $('#quota-note');
      if (!note) return;
      try {
        const data = await api('/api/zlib/quota', { quiet: true, redirectOn401: false });
        const remaining = Number(data.remaining);
        const limit = Number(data.limit);
        const used = Number(data.used);
        if (Number.isFinite(remaining) && Number.isFinite(limit)) {
          const parts = ['当前剩余下载额度 ' + remaining + ' / ' + limit];
          if (Number.isFinite(used)) parts.push('已用 ' + used);
          if (data.reset_text) parts.push(String(data.reset_text));
          note.textContent = parts.join(' · ');
          note.className = 'quota-note ' + (remaining <= 0 ? 'is-empty' : 'is-ok');
          if (remaining <= 0) {
            note.textContent = '今日剩余下载额度 0 / ' + limit + '（已用 ' + used + '）。额度重置后再来下载。' +
              (data.reset_text ? '（' + data.reset_text + '）' : '');
          } else if (pick.rows.size && remaining < pick.rows.size) {
            note.textContent += '；按当前额度，最多还能下载 ' + remaining + ' 本';
          }
        } else {
          note.className = 'quota-note';
          note.textContent = '已连接 Z-Library，额度信息暂时读不到，稍后刷新可再看。';
        }
      } catch (error) {
        note.className = 'quota-note is-muted';
        if (error.status === 401) {
          note.innerHTML = '未连接 Z-Library：先在 <a href="/admin">后台</a> 完成连接，就能看到剩余下载额度。';
        } else {
          note.innerHTML = '未连接 Z-Library，暂时读不到剩余下载额度。可到 <a href="/admin">后台</a> 检查连接。';
        }
      }
    }

    // 首页标签栏：展示当前书单里出现的多维标签（来自每本书的 tags 字段），
    // 按出现次数排序取前 8 个；点击跳到目录页搜索同类书。
    function renderListTags(books) {
      const host = $('#tags');
      if (!host) return;
      const counts = {};
      const order = [];
      (Array.isArray(books) ? books : []).forEach(book => {
        const tags = Array.isArray(book && book.tags) ? book.tags : [];
        tags.forEach(item => {
          const tag = item && item.tag !== null && item.tag !== undefined ? String(item.tag) : '';
          if (!tag) return;
          if (Object.prototype.hasOwnProperty.call(counts, tag)) {
            counts[tag] += 1;
          } else {
            counts[tag] = 1;
            order.push(tag);
          }
        });
      });
      order.sort((a, b) => counts[b] - counts[a]);
      const top = order.slice(0, 8);
      if (!top.length) {
        host.innerHTML = '<span class="tags-empty">当前书单还没有标签。</span>';
        return;
      }
      host.innerHTML = top.map(tag => {
        const href = '/catalog?q=' + encodeURIComponent(tag);
        return '<a class="tag" href="' + esc(href) + '">' + esc(tag) +
          '<span class="tag-count">' + esc(fmtNum(counts[tag])) + '</span></a>';
      }).join('');
    }

    /* -------------------------------------------------------- 下载与轮询 */

    function applyProgress(data) {
      const results = Array.isArray(data.results) ? data.results : [];
      const done = new Set();
      results.forEach(result => {
        if (!result) return;
        // 服务端 result.title 是 Z-Library 实际书名（可能带副标题/套装名），
        // 行是按用户请求的书名 key 的；必须优先用 requested_title 对齐。
        const key = result.requested_title || result.title;
        const row = pick.rows.get(key);
        if (!row) return;
        done.add(key);
        if (result.ok) {
          const bits = ['已保存'];
          if (result.ext) bits.push(String(result.ext).toUpperCase());
          if (result.rating) bits.push(fmtRating(result.rating));
          if (result.size) bits.push(fmtSize(result.size));
          setStatus(row, bits.join(' · '), 'ok');
          row.classList.add('is-done');
          if (result.file) row.setAttribute('title', String(result.file));
        } else {
          setStatus(row, '失败：' + (result.error || '未知错误'), 'err');
          row.classList.add('is-failed');
        }
      });

      const total = Number(data.total) || pick.titles.length;
      const finished = typeof data.finished === 'number' ? data.finished : results.length;
      const pending = pick.titles.filter(title => !done.has(title));
      pending.forEach((title, index) => {
        const row = pick.rows.get(title);
        if (!row) return;
        setStatus(row, index === 0 ? '下载中…' : '等待中', index === 0 ? 'run' : 'wait');
      });

      const shown = Math.min(finished, total);
      pick.busyLabel = '下载中 ' + shown + '/' + total;
      say('正在下载 ' + shown + '/' + total + ' 本…', '');
      syncPick();
    }

    function finishJob(data) {
      pick.jobId = '';
      pick.busy = false;
      pick.busyLabel = '';
      const results = Array.isArray(data.results) ? data.results : [];
      const okList = [];
      const badList = [];

      pick.titles.forEach(title => {
        const hits = results.filter(result => result && (result.requested_title || result.title) === title);
        const hit = hits.length ? hits[hits.length - 1] : null;
        if (hit && hit.ok) {
          okList.push(hit);
        } else if (hit) {
          badList.push({ title: title, error: hit.error || '下载失败' });
        } else {
          const reason = data.error || '没有返回结果';
          badList.push({ title: title, error: reason });
          const row = pick.rows.get(title);
          setStatus(row, '失败：' + reason, 'err');
          if (row) row.classList.add('is-failed');
        }
      });

      let message = '成功 ' + okList.length + ' 本，失败 ' + badList.length + ' 本，已存到下载目录。';
      if (badList.length) {
        message += ' 失败：' + badList.map(item => item.title + '（' + item.error + '）').join('；') + '。';
      }
      if (data.state === 'failed' && data.error) message += ' 任务中断：' + data.error + '。';
      const kind = badList.length ? (data.state === 'failed' ? 'error' : 'warn') : 'ok';
      say(message, kind);
      if (badList.length) toast('有 ' + badList.length + ' 本没有下载成功', kind === 'error' ? 'error' : 'warn');
      else toast('下载完成，成功 ' + okList.length + ' 本', 'ok');

      okList.forEach(result => {
        const row = pick.rows.get(result.requested_title || result.title);
        const box = row ? $('.pick-box', row) : null;
        if (box) box.checked = false;
      });
      syncPick();
      loadQuota();
      // 下载成功后服务端已重算今日书单（刚下载的书会被剔除），自动刷新列表
      if (okList.length) setTimeout(() => { loadBooks(); }, 1200);
    }

    async function pollJob() {
      while (pick.jobId) {
        await sleep(1500);
        if (!pick.jobId) return;
        let data;
        try {
          data = await api('/api/download/' + encodeURIComponent(pick.jobId), {
            quiet: true,
            timeout: 15000
          });
        } catch (error) {
          if (error.status === 404 || error.status === 410) {
            finishJob({ state: 'failed', results: [], error: '任务已不存在，请重新提交' });
            return;
          }
          pick.failures += 1;
          if (pick.failures >= 3) {
            finishJob({ state: 'failed', results: [], error: '读取进度失败（' + error.message + '）' });
            return;
          }
          say('读取进度失败，正在重试（' + pick.failures + '/3）…', 'warn');
          continue;
        }
        pick.failures = 0;
        applyProgress(data || {});
        if (!data || data.state !== 'running') {
          finishJob(data || {});
          return;
        }
      }
    }

    async function startDownload() {
      if (pick.busy) return;
      const checked = syncPick();
      const titles = [];
      checked.forEach(box => {
        const title = box.getAttribute('data-title') || '';
        if (title && titles.indexOf(title) < 0) titles.push(title);
      });
      if (!titles.length) {
        say('还没有勾选任何书。', '');
        return;
      }
      if (titles.length > MAX_DOWNLOAD) {
        say('一次最多下载 ' + MAX_DOWNLOAD + ' 本，请先取消几本。', 'warn');
        return;
      }

      pick.busy = true;
      pick.busyLabel = '准备下载…';
      pick.jobId = '';
      pick.titles = titles;
      pick.failures = 0;
      clearStatuses();
      titles.forEach(title => setStatus(pick.rows.get(title), '等待中', 'wait'));
      say('正在提交 ' + titles.length + ' 本…', '');
      syncPick();

      try {
        const data = await api('/api/download', {
          method: 'POST',
          body: { titles: titles },
          quiet: true,
          timeout: 120000
        });
        if (!data || !data.job_id) throw new ApiError(500, '服务没有返回任务号');
        pick.jobId = data.job_id;
        if (typeof data.remaining === 'number') {
          say('任务已开始：' + (data.total || titles.length) + ' 本，剩余额度 ' + data.remaining + ' 本，正在下载…', '');
        } else {
          say('任务已开始：' + (data.total || titles.length) + ' 本，正在下载…', '');
        }
        await pollJob();
      } catch (error) {
        pick.busy = false;
        pick.busyLabel = '';
        pick.jobId = '';
        if (error.status === 409) {
          say(error.message + '。', 'warn');
          toast(error.message, 'warn');
        } else if (error.status === 401) {
          say('需要先在后台登录，正在跳转…', 'warn');
        } else {
          say('下载没有开始：' + error.message + '。', 'error');
        }
        titles.forEach(title => setStatus(pick.rows.get(title), '未开始', 'muted'));
        syncPick();
      }
    }

    /* -------------------------------------------------------- 事件绑定 */

    document.addEventListener('change', event => {
      const target = event.target;
      if (!target || !target.classList || !target.classList.contains('pick-box')) return;
      if (pick.busy) {
        target.checked = false;
        return;
      }
      syncPick();
    });

    area.addEventListener('click', event => {
      const button = event.target && event.target.closest ? event.target.closest('.fb-btn') : null;
      if (!button) return;
      const row = button.closest('.book');
      if (row) sendFeedback(button, row);
    });

    const all = $('#pick-all');
    if (all) {
      all.addEventListener('change', event => {
        if (pick.busy) return;
        const on = !!event.target.checked;
        pick.rows.forEach(row => {
          const box = $('.pick-box', row);
          if (box) box.checked = on;
        });
        syncPick();
      });
    }

    const invert = $('#pick-invert');
    if (invert) {
      invert.addEventListener('click', () => {
        if (pick.busy) return;
        pick.rows.forEach(row => {
          const box = $('.pick-box', row);
          if (box) box.checked = !box.checked;
        });
        syncPick();
      });
    }

    const action = $('#pick-download');
    if (action) action.addEventListener('click', startDownload);

    const shuffle = $('#pick-shuffle');
    if (shuffle) shuffle.addEventListener('click', onShuffle);
    const refreshBtn = $('#pick-refresh');
    if (refreshBtn) refreshBtn.addEventListener('click', onRefreshList);

    loadTheme();
    loadQuota();
    loadBooks();
  }

  /* ---------------------------------------------------------------- 对外暴露 */

  window.DB = {
    $,
    $$,
    esc,
    api,
    toast,
    sleep,
    fmtNum,
    fmtRating,
    fmtRatings,
    fmtSize,
    fmtDay,
    fmtTime,
    fmtElapsed,
    applyTheme,
    loadTheme,
    markNav,
    goLogin
  };

  async function refreshList(btn, busyLabel, url, okToast, failPrefix) {
    if (!btn || btn.disabled) return;
    const label = btn.textContent;
    btn.disabled = true;
    btn.textContent = busyLabel;
    try {
      const data = await api(url, { method: 'POST', body: {} });
      renderBooks(data);
      loadQuota();
      toast(okToast + '（' + (data.count || (data.books || []).length) + ' 本）');
    } catch (error) {
      toast(failPrefix + error.message, 'error');
    } finally {
      btn.disabled = false;
      btn.textContent = label;
    }
  }

  function onShuffle() {
    const btn = $('#pick-shuffle');
    if (!btn || btn.disabled) return;
    refreshList(btn, '换一批中…', '/api/books/reshuffle', '已换一批新书', '换一批失败：');
  }

  function onRefreshList() {
    const btn = $('#pick-refresh');
    if (!btn || btn.disabled) return;
    refreshList(btn, '刷新推荐中…', '/api/books/refresh', '推荐已重新计算', '刷新推荐失败：');
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', () => {
      markNav();
      initIndex();
    });
  } else {
    markNav();
    initIndex();
  }
})();
