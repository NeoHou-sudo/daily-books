// 今日书单：今日推荐、喜欢/不感兴趣、加入书架、换一批、重算、本数选择。
import {
  escapeHtml,
  safeUrl,
  toast,
  loadingHtml,
  emptyHtml,
  errorHtml,
  spinnerHtml,
  setBtnBusy,
  formatCount,
} from '../lib/ui.js';

const FAMILY_LABELS = {
  webnovel: '男频网文',
  suspense: '悬疑推理',
  psychology: '心理学',
  history: '历史社科',
  literature: '经典文学',
  learning: '学习考证',
  business: '商业财会',
  scifi: '科幻',
  other: '其他',
};

const COUNT_OPTIONS = [3, 5, 8, 10, 12, 15, 20];

function familyLabel(family) {
  if (!family) return '其他';
  return FAMILY_LABELS[family] || family;
}

function normTitle(title) {
  return String(title || '').trim().replace(/[《》〈〉\s·:：\-—_]/g, '').toLowerCase();
}

function formatDayLabel(day) {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(String(day || ''));
  if (!m) return day || '';
  const d = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]));
  const wd = ['周日', '周一', '周二', '周三', '周四', '周五', '周六'][d.getDay()];
  return `${Number(m[1])} 年 ${Number(m[2])} 月 ${Number(m[3])} 日 · ${wd}`;
}

function fmtScore(value) {
  const n = Number(value);
  return Number.isFinite(n) && n > 0 ? n.toFixed(1) : '—';
}

function fmtRatingText(book) {
  const n = Number(book.rating);
  if (!Number.isFinite(n) || n <= 0) return '';
  const label = book.source_label || book.source || '评分';
  if (book.rating_scale === 5) return `${label} ${n.toFixed(1)}/5`;
  return `${label} ${n.toFixed(1)}/10`;
}

function bookTags(book) {
  return (Array.isArray(book.tags) ? book.tags : [])
    .map((t) => (typeof t === 'string' ? { dim: '', tag: t, w: 0 } : t))
    .filter((t) => t && t.tag);
}

function linkHtml(url, label, primary = false) {
  const href = safeUrl(url);
  if (!href) return '';
  return `<a class="link-pill${primary ? ' primary' : ''}" href="${escapeHtml(href)}" target="_blank" rel="noopener noreferrer">${escapeHtml(label)}<span class="ext-arrow" aria-hidden="true">↗</span></a>`;
}

export async function render(container, ctx) {
  const { call } = ctx;
  let alive = true;
  let loading = true;
  let loadError = '';
  let settings = { auto_refill: true, book_count: 5 };
  let data = null;
  let feedbackItems = [];
  let bias = { family_bias: {}, disliked: 0 };
  let shelfKeys = new Set();
  let shelfTitles = new Set();
  let selectedCount = 5;
  let busyBook = '';
  let busyAction = '';
  let regenerating = '';
  let shelfBusy = false;

  function isInShelf(book) {
    if (!book) return false;
    if (book.key && shelfKeys.has(String(book.key))) return true;
    if (shelfTitles.has(normTitle(book.title))) return true;
    return false;
  }

  function feedbackFor(book) {
    const key = book.key || '';
    const nt = normTitle(book.title);
    return feedbackItems.find((f) => (key && f.title_key === key) || f.title_key === nt || f.title === book.title) || null;
  }

  function countOptions() {
    const set = new Set(COUNT_OPTIONS);
    const candidates = [selectedCount, Number(settings.book_count), Number(data?.count)];
    for (const n of candidates) {
      if (Number.isFinite(n) && n > 0) set.add(Math.min(50, Math.round(n)));
    }
    return [...set].sort((a, b) => a - b);
  }

  function statsHtml() {
    const likes = feedbackItems.filter((f) => f.verdict === 'like').length;
    const dislikes = feedbackItems.filter((f) => f.verdict === 'dislike').length;
    const biasEntries = Object.entries(bias.family_bias || {}).sort((a, b) => b[1] - a[1]);
    const autoOn = settings.auto_refill !== false;
    const biasHtml = biasEntries.length
      ? biasEntries
          .map(([fam, value]) => {
            const v = Number(value) || 1;
            const pct = Math.max(6, Math.min(100, Math.round((v / 1.5) * 100)));
            return `
              <div class="taste-family-row">
                <div class="taste-family-head"><span>${escapeHtml(familyLabel(fam))}</span><b>×${v.toFixed(2)}</b></div>
                <div class="progress thin" title="家族权重 ×${v.toFixed(2)}（基准 ×1.00）"><div class="progress-bar" style="width:${pct}%"></div></div>
              </div>`;
          })
          .join('')
      : '<div class="muted">还没有家族反馈。给书单里的书点「喜欢」或「不感兴趣」，这里会出现口味权重。</div>';

    return `
      <section class="card" style="margin-bottom:16px">
        <div class="taste-panel">
          <div>
            <div class="taste-block-title">阅读口味与反馈</div>
            <div class="taste-summary">
              <span class="taste-metric">已读反馈 <b>${feedbackItems.length}</b> 条</span>
              <span class="taste-metric">喜欢 <b>${likes}</b></span>
              <span class="taste-metric">不感兴趣 <b>${dislikes}</b></span>
              <span class="taste-metric">自动补位 <b>${autoOn ? '开' : '关'}</b></span>
            </div>
            <div class="muted" style="margin-top:9px;line-height:1.7">
              ${autoOn
                ? '标记「不感兴趣」后会自动补入新书；喜欢/踩都会参与下一次排序与换一批。'
                : '自动补位已关闭：标记「不感兴趣」后只移除本书，不会补入新书（可在「设置 → 推荐参数」中开启）。'}
            </div>
          </div>
          <div>
            <div class="taste-block-title">家族权重 <span class="muted" style="font-weight:400">（基准 ×1.00，影响补位与换一批）</span></div>
            <div class="taste-families">${biasHtml}</div>
          </div>
        </div>
      </section>`;
  }

  function bookCardHtml(book, idx) {
    const fb = feedbackFor(book);
    const verdict = fb?.verdict || '';
    const inShelf = isInShelf(book);
    const busy = busyBook === (book.key || book.title);
    const tags = bookTags(book);
    const whyText = String(book.why || '').trim();
    const noteText = String(book.note || '').trim();
    const metaText = String(book.meta || '').trim();
    const score = fmtScore(book.composite);
    const ratingText = fmtRatingText(book);
    const sourceLabel = book.source_label || book.source || '推荐';
    const fam = familyLabel(book.family);
    const zlibLink = linkHtml(book.zlib_url, 'Z-Library 检索', true);
    const buyLinks = (Array.isArray(book.buy_links) ? book.buy_links : [])
      .map((l) => linkHtml(l?.url, l?.name || '购买'))
      .filter(Boolean)
      .join('');
    const linksHtml = zlibLink || buyLinks
      ? `<div class="book-links">${zlibLink}${buyLinks}</div>`
      : '';

    return `
      <article class="book-card${busy ? ' is-busy' : ''}" data-idx="${idx}">
        <div class="book-head">
          <div class="book-head-main">
            <h2 class="book-title">${escapeHtml(book.title || '未命名')}</h2>
            <div class="book-author">${escapeHtml(book.author || '佚名')}</div>
          </div>
          <div class="book-score" title="综合分来自豆瓣 / 起点 / Z-Library 多来源加权">
            <span class="score-main">${score}</span>
            <span class="score-label">综合分</span>
            ${ratingText ? `<span class="score-sub">${escapeHtml(ratingText)}</span>` : ''}
          </div>
        </div>

        <div class="book-badges">
          <span class="badge family">${escapeHtml(fam)}家族</span>
          ${book.category ? `<span class="tag accent">${escapeHtml(book.category)}</span>` : ''}
          <span class="tag">来源：${escapeHtml(sourceLabel)}</span>
          ${book.votes ? `<span class="tag">${escapeHtml(formatCount(book.votes))} 人评价</span>` : ''}
          ${verdict === 'like' ? '<span class="tag ok">已喜欢</span>' : ''}
          ${verdict === 'dislike' ? '<span class="tag danger">不感兴趣</span>' : ''}
        </div>

        ${tags.length
          ? `<div class="book-tags">${tags
              .slice(0, 8)
              .map((t) => `<span class="tag"${t.dim ? ` title="维度：${escapeHtml(t.dim)}"` : ''}>${escapeHtml(t.tag)}</span>`)
              .join('')}</div>`
          : ''}

        <div class="book-why">
          <span class="why-label">推荐理由${book.why_source === 'llm' ? '<span class="llm-mark">AI 补充</span>' : ''}</span>
          ${whyText ? escapeHtml(whyText) : '<span class="muted">暂无推荐理由，可点击「重算」按最新口味生成。</span>'}
        </div>

        ${noteText ? `<div class="book-note"><b>来源线索：</b>${escapeHtml(noteText)}</div>` : ''}
        ${metaText ? `<div class="book-note"><b>书籍信息：</b>${escapeHtml(metaText)}</div>` : ''}
        ${linksHtml}

        <div class="book-actions">
          <button type="button" class="btn btn-like${verdict === 'like' ? ' on' : ''}" data-act="like" data-idx="${idx}" aria-pressed="${verdict === 'like'}" ${busy ? 'disabled' : ''}>
            ${busy && busyAction === 'like' ? spinnerHtml('记录中…') : (verdict === 'like' ? '已喜欢' : '喜欢')}
          </button>
          <button type="button" class="btn btn-dislike${verdict === 'dislike' ? ' on' : ''}" data-act="dislike" data-idx="${idx}" aria-pressed="${verdict === 'dislike'}" ${busy ? 'disabled' : ''}>
            ${busy && busyAction === 'dislike' ? spinnerHtml('记录中…') : (verdict === 'dislike' ? '已标记不感兴趣' : '不感兴趣')}
          </button>
          ${inShelf
            ? '<button type="button" class="btn btn-success" disabled>已在书架</button>'
            : `<button type="button" class="btn" data-act="shelf" data-idx="${idx}" ${busy || shelfBusy ? 'disabled' : ''}>${shelfBusy ? spinnerHtml('加入中…') : '加入书架'}</button>`}
        </div>
      </article>`;
  }

  function headHtml() {
    const opts = countOptions()
      .map((n) => `<option value="${n}" ${n === selectedCount ? 'selected' : ''}>${n} 本</option>`)
      .join('');
    const dayText = data?.day ? formatDayLabel(data.day) : '今日';
    const countText = data ? `共 ${data.count} 本` : '';
    const regBusy = !!regenerating;
    return `
      <header class="page-head">
        <div class="page-head-main">
          <h1 class="page-title">今日书单</h1>
          <p class="page-sub">${escapeHtml(dayText)}${countText ? ` · ${escapeHtml(countText)}` : ''} · 结合你的口味反馈、家族权重与多来源评分生成</p>
        </div>
        <div class="page-actions">
          <label class="count-select" for="count-select">本数
            <select class="select" id="count-select" ${loading || !data ? 'disabled' : ''}>${opts}</select>
          </label>
          <button type="button" class="btn" id="btn-refresh" ${loading || !data || regBusy ? 'disabled' : ''}>${regenerating === 'refresh' ? spinnerHtml('重算中…') : '重算'}</button>
          <button type="button" class="btn btn-primary" id="btn-reshuffle" ${loading || !data || regBusy ? 'disabled' : ''}>${regenerating === 'reshuffle' ? spinnerHtml('换批中…') : '换一批'}</button>
        </div>
      </header>`;
  }

  function bodyHtml() {
    if (loading) {
      return loadingHtml('正在准备今日书单…');
    }
    if (loadError) {
      return errorHtml(loadError, { retryText: '重新加载' }).replace('data-retry', 'data-retry-load');
    }
    const books = Array.isArray(data?.books) ? data.books : [];
    if (!books.length) {
      return emptyHtml({
        icon: '📖',
        title: '今天的书单是空的',
        desc: '可能是候选书都被标记成了「不感兴趣」，或者书库还没有可推荐的候选。可以试试重算或换一批。',
        actionHtml: `<button type="button" class="btn btn-primary" id="btn-empty-refresh">重算</button>
          <button type="button" class="btn" id="btn-empty-reshuffle">换一批</button>`,
      });
    }
    return `<div class="book-grid" id="book-grid">${books.map((b, i) => bookCardHtml(b, i)).join('')}</div>`;
  }

  function renderView() {
    const scroll = container.scrollTop;
    container.innerHTML = `
      <section class="page" aria-label="今日书单">
        ${headHtml()}
        ${!loading && !loadError ? statsHtml() : ''}
        <div id="books-body">${bodyHtml()}</div>
      </section>`;
    bindEvents();
    container.scrollTop = scroll;
  }

  async function loadInitial() {
    loading = true;
    loadError = '';
    renderView();
    const [sRes, tRes, fRes, bRes, shRes] = await Promise.all([
      call('settings.get'),
      call('books.today'),
      call('feedback.list'),
      call('feedback.bias'),
      call('bookshelf.list'),
    ]);
    if (!alive) return;
    if (sRes.ok && sRes.settings) {
      settings = { ...settings, ...sRes.settings };
      selectedCount = Number(settings.book_count) > 0 ? Number(settings.book_count) : selectedCount;
    }
    if (fRes.ok) feedbackItems = Array.isArray(fRes.items) ? fRes.items : [];
    if (bRes.ok) bias = { family_bias: bRes.family_bias || {}, disliked: Number(bRes.disliked) || 0 };
    if (shRes.ok) {
      const items = Array.isArray(shRes.items) ? shRes.items : [];
      shelfKeys = new Set(items.map((it) => String(it.book_key || '')));
      shelfTitles = new Set(items.map((it) => normTitle(it.title || '')));
    }
    if (tRes.ok) {
      data = { day: tRes.day, count: Number(tRes.count) || 0, books: Array.isArray(tRes.books) ? tRes.books : [] };
      if (data.count !== selectedCount && !COUNT_OPTIONS.includes(data.count) && data.count > 0) {
        // 保持当前选择；返回数量不足时在副标题显示实际本数
      }
    } else {
      loadError = tRes.error || '加载今日书单失败';
    }
    loading = false;
    renderView();
  }

  async function refreshFeedback() {
    const [fRes, bRes] = await Promise.all([call('feedback.list'), call('feedback.bias')]);
    if (!alive) return;
    if (fRes.ok) feedbackItems = Array.isArray(fRes.items) ? fRes.items : [];
    if (bRes.ok) bias = { family_bias: bRes.family_bias || {}, disliked: Number(bRes.disliked) || 0 };
  }

  async function handleRegenerate(kind, button) {
    if (!data || regenerating) return;
    regenerating = kind;
    const restore = setBtnBusy(button, true, kind === 'refresh' ? '重算中…' : '换批中…');
    const otherBtn = container.querySelector(kind === 'refresh' ? '#btn-reshuffle' : '#btn-refresh');
    if (otherBtn) otherBtn.disabled = true;
    const res = await call(kind === 'refresh' ? 'books.refresh' : 'books.reshuffle', { count: selectedCount });
    if (!alive) return;
    if (!res.ok) {
      regenerating = '';
      restore();
      toast(res.error || (kind === 'refresh' ? '重算失败' : '换一批失败'), 'error');
      renderView();
      return;
    }
    data = { day: res.day, count: Number(res.count) || 0, books: Array.isArray(res.books) ? res.books : [] };
    await refreshFeedback();
    if (!alive) return;
    regenerating = '';
    restore();
    if (data.count < selectedCount) {
      toast(kind === 'refresh'
        ? `已按最新口味重算，候选书池共 ${data.count} 本`
        : `已换一批，候选书池共 ${data.count} 本`, 'info');
    } else {
      toast(kind === 'refresh' ? '已按最新口味重算今日书单' : '已换一批新书', 'success');
    }
    renderView();
  }

  async function handleCountChange(select) {
    const desired = Number(select.value) || selectedCount;
    if (desired === selectedCount && data?.count === desired) return;
    selectedCount = desired;
    select.disabled = true;
    const res = await call('books.today', { count: desired });
    if (!alive) return;
    if (!res.ok) {
      toast(res.error || '调整本数失败', 'error');
      renderView();
      return;
    }
    data = { day: res.day, count: Number(res.count) || 0, books: Array.isArray(res.books) ? res.books : [] };
    // 本数选择同时作为「每日书单本数」保存，设置页与下次打开保持一致
    const sRes = await call('settings.update', { book_count: desired });
    if (!alive) return;
    if (sRes.ok && sRes.settings) settings = { ...settings, ...sRes.settings };
    if (data.count < desired) toast(`候选书池只有 ${data.count} 本，已全部展示`, 'info');
    renderView();
  }

  async function handleFeedback(book, act, button) {
    if (busyBook || !book) return;
    const verdict = act === 'like' ? 'like' : 'dislike';
    const key = book.key || book.title;
    busyBook = key;
    busyAction = verdict;
    setBtnBusy(button, true, '记录中…');
    button.closest('.book-actions')?.querySelectorAll('button').forEach((b) => { b.disabled = true; });
    const setRes = await call('feedback.set', { title: book.title, verdict, family: book.family || '' });
    if (!alive) return;
    if (!setRes.ok) {
      busyBook = '';
      busyAction = '';
      toast(setRes.error || '记录反馈失败', 'error');
      renderView();
      return;
    }
    const autoRefill = settings.auto_refill !== false;
    const refillRes = await call('books.refill', { only_remove: !autoRefill });
    if (!alive) return;
    busyBook = '';
    busyAction = '';
    if (refillRes.ok) {
      data = { day: refillRes.day, count: Number(refillRes.count) || 0, books: Array.isArray(refillRes.books) ? refillRes.books : [] };
      await refreshFeedback();
      if (!alive) return;
      const refilled = Number(refillRes.refilled) || 0;
      if (verdict === 'like') {
        toast(refilled > 0 ? `已记录「喜欢」，并补入 ${refilled} 本新书` : '已记录「喜欢」，会用于后续推荐排序', 'success');
      } else if (refilled > 0) {
        toast(`已标记不感兴趣，并补入 ${refilled} 本新书`, 'success');
      } else if (!autoRefill) {
        toast('已标记不感兴趣，自动补位已关闭，仅移除本书', 'success');
      } else {
        toast('已标记不感兴趣，暂时没有更多候选可补位', 'info');
      }
    } else {
      await refreshFeedback();
      if (!alive) return;
      toast(`反馈已记录，但刷新书单失败：${refillRes.error || '未知错误'}`, 'error');
    }
    renderView();
  }

  async function handleAddShelf(book, button) {
    if (shelfBusy || !book) return;
    shelfBusy = true;
    setBtnBusy(button, true, '加入中…');
    button.closest('.book-actions')?.querySelectorAll('button').forEach((b) => { b.disabled = true; });
    const payload = {
      key: book.key || `title:${normTitle(book.title)}`,
      title: book.title,
      author: book.author || '',
      cover: book.cover || '',
      category: book.category || '',
      family: book.family || '',
      tags: bookTags(book).map((t) => t.tag),
      status: 'want',
    };
    const res = await call('bookshelf.add', payload);
    if (!alive) return;
    shelfBusy = false;
    if (!res.ok) {
      toast(res.error || '加入书架失败', 'error');
      renderView();
      return;
    }
    shelfKeys.add(String(book.key || ''));
    if (res.item?.book_key) shelfKeys.add(String(res.item.book_key));
    shelfKeys.add(`title:${normTitle(book.title)}`);
    shelfTitles.add(normTitle(book.title));
    toast(res.existed ? `《${book.title}》已经在书架里了` : `已将《${book.title}》加入书架`, res.existed ? 'info' : 'success');
    renderView();
  }

  function bindEvents() {
    const refreshBtn = container.querySelector('#btn-refresh');
    if (refreshBtn) refreshBtn.addEventListener('click', () => handleRegenerate('refresh', refreshBtn));
    const reshuffleBtn = container.querySelector('#btn-reshuffle');
    if (reshuffleBtn) reshuffleBtn.addEventListener('click', () => handleRegenerate('reshuffle', reshuffleBtn));

    const emptyRefresh = container.querySelector('#btn-empty-refresh');
    if (emptyRefresh) emptyRefresh.addEventListener('click', () => handleRegenerate('refresh', emptyRefresh));
    const emptyShuffle = container.querySelector('#btn-empty-reshuffle');
    if (emptyShuffle) emptyShuffle.addEventListener('click', () => handleRegenerate('reshuffle', emptyShuffle));

    const retry = container.querySelector('[data-retry-load]');
    if (retry) retry.addEventListener('click', () => loadInitial());

    const countSelect = container.querySelector('#count-select');
    if (countSelect) countSelect.addEventListener('change', () => handleCountChange(countSelect));

    const grid = container.querySelector('#book-grid');
    if (grid) {
      grid.addEventListener('click', (ev) => {
        const btn = ev.target.closest('button[data-act]');
        if (!btn || !data) return;
        const idx = Number(btn.dataset.idx);
        const book = data.books[idx];
        if (!book) return;
        const act = btn.dataset.act;
        if (act === 'like' || act === 'dislike') handleFeedback(book, act, btn);
        else if (act === 'shelf') handleAddShelf(book, btn);
      });
    }
  }

  await loadInitial();

  return () => {
    alive = false;
  };
}

export default { render };
