// 桌面端「书架」页（一级页面）：iBooks 仿真书架（木质隔板 + 3D 封面）/ 列表两种视图。
// 数据仍走 bookshelf.* ；视图偏好 settings.update({shelf_view})。
import { escapeHtml } from '../lib/ui.js';
import { designCoverDataUri, resolveCoverSrc, coverFileKey } from '../lib/cover.js';

const VIEW_KEY = 'shelf_view';
const PER_SHELF_MIN = 4;
const PER_SHELF_MAX = 6;
const SHELF_HEIGHT = 232;
const COVER_RATIO = 2 / 3; // 封面宽:高

const STATUS_META = {
  want: { label: '想读', cls: 'sh-st-want' },
  reading: { label: '在读', cls: 'sh-st-reading' },
  finished: { label: '读完', cls: 'sh-st-finished' },
  dropped: { label: '搁置', cls: 'sh-st-dropped' },
};

const STYLE_ID = 'shelf-page-style';

function ensureStyles() {
  if (typeof document === 'undefined' || document.getElementById(STYLE_ID)) return;
  const el = document.createElement('style');
  el.id = STYLE_ID;
  el.textContent = `
  .shelf-page{display:flex;flex-direction:column;gap:16px;max-width:1280px;margin:0 auto;color:var(--ink,#2e231c);font-family:inherit;}
  .shelf-head{display:flex;justify-content:space-between;align-items:flex-start;gap:16px;flex-wrap:wrap;}
  .shelf-h1{margin:0;font-size:25px;letter-spacing:.5px;font-family:"Songti SC","Noto Serif SC",Georgia,serif;}
  .shelf-sub{margin-top:5px;font-size:13px;color:var(--muted,#8a7a6b);}
  .shelf-head-actions{display:flex;gap:8px;flex-wrap:wrap;align-items:center;}
  .shelf-toolbar{display:flex;flex-direction:column;gap:9px;padding:12px 14px;border-radius:14px;background:var(--panel,#fffdf9);border:1px solid var(--border,#eadfce);}
  .shelf-row{display:flex;align-items:center;gap:8px;flex-wrap:wrap;}
  .shelf-chips{display:flex;gap:6px;flex-wrap:wrap;flex:1 1 auto;min-width:180px;}
  .shelf-chip{border:1px solid var(--border,#eadfce);background:transparent;color:var(--ink,#2e231c);border-radius:99px;padding:5px 11px;font-size:12.5px;cursor:pointer;font-family:inherit;line-height:1.3;transition:all .12s;}
  .shelf-chip:hover{border-color:var(--accent,#b4552d);color:var(--accent,#b4552d);}
  .shelf-chip .count{font-size:11px;color:var(--muted,#8a7a6b);margin-left:3px;}
  .shelf-chip.active{background:var(--accent,#b4552d);border-color:var(--accent,#b4552d);color:#fff;}
  .shelf-chip.active .count{color:rgba(255,255,255,.82);}
  .shelf-search{position:relative;display:flex;align-items:center;flex:0 1 250px;min-width:180px;margin-left:auto;}
  .shelf-search-icon{position:absolute;left:9px;font-size:12px;opacity:.55;pointer-events:none;}
  .shelf-input{font-family:inherit;font-size:13px;color:var(--ink,#2e231c);background:#fffdf9;border:1px solid var(--border,#eadfce);border-radius:8px;padding:6px 9px;outline:none;width:100%;box-sizing:border-box;}
  .shelf-search .shelf-input{padding-left:27px;}
  .shelf-input:focus{border-color:var(--accent,#b4552d);box-shadow:0 0 0 2px rgba(180,85,45,.14);}
  .shelf-seg{display:inline-flex;background:#f3ece0;border:1px solid var(--border,#eadfce);border-radius:9px;padding:2px;gap:2px;}
  .shelf-seg button{border:0;background:transparent;color:#7f6f60;padding:5px 10px;border-radius:7px;font-size:12.5px;cursor:pointer;font-family:inherit;line-height:1.3;white-space:nowrap;}
  .shelf-seg button.active{background:var(--panel,#fffdf9);color:var(--accent,#b4552d);font-weight:600;box-shadow:0 1px 3px rgba(60,40,20,.12);}
  .shelf-tools{display:flex;align-items:center;gap:7px;flex-wrap:wrap;margin-left:auto;}
  .shelf-select{font-family:inherit;font-size:12.5px;color:var(--ink,#2e231c);background:#fffdf9;border:1px solid var(--border,#eadfce);border-radius:8px;padding:5px 8px;outline:none;box-sizing:border-box;}
  .shelf-btn{appearance:none;border:1px solid var(--border,#eadfce);background:var(--panel,#fffdf9);color:var(--ink,#2e231c);border-radius:8px;padding:5px 10px;font-size:12.5px;cursor:pointer;line-height:1.35;font-family:inherit;white-space:nowrap;transition:all .12s;}
  .shelf-btn:hover:not(:disabled){border-color:var(--accent,#b4552d);color:var(--accent,#b4552d);}
  .shelf-btn:disabled{opacity:.42;cursor:not-allowed;}
  .shelf-btn.primary{background:linear-gradient(180deg,#c06033,#ad512a);border-color:#a64d27;color:#fffaf5;}
  .shelf-batch{display:flex;align-items:center;gap:7px;flex-wrap:wrap;padding-top:9px;border-top:1px dashed var(--border,#eadfce);font-size:12.5px;color:var(--muted,#8a7a6b);}
  .shelf-batch-spacer{flex:1;}
  /* ---- iBooks 书架 ---- */
  .shelf-wall{display:flex;flex-direction:column;gap:6px;background:linear-gradient(180deg,#efe4d2,#e6d7c0);border:1px solid #d9c6a8;border-radius:16px;padding:14px 18px 10px;box-shadow:inset 0 2px 10px rgba(90,60,30,.16);}
  .shelf-tier{position:relative;display:flex;align-items:flex-end;justify-content:center;gap:14px;min-height:${SHELF_HEIGHT}px;padding:0 8px 0;perspective:1200px;}
  .shelf-board{position:relative;height:22px;margin:2px 0 14px;border-radius:3px;
    background:linear-gradient(180deg,#a9743f 0%,#8d5a2b 46%,#6f4520 100%);
    box-shadow:inset 0 1px 0 rgba(255,236,208,.42),inset 0 -3px 6px rgba(46,24,8,.55),0 7px 14px -7px rgba(50,28,10,.6);
    background-image:linear-gradient(180deg,rgba(255,240,214,.30) 0,rgba(0,0,0,.16) 60%),url("data:image/svg+xml;utf8,<svg xmlns='http://www.w3.org/2000/svg' width='140' height='22'><g fill='none' stroke='%235c3413' stroke-width='1' opacity='.35'><path d='M0 5h140M0 12h140M0 19h140'/><path d='M14 0c3 5-2 8 1 13M62 0c4 6-3 9 2 14M108 0c3 5-2 9 1 14'/></g></svg>"),linear-gradient(180deg,#a9743f,#6f4520);
  }
  .shelf-book{position:relative;display:flex;flex-direction:column;align-items:center;gap:7px;cursor:pointer;transform-style:preserve-3d;transition:transform .24s ease,filter .24s ease;}
  .shelf-book:hover{transform:translateY(-5px) rotateY(0deg) !important;z-index:4;}
  .shelf-book.is-hover .shelf-cover{box-shadow:0 18px 26px -14px rgba(40,22,6,.62);}
  .shelf-cover{position:relative;width:104px;aspect-ratio:2/3;flex:none;border-radius:2px 5px 5px 2px;overflow:hidden;background:#e8ddcb;
    transform:rotateY(-6deg);transform-origin:20% 50%;
    box-shadow:0 10px 18px -12px rgba(40,22,6,.55),inset 4px 0 6px -3px rgba(255,255,255,.5),inset -5px 0 8px -4px rgba(0,0,0,.28);}
  .shelf-cover img{position:absolute;inset:0;width:100%;height:100%;object-fit:cover;display:block;}
  .shelf-cover-fallback{position:absolute;inset:0;display:grid;place-items:center;color:#fff;font-family:"Songti SC",serif;font-size:20px;letter-spacing:1px;text-shadow:0 1px 3px rgba(0,0,0,.3);}
  .shelf-cover-flag{position:absolute;top:6px;right:6px;z-index:3;display:inline-flex;align-items:center;gap:3px;background:rgba(255,253,247,.94);color:#a4622c;border-radius:99px;padding:1px 7px;font-size:10.5px;font-weight:600;box-shadow:0 1px 3px rgba(0,0,0,.22);}
  .shelf-badge{position:absolute;left:-7px;bottom:16px;z-index:3;display:inline-flex;align-items:center;height:22px;padding:0 8px;border-radius:11px 11px 0 0;background:linear-gradient(180deg,#c0603a,#a54a25);color:#fff;font-size:11px;font-weight:600;letter-spacing:.6px;box-shadow:0 3px 7px -3px rgba(60,28,6,.5);}
  .shelf-title{max-width:112px;font-size:12.5px;font-weight:600;line-height:1.3;text-align:center;color:#3d2c1d;text-shadow:0 1px 0 rgba(255,250,240,.5);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;}
  .shelf-progress{width:112px;height:4px;border-radius:99px;background:rgba(96,62,32,.28);overflow:hidden;box-shadow:inset 0 1px 2px rgba(60,34,12,.3);}
  .shelf-progress-fill{height:100%;border-radius:99px;background:linear-gradient(90deg,#b4552d,#d9a45c);}
  .shelf-book.selected .shelf-cover{outline:2px solid var(--accent,#b4552d);outline-offset:2px;}
  .shelf-book-check{position:absolute;top:-6px;left:50%;transform:translateX(-50%);z-index:4;width:20px;height:20px;border-radius:50%;background:rgba(255,253,247,.96);border:1px solid var(--border,#eadfce);display:none;align-items:center;justify-content:center;box-shadow:0 1px 3px rgba(40,25,10,.2);}
  .shelf-wall.batch-mode .shelf-book-check{display:flex;}
  .shelf-book-check input{margin:0;width:13px;height:13px;accent-color:var(--accent,#b4552d);cursor:pointer;}
  .shelf-meta{display:flex;gap:4px;flex-wrap:wrap;justify-content:center;max-width:118px;}
  .shelf-meta-tag{font-size:10px;padding:0 5px;border-radius:4px;background:rgba(120,86,52,.16);color:#6a5140;line-height:1.6;}
  .shelf-meta-tag.sh-st-reading{background:rgba(180,85,45,.18);color:#a5461f;}
  .shelf-meta-tag.sh-st-finished{background:rgba(61,122,79,.16);color:#3d7a4f;}
  .shelf-empty{padding:44px 20px;text-align:center;border-radius:16px;background:var(--panel,#fffdf9);border:1px dashed var(--border,#eadfce);}
  .shelf-empty-icon{font-size:38px;line-height:1;margin-bottom:8px;}
  .shelf-empty h3{margin:0 0 6px;font-size:17px;}
  .shelf-empty p{margin:0 0 14px;font-size:13px;color:var(--muted,#8a7a6b);}
  .shelf-empty-actions{display:flex;justify-content:center;gap:8px;flex-wrap:wrap;}
  .shelf-skeleton{width:104px;aspect-ratio:2/3;border-radius:3px;background:linear-gradient(100deg,#ddd0bb 40%,#eee4d5 50%,#ddd0bb 60%);background-size:200% 100%;animation:shelf-shimmer 1.4s infinite;}
  @keyframes shelf-shimmer{from{background-position:180% 0}to{background-position:-20% 0}}
  `.trim();
  document.head.appendChild(el);
}

function clamp(n, min, max) {
  const v = Number(n);
  if (!Number.isFinite(v)) return min;
  return Math.min(max, Math.max(min, v));
}

function parseTags(raw) {
  if (Array.isArray(raw)) return raw.map((x) => String(x).trim()).filter(Boolean);
  if (typeof raw === 'string' && raw.trim()) {
    const t = raw.trim();
    if (t.startsWith('[')) {
      try {
        const arr = JSON.parse(t);
        if (Array.isArray(arr)) return arr.map((x) => String(x).trim()).filter(Boolean);
      } catch (_e) {
        /* fallthrough */
      }
    }
    return t.split(/[,，;；]+/).map((s) => s.trim()).filter(Boolean);
  }
  return [];
}

function coverInitials(title) {
  const s = String(title || '书').trim();
  if (!s) return '书';
  const chars = Array.from(s.replace(/^[《【\[]+|[》】\]]+$/g, ''));
  return chars.slice(0, 2).join('');
}

function hashString(str) {
  let h = 0;
  const s = String(str || '');
  for (let i = 0; i < s.length; i += 1) h = (h * 31 + s.charCodeAt(i)) >>> 0;
  return h;
}

const COVER_GRADIENTS = [
  ['#cb7650', '#8f3f23'],
  ['#527f72', '#2a4c43'],
  ['#8b6b9e', '#523a62'],
  ['#bd9245', '#806020'],
  ['#54738f', '#2c455c'],
  ['#b26370', '#753744'],
];

export async function render(container, ctx = {}) {
  ensureStyles();
  const { call, toast: notify, navigate } = ctx;
  let alive = true;

  const ui = {
    view: 'ibooks',
    group: '',
    status: 'all',
    starredOnly: false,
    q: '',
    sort: 'updated',
    order: 'desc',
    allItems: [],
    items: [],
    groups: [],
    stats: null,
    selected: new Set(),
    batchMode: false,
    loadedOnce: false,
    loading: false,
    error: '',
  };

  const root = document.createElement('div');
  root.className = 'shelf-page';
  root.innerHTML = `
    <header class="shelf-head">
      <div>
        <h1 class="shelf-h1">我的书架</h1>
        <p class="shelf-sub" data-role="subtitle">本地文件与在线书籍，都在这里。</p>
      </div>
      <div class="shelf-head-actions">
        <button type="button" class="shelf-btn primary" data-action="import-local">＋ 导入本地文件</button>
        <button type="button" class="shelf-btn" data-action="refresh">刷新</button>
      </div>
    </header>
    <div class="shelf-toolbar">
      <div class="shelf-row">
        <div class="shelf-chips" data-role="group-chips"></div>
        <label class="shelf-search">
          <span class="shelf-search-icon">🔍</span>
          <input class="shelf-input" type="search" data-role="search" placeholder="搜索书名、作者…" autocomplete="off" />
        </label>
      </div>
      <div class="shelf-row">
        <div class="shelf-seg" data-role="status-filter" role="group" aria-label="阅读状态">
          ${Object.entries(STATUS_META)
            .concat([['all', { label: '全部' }]])
            .map(([k, v]) => `<button type="button" data-status="${k}" class="${k === 'all' ? 'active' : ''}">${v.label}</button>`)
            .join('')}
        </div>
        <button type="button" class="shelf-btn" data-action="toggle-star">★ 仅星标</button>
        <div class="shelf-tools">
          <select class="shelf-select" data-role="sort" aria-label="排序方式">
            <option value="updated">最近阅读</option>
            <option value="added">加入时间</option>
            <option value="title">书名</option>
            <option value="rating">评分</option>
          </select>
          <button type="button" class="shelf-btn" data-action="toggle-batch">批量</button>
          <div class="shelf-seg" role="group" aria-label="视图切换">
            <button type="button" data-view="ibooks" title="iBooks 书架">iBooks</button>
            <button type="button" data-view="list" title="列表">列表</button>
          </div>
        </div>
      </div>
      <div class="shelf-batch" data-role="batch-bar">
        <label style="display:inline-flex;align-items:center;gap:5px;cursor:pointer"><input type="checkbox" data-role="select-all" /> 全选</label>
        <button type="button" class="shelf-btn" data-action="invert-select">反选</button>
        <span>已选 <b data-role="selected-count">0</b> 本</span>
        <span class="shelf-batch-spacer"></span>
        <button type="button" class="shelf-btn" data-action="batch-status">改状态</button>
        <button type="button" class="shelf-btn" data-action="batch-delete">批量移出</button>
      </div>
    </div>
    <div data-role="shelf-body"></div>
  `;

  container.innerHTML = '';
  container.appendChild(root);

  const els = {
    subtitle: root.querySelector('[data-role="subtitle"]'),
    groupChips: root.querySelector('[data-role="group-chips"]'),
    search: root.querySelector('[data-role="search"]'),
    statusFilter: root.querySelector('[data-role="status-filter"]'),
    sort: root.querySelector('[data-role="sort"]'),
    selectedCount: root.querySelector('[data-role="selected-count"]'),
    selectAll: root.querySelector('[data-role="select-all"]'),
    body: root.querySelector('[data-role="shelf-body"]'),
    batchBar: root.querySelector('[data-role="batch-bar"]'),
  };
  const viewBtns = root.querySelectorAll('[data-view]');
  const starBtn = root.querySelector('[data-action="toggle-star"]');

  /* ---------------- 数据 ---------------- */

  function buildParams() {
    const params = { sort: ui.sort, order: ui.order };
    if (ui.group) params.group = ui.group;
    if (ui.status !== 'all') params.status = ui.status;
    if (ui.starredOnly) params.starred = true;
    const q = ui.q.trim();
    if (q) params.q = q;
    return params;
  }

  function normalizeItem(raw) {
    const r = raw && typeof raw === 'object' ? raw : {};
    let status = String(r.status || 'want');
    if (!STATUS_META[status]) status = 'want';
    const starredRaw = r.starred;
    const starred = starredRaw === true || starredRaw === 1 || starredRaw === '1' || starredRaw === 'true';
    const rawFormat = String(r.format || '').toLowerCase();
    const format = rawFormat === 'source' ? 'online' : rawFormat;
    const progress = clamp((Number(r.progress) || 0) * 100, 0, 100);
    return {
      id: r.id != null ? r.id : r.book_id != null ? r.book_id : r.book_key,
      book_key: r.book_key || '',
      title: r.title || '未命名',
      author: r.author || '',
      cover: r.cover || '',
      category: r.category || '',
      format,
      file_path: r.file_path || '',
      source_id: r.source_id || '',
      source_url: r.source_url || '',
      group_name: r.group_name || '默认',
      status,
      starred,
      rating: clamp(Number(r.rating) || 0, 0, 5),
      tags: parseTags(r.tags),
      total_chapters: Math.max(0, Number(r.total_chapters) || 0),
      current_chapter: Math.max(0, Number(r.current_chapter) || 0),
      progress,
      added_at: Number(r.added_at) || 0,
      updated_at: Number(r.updated_at) || 0,
    };
  }

  function displayProgress(item) {
    let p = item.progress;
    if (item.format === 'online' && p <= 0 && item.total_chapters > 0 && item.current_chapter > 0) {
      p = (item.current_chapter / item.total_chapters) * 100;
    }
    return clamp(p, 0, 100);
  }

  function applyView() {
    const q = ui.q.trim().toLowerCase();
    const list = ui.allItems.filter((item) => {
      if (ui.group && item.group_name !== ui.group) return false;
      if (ui.status !== 'all' && item.status !== ui.status) return false;
      if (ui.starredOnly && !item.starred) return false;
      if (q) {
        const hay = [item.title, item.author, item.category, item.group_name, item.tags.join(' ')].join(' ').toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
    const dir = ui.order === 'asc' ? 1 : -1;
    const sorter = (a, b) => {
      switch (ui.sort) {
        case 'title': return String(a.title).localeCompare(String(b.title), 'zh-Hans-CN') * dir;
        case 'rating': return (a.rating - b.rating) * dir;
        case 'added': return ((a.added_at || 0) - (b.added_at || 0)) * dir;
        case 'updated':
        default: return ((a.updated_at || 0) - (b.updated_at || 0)) * dir;
      }
    };
    list.sort(sorter);
    ui.items = list;
    const visibleIds = new Set(list.map((i) => String(i.id)));
    for (const id of Array.from(ui.selected)) if (!visibleIds.has(id)) ui.selected.delete(id);
    renderShelf();
    syncSelectionUI();
  }

  async function loadListOnly() {
    const res = await call('bookshelf.list', buildParams());
    if (!alive) return;
    if (!res || !res.ok) {
      if (!ui.allItems.length) {
        ui.error = (res && res.error) || '加载书架失败';
        renderShelf();
      } else notify((res && res.error) || '刷新失败', 'error');
      return;
    }
    ui.error = '';
    ui.allItems = (Array.isArray(res.items) ? res.items : []).map(normalizeItem);
    ui.loadedOnce = true;
    applyView();
  }

  async function loadData() {
    if (ui.loading) return;
    ui.loading = true;
    ui.error = '';
    renderShelf();
    const [statsRes, groupsRes, listRes] = await Promise.all([
      call('bookshelf.stats', {}),
      call('bookshelf.groups', {}),
      call('bookshelf.list', buildParams()),
    ]);
    if (!alive) return;
    ui.loading = false;
    if (listRes && listRes.ok) {
      ui.allItems = (Array.isArray(listRes.items) ? listRes.items : []).map(normalizeItem);
      ui.loadedOnce = true;
      ui.error = '';
    } else {
      ui.error = (listRes && listRes.error) || '加载书架失败';
    }
    if (statsRes && statsRes.ok && statsRes.total != null) ui.stats = statsRes;
    if (groupsRes && groupsRes.ok && Array.isArray(groupsRes.items)) {
      ui.groups = groupsRes.items;
    } else if (ui.allItems.length) {
      const map = new Map();
      for (const it of ui.allItems) map.set(it.group_name, (map.get(it.group_name) || 0) + 1);
      ui.groups = [...map.entries()].map(([name, count]) => ({ name, count }));
    }
    renderGroupChips();
    applyView();
  }

  /* ---------------- 渲染 ---------------- */

  function renderGroupChips() {
    const chips = [`<button type="button" class="shelf-chip${ui.group === '' ? ' active' : ''}" data-group="">全部 <span class="count">${ui.allItems.length}</span></button>`]
      .concat(
        ui.groups.map(
          (g) =>
            `<button type="button" class="shelf-chip${ui.group === g.name ? ' active' : ''}" data-group="${escapeHtml(g.name)}">${escapeHtml(g.name)} <span class="count">${Number(g.count) || 0}</span></button>`,
        ),
      );
    els.groupChips.innerHTML = chips.join('');
  }

  function syncToolbarUI() {
    els.statusFilter.querySelectorAll('[data-status]').forEach((btn) => {
      btn.classList.toggle('active', btn.dataset.status === ui.status);
    });
    starBtn.classList.toggle('active', ui.starredOnly);
    starBtn.textContent = ui.starredOnly ? '★ 仅星标（已开）' : '★ 仅星标';
    els.sort.value = ui.sort;
    viewBtns.forEach((btn) => btn.classList.toggle('active', btn.dataset.view === ui.view));
    els.search.value = ui.q;
    root.classList.toggle('batch-mode', ui.batchMode);
    renderGroupChips();
  }

  function syncSelectionUI() {
    const count = ui.items.filter((i) => ui.selected.has(String(i.id))).length;
    els.selectedCount.textContent = String(count);
    els.selectAll.disabled = !ui.items.length;
    els.selectAll.checked = ui.items.length > 0 && count === ui.items.length;
    els.selectAll.indeterminate = count > 0 && count < ui.items.length;
    root.querySelectorAll('[data-action="batch-status"],[data-action="batch-delete"]').forEach((btn) => {
      btn.disabled = count === 0;
    });
  }

  function tiers(items) {
    const width = root.clientWidth || 1100;
    const per = clamp(Math.floor((width - 60) / (104 + 14)), PER_SHELF_MIN, PER_SHELF_MAX);
    const out = [];
    for (let i = 0; i < items.length; i += per) out.push(items.slice(i, i + per));
    return out.length ? out : [[]];
  }

  function bookHtml(item, idx) {
    const id = String(item.id);
    const pct = Math.round(displayProgress(item));
    const st = STATUS_META[item.status] || STATUS_META.want;
    const gradient = COVER_GRADIENTS[hashString(`${item.title}|${item.author}`) % COVER_GRADIENTS.length];
    const direct = resolveCoverSrc(item.cover);
    const fileKey = coverFileKey(item.cover);
    const selected = ui.selected.has(id);
    const design = designCoverDataUri({ title: item.title, author: item.author, category: item.category });
    return `
      <div class="shelf-book${selected ? ' selected' : ''}" data-id="${escapeHtml(id)}" style="animation-delay:${(idx % 8) * 60}ms" title="${escapeHtml(item.title)} — ${escapeHtml(item.author || '未知作者')}">
        <label class="shelf-book-check" title="选择">
          <input type="checkbox" data-role="select-item" data-id="${escapeHtml(id)}" ${selected ? 'checked' : ''} aria-label="选择《${escapeHtml(item.title)}》" />
        </label>
        <div class="shelf-cover" style="background:linear-gradient(150deg, ${gradient[0]}, ${gradient[1]})">
          ${item.status === 'reading' ? `<span class="shelf-badge">在读</span>` : ''}
          ${item.starred ? '<span class="shelf-cover-flag">★</span>' : ''}
          <img src="${escapeHtml(direct || design)}" alt="" loading="lazy" decoding="async" data-cover-key="${escapeHtml(fileKey)}" />
        </div>
        <div class="shelf-title">${escapeHtml(item.title)}</div>
        <div class="shelf-progress"><div class="shelf-progress-fill" style="width:${pct}%"></div></div>
        <div class="shelf-meta"><span class="shelf-meta-tag ${st.cls}">${st.label}</span>${item.format ? `<span class="shelf-meta-tag">${escapeHtml(item.format === 'online' ? '在线' : item.format.toUpperCase())}</span>` : ''}</div>
      </div>`;
  }

  function renderShelf() {
    if (ui.view === 'list') {
      renderListView();
      return;
    }
    if (!ui.loadedOnce && !ui.error) {
      els.body.innerHTML = `<div class="shelf-wall"><div class="shelf-tier">${Array.from({ length: 6 }).map(() => '<div class="shelf-skeleton"></div>').join('')}</div><div class="shelf-board"></div></div>`;
      return;
    }
    if (ui.error && !ui.allItems.length) {
      els.body.innerHTML = `<div class="shelf-empty"><div class="shelf-empty-icon">⚠️</div><h3>书架加载失败</h3><p>${escapeHtml(ui.error)}</p><div class="shelf-empty-actions"><button type="button" class="shelf-btn primary" data-action="refresh">重试</button></div></div>`;
      return;
    }
    if (!ui.allItems.length) {
      els.body.innerHTML = `
        <div class="shelf-empty">
          <div class="shelf-empty-icon">📚</div>
          <h3>书架还是空的</h3>
          <p>导入本地的 TXT / EPUB / PDF 文件，或到书源、书库里挑一本加入书架。</p>
          <div class="shelf-empty-actions">
            <button type="button" class="shelf-btn primary" data-action="import-local">导入本地文件</button>
            <button type="button" class="shelf-btn" data-action="go-sources">去书源找书</button>
            <button type="button" class="shelf-btn" data-action="go-catalog">去书库</button>
          </div>
        </div>`;
      return;
    }
    if (!ui.items.length) {
      els.body.innerHTML = `<div class="shelf-empty"><div class="shelf-empty-icon">🔎</div><h3>没有符合条件的书</h3><p>换个关键词，或清除当前的筛选条件再看看。</p><div class="shelf-empty-actions"><button type="button" class="shelf-btn primary" data-action="clear-filters">清除筛选</button></div></div>`;
      return;
    }
    const rows = tiers(ui.items);
    let idx = 0;
    els.body.innerHTML = `<div class="shelf-wall${ui.batchMode ? ' batch-mode' : ''}">
      ${rows
        .map(
          (row) =>
            `<div class="shelf-tier">${row.map((it) => bookHtml(it, idx++ )).join('')}</div>
             <div class="shelf-board" aria-hidden="true"></div>`,
        )
        .join('')}
    </div>`;
    bindCoverFallbacks();
  }

  function renderListView() {
    if (!ui.items.length) {
      renderShelf();
      return;
    }
    const rows = ui.items
      .map((it) => {
        const pct = Math.round(displayProgress(it));
        const st = STATUS_META[it.status] || STATUS_META.want;
        const direct = resolveCoverSrc(it.cover);
        const design = designCoverDataUri({ title: it.title, author: it.author, category: it.category });
        return `
        <div class="list-row" data-id="${escapeHtml(String(it.id))}">
          <div class="list-row-main">
            <div class="list-row-title">${escapeHtml(it.title)}</div>
            <div class="list-row-sub">${escapeHtml(it.author || '未知作者')} · ${escapeHtml(it.group_name)} · ${escapeHtml(it.category || '未分类')}</div>
          </div>
          <div class="list-row-actions">
            <span class="tag ${st.cls || ''}">${st.label}</span>
            <span class="muted" style="white-space:nowrap">${pct}%</span>
            <button type="button" class="btn btn-sm" data-action="read" data-id="${escapeHtml(String(it.id))}">继续阅读</button>
            <button type="button" class="btn btn-sm" data-action="edit" data-id="${escapeHtml(String(it.id))}">编辑</button>
            <button type="button" class="btn btn-sm btn-danger" data-action="delete" data-id="${escapeHtml(String(it.id))}">移出</button>
          </div>
        </div>`;
      })
      .join('');
    els.body.innerHTML = `<div class="list-rows">${rows}</div>`;
    bindCoverFallbacks();
  }

  function bindCoverFallbacks() {
    root.querySelectorAll('img[data-cover-key]').forEach((img) => {
      const swap = () => {
        const book = img.closest('.shelf-book');
        const cover = img.closest('.shelf-cover');
        if (!cover) return;
        const existing = cover.querySelector('.shelf-cover-fallback');
        if (existing) existing.remove();
        const titleEl = book ? book.querySelector('.shelf-title') : null;
        const title = titleEl ? titleEl.textContent : '书';
        const div = document.createElement('div');
        div.className = 'shelf-cover-fallback';
        div.textContent = coverInitials(title);
        cover.insertBefore(div, cover.firstChild);
      };
      img.addEventListener('error', swap, { once: true });
      if (img.complete && img.naturalWidth === 0) swap();
    });
  }

  /* ---------------- 操作 ---------------- */

  function findItem(id) {
    return ui.items.find((i) => String(i.id) === String(id)) || ui.allItems.find((i) => String(i.id) === String(id));
  }

  function goReader(item) {
    const isOnline = item.format === 'online' || (!item.file_path && item.source_id && item.source_url);
    if (isOnline) {
      if (!item.source_id || !item.source_url) {
        notify('这条在线书籍缺少书源信息，无法打开', 'error');
        return;
      }
      const chapter = Math.max(0, item.current_chapter || 0);
      navigate(`#/reader?source_id=${encodeURIComponent(item.source_id)}&book_url=${encodeURIComponent(item.source_url)}&chapter=${chapter}`);
      return;
    }
    if (!item.file_path) {
      notify('这本书没有关联本地文件路径，可移出后重新导入', 'error');
      return;
    }
    navigate(`#/reader?book_id=${encodeURIComponent(item.id)}`);
  }

  async function setView(view) {
    if (!view || ui.view === view) return;
    ui.view = view;
    try {
      await call('settings.update', { [VIEW_KEY]: view });
    } catch (_e) {
      /* 本地仍可切换 */
    }
    syncToolbarUI();
    renderShelf();
  }

  async function handleDelete(item) {
    const ok = await ctx.confirmDialog
      ? ctx.confirmDialog(`确定将《${item.title}》移出书架吗？此操作不可恢复。`)
      : window.confirm(`确定将《${item.title}》移出书架吗？`);
    if (!ok || !alive) return;
    const res = await call('bookshelf.remove', { id: item.id });
    if (!res || !res.ok) {
      notify((res && res.error) || '移出失败', 'error');
      return;
    }
    ui.selected.delete(String(item.id));
    notify(`已移出《${item.title}》`, 'success');
    await loadData();
  }

  async function handleBatchDelete() {
    const ids = ui.items.filter((i) => ui.selected.has(String(i.id))).map((i) => i.id);
    if (!ids.length) return;
    const ok = await (ctx.confirmDialog
      ? ctx.confirmDialog(`确定移出选中的 ${ids.length} 本书吗？此操作不可恢复。`)
      : window.confirm(`确定移出选中的 ${ids.length} 本书吗？`));
    if (!ok || !alive) return;
    const res = await call('bookshelf.batch', { ids, action: 'delete' });
    if (!res || !res.ok) {
      notify((res && res.error) || '批量移出失败', 'error');
      return;
    }
    ui.selected.clear();
    notify(`已移出 ${res.affected != null ? res.affected : ids.length} 本书`, 'success');
    await loadData();
  }

  async function handleBatchStatus() {
    const ids = ui.items.filter((i) => ui.selected.has(String(i.id))).map((i) => i.id);
    if (!ids.length) return;
    const status = window.prompt('设为哪种阅读状态？（reading / want / finished / dropped）', 'reading');
    if (!status || !alive) return;
    const res = await call('bookshelf.batch', { ids, action: 'update', patch: { status } });
    if (!res || !res.ok) {
      notify((res && res.error) || '批量修改失败', 'error');
      return;
    }
    ui.selected.clear();
    notify('已批量修改状态', 'success');
    await loadData();
  }

  function openImportModal() {
    const path = window.prompt('请填写本机文件的完整路径（例如 /Users/me/Books/三体.epub）：');
    if (!path) return;
    const title = window.prompt('书名（可留空自动识别）：') || '';
    const params = { path };
    if (title) params.title = title;
    const res = call('bookshelf.import_local', params);
    res.then((r) => {
      if (!alive) return;
      if (r && r.ok) {
        notify('已导入书架', 'success');
        loadData();
      } else {
        notify((r && r.error) || '导入失败', 'error');
      }
    });
  }

  /* ---------------- 事件 ---------------- */

  root.addEventListener('click', (e) => {
    const groupChip = e.target.closest('[data-group]');
    if (groupChip) {
      const g = groupChip.getAttribute('data-group') || '';
      if (ui.group === g) return;
      ui.group = g;
      ui.selected.clear();
      loadListOnly();
      return;
    }
    const statusBtn = e.target.closest('[data-status]');
    if (statusBtn) {
      const s = statusBtn.getAttribute('data-status') || 'all';
      if (ui.status === s) return;
      ui.status = s;
      ui.selected.clear();
      syncToolbarUI();
      loadListOnly();
      return;
    }
    const viewBtn = e.target.closest('[data-view]');
    if (viewBtn) {
      setView(viewBtn.getAttribute('data-view'));
      return;
    }
    const book = e.target.closest('.shelf-book');
    if (book && !e.target.closest('.shelf-book-check')) {
      const item = findItem(book.getAttribute('data-id'));
      if (item && !ui.batchMode) goReader(item);
      return;
    }
    const actionEl = e.target.closest('[data-action]');
    if (!actionEl) return;
    const action = actionEl.getAttribute('data-action');
    const id = actionEl.getAttribute('data-id');
    switch (action) {
      case 'read': {
        const item = findItem(id);
        if (item) goReader(item);
        break;
      }
      case 'delete': {
        const item = findItem(id);
        if (item) handleDelete(item);
        break;
      }
      case 'import-local':
        openImportModal();
        break;
      case 'refresh':
        loadData();
        break;
      case 'go-sources':
        navigate('#/settings?tab=sources');
        break;
      case 'go-catalog':
        navigate('#/settings?tab=catalog');
        break;
      case 'toggle-star':
        ui.starredOnly = !ui.starredOnly;
        ui.selected.clear();
        syncToolbarUI();
        applyView();
        loadListOnly();
        break;
      case 'toggle-batch':
        ui.batchMode = !ui.batchMode;
        if (!ui.batchMode) ui.selected.clear();
        syncToolbarUI();
        renderShelf();
        syncSelectionUI();
        break;
      case 'clear-filters':
        ui.group = '';
        ui.status = 'all';
        ui.starredOnly = false;
        ui.q = '';
        ui.selected.clear();
        syncToolbarUI();
        loadData();
        break;
      case 'invert-select': {
        for (const item of ui.items) {
          const key = String(item.id);
          if (ui.selected.has(key)) ui.selected.delete(key);
          else ui.selected.add(key);
        }
        syncSelectionUI();
        renderShelf();
        break;
      }
      case 'batch-status':
        handleBatchStatus();
        break;
      case 'batch-delete':
        handleBatchDelete();
        break;
      default:
        break;
    }
  });

  root.addEventListener('change', (e) => {
    const t = e.target;
    if (!t) return;
    if (t.matches('[data-role="select-all"]')) {
      if (t.checked) for (const item of ui.items) ui.selected.add(String(item.id));
      else for (const item of ui.items) ui.selected.delete(String(item.id));
      syncSelectionUI();
      renderShelf();
      return;
    }
    if (t.matches('[data-role="select-item"]')) {
      const id = t.getAttribute('data-id');
      if (t.checked) ui.selected.add(String(id));
      else ui.selected.delete(String(id));
      const row = t.closest('.shelf-book');
      if (row) row.classList.toggle('selected', t.checked);
      syncSelectionUI();
      return;
    }
    if (t.matches('[data-role="sort"]')) {
      ui.sort = t.value || 'updated';
      ui.order = ui.sort === 'title' ? 'asc' : 'desc';
      ui.selected.clear();
      loadListOnly();
    }
  });

  let searchTimer = null;
  root.addEventListener('input', (e) => {
    const t = e.target;
    if (!t || !t.matches('[data-role="search"]')) return;
    ui.q = t.value || '';
    ui.selected.clear();
    applyView();
    if (searchTimer) clearTimeout(searchTimer);
    searchTimer = setTimeout(() => {
      searchTimer = null;
      loadListOnly();
    }, 300);
  });

  // 进入书架时按 settings.shelf_view 恢复视图
  try {
    const sRes = await call('settings.get');
    if (sRes && sRes.ok && sRes.settings && (sRes.settings[VIEW_KEY] === 'ibooks' || sRes.settings[VIEW_KEY] === 'list')) {
      ui.view = sRes.settings[VIEW_KEY];
    }
  } catch (_e) {
    /* 默认 ibooks */
  }

  syncToolbarUI();
  await loadData();

  return function cleanup() {
    alive = false;
    if (searchTimer) clearTimeout(searchTimer);
    if (root.parentNode) root.parentNode.removeChild(root);
  };
}

export default { render };
