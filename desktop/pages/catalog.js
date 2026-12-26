// 书库：标签 chips、格式筛选、搜索（防抖）、分页、加入书架、Z-Library 链接。
import {
  escapeHtml,
  safeUrl,
  toast,
  emptyHtml,
  errorHtml,
  spinnerHtml,
  debounce,
  formatNumber,
} from '../lib/ui.js';

const PAGE_SIZE = 8;

function normTitle(title) {
  return String(title || '').trim().replace(/[《》〈〉\s·:：\-—_]/g, '').toLowerCase();
}

export async function render(container, ctx) {
  const { call } = ctx;
  let alive = true;
  let token = 0;

  const state = { tag: '全部', format: '', q: '', page: 1 };
  let tags = [];
  let formats = [];
  let stats = null;
  let statsError = '';
  let tagsError = '';
  let formatsError = '';
  let shelfKeys = new Set();
  let shelfTitles = new Set();
  let addingKey = '';
  let results = { total: 0, page: 1, pages: 1, books: [], page_size: PAGE_SIZE };
  let resultsLoading = true;
  let resultsError = '';

  function isInShelf(book) {
    const key = `catalog:${book.book_id || book.id}`;
    return shelfKeys.has(key) || shelfTitles.has(normTitle(book.title));
  }

  function activeFilters() {
    return state.tag !== '全部' || state.format !== '' || state.q !== '';
  }

  container.innerHTML = `
    <section class="page" aria-label="书库">
      <header class="page-head">
        <div class="page-head-main">
          <h1 class="page-title">书库</h1>
          <p class="page-sub">本地馆藏目录 · 按标签与格式筛选，支持书名、作者、出版社搜索；可直接加入书架或跳转 Z-Library</p>
        </div>
      </header>

      <div id="catalog-stats" class="stats-grid"></div>

      <section class="card catalog-filters">
        <div class="filter-row">
          <div class="search-box">
            <span class="search-icon" aria-hidden="true">
              <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.2-3.2"/></svg>
            </span>
            <input class="input" id="catalog-q" type="search" placeholder="搜索书名、作者或出版社…" autocomplete="off" spellcheck="false" aria-label="搜索书库" />
            <button type="button" class="search-clear hidden" id="catalog-clear" aria-label="清空搜索">✕</button>
          </div>
          <select class="select" id="catalog-format" aria-label="按格式筛选">
            <option value="">全部格式</option>
          </select>
          <span id="format-error" class="error-text"></span>
        </div>
        <div class="tag-chips" id="catalog-tags" role="group" aria-label="按标签筛选"></div>
      </section>

      <div class="result-summary" id="catalog-summary"></div>
      <div id="catalog-results"></div>
      <div id="catalog-pagination"></div>
    </section>`;

  const statsEl = container.querySelector('#catalog-stats');
  const tagsEl = container.querySelector('#catalog-tags');
  const formatSelect = container.querySelector('#catalog-format');
  const formatErrorEl = container.querySelector('#format-error');
  const summaryEl = container.querySelector('#catalog-summary');
  const resultsEl = container.querySelector('#catalog-results');
  const paginationEl = container.querySelector('#catalog-pagination');
  const searchInput = container.querySelector('#catalog-q');
  const clearBtn = container.querySelector('#catalog-clear');

  function renderStats() {
    if (!statsEl) return;
    if (statsError) {
      statsEl.innerHTML = `
        <div class="card" style="grid-column:1/-1;display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap">
          <span class="error-text">书库统计加载失败：${escapeHtml(statsError)}</span>
          <button type="button" class="btn btn-sm" data-retry-stats>重试</button>
        </div>`;
      return;
    }
    if (!stats) {
      statsEl.innerHTML = Array.from({ length: 4 }, () => '<div class="skeleton" style="height:72px"></div>').join('');
      return;
    }
    const byCat = stats.by_category && typeof stats.by_category === 'object' ? stats.by_category : {};
    const topCats = Object.entries(byCat)
      .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0], 'zh'))
      .slice(0, 3)
      .map(([name, n]) => `${name} ${n}`)
      .join('、');
    statsEl.innerHTML = `
      <div class="stat-card">
        <div class="stat-label">馆藏总数</div>
        <div class="stat-value accent">${escapeHtml(formatNumber(stats.total || 0))}<span style="font-size:12px;font-family:var(--font-sans);font-weight:400;color:var(--muted)"> 本</span></div>
        <div class="stat-hint">已收录进本地目录</div>
      </div>
      <div class="stat-card">
        <div class="stat-label">分类数量</div>
        <div class="stat-value">${escapeHtml(String(Object.keys(byCat).length))}</div>
        <div class="stat-hint">${topCats ? `主要：${escapeHtml(topCats)}` : '暂无分类'}</div>
      </div>
      <div class="stat-card">
        <div class="stat-label">最近导入 / 刷新</div>
        <div class="stat-value" style="font-size:16px;line-height:1.9;font-family:var(--font-sans);font-weight:600">${escapeHtml(stats.last_import_at || '尚未导入')}</div>
        <div class="stat-hint">可通过设置导入书库快照</div>
      </div>
      <div class="stat-card">
        <div class="stat-label">当前筛选</div>
        <div class="stat-value">${escapeHtml(state.tag === '全部' ? '全部' : state.tag)}</div>
        <div class="stat-hint">${state.format ? `格式：${escapeHtml(state.format.toUpperCase())}` : '格式：不限'}${state.q ? ` · 关键词：${escapeHtml(state.q)}` : ''}</div>
      </div>`;
  }

  function renderChips() {
    if (!tagsEl) return;
    if (tagsError) {
      tagsEl.innerHTML = `<span class="error-text">标签加载失败：${escapeHtml(tagsError)}</span>
        <button type="button" class="btn btn-sm" data-retry-tags>重试</button>`;
      return;
    }
    if (!tags.length) {
      tagsEl.innerHTML = '<span class="muted">正在加载标签…</span>';
      return;
    }
    const list = tags.some((t) => t.tag === '全部') ? tags : [{ tag: '全部', count: stats?.total ?? 0 }, ...tags];
    tagsEl.innerHTML = list
      .map((t) => {
        const active = t.tag === state.tag;
        return `<button type="button" class="chip${active ? ' active' : ''}" data-tag="${escapeHtml(t.tag)}" aria-pressed="${active}">${escapeHtml(t.tag)}<span class="chip-count">${escapeHtml(String(t.count ?? ''))}</span></button>`;
      })
      .join('');
  }

  function renderFormats() {
    if (!formatSelect) return;
    if (formatErrorEl) {
      formatErrorEl.textContent = formatsError ? `格式列表加载失败：${formatsError}（点击重试）` : '';
      formatErrorEl.style.cursor = formatsError ? 'pointer' : '';
      formatErrorEl.title = formatsError ? '点击重试' : '';
    }
    const prev = state.format;
    const list = formats.length ? formats : [{ ext: '', count: '' }];
    const hasCurrent = prev === '' || list.some((f) => f.ext === prev);
    if (!hasCurrent) state.format = '';
    const options = [`<option value="">全部格式${list[0] && list[0].ext === '' && list[0].count !== '' ? `（${escapeHtml(String(list[0].count))}）` : ''}</option>`];
    for (const f of list) {
      if (!f.ext) continue;
      options.push(`<option value="${escapeHtml(f.ext)}">${escapeHtml(String(f.ext).toUpperCase())}（${escapeHtml(String(f.count))}）</option>`);
    }
    formatSelect.innerHTML = options.join('');
    formatSelect.value = state.format;
    formatSelect.disabled = !!formatsError;
  }

  function renderSummary() {
    if (!summaryEl) return;
    if (resultsLoading) {
      summaryEl.innerHTML = '<span><span class="loading-inline"><span class="spinner" aria-hidden="true"></span><span>正在检索书库…</span></span></span>';
      return;
    }
    if (resultsError) {
      summaryEl.innerHTML = '<span class="muted">检索失败</span>';
      return;
    }
    const parts = [`共找到 <b>${escapeHtml(formatNumber(results.total))}</b> 本`];
    if (state.tag !== '全部') parts.push(`标签「${escapeHtml(state.tag)}」`);
    if (state.format) parts.push(`格式 ${escapeHtml(state.format.toUpperCase())}`);
    if (state.q) parts.push(`关键词「${escapeHtml(state.q)}」`);
    const right = activeFilters()
      ? `<button type="button" class="btn btn-sm btn-ghost" data-reset-filters>清除筛选</button>`
      : '';
    summaryEl.innerHTML = `<span>${parts.join(' · ')}</span><span class="row" style="gap:6px">${results.total > 0 ? `<span>第 <b>${escapeHtml(String(results.page))}</b> / ${escapeHtml(String(results.pages))} 页</span>` : ''}${right}</span>`;
  }

  function renderResults() {
    if (!resultsEl) return;
    if (resultsLoading) {
      resultsEl.innerHTML = `<div class="catalog-grid">${Array.from({ length: 4 }, () => '<div class="skeleton" style="height:168px"></div>').join('')}</div>`;
      return;
    }
    if (resultsError) {
      resultsEl.innerHTML = errorHtml(resultsError, { retryText: '重试检索' }).replace('data-retry', 'data-retry-results');
      return;
    }
    if (!results.books.length) {
      resultsEl.innerHTML = emptyHtml({
        icon: '🔍',
        title: '没有找到匹配的书',
        desc: activeFilters() ? '当前筛选条件下没有结果，可以清空筛选或换一个关键词再试。' : '书库还是空的，可在「设置 → 数据导入导出」里导入书库快照 JSON。',
        actionHtml: activeFilters()
          ? '<button type="button" class="btn btn-primary" data-reset-filters>清空筛选</button>'
          : '<button type="button" class="btn btn-primary" data-goto-settings>去导入书库</button>',
      });
      return;
    }
    resultsEl.innerHTML = `<div class="catalog-grid">${results.books.map((b) => cardHtml(b)).join('')}</div>`;
  }

  function cardHtml(book) {
    const key = `catalog:${book.book_id || book.id}`;
    const href = safeUrl(book.zlib_url);
    const inShelf = isInShelf(book);
    const busy = addingKey === key;
    const rating = Number(book.rating);
    const ext = String(book.extension || '').toLowerCase();
    const metaBits = [];
    if (book.year) metaBits.push(escapeHtml(String(book.year)));
    if (book.publisher) metaBits.push(escapeHtml(book.publisher));
    if (book.language) metaBits.push(escapeHtml(book.language));
    return `
      <article class="catalog-card" data-book-id="${escapeHtml(String(book.id))}">
        <div class="catalog-top">
          <div style="min-width:0">
            <h2 class="catalog-title">${escapeHtml(book.title || '未命名')}</h2>
            <div class="catalog-author">${escapeHtml(book.author || '佚名')}</div>
          </div>
          ${Number.isFinite(rating) && rating > 0 ? `<div class="catalog-rating" title="书库评分">${escapeHtml(rating.toFixed(1))}<small>/10</small></div>` : ''}
        </div>
        <div class="catalog-meta">
          <span class="tag accent">${escapeHtml(book.category || '未分类')}</span>
          ${metaBits.length ? `<span>${metaBits.join(' · ')}</span>` : ''}
        </div>
        <div class="catalog-meta">
          <span class="badge format">${escapeHtml(ext || '未知')}</span>
          ${book.filesize ? `<span>${escapeHtml(String(book.filesize))}</span>` : ''}
          ${book.origin === 'downloads' ? '<span class="badge neutral">来自下载</span>' : '<span class="badge neutral">来自书库</span>'}
        </div>
        <div class="catalog-foot">
          <div class="mini-links">
            ${href ? `<a class="link-pill primary" href="${escapeHtml(href)}" target="_blank" rel="noopener noreferrer">Z-Library<span class="ext-arrow" aria-hidden="true">↗</span></a>` : '<span class="muted">暂无 Z-Library 链接</span>'}
          </div>
          ${inShelf
            ? '<button type="button" class="btn btn-sm btn-success" disabled>已在书架</button>'
            : `<button type="button" class="btn btn-sm${busy ? ' is-busy' : ''}" data-add-shelf="${escapeHtml(String(book.id))}" ${busy ? 'disabled' : ''}>${busy ? spinnerHtml('加入中…') : '加入书架'}</button>`}
        </div>
      </article>`;
  }

  function renderPagination() {
    if (!paginationEl) return;
    if (resultsLoading || resultsError || results.pages <= 1 || !results.books.length) {
      paginationEl.innerHTML = '';
      return;
    }
    const pages = results.pages;
    const cur = results.page;
    const nums = [];
    if (pages <= 7) {
      for (let i = 1; i <= pages; i += 1) nums.push(i);
    } else {
      nums.push(1);
      if (cur > 4) nums.push('…');
      const start = Math.max(2, cur - 1);
      const end = Math.min(pages - 1, cur + 1);
      for (let i = start; i <= end; i += 1) nums.push(i);
      if (cur < pages - 3) nums.push('…');
      nums.push(pages);
    }
    const btns = nums
      .map((n) => {
        if (n === '…') return '<span class="ellipsis">…</span>';
        return `<button type="button" class="page-btn${n === cur ? ' active' : ''}" data-page="${n}" ${n === cur ? 'aria-current="page"' : ''}>${n}</button>`;
      })
      .join('');
    paginationEl.innerHTML = `
      <nav class="pagination" aria-label="分页">
        <button type="button" class="page-btn" data-page="${cur - 1}" ${cur <= 1 ? 'disabled' : ''}>上一页</button>
        ${btns}
        <button type="button" class="page-btn" data-page="${cur + 1}" ${cur >= pages ? 'disabled' : ''}>下一页</button>
        <span class="page-info">第 ${cur} / ${pages} 页 · 共 ${results.total} 本</span>
      </nav>`;
  }

  async function loadStats() {
    statsError = '';
    renderStats();
    const res = await call('catalog.stats');
    if (!alive) return;
    if (!res.ok) {
      statsError = res.error || '未知错误';
      stats = null;
    } else {
      stats = res;
    }
    renderStats();
  }

  async function loadTags() {
    tagsError = '';
    renderChips();
    const res = await call('catalog.tags');
    if (!alive) return;
    if (!res.ok) {
      tagsError = res.error || '未知错误';
      tags = [];
    } else {
      tags = Array.isArray(res.tags) ? res.tags : [];
      tagsError = '';
      if (state.tag !== '全部' && !tags.some((t) => t.tag === state.tag)) {
        state.tag = '全部';
        state.page = 1;
      }
    }
    renderChips();
  }

  async function loadFormats() {
    formatsError = '';
    renderFormats();
    const res = await call('catalog.formats');
    if (!alive) return;
    if (!res.ok) {
      formatsError = res.error || '未知错误';
      formats = [];
    } else {
      formats = Array.isArray(res.formats) ? res.formats : [];
      formatsError = '';
    }
    renderFormats();
  }

  async function loadShelfKeys() {
    const res = await call('bookshelf.list');
    if (!alive || !res.ok) return;
    const items = Array.isArray(res.items) ? res.items : [];
    shelfKeys = new Set(items.map((it) => String(it.book_key || '')));
    shelfTitles = new Set(items.map((it) => normTitle(it.title || '')));
    renderResults();
  }

  async function loadResults() {
    const myToken = ++token;
    resultsLoading = true;
    resultsError = '';
    renderSummary();
    renderResults();
    renderPagination();
    renderStats();
    const params = { page: state.page, page_size: PAGE_SIZE };
    if (state.tag && state.tag !== '全部') params.tag = state.tag;
    if (state.format) params.format = state.format;
    if (state.q) params.q = state.q;
    const res = await call('catalog.search', params);
    if (!alive || myToken !== token) return;
    resultsLoading = false;
    if (!res.ok) {
      resultsError = res.error || '检索失败';
    } else {
      results = {
        total: Number(res.total) || 0,
        page: Number(res.page) || 1,
        pages: Number(res.pages) || 1,
        page_size: Number(res.page_size) || PAGE_SIZE,
        books: Array.isArray(res.books) ? res.books : [],
      };
      state.page = results.page;
    }
    renderSummary();
    renderResults();
    renderPagination();
    renderStats();
  }

  function resetFilters({ focus = false } = {}) {
    state.tag = '全部';
    state.format = '';
    state.q = '';
    state.page = 1;
    if (searchInput) searchInput.value = '';
    if (clearBtn) clearBtn.classList.add('hidden');
    if (formatSelect) formatSelect.value = '';
    renderChips();
    renderFormats();
    loadResults();
    if (focus && searchInput) searchInput.focus();
  }

  async function handleAddShelf(bookId) {
    if (addingKey) return;
    const book = results.books.find((b) => String(b.id) === String(bookId));
    if (!book) return;
    const key = `catalog:${book.book_id || book.id}`;
    addingKey = key;
    renderResults();
    const res = await call('bookshelf.add', {
      key,
      title: book.title,
      author: book.author || '',
      category: book.category || '',
      format: book.extension || '',
      total_chapters: 0,
      status: 'want',
    });
    if (!alive) return;
    addingKey = '';
    if (!res.ok) {
      toast(res.error || '加入书架失败', 'error');
      renderResults();
      return;
    }
    shelfKeys.add(key);
    if (res.item?.book_key) shelfKeys.add(String(res.item.book_key));
    shelfKeys.add(`title:${normTitle(book.title)}`);
    shelfTitles.add(normTitle(book.title));
    toast(res.existed ? `《${book.title}》已经在书架里了` : `已将《${book.title}》加入书架`, res.existed ? 'info' : 'success');
    renderResults();
  }

  // ---------- 事件绑定 ----------
  const runSearch = debounce(() => {
    if (!searchInput) return;
    const q = searchInput.value.trim();
    if (q === state.q) return;
    state.q = q;
    state.page = 1;
    loadResults();
  }, 300);

  if (searchInput) {
    searchInput.addEventListener('input', () => {
      if (clearBtn) clearBtn.classList.toggle('hidden', !searchInput.value);
      runSearch();
    });
    searchInput.addEventListener('keydown', (ev) => {
      if (ev.key === 'Enter') {
        ev.preventDefault();
        runSearch.cancel();
        const q = searchInput.value.trim();
        if (q !== state.q) {
          state.q = q;
          state.page = 1;
        }
        loadResults();
      } else if (ev.key === 'Escape') {
        if (searchInput.value) {
          searchInput.value = '';
          if (clearBtn) clearBtn.classList.add('hidden');
          runSearch.cancel();
          state.q = '';
          state.page = 1;
          loadResults();
        }
      }
    });
  }
  if (clearBtn) {
    clearBtn.addEventListener('click', () => {
      if (!searchInput) return;
      searchInput.value = '';
      clearBtn.classList.add('hidden');
      runSearch.cancel();
      state.q = '';
      state.page = 1;
      loadResults();
      searchInput.focus();
    });
  }
  if (formatSelect) {
    formatSelect.addEventListener('change', () => {
      state.format = formatSelect.value;
      state.page = 1;
      loadResults();
    });
  }

  if (tagsEl) {
    tagsEl.addEventListener('click', (ev) => {
      if (ev.target.closest('[data-retry-tags]')) {
        loadTags();
        return;
      }
      const chip = ev.target.closest('.chip[data-tag]');
      if (!chip) return;
      const next = chip.dataset.tag || '全部';
      if (next === state.tag) return;
      state.tag = next;
      state.page = 1;
      renderChips();
      loadResults();
    });
  }
  if (statsEl) {
    statsEl.addEventListener('click', (ev) => {
      if (ev.target.closest('[data-retry-stats]')) loadStats();
    });
  }
  if (resultsEl) {
    resultsEl.addEventListener('click', (ev) => {
      const retry = ev.target.closest('[data-retry-results]');
      if (retry) {
        loadResults();
        return;
      }
      const add = ev.target.closest('[data-add-shelf]');
      if (add) {
        handleAddShelf(add.dataset.addShelf);
        return;
      }
      if (ev.target.closest('[data-reset-filters]')) {
        resetFilters();
        return;
      }
      if (ev.target.closest('[data-goto-settings]')) {
        ctx.navigate('#/settings');
      }
    });
  }
  if (summaryEl) {
    summaryEl.addEventListener('click', (ev) => {
      if (ev.target.closest('[data-reset-filters]')) resetFilters();
    });
  }
  if (paginationEl) {
    paginationEl.addEventListener('click', (ev) => {
      const btn = ev.target.closest('[data-page]');
      if (!btn || btn.disabled) return;
      const next = Number(btn.dataset.page);
      if (!Number.isFinite(next) || next < 1 || next > results.pages || next === state.page) return;
      state.page = next;
      loadResults();
      container.scrollTo({ top: 0, behavior: 'smooth' });
    });
  }
  if (formatErrorEl) {
    formatErrorEl.addEventListener('click', () => {
      if (formatsError) loadFormats();
    });
  }

  // ---------- 首次加载 ----------
  renderStats();
  renderChips();
  renderFormats();
  renderSummary();
  renderResults();
  renderPagination();

  await Promise.all([loadStats(), loadTags(), loadFormats(), loadShelfKeys()]);
  if (!alive) return;
  await loadResults();

  return () => {
    alive = false;
    token += 1;
    runSearch.cancel();
  };
}

export default { render };
