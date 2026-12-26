// 桌面端「推荐图书」页（一级页面，默认）：瀑布流卡片 / 经典对称卡片两种布局，无限滚动。
// 数据源：feed.start / feed.next（每批 12）；反馈：feedback.set；入架：bookshelf.add。
// 布局偏好持久化：settings.update({feed_layout})。
import {
  escapeHtml,
  toast,
  spinnerHtml,
  formatCount,
} from '../lib/ui.js';
import { createMasonry } from '../lib/masonry.js';
import { designCoverDataUri, resolveCoverSrc, coverFileKey } from '../lib/cover.js';

const PAGE_SIZE = 12;
const LAYOUT_KEY = 'feed_layout';
const SCROLL_MARGIN = 600;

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

function familyLabel(family) {
  if (!family) return '';
  return FAMILY_LABELS[family] || family;
}

function ratingText(card) {
  const n = Number(card.rating);
  if (!Number.isFinite(n) || n <= 0) return '';
  const scale = Number(card.rating_scale) === 5 ? 5 : 10;
  return `${n.toFixed(1)}/${scale}`;
}

const STYLE_ID = 'feed-page-style';

function ensureStyles() {
  if (typeof document === 'undefined') return;
  if (document.getElementById(STYLE_ID)) return;
  const el = document.createElement('style');
  el.id = STYLE_ID;
  el.textContent = `
  .feed-page{display:flex;flex-direction:column;gap:16px;max-width:1240px;margin:0 auto;color:var(--ink,#2e231c);font-family:inherit;}
  .feed-head{display:flex;justify-content:space-between;align-items:flex-start;gap:16px;flex-wrap:wrap;}
  .feed-h1{margin:0;font-size:25px;letter-spacing:.5px;font-family:"Songti SC","Noto Serif SC",Georgia,serif;}
  .feed-sub{margin-top:5px;font-size:13px;color:var(--muted,#8a7a6b);}
  .feed-head-actions{display:flex;gap:8px;flex-wrap:wrap;align-items:center;}
  .feed-layout-toggle{display:inline-flex;border:1px solid var(--border,#eadfce);border-radius:9px;overflow:hidden;background:#fffdf9;}
  .feed-layout-toggle button{border:0;background:transparent;color:#6a5442;font-size:12.5px;padding:6px 11px;cursor:pointer;font-family:inherit;line-height:1.35;}
  .feed-layout-toggle button.active{background:var(--accent,#b4552d);color:#fff;}
  .feed-layout-toggle button:disabled{opacity:.55;cursor:default;}
  .feed-count{font-size:12.5px;color:var(--muted,#8a7a6b);white-space:nowrap;}
  .feed-grid{position:relative;display:block;}
  .feed-grid.cards-mode{position:static;display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:18px;}
  .feed-skeleton{background:linear-gradient(100deg,#f3ecdf 40%,#faf5ec 50%,#f3ecdf 60%);background-size:200% 100%;animation:feed-shimmer 1.4s infinite;border-radius:12px;}
  @keyframes feed-shimmer{from{background-position:180% 0}to{background-position:-20% 0}}
  .feed-more{display:flex;justify-content:center;padding:14px 0 4px;}
  .feed-end{display:flex;flex-direction:column;align-items:center;gap:12px;padding:26px 0 8px;}
  .feed-end-line{display:flex;align-items:center;gap:14px;color:var(--muted,#8a7a6b);font-size:12.5px;}
  .feed-end-line::before,.feed-end-line::after{content:"";height:1px;width:130px;background:var(--border,#eadfce);}
  .feed-card{background:#fffdf9;border:1px solid var(--border,#eadfce);border-radius:14px;overflow:hidden;display:flex;flex-direction:column;box-shadow:0 1px 2px rgba(90,60,30,.05),0 10px 26px -22px rgba(90,60,30,.4);transition:box-shadow .25s ease,transform .25s ease;}
  .feed-card:hover{box-shadow:0 6px 20px -14px rgba(120,70,30,.45);}
  .feed-cover{position:relative;width:100%;overflow:hidden;background:#efe7d9;display:block;}
  .feed-cover img{display:block;width:100%;height:100%;object-fit:cover;}
  .feed-cover-fallback{position:absolute;inset:0;display:grid;place-items:center;color:#b9a993;font-size:12px;background:linear-gradient(180deg,#f2ebdd,#e7dcc9);}
  .feed-body{padding:11px 12px 12px;display:flex;flex-direction:column;gap:7px;}
  .feed-title{margin:0;font-size:14.5px;font-weight:600;line-height:1.4;letter-spacing:.2px;font-family:"Songti SC","Noto Serif SC",serif;}
  .feed-author{font-size:12px;color:var(--muted,#8a7a6b);}
  .feed-meta{display:flex;flex-wrap:wrap;gap:5px;align-items:center;}
  .feed-tag{display:inline-block;padding:1px 7px;border-radius:99px;background:#f4eee2;color:#7a6552;font-size:11px;line-height:1.7;}
  .feed-tag.rating{background:#f7e8dc;color:var(--accent,#b4552d);font-weight:600;}
  .feed-why{font-size:12.5px;line-height:1.62;color:#5b4b3f;}
  .feed-actions{display:flex;gap:6px;margin-top:2px;}
  .feed-btn{flex:1 1 0;display:inline-flex;align-items:center;justify-content:center;gap:5px;border:1px solid var(--border,#eadfce);background:#fffdf9;color:#5b4b3f;border-radius:8px;padding:5px 6px;font-size:12px;cursor:pointer;font-family:inherit;line-height:1.35;transition:all .16s ease;white-space:nowrap;}
  .feed-btn:hover:not(:disabled){border-color:rgba(180,85,45,.45);color:var(--accent,#b4552d);background:#fbf3e9;}
  .feed-btn:disabled{opacity:.55;cursor:default;}
  .feed-btn.on-like{background:var(--accent,#b4552d);border-color:var(--accent,#b4552d);color:#fff;}
  .feed-btn.on-like:hover:not(:disabled){background:var(--accent,#b4552d);color:#fff;}
  .feed-btn.on-dislike{background:#efeae0;border-color:#ded5c5;color:#6a5442;}
  .feed-btn.on-shelf{background:#edf5ef;border-color:#cfe3d5;color:var(--ok,#3d7a4f);}
  .feed-empty-actions{display:flex;gap:8px;flex-wrap:wrap;justify-content:center;}
  `.trim();
  document.head.appendChild(el);
}

/** 封面解析：https/data → 直接用；file:<key> → covers.get 取 base64；空/失败 → 设计封面。 */
async function resolveCover(card, ctx) {
  const direct = resolveCoverSrc(card.cover);
  if (direct) return direct;
  const key = coverFileKey(card.cover);
  if (key && ctx && typeof ctx.call === 'function') {
    try {
      const res = await ctx.call('covers.get', { path: `file:${key}` });
      if (res && res.ok && res.base64) return `data:${res.mime || 'image/svg+xml'};base64,${res.base64}`;
    } catch (_e) {
      /* 落到设计封面 */
    }
  }
  return designCoverDataUri({ title: card.title, author: card.author, category: card.category });
}

function cardHtml(card, opts = {}) {
  const { liked, disliked, shelved, busy = '' } = opts;
  const aspect = card.card_aspect || '2/3';
  const score = ratingText(card);
  const fam = familyLabel(card.family);
  const why = String(card.why || '').trim();
  const meta = String(card.meta || '').trim();
  const coverSrc = resolveCoverSrc(card.cover);
  const fileKey = coverFileKey(card.cover);
  const style = `--feed-aspect:${aspect}`;

  return `
    <article class="feed-card" data-key="${escapeHtml(card.core_key)}" style="${style}">
      <div class="feed-cover" style="aspect-ratio:${escapeHtml(aspect)}">
        <img src="${escapeHtml(coverSrc || designCoverDataUri({ title: card.title, author: card.author, category: card.category }))}" alt="${escapeHtml(card.title)} 封面" loading="lazy" decoding="async" data-fallback="1" ${fileKey ? `data-cover-key="${escapeHtml(fileKey)}"` : ''} />
        <div class="feed-cover-fallback" hidden>没有封面图</div>
      </div>
      <div class="feed-body">
        <h3 class="feed-title">${escapeHtml(card.title || '未命名')}</h3>
        ${card.author ? `<div class="feed-author">${escapeHtml(card.author)}</div>` : ''}
        <div class="feed-meta">
          ${card.category ? `<span class="feed-tag">${escapeHtml(card.category)}</span>` : ''}
          ${fam ? `<span class="feed-tag">${escapeHtml(fam)}</span>` : ''}
          ${score ? `<span class="feed-tag rating" title="综合评分">${escapeHtml(score)}</span>` : ''}
          ${card.votes ? `<span class="feed-tag">${escapeHtml(formatCount(card.votes))} 人评价</span>` : ''}
        </div>
        ${why ? `<p class="feed-why">${escapeHtml(why)}</p>` : ''}
        ${meta ? `<p class="feed-why muted" style="font-size:11.5px;color:var(--muted,#8a7a6b)">${escapeHtml(meta)}</p>` : ''}
        <div class="feed-actions">
          <button type="button" class="feed-btn${liked ? ' on-like' : ''}" data-act="like" ${busy ? 'disabled' : ''}>${liked ? '✓ 已喜欢' : '♥ 喜欢'}</button>
          <button type="button" class="feed-btn${disliked ? ' on-dislike' : ''}" data-act="dislike" ${busy ? 'disabled' : ''}>${disliked ? '已不感兴趣' : '不感兴趣'}</button>
          <button type="button" class="feed-btn${shelved ? ' on-shelf' : ''}" data-act="shelf" ${busy || shelved ? 'disabled' : ''}>${shelved ? '已在书架' : '加入书架'}</button>
        </div>
      </div>
    </article>`;
}

export async function render(container, ctx) {
  ensureStyles();
  const { call, toast: notify } = ctx;
  let alive = true;

  const st = {
    sessionId: '',
    cards: [],
    layout: 'waterfall',
    loading: true,
    loadingMore: false,
    hasMore: true,
    exhausted: false,
    error: '',
    busyKey: '',
    busyAct: '',
    liked: new Set(),
    disliked: new Set(),
    shelvedKeys: new Set(),
    shelvedTitles: new Set(),
  };

  const root = document.createElement('div');
  root.className = 'feed-page';
  root.innerHTML = `
    <header class="feed-head">
      <div>
        <h1 class="feed-h1">推荐图书</h1>
        <p class="feed-sub" data-role="subtitle">按你的口味逐本推荐，往下滑持续刷新</p>
      </div>
      <div class="feed-head-actions">
        <div class="feed-layout-toggle" role="group" aria-label="布局切换">
          <button type="button" data-layout="waterfall" title="瀑布流">瀑布流</button>
          <button type="button" data-layout="cards" title="经典卡片">经典卡片</button>
        </div>
        <button type="button" class="btn btn-ghost" data-action="reshuffle">换一批</button>
      </div>
    </header>
    <div class="feed-status" data-role="status"></div>
    <div class="feed-grid" data-role="grid" data-mode="waterfall"></div>
    <div class="feed-more" data-role="more"></div>
  `;

  container.innerHTML = '';
  container.appendChild(root);

  const grid = root.querySelector('[data-role="grid"]');
  const moreEl = root.querySelector('[data-role="more"]');
  const statusEl = root.querySelector('[data-role="status"]');
  const toggles = root.querySelectorAll('.feed-layout-toggle button');

  let masonry = null;
  const coverCache = new Map();
  let scrollRaf = 0;

  function logError(msg, err) {
    if (typeof console !== 'undefined' && console.error) console.error('[feed]', msg, err || '');
  }

  /* ---------------- 状态同步 ---------------- */

  /** 书名归一化（与 mock 的 normKey 同规则，用于「已在书架」判定） */
  function titleKey(title) {
    return String(title || '')
      .trim()
      .replace(/[《》〈〉\s·:：\-—_]/g, '')
      .toLowerCase();
  }

  function isShelved(card) {
    const key = String(card.core_key || '');
    if (key && st.shelvedKeys.has(key)) return true;
    if (st.shelvedTitles.has(titleKey(card.title))) return true;
    return false;
  }

  function cardState(card) {
    return {
      liked: st.liked.has(card.core_key),
      disliked: st.disliked.has(card.core_key),
      shelved: isShelved(card),
      busy: st.busyKey === card.core_key ? st.busyAct : '',
    };
  }

  function renderAll() {
    if (st.layout === 'cards') {
      grid.classList.add('cards-mode');
      grid.style.height = 'auto';
      grid.innerHTML = st.cards.map((c) => cardHtml(c, cardState(c))).join('');
      if (masonry) {
        masonry.destroy();
        masonry = null;
      }
      bindCoverFallbacks();
      return;
    }
    grid.classList.remove('cards-mode');
    grid.innerHTML = st.cards.map((c) => cardHtml(c, cardState(c))).join('');
    if (!masonry) masonry = createMasonry({ container: grid, itemSelector: '.feed-card', cols: 4, baseWidth: 1184 });
    masonry.layout();
    bindCoverFallbacks();
  }

  /** 就地更新单张卡片按钮状态：不重排整页、不丢滚动位置。 */
  function patchCard(cardKey) {
    const card = st.cards.find((c) => c.core_key === cardKey);
    if (!card) return;
    const el = grid.querySelector(`.feed-card[data-key="${CSS.escape(cardKey)}"]`);
    if (!el) {
      renderAll();
      return;
    }
    const like = el.querySelector('[data-act="like"]');
    const dislike = el.querySelector('[data-act="dislike"]');
    const shelf = el.querySelector('[data-act="shelf"]');
    if (like) {
      const on = st.liked.has(cardKey);
      like.classList.toggle('on-like', on);
      like.textContent = on ? '✓ 已喜欢' : '♥ 喜欢';
    }
    if (dislike) {
      const on = st.disliked.has(cardKey);
      dislike.classList.toggle('on-dislike', on);
      dislike.textContent = on ? '已不感兴趣' : '不感兴趣';
    }
    if (shelf) {
      const on = isShelved(card);
      shelf.classList.toggle('on-shelf', on);
      shelf.textContent = on ? '已在书架' : '加入书架';
      shelf.disabled = on;
    }
  }

  function skeletonHtml(count, wide) {
    return Array.from({ length: count })
      .map(() => `<div class="feed-skeleton" style="width:${wide ? '100%' : '260px'};height:${wide ? 120 : 300}px;border-radius:14px"></div>`)
      .join('');
  }

  function renderMore() {
    if (!alive) return;
    if (st.loading) {
      moreEl.innerHTML = `<div class="loading-state" style="min-height:180px">${spinnerHtml('正在准备推荐…')}</div>`;
      return;
    }
    if (st.loadingMore) {
      moreEl.innerHTML = `<div style="display:flex;gap:16px;justify-content:center;padding:10px 0">${skeletonHtml(2)}</div>`;
      return;
    }
    if (st.exhausted || !st.hasMore) {
      moreEl.innerHTML = `
        <div class="feed-end">
          <div class="feed-end-line">已经到底了</div>
          <button type="button" class="btn btn-primary" data-action="reshuffle-bottom">${st.loadingMore ? '换批中…' : '换一批'}</button>
        </div>`;
      const btn = moreEl.querySelector('[data-action="reshuffle-bottom"]');
      if (btn) btn.addEventListener('click', reshuffle);
      return;
    }
    moreEl.innerHTML = `<div class="loading-state">${spinnerHtml('继续加载更多…')}</div>`;
  }

  function renderStatus() {
    if (!statusEl) return;
    const total = st.cards.length;
    statusEl.textContent = total ? `已加载 ${total} 本` : '';
  }

  function bindCoverFallbacks() {
    const imgs = grid.querySelectorAll('img[data-fallback]');
    for (const img of imgs) {
      const fallback = img.closest('.feed-cover')?.querySelector('.feed-cover-fallback');
      const swap = () => {
        const card = img.closest('.feed-card');
        const key = card?.getAttribute('data-key');
        const cardData = key ? st.cards.find((c) => c.core_key === key) : null;
        const uri = coverCache.get(key) || (cardData ? designCoverDataUri(cardData) : '');
        if (uri) img.src = uri;
        if (fallback) fallback.hidden = true;
      };
      img.addEventListener('error', swap, { once: true });
      if (img.complete && img.naturalWidth === 0) swap();
    }
  }

  /* ---------------- 数据加载 ---------------- */

  async function fetchCover(card) {
    if (coverCache.has(card.core_key)) return coverCache.get(card.core_key);
    const uri = await resolveCover(card, ctx);
    coverCache.set(card.core_key, uri);
    return uri;
  }

  function appendCards(items) {
    const added = [];
    for (const raw of items) {
      const card = { ...raw };
      if (!st.cards.some((c) => c.core_key === card.core_key)) {
        st.cards.push(card);
        added.push(card);
      }
    }
    return added;
  }

  async function initialLoad() {
    st.loading = true;
    st.error = '';
    renderMore();
    try {
      const [sRes, fRes, bRes, shRes] = await Promise.all([call('settings.get'), call('feed.start', { count: PAGE_SIZE }), call('feedback.list'), call('bookshelf.list')]);
      if (!alive) return;
      if (sRes && sRes.ok && sRes.settings) {
        const layout = sRes.settings[LAYOUT_KEY];
        if (layout === 'waterfall' || layout === 'cards') st.layout = layout;
      }
      if (fRes && fRes.ok && Array.isArray(fRes.items)) {
        st.sessionId = fRes.session_id || '';
        st.hasMore = !!fRes.has_more;
        st.exhausted = false;
        appendCards(fRes.items);
      } else {
        st.error = (fRes && fRes.error) || '推荐列表加载失败';
      }
      if (bRes && bRes.ok && Array.isArray(bRes.items)) {
        for (const f of bRes.items) {
          const k = String(f.core_key || f.book_id || f.title || '');
          if (!k) continue;
          if (f.verdict === 'like') st.liked.add(k);
          else if (f.verdict === 'dislike') st.disliked.add(k);
        }
      }
      if (shRes && shRes.ok && Array.isArray(shRes.items)) {
        for (const it of shRes.items) {
          if (it.book_key) st.shelvedKeys.add(String(it.book_key));
          st.shelvedTitles.add(titleKey(it.title));
        }
      }
      await hydrateCovers();
    } catch (err) {
      if (!alive) return;
      st.error = err?.message || '加载失败';
      logError('initialLoad', err);
    }
    st.loading = false;
    syncLayoutUI();
    renderAll();
    renderMore();
    renderStatus();
    maybeLoadMore();
  }

  async function hydrateCovers() {
    const pending = st.cards.filter((c) => coverFileKey(c.cover) && !coverCache.has(c.core_key));
    if (!pending.length) return;
    await Promise.all(
      pending.slice(0, 24).map(async (c) => {
        const uri = await fetchCover(c);
        if (!uri) return;
        const el = grid.querySelector(`.feed-card[data-key="${CSS.escape(c.core_key)}"] img[data-fallback]`);
        if (el) el.src = uri;
      }),
    );
  }

  async function loadMore() {
    if (!alive || st.loadingMore || st.loading || st.exhausted || !st.hasMore) return;
    st.loadingMore = true;
    renderMore();
    try {
      const res = await call('feed.next', { session_id: st.sessionId, count: PAGE_SIZE });
      if (!alive) return;
      if (res && res.ok && Array.isArray(res.items)) {
        appendCards(res.items);
        st.hasMore = !!res.has_more;
        st.exhausted = !!res.exhausted;
        await hydrateCovers();
        renderAll();
      } else {
        st.error = (res && res.error) || '加载更多失败';
      }
    } catch (err) {
      if (!alive) return;
      st.error = err?.message || '加载更多失败';
      logError('loadMore', err);
    }
    st.loadingMore = false;
    renderAll();
    renderMore();
    renderStatus();
    maybeLoadMore();
  }

  function maybeLoadMore() {
    if (typeof window === 'undefined') return;
    const scroller = container.closest('.view') || container;
    const bottom = scroller.scrollTop + scroller.clientHeight;
    const height = scroller.scrollHeight;
    if (height - bottom < SCROLL_MARGIN) loadMore();
  }

  function onScroll() {
    if (scrollRaf) return;
    scrollRaf = requestAnimationFrame(() => {
      scrollRaf = 0;
      maybeLoadMore();
    });
  }

  /* ---------------- 交互 ---------------- */

  async function reshuffle() {
    if (st.loadingMore) return;
    try {
      await call('feed.reset', {});
      st.cards = [];
      st.exhausted = false;
      st.hasMore = true;
      st.busyKey = '';
      st.busyAct = '';
      const res = await call('feed.start', { count: PAGE_SIZE });
      if (!alive) return;
      if (res && res.ok && Array.isArray(res.items)) {
        st.sessionId = res.session_id || '';
        st.hasMore = !!res.has_more;
        appendCards(res.items);
        await hydrateCovers();
      } else {
        notify((res && res.error) || '换一批失败', 'error');
      }
      renderAll();
      renderMore();
      renderStatus();
      notify('已换一批推荐', 'success');
    } catch (err) {
      if (!alive) return;
      notify(err?.message || '换一批失败', 'error');
    }
  }

  async function handleAction(cardKey, act) {
    const card = st.cards.find((c) => c.core_key === cardKey);
    if (!card || st.busyKey) return;
    st.busyKey = cardKey;
    st.busyAct = act;
    patchCard(cardKey);
    try {
      if (act === 'like' || act === 'dislike') {
        const res = await call('feedback.set', {
          title: card.title,
          verdict: act === 'like' ? 'like' : 'dislike',
          family: card.family || '',
        });
        if (!alive) return;
        if (res && res.ok) {
          if (act === 'like') {
            st.liked.add(cardKey);
            st.disliked.delete(cardKey);
          } else {
            st.disliked.add(cardKey);
            st.liked.delete(cardKey);
          }
          notify(act === 'like' ? `已喜欢《${card.title}》` : '已标记不感兴趣', 'success');
        } else {
          notify((res && res.error) || '反馈记录失败', 'error');
        }
      } else if (act === 'shelf') {
        const res = await call('bookshelf.add', {
          title: card.title,
          author: card.author || '',
          cover: card.cover || '',
          category: card.category || '',
          family: card.family || '',
          key: card.core_key,
          tags: Array.isArray(card.tags) ? card.tags : [],
          status: 'want',
        });
        if (!alive) return;
        if (res && res.ok) {
          st.shelvedKeys.add(card.core_key);
          st.shelvedTitles.add(titleKey(card.title));
          notify(`已将《${card.title}》加入书架`, 'success');
        } else {
          notify((res && res.error) || '加入书架失败', 'error');
        }
      }
    } catch (err) {
      if (!alive) return;
      notify(err?.message || '操作失败', 'error');
    }
    st.busyKey = '';
    st.busyAct = '';
    patchCard(cardKey);
  }

  function syncLayoutUI() {
    toggles.forEach((btn) => {
      const on = btn.dataset.layout === st.layout;
      btn.classList.toggle('active', on);
      btn.setAttribute('aria-pressed', on ? 'true' : 'false');
    });
  }

  async function setLayout(layout) {
    if (st.layout === layout) return;
    st.layout = layout;
    try {
      await call('settings.update', { [LAYOUT_KEY]: layout });
    } catch (_e) {
      /* 本地仍可切换 */
    }
    syncLayoutUI();
    renderAll();
    renderMore();
  }

  /* ---------------- 事件绑定 ---------------- */

  root.addEventListener('click', (ev) => {
    const btn = ev.target.closest('[data-act]');
    if (!btn) return;
    const cardEl = btn.closest('.feed-card');
    const key = cardEl?.getAttribute('data-key');
    if (!key) return;
    handleAction(key, btn.dataset.act);
  });

  root.querySelectorAll('.feed-layout-toggle button').forEach((btn) => {
    btn.addEventListener('click', () => setLayout(btn.dataset.layout));
  });

  root.addEventListener('click', (ev) => {
    const btn = ev.target.closest('[data-action="reshuffle"]');
    if (btn) reshuffle();
  });

  const scroller = container.closest('.view') || container;
  scroller.addEventListener('scroll', onScroll, { passive: true });

  syncLayoutUI();
  await initialLoad();

  return function cleanup() {
    alive = false;
    if (masonry) {
      masonry.destroy();
      masonry = null;
    }
    scroller.removeEventListener('scroll', onScroll);
    if (scrollRaf) cancelAnimationFrame(scrollRaf);
    if (root.parentNode) root.parentNode.removeChild(root);
  };
}

export default { render };
