// 桌面端「书架」页（一级页面）：开源阅读（Legado）原版风格的网格书架 / 列表两种视图。
// 网格：3:4 封面 + 书名（最多两行）+ 阅读进度（百分比或「读至第 x 章」），无木质隔板、无 3D 倾斜、无「在读」角标。
// 工具条：分组（bookshelf.groups）/ 搜索 / 排序（最近阅读·添加时间·书名·进度）/ 网格·列表切换。
// 右键或长按：继续阅读 / 书籍详情 / 删除（bookshelf.remove，二次确认）。
// 数据仍走 bookshelf.* ；视图偏好 settings.update({shelf_view})（grid | list）。
import { escapeHtml } from '../lib/ui.js';
import { designCoverDataUri, resolveCoverSrc, coverFileKey } from '../lib/cover.js';

const VIEW_KEY = 'shelf_view';
const SORT_KEY = 'shelf_sort';
const PER_ROW_MIN = 3;
const COVER_W = 108; // 单本封面宽度（px），3:4
const COVER_GAP = 16; // 相邻封面水平间距

const SORTS = [
  { value: 'updated', label: '最近阅读' },
  { value: 'added', label: '添加时间' },
  { value: 'title', label: '书名' },
  { value: 'progress', label: '进度' },
];

const STYLE_ID = 'shelf-page-style';

function ensureStyles() {
  if (typeof document === 'undefined' || document.getElementById(STYLE_ID)) return;
  const el = document.createElement('style');
  el.id = STYLE_ID;
  el.textContent = `
  .shelf-page{display:flex;flex-direction:column;gap:14px;max-width:1280px;margin:0 auto;color:var(--ink,#2e231c);font-family:inherit;}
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
  .shelf-batch[hidden]{display:none;}
  .shelf-batch-spacer{flex:1;}
  /* ---- 开源阅读（Legado）网格书架 ---- */
  .shelf-grid{display:grid;grid-template-columns:repeat(auto-fill, minmax(${COVER_W + 26}px, 1fr));gap:18px ${COVER_GAP}px;align-items:start;padding:16px 4px 6px;}
  .shelf-book{position:relative;display:flex;flex-direction:column;align-items:center;gap:6px;cursor:pointer;padding:2px;border-radius:8px;user-select:none;-webkit-user-select:none;transition:opacity .15s;}
  .shelf-book:hover .shelf-cover{box-shadow:0 10px 20px -12px rgba(60,38,14,.45);}
  .shelf-cover{position:relative;width:100%;aspect-ratio:3/4;flex:none;border-radius:3px;overflow:hidden;background:#e8ddcb;box-shadow:0 3px 10px -6px rgba(60,38,14,.4);}
  .shelf-cover img{position:absolute;inset:0;width:100%;height:100%;object-fit:cover;display:block;}
  .shelf-cover-fallback{position:absolute;inset:0;display:grid;place-items:center;color:#fff;font-family:"Songti SC",serif;font-size:22px;letter-spacing:1px;text-shadow:0 1px 3px rgba(0,0,0,.3);}
  .shelf-title{width:100%;font-size:12.5px;font-weight:600;line-height:1.4;color:var(--ink,#2e231c);display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;overflow:hidden;word-break:break-word;}
  .shelf-progress{width:100%;font-size:11.5px;color:var(--muted,#8a7a6b);line-height:1.5;text-align:center;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;}
  .shelf-book.selected .shelf-cover{outline:2px solid var(--accent,#b4552d);outline-offset:2px;}
  .shelf-grid.batch-mode .shelf-book{opacity:.55;}
  .shelf-grid.batch-mode .shelf-book.selected{opacity:1;}
  .shelf-book-check{position:absolute;top:0;left:50%;transform:translateX(-50%);z-index:4;width:20px;height:20px;border-radius:50%;background:rgba(255,253,247,.96);border:1px solid var(--border,#eadfce);display:none;align-items:center;justify-content:center;box-shadow:0 1px 3px rgba(40,25,10,.2);}
  .shelf-grid.batch-mode .shelf-book-check{display:flex;}
  .shelf-book-check input{margin:0;width:13px;height:13px;accent-color:var(--accent,#b4552d);cursor:pointer;}
  /* ---- 长按 / 右键菜单 ---- */
  .shelf-menu{position:fixed;z-index:2200;min-width:150px;background:#fffdf9;border:1px solid var(--border,#eadfce);border-radius:12px;box-shadow:0 20px 48px -18px rgba(50,32,12,.45);padding:6px;display:flex;flex-direction:column;gap:2px;opacity:0;transform:translateY(-4px);transition:opacity .12s,transform .12s;}
  .shelf-menu.show{opacity:1;transform:none;}
  .shelf-menu-item{border:0;background:transparent;text-align:left;font-family:inherit;font-size:13px;color:var(--ink,#2e231c);border-radius:8px;padding:8px 12px;cursor:pointer;line-height:1.4;white-space:nowrap;}
  .shelf-menu-item:hover{background:var(--accent-soft,#f6e7da);color:var(--accent,#b4552d);}
  .shelf-menu-item.danger{color:var(--danger,#b33a3a);}
  .shelf-menu-item.danger:hover{background:var(--danger-soft,#fbeeee);color:var(--danger,#b33a3a);}
  .shelf-menu-sep{height:1px;background:var(--border,#eadfce);margin:4px 2px;}
  /* ---- 书籍详情弹窗 ---- */
  .shelf-detail-backdrop{position:fixed;inset:0;z-index:2150;background:rgba(30,22,15,.5);display:flex;align-items:center;justify-content:center;padding:24px;backdrop-filter:blur(2px);}
  .shelf-detail{width:100%;max-width:420px;background:#fffdf9;border:1px solid var(--border,#eadfce);border-radius:16px;box-shadow:0 24px 60px -20px rgba(50,32,12,.45);overflow:hidden;}
  .shelf-detail-head{display:flex;gap:14px;padding:18px 18px 12px;align-items:center;}
  .shelf-detail-cover{width:64px;aspect-ratio:3/4;flex:none;border-radius:3px;overflow:hidden;background:#e8ddcb;box-shadow:0 3px 10px -6px rgba(60,38,14,.4);}
  .shelf-detail-cover img{width:100%;height:100%;object-fit:cover;display:block;}
  .shelf-detail-title{margin:0;font-size:18px;font-weight:700;font-family:"Songti SC","Noto Serif SC",Georgia,serif;line-height:1.4;word-break:break-word;}
  .shelf-detail-author{margin-top:3px;font-size:12.5px;color:var(--muted,#8a7a6b);}
  .shelf-detail-body{padding:0 18px 14px;display:flex;flex-direction:column;gap:0;border-top:1px dashed var(--border,#eadfce);margin:0 0;}
  .shelf-detail-row{display:flex;align-items:center;gap:10px;padding:9px 2px;border-bottom:1px dashed var(--border,#eadfce);font-size:12.5px;}
  .shelf-detail-row:last-child{border-bottom:0;}
  .shelf-detail-key{flex:0 0 64px;color:var(--muted,#8a7a6b);}
  .shelf-detail-val{flex:1;min-width:0;color:var(--ink,#2e231c);word-break:break-word;}
  .shelf-detail-actions{display:flex;gap:8px;justify-content:flex-end;padding:10px 18px 16px;border-top:1px solid var(--border,#eadfce);}
  /* ---- 空态 / 骨架 ---- */
  .shelf-empty{padding:44px 20px;text-align:center;border-radius:16px;background:var(--panel,#fffdf9);border:1px dashed var(--border,#eadfce);}
  .shelf-empty-icon{font-size:38px;line-height:1;margin-bottom:8px;}
  .shelf-empty h3{margin:0 0 6px;font-size:17px;}
  .shelf-empty p{margin:0 0 14px;font-size:13px;color:var(--muted,#8a7a6b);}
  .shelf-empty-actions{display:flex;justify-content:center;gap:8px;flex-wrap:wrap;}
  .shelf-skeleton{width:100%;aspect-ratio:3/4;border-radius:3px;background:linear-gradient(100deg,#ddd0bb 40%,#eee4d5 50%,#ddd0bb 60%);background-size:200% 100%;animation:shelf-shimmer 1.4s infinite;}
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

const COVER_GRADIENTS = [
  ['#cb7650', '#8f3f23'],
  ['#527f72', '#2a4c43'],
  ['#8b6b9e', '#523a62'],
  ['#bd9245', '#806020'],
  ['#54738f', '#2c455c'],
  ['#b26370', '#753744'],
];

function gradientFor(title, author) {
  const s = `${title}|${author}`;
  let h = 0;
  for (let i = 0; i < s.length; i += 1) h = (h * 31 + s.charCodeAt(i)) >>> 0;
  return COVER_GRADIENTS[h % COVER_GRADIENTS.length];
}

export async function render(container, ctx = {}) {
  ensureStyles();
  const { call, toast: notify, navigate } = ctx;
  let alive = true;

  const ui = {
    view: 'grid',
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
        <div class="shelf-tools">
          <select class="shelf-select" data-role="sort" aria-label="排序方式">
            ${SORTS.map((s) => `<option value="${s.value}">${s.label}</option>`).join('')}
          </select>
          <div class="shelf-seg" role="group" aria-label="视图切换">
            <button type="button" data-view="grid" title="网格书架">网格</button>
            <button type="button" data-view="list" title="列表">列表</button>
          </div>
        </div>
      </div>
      <div class="shelf-batch" data-role="batch-bar" hidden>
        <label style="display:inline-flex;align-items:center;gap:5px;cursor:pointer"><input type="checkbox" data-role="select-all" /> 全选</label>
        <button type="button" class="shelf-btn" data-action="invert-select">反选</button>
        <span>已选 <b data-role="selected-count">0</b> 本</span>
        <span class="shelf-batch-spacer"></span>
        <button type="button" class="shelf-btn" data-action="batch-delete">批量移出</button>
        <button type="button" class="shelf-btn" data-action="exit-batch">退出</button>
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
    sort: root.querySelector('[data-role="sort"]'),
    selectedCount: root.querySelector('[data-role="selected-count"]'),
    selectAll: root.querySelector('[data-role="select-all"]'),
    body: root.querySelector('[data-role="shelf-body"]'),
    batchBar: root.querySelector('[data-role="batch-bar"]'),
  };
  const viewBtns = root.querySelectorAll('[data-view]');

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
    const starredRaw = r.starred;
    const starred = starredRaw === true || starredRaw === 1 || starredRaw === '1' || starredRaw === 'true';
    const rawFormat = String(r.format || '').toLowerCase();
    const format = rawFormat === 'source' ? 'online' : rawFormat;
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
      status: String(r.status || 'want'),
      starred,
      rating: clamp(Number(r.rating) || 0, 0, 5),
      tags: parseTags(r.tags),
      total_chapters: Math.max(0, Number(r.total_chapters) || 0),
      current_chapter: Math.max(0, Number(r.current_chapter) || 0),
      progress: clamp((Number(r.progress) || 0) * 100, 0, 100),
      added_at: Number(r.added_at) || 0,
      updated_at: Number(r.updated_at) || 0,
    };
  }

  /** 进度文本：在线书显示「读至第 x 章」，其余显示百分比。 */
  function progressText(item) {
    const pct = Math.round(progressOf(item));
    if (item.format === 'online') {
      const cur = Number(item.current_chapter) || 0;
      const total = Number(item.total_chapters) || 0;
      if (cur > 0) return total > 0 ? `读至第 ${cur} / ${total} 章` : `读至第 ${cur} 章`;
      if (total > 0) return `共 ${total} 章 · 未开始`;
      return '未开始';
    }
    if (pct >= 100) return '已读完';
    return `${pct}%`;
  }

  function progressOf(item) {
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
    list.sort((a, b) => {
      switch (ui.sort) {
        case 'title': return String(a.title).localeCompare(String(b.title), 'zh-Hans-CN') * dir;
        case 'added': return ((a.added_at || 0) - (b.added_at || 0)) * dir;
        case 'progress': return (progressOf(a) - progressOf(b)) * dir;
        case 'updated':
        default: return ((a.updated_at || 0) - (b.updated_at || 0)) * dir;
      }
    });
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
    updateSubtitle();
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

  function updateSubtitle() {
    const total = ui.stats && ui.stats.total != null ? ui.stats.total : ui.allItems.length;
    els.subtitle.textContent = `共 ${total} 本 · 本地文件与在线书籍都在这里`;
  }

  function syncToolbarUI() {
    els.sort.value = SORTS.some((s) => s.value === ui.sort) ? ui.sort : 'updated';
    viewBtns.forEach((btn) => btn.classList.toggle('active', btn.dataset.view === ui.view));
    els.search.value = ui.q;
    els.batchBar.hidden = !ui.batchMode;
    renderGroupChips();
    updateSubtitle();
  }

  function syncSelectionUI() {
    const count = ui.items.filter((i) => ui.selected.has(String(i.id))).length;
    els.selectedCount.textContent = String(count);
    els.selectAll.disabled = !ui.items.length;
    els.selectAll.checked = ui.items.length > 0 && count === ui.items.length;
    els.selectAll.indeterminate = count > 0 && count < ui.items.length;
    root.querySelectorAll('[data-action="batch-delete"]').forEach((btn) => {
      btn.disabled = count === 0;
    });
  }

  function bookHtml(item) {
    const id = String(item.id);
    const text = progressText(item);
    const gradient = gradientFor(item.title, item.author);
    const direct = resolveCoverSrc(item.cover);
    const fileKey = coverFileKey(item.cover);
    const selected = ui.selected.has(id);
    const design = designCoverDataUri({ title: item.title, author: item.author, category: item.category });
    const label = `${item.title}${item.author ? ` — ${item.author}` : ''}`;
    return `
      <div class="shelf-book${selected ? ' selected' : ''}" data-id="${escapeHtml(id)}" title="${escapeHtml(label)}">
        <label class="shelf-book-check" title="选择">
          <input type="checkbox" data-role="select-item" data-id="${escapeHtml(id)}" ${selected ? 'checked' : ''} aria-label="选择《${escapeHtml(item.title)}》" />
        </label>
        <div class="shelf-cover" style="background:linear-gradient(150deg, ${gradient[0]}, ${gradient[1]})">
          ${item.starred ? '<span style="position:absolute;top:5px;right:6px;z-index:3;font-size:12px;line-height:1;color:#ffd684;text-shadow:0 1px 2px rgba(0,0,0,.4);">★</span>' : ''}
          <img src="${escapeHtml(direct || design)}" alt="" loading="lazy" decoding="async" data-cover-key="${escapeHtml(fileKey)}" />
        </div>
        <div class="shelf-title">${escapeHtml(item.title)}</div>
        <div class="shelf-progress">${escapeHtml(text)}</div>
      </div>`;
  }

  function renderShelf() {
    if (ui.view === 'list') {
      renderListView();
      return;
    }
    if (!ui.loadedOnce && !ui.error) {
      els.body.innerHTML = `<div class="shelf-grid">${Array.from({ length: 6 }).map(() => '<div class="shelf-skeleton"></div>').join('')}</div>`;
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
            <button type="button" class="shelf-btn" data-action="go-catalog">从推荐加入</button>
            <button type="button" class="shelf-btn" data-action="go-sources">去书源找书</button>
          </div>
        </div>`;
      return;
    }
    if (!ui.items.length) {
      els.body.innerHTML = `<div class="shelf-empty"><div class="shelf-empty-icon">🔎</div><h3>没有符合条件的书</h3><p>换个关键词，或清除当前的筛选条件再看看。</p></div>`;
      return;
    }
    els.body.innerHTML = `<div class="shelf-grid${ui.batchMode ? ' batch-mode' : ''}" data-role="grid">
      ${ui.items.map((it) => bookHtml(it)).join('')}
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
        const text = progressText(it);
        const direct = resolveCoverSrc(it.cover);
        const design = designCoverDataUri({ title: it.title, author: it.author, category: it.category });
        return `
        <div class="list-row" data-id="${escapeHtml(String(it.id))}">
          <div class="list-row-main">
            <div class="list-row-title">${escapeHtml(it.title)}</div>
            <div class="list-row-sub">${escapeHtml(it.author || '未知作者')} · ${escapeHtml(it.group_name)} · ${escapeHtml(it.category || '未分类')}</div>
          </div>
          <div class="list-row-actions">
            <span class="muted" style="white-space:nowrap">${escapeHtml(text)}</span>
            <button type="button" class="btn btn-sm" data-action="read" data-id="${escapeHtml(String(it.id))}">继续阅读</button>
            <button type="button" class="btn btn-sm" data-action="detail" data-id="${escapeHtml(String(it.id))}">详情</button>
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

  /* ---------------- 长按 / 右键菜单 ---------------- */

  let menu = null;
  let menuCloseHandler = null;

  function closeMenu() {
    if (!menu) return;
    const m = menu;
    menu = null;
    if (menuCloseHandler) {
      document.removeEventListener('pointerdown', menuCloseHandler);
      window.removeEventListener('scroll', menuCloseHandler);
      menuCloseHandler = null;
    }
    if (m.parentNode) m.parentNode.removeChild(m);
  }

  function showMenu(item, x, y) {
    if (!item) return;
    closeMenu();
    const el = document.createElement('div');
    el.className = 'shelf-menu';
    el.setAttribute('role', 'menu');
    el.innerHTML = `
      <button type="button" class="shelf-menu-item" data-menu="read" role="menuitem">继续阅读</button>
      <button type="button" class="shelf-menu-item" data-menu="detail" role="menuitem">书籍详情</button>
      <div class="shelf-menu-sep" role="separator"></div>
      <button type="button" class="shelf-menu-item danger" data-menu="delete" role="menuitem">移出书架</button>`;
    document.body.appendChild(el);
    const w = el.offsetWidth || 160;
    const h = el.offsetHeight || 140;
    const left = Math.max(6, Math.min(x, (window.innerWidth || 800) - w - 6));
    const top = Math.max(6, Math.min(y, (window.innerHeight || 600) - h - 6));
    el.style.left = `${left}px`;
    el.style.top = `${top}px`;
    el.addEventListener('click', (e) => {
      const btn = e.target.closest('[data-menu]');
      if (!btn) return;
      e.preventDefault();
      e.stopPropagation();
      const act = btn.getAttribute('data-menu');
      closeMenu();
      if (act === 'read') goReader(item);
      else if (act === 'detail') openDetail(item);
      else if (act === 'delete') handleDelete(item);
    });
    requestAnimationFrame(() => el.classList.add('show'));
    menu = el;
    menuCloseHandler = (e) => {
      if (e.target && el.contains(e.target)) return;
      closeMenu();
    };
    setTimeout(() => {
      document.addEventListener('pointerdown', menuCloseHandler, true);
      window.addEventListener('scroll', menuCloseHandler, true);
    }, 0);
  }

  /** 长按检测（桌面端用长按压代替触屏长按）。 */
  let pressTimer = null;
  let pressFired = false;
  let pressTarget = null;

  function onBookPointerDown(e) {
    if (e.button != null && e.button !== 0) return;
    const book = e.target.closest('.shelf-book');
    if (!book) return;
    pressTarget = book;
    pressFired = false;
    if (pressTimer) clearTimeout(pressTimer);
    const id = book.getAttribute('data-id');
    const item = findItem(id);
    pressTimer = setTimeout(() => {
      pressFired = true;
      const rect = book.getBoundingClientRect();
      showMenu(item, rect.left + rect.width / 2, rect.bottom + 6);
    }, 520);
  }

  function onBookPointerMove(e) {
    if (!pressTimer) return;
    const t = e.target;
    if (!pressTarget || !(t instanceof Element) || !pressTarget.contains(t)) cancelPress();
  }

  function cancelPress() {
    if (pressTimer) {
      clearTimeout(pressTimer);
      pressTimer = null;
    }
    pressTarget = null;
  }

  function onBookContextMenu(e) {
    const book = e.target.closest('.shelf-book');
    if (!book) return;
    e.preventDefault();
    cancelPress();
    showMenu(findItem(book.getAttribute('data-id')), e.clientX, e.clientY);
  }

  /* ---------------- 书籍详情弹窗 ---------------- */

  let detailEl = null;
  let detailCloseHandler = null;

  function closeDetail() {
    if (!detailEl) return;
    const el = detailEl;
    detailEl = null;
    if (detailCloseHandler) {
      document.removeEventListener('keydown', detailCloseHandler, true);
      detailCloseHandler = null;
    }
    if (el.parentNode) el.parentNode.removeChild(el);
  }

  function fmtDate(ts) {
    if (!ts) return '—';
    const d = new Date(ts < 1e12 ? ts * 1000 : ts);
    if (Number.isNaN(d.getTime())) return '—';
    const p = (n) => String(n).padStart(2, '0');
    return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
  }

  function openDetail(item) {
    closeDetail();
    const gradient = gradientFor(item.title, item.author);
    const direct = resolveCoverSrc(item.cover);
    const design = designCoverDataUri({ title: item.title, author: item.author, category: item.category });
    const source =
      item.format === 'online'
        ? '在线书源'
        : item.format
          ? `本地文件（${String(item.format).toUpperCase()}）`
          : '—';
    const rows = [
      ['作者', item.author || '未知作者'],
      ['来源', source],
      ['分组', item.group_name || '默认'],
      ['分类', item.category || '未分类'],
      ['进度', progressText(item)],
      ['加入时间', fmtDate(item.added_at)],
      ['最近阅读', fmtDate(item.updated_at)],
    ];
    const backdrop = document.createElement('div');
    backdrop.className = 'shelf-detail-backdrop';
    backdrop.setAttribute('data-db-modal', '1');
    backdrop.innerHTML = `
      <div class="shelf-detail" role="dialog" aria-modal="true" aria-label="书籍详情">
        <div class="shelf-detail-head">
          <div class="shelf-detail-cover" style="background:linear-gradient(150deg, ${gradient[0]}, ${gradient[1]})">
            <img src="${escapeHtml(direct || design)}" alt="" />
          </div>
          <div>
            <h3 class="shelf-detail-title">${escapeHtml(item.title)}</h3>
            <div class="shelf-detail-author">${escapeHtml(item.author || '未知作者')}</div>
          </div>
        </div>
        <div class="shelf-detail-body">
          ${rows
            .map(
              ([k, v]) => `
              <div class="shelf-detail-row">
                <span class="shelf-detail-key">${escapeHtml(k)}</span>
                <span class="shelf-detail-val">${escapeHtml(v)}</span>
              </div>`,
            )
            .join('')}
        </div>
        <div class="shelf-detail-actions">
          <button type="button" class="shelf-btn" data-detail="close">关闭</button>
          <button type="button" class="shelf-btn primary" data-detail="read">继续阅读</button>
        </div>
      </div>`;
    const onKey = (e) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        closeDetail();
      }
    };
    detailCloseHandler = onKey;
    document.addEventListener('keydown', onKey, true);
    backdrop.addEventListener('mousedown', (e) => {
      if (e.target === backdrop) closeDetail();
    });
    backdrop.addEventListener('click', (e) => {
      const btn = e.target.closest('[data-detail]');
      if (!btn) return;
      const act = btn.getAttribute('data-detail');
      if (act === 'close') closeDetail();
      else if (act === 'read') {
        closeDetail();
        goReader(item);
      }
    });
    document.body.appendChild(backdrop);
    detailEl = backdrop;
    const coverImg = backdrop.querySelector('.shelf-detail-cover img');
    if (coverImg) {
      coverImg.addEventListener('error', () => {
        const parent = coverImg.parentNode;
        if (parent) parent.innerHTML = `<div style="width:100%;height:100%;display:grid;place-items:center;color:#fff;font-size:18px;">${escapeHtml(coverInitials(item.title))}</div>`;
      }, { once: true });
      if (coverImg.complete && coverImg.naturalWidth === 0) {
        const parent = coverImg.parentNode;
        if (parent) parent.innerHTML = `<div style="width:100%;height:100%;display:grid;place-items:center;color:#fff;font-size:18px;">${escapeHtml(coverInitials(item.title))}</div>`;
      }
    }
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
    const viewBtn = e.target.closest('[data-view]');
    if (viewBtn) {
      setView(viewBtn.getAttribute('data-view'));
      return;
    }
    if (pressFired) {
      pressFired = false;
      return;
    }
    const book = e.target.closest('.shelf-book');
    if (book && !e.target.closest('.shelf-book-check') && !ui.batchMode) {
      const item = findItem(book.getAttribute('data-id'));
      if (item) goReader(item);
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
      case 'detail': {
        const item = findItem(id);
        if (item) openDetail(item);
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
      case 'exit-batch':
        ui.batchMode = false;
        ui.selected.clear();
        syncToolbarUI();
        renderShelf();
        syncSelectionUI();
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
      ui.order = ui.sort === 'title' || ui.sort === 'added' || ui.sort === 'progress' ? 'asc' : 'desc';
      ui.selected.clear();
      try {
        call('settings.update', { [SORT_KEY]: ui.sort });
      } catch (_e) {
        /* 忽略 */
      }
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

  root.addEventListener('contextmenu', onBookContextMenu);
  root.addEventListener('pointerdown', onBookPointerDown);
  root.addEventListener('pointermove', onBookPointerMove);
  root.addEventListener('pointerup', cancelPress);
  root.addEventListener('pointercancel', cancelPress);
  root.addEventListener('pointerleave', cancelPress);

  // 进入书架时按 settings.shelf_view 恢复视图（旧的 iBooks 值归为网格）
  try {
    const sRes = await call('settings.get');
    if (sRes && sRes.ok && sRes.settings) {
      const saved = sRes.settings[VIEW_KEY];
      if (saved === 'list') ui.view = 'list';
      else ui.view = 'grid';
      if (typeof sRes.settings[SORT_KEY] === 'string' && SORTS.some((s) => s.value === sRes.settings[SORT_KEY])) {
        ui.sort = sRes.settings[SORT_KEY];
        ui.order = ui.sort === 'title' || ui.sort === 'added' || ui.sort === 'progress' ? 'asc' : 'desc';
      }
    }
  } catch (_e) {
    /* 默认网格 + 最近阅读 */
  }

  syncToolbarUI();
  await loadData();

  return function cleanup() {
    alive = false;
    if (searchTimer) clearTimeout(searchTimer);
    if (pressTimer) clearTimeout(pressTimer);
    closeMenu();
    closeDetail();
    root.removeEventListener('contextmenu', onBookContextMenu);
    root.removeEventListener('pointerdown', onBookPointerDown);
    root.removeEventListener('pointermove', onBookPointerMove);
    root.removeEventListener('pointerup', cancelPress);
    root.removeEventListener('pointercancel', cancelPress);
    root.removeEventListener('pointerleave', cancelPress);
    if (root.parentNode) root.parentNode.removeChild(root);
  };
}

export default { render };