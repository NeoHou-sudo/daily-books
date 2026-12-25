/* Daily Books · 线上书库目录页
 * 读取 URL 的 ?tag= / ?q= / ?page=，调用 /api/catalog 分页展示。
 */
(function () {
  'use strict';

  const DB = window.DB;
  if (!DB) return;

  const { $, $$, api, esc, fmtNum, fmtRating, fmtSize, applyTheme } = DB;

  const LANG_LABELS = {
    chinese: '中文',
    english: '英文',
    japanese: '日文',
    korean: '韩文',
    french: '法文',
    german: '德文',
    russian: '俄文',
    spanish: '西班牙文',
    italian: '意大利文',
    portuguese: '葡萄牙文',
    arabic: '阿拉伯文'
  };

  const state = {
    tag: '',
    q: '',
    page: 1,
    pages: 1,
    pageSize: 24,
    total: 0,
    tagsExpanded: false
  };

  const TAG_PREVIEW = 6;

  function readParams() {
    const params = new URLSearchParams(location.search);
    state.tag = (params.get('tag') || '').trim();
    if (state.tag === '全部') state.tag = '';
    state.q = (params.get('q') || '').trim();
    state.format = (params.get('format') || '').trim();
    const page = parseInt(params.get('page'), 10);
    state.page = Number.isFinite(page) && page > 0 ? page : 1;
  }

  function queryWith(patch) {
    const params = new URLSearchParams(location.search);
    Object.keys(patch).forEach(key => {
      const value = patch[key];
      if (value === '' || value === null || value === undefined) params.delete(key);
      else params.set(key, String(value));
    });
    const text = params.toString();
    return text ? '?' + text : '';
  }

  function navigate(patch) {
    const next = queryWith(patch);
    if (next !== location.search) {
      try {
        history.pushState(null, '', location.pathname + next);
      } catch (error) {
        location.search = next;
        return;
      }
    }
    readParams();
    syncSearchUi();
    load();
  }

  function syncSearchUi() {
    const input = $('#search-input');
    if (input) input.value = state.q;
    const clear = $('#search-clear');
    if (clear) clear.hidden = !state.q;
  }

  function loginCard() {
    return '<div class="card empty">' +
      '<p class="empty-title">需要先登录</p>' +
      '<p class="empty-text">书库目录需要登录后台才能查看，登录后会回到这一页。</p>' +
      '<p class="empty-actions"><a class="btn btn-primary" href="/admin?next=' +
      encodeURIComponent(location.pathname + location.search) + '">去后台登录</a></p>' +
      '</div>';
  }

  function emptyCard() {
    if (state.q) {
      return '<div class="card empty">' +
        '<p class="empty-title">没有找到「' + esc(state.q) + '」</p>' +
        '<p class="empty-text">换个书名或作者关键词试试；也可以回到今日书单看看推荐。</p>' +
        '<p class="empty-actions"><a class="btn" href="/catalog">看看全部目录</a><a class="btn btn-ghost" href="/">回到今日书单</a></p>' +
        '</div>';
    }
    if (state.tag) {
      return '<div class="card empty">' +
        '<p class="empty-title">「' + esc(state.tag) + '」下暂时没有书</p>' +
        '<p class="empty-text">这个分类还是空的，可以切换到其他标签，或回后台导入更多书库记录。</p>' +
        '<p class="empty-actions"><a class="btn" href="/catalog">看看全部目录</a></p>' +
        '</div>';
    }
    return '<div class="card empty">' +
      '<p class="empty-title">线上书库还是空的</p>' +
      '<p class="empty-text">先去后台导入线上书库，导入后这里会按分类列出所有书。</p>' +
      '<p class="empty-actions"><a class="btn btn-primary" href="/admin">去后台导入线上书库</a></p>' +
      '</div>';
  }

  function card(book) {
    const title = String(book.title || '未命名');
    const url = book.zlib_url || '';
    const facts = [];
    const push = (label, value) => {
      if (value === null || value === undefined || String(value).trim() === '') return;
      facts.push('<dt>' + esc(label) + '</dt><dd>' + esc(value) + '</dd>');
    };
    push('作者', book.author);
    push('分类', book.category);
    push('年份', book.year);
    push('出版社', book.publisher);
    const language = String(book.language || '').trim();
    push('语言', LANG_LABELS[language.toLowerCase()] || language);

    const ext = book.extension ? String(book.extension).toUpperCase() : '';
    const rating = DB.fmtRatings ? DB.fmtRatings(book) : fmtRating(book.rating);
    const size = fmtSize(book.filesize);
    const titleHtml = url
      ? '<a href="' + esc(url) + '" target="_blank" rel="noopener">' + esc(title) + '</a>'
      : esc(title);

    return '<article class="cbook">' +
      '<h3 class="cbook-title">' + titleHtml + '</h3>' +
      '<dl class="cbook-facts">' + facts.join('') + '</dl>' +
      '<p class="cbook-foot">' +
      (rating ? '<span class="rating-wrap">' + rating + '</span>' : '') +
      (ext ? '<span class="badge">' + esc(ext) + '</span>' : '') +
      (size ? '<span>' + esc(size) + '</span>' : '') +
      '<button class="btn btn-sm cbook-dl" type="button" data-title="' + esc(title) + '">下载</button>' +
      '</p></article>';
  }

  function renderPager() {
    const pager = $('#pager');
    if (!pager) return;
    pager.hidden = state.total === 0;
    const info = $('#pager-info');
    if (info) info.textContent = '第 ' + state.page + ' / ' + state.pages + ' 页';
    const prev = $('#prev-page');
    const next = $('#next-page');
    if (prev) prev.disabled = state.page <= 1;
    if (next) next.disabled = state.page >= state.pages;
  }

  function render(data) {
    const books = Array.isArray(data.books) ? data.books : [];
    state.total = Number(data.total) || books.length;
    state.pages = Math.max(1, Number(data.pages) || 1);
    if (Number(data.page) > 0) state.page = Number(data.page);
    if (Number(data.page_size) > 0) state.pageSize = Number(data.page_size);

    const meta = $('#result-meta');
    if (meta) {
      const bits = [];
      if (state.total) bits.push('共 ' + fmtNum(state.total) + ' 本');
      if (state.tag) bits.push('标签「' + state.tag + '」');
      if (state.q) bits.push('搜索「' + state.q + '」');
      meta.textContent = bits.join(' · ');
    }

    const grid = $('#catalog-results');
    if (!books.length) {
      if (grid) grid.innerHTML = emptyCard();
      renderPager();
      return;
    }
    if (grid) grid.innerHTML = '<div class="catalog-grid">' + books.map(card).join('') + '</div>';
    renderPager();
  }

  async function load() {
    const grid = $('#catalog-results');
    if (!grid) return;
    const params = new URLSearchParams();
    if (state.tag) params.set('tag', state.tag);
    if (state.q) params.set('q', state.q);
    if (state.format) params.set('format', state.format);
    params.set('page', String(state.page));
    params.set('page_size', String(state.pageSize));

    grid.innerHTML = '<div class="card loading"><span class="spinner" aria-hidden="true"></span>正在读取书库…</div>';
    const pager = $('#pager');
    if (pager) pager.hidden = true;

    try {
      const data = await api('/api/catalog?' + params.toString(), { quiet: true, redirectOn401: false });
      render(data || {});
    } catch (error) {
      if (error.status === 401) {
        DB.goLogin();
        grid.innerHTML = loginCard();
        return;
      }
      grid.innerHTML = '<div class="card empty is-error">' +
        '<p class="empty-title">目录读取失败</p>' +
        '<p class="empty-text">' + esc(error.message) + '</p>' +
        '<p class="empty-actions"><button class="btn" type="button" id="retry-catalog">重试</button></p>' +
        '</div>';
      const retry = $('#retry-catalog');
      if (retry) retry.addEventListener('click', load);
    }
  }

  function syncTagToggle() {
    const toggle = $('#tag-toggle');
    const host = $('#tags');
    if (!toggle || !host) return;
    const count = host.querySelectorAll('.tag').length;
    if (count <= TAG_PREVIEW) {
      toggle.hidden = true;
      host.classList.remove('expanded');
      state.tagsExpanded = false;
      return;
    }
    toggle.hidden = false;
    host.classList.toggle('expanded', state.tagsExpanded);
    toggle.textContent = state.tagsExpanded ? '收起 ▴' : '展开全部 ▾';
    toggle.setAttribute('aria-expanded', state.tagsExpanded ? 'true' : 'false');
  }

  function toggleTags() {
    state.tagsExpanded = !state.tagsExpanded;
    syncTagToggle();
  }

  async function loadFormats() {
    const host = $('#formats');
    if (!host) return;
    try {
      const data = await DB.api('/api/catalog/formats');
      // 接口返回的是裸数组；兼容 {formats: [...]} 的信封形状
      const list = Array.isArray(data) ? data : ((data && data.formats) || []);
      if (!list.length) { host.innerHTML = ''; return; }
      host.innerHTML = list.map(function (item) {
        const ext = String(item.ext || '');
        const active = ext === state.format;
        const label = ext ? ext.toUpperCase() : '全部';
        return '<button class="fmt-chip' + (active ? ' on' : '') + '" type="button" ' +
          'data-ext="' + esc(ext) + '">' + esc(label) +
          '<small>' + esc(String(item.count || 0)) + '</small></button>';
      }).join('');
    } catch (error) {
      host.innerHTML = '';
    }
  }

  async function downloadOne(title, button) {
    const label = button.textContent;
    button.disabled = true;
    button.textContent = '提交中…';
    try {
      const data = await DB.api('/api/catalog/download', {
        method: 'POST',
        body: { titles: [title] }
      });
      DB.toast('已加入下载队列（' + (data.total || 1) + ' 本）');
      button.textContent = '已提交';
      setTimeout(function () { button.disabled = false; button.textContent = label; }, 2500);
    } catch (error) {
      DB.toast('下载失败：' + error.message, 'error');
      button.disabled = false;
      button.textContent = label;
    }
  }

  async function loadTags() {
    const host = $('#tags');
    if (!host) return;
    try {
      const tags = await api('/api/catalog/tags', { quiet: true, redirectOn401: false });
      if (!Array.isArray(tags) || !tags.length) {
        host.innerHTML = '<span class="tags-empty">书库目录还是空的，先去后台导入线上书库。</span>';
        host.classList.remove('expanded');
        state.tagsExpanded = false;
        syncTagToggle();
        return;
      }
      host.innerHTML = tags.map(item => {
        const tag = item && item.tag !== null && item.tag !== undefined ? String(item.tag) : '';
        const isAll = tag === '全部';
        const href = '/catalog' + (isAll ? '' : '?tag=' + encodeURIComponent(tag));
        const active = (isAll && !state.tag) || (!isAll && state.tag === tag);
        const count = item && item.count !== null && item.count !== undefined ? fmtNum(item.count) : '';
        return '<a class="tag' + (active ? ' is-active' : '') + '" href="' + href + '"' +
          (active ? ' aria-current="page"' : '') + '>' + esc(tag) +
          (count ? '<span class="tag-count">' + esc(count) + '</span>' : '') + '</a>';
      }).join('');
      syncTagToggle();
    } catch (error) {
      host.innerHTML = '<span class="tags-empty">标签暂时读不到，可在后台导入线上书库后再来。</span>';
      host.classList.remove('expanded');
      state.tagsExpanded = false;
      syncTagToggle();
    }
  }

  async function boot() {
    DB.markNav();
    readParams();
    syncSearchUi();

    const form = $('#search-form');
    if (form) {
      form.addEventListener('submit', event => {
        event.preventDefault();
        const input = $('#search-input');
        navigate({ q: input ? input.value.trim() : '', page: 1 });
      });
    }

    const clear = $('#search-clear');
    if (clear) {
      clear.addEventListener('click', () => navigate({ q: '', page: 1 }));
    }

    const toggle = $('#tag-toggle');
    if (toggle) toggle.addEventListener('click', toggleTags);

    // 格式筛选：点一下切换，同格式再点一次回到「全部」
    const formats = $('#formats');
    if (formats) {
      formats.addEventListener('click', event => {
        const chip = event.target.closest ? event.target.closest('.fmt-chip') : null;
        if (!chip) return;
        const ext = chip.getAttribute('data-ext') || '';
        const next = (ext === state.format) ? '' : ext;
        navigate({ format: next, page: 1 });
      });
    }

    // 书库直接下载：事件委托到结果区
    const results = $('#catalog-results');
    if (results) {
      results.addEventListener('click', event => {
        const btn = event.target.closest ? event.target.closest('.cbook-dl') : null;
        if (!btn || btn.disabled) return;
        downloadOne(btn.getAttribute('data-title') || '', btn);
      });
    }

    const prev = $('#prev-page');
    if (prev) prev.addEventListener('click', () => { if (state.page > 1) navigate({ page: state.page - 1 }); });
    const next = $('#next-page');
    if (next) next.addEventListener('click', () => { if (state.page < state.pages) navigate({ page: state.page + 1 }); });

    window.addEventListener('popstate', () => {
      readParams();
      syncSearchUi();
      load();
    });

    try {
      const data = await api('/api/settings', { quiet: true, redirectOn401: false });
      const settings = data && data.settings ? data.settings : data;
      const size = Number(settings && settings.catalog_page_size);
      if (Number.isFinite(size) && size >= 6 && size <= 120) state.pageSize = Math.floor(size);
      if (settings && settings.theme) applyTheme(settings.theme);
    } catch (error) {
      /* 未登录时用默认分页大小，页面会给出登录引导 */
    }

    await loadFormats();
    await loadTags();
    await load();
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', boot);
  } else {
    boot();
  }
})();
