// desktop/pages/bookshelf.js
// 书架页：统计 / 分组 / 筛选 / 搜索 / 排序 / 卡片 / 批量操作 / 导入本地文件
import { resolveCoverSrc, coverFileKey } from '../lib/cover.js';

const STATUS_META = {
  want: { label: '想读', cls: 'bs-st-want' },
  reading: { label: '在读', cls: 'bs-st-reading' },
  finished: { label: '读完', cls: 'bs-st-finished' },
  dropped: { label: '搁置', cls: 'bs-st-dropped' },
};

const STATUS_FILTERS = [
  { value: 'all', label: '全部' },
  { value: 'want', label: '想读' },
  { value: 'reading', label: '在读' },
  { value: 'finished', label: '读完' },
  { value: 'dropped', label: '搁置' },
];

const SORTS = [
  { value: 'updated', label: '最近阅读', order: 'desc' },
  { value: 'added', label: '加入时间', order: 'desc' },
  { value: 'title', label: '标题', order: 'asc' },
  { value: 'author', label: '作者', order: 'asc' },
  { value: 'progress', label: '进度', order: 'desc' },
];

const COVER_GRADIENTS = [
  ['#cb7650', '#8f3f23'],
  ['#527f72', '#2a4c43'],
  ['#8b6b9e', '#523a62'],
  ['#bd9245', '#806020'],
  ['#54738f', '#2c455c'],
  ['#b26370', '#753744'],
  ['#6b8657', '#3d522f'],
  ['#a4703f', '#67431f'],
];

const STYLE_ID = 'bs-page-style';

// 封面缓存：file:<key> → data URI（同源内只取一次）
const coverUriCache = new Map();

async function coverDataUri(key, api) {
  const id = String(key || '').trim();
  if (!id) return '';
  if (coverUriCache.has(id)) return coverUriCache.get(id);
  let uri = '';
  try {
    const res = await api('covers.get', { path: `file:${id}` });
    if (res && res.ok && res.base64) uri = `data:${res.mime || 'image/svg+xml'};base64,${res.base64}`;
  } catch (_e) {
    /* 由调用方换设计封面 */
  }
  coverUriCache.set(id, uri);
  return uri;
}

/** 封面 <img> 的 src：https/data 直接用，其余返回 ''（file: 走异步 covers.get）。 */
export function coverImgSrc(cover) {
  return resolveCoverSrc(cover);
}

function esc(value) {
  return String(value == null ? '' : value)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

function clamp(n, min, max) {
  const v = Number(n);
  if (!Number.isFinite(v)) return min;
  return Math.min(max, Math.max(min, v));
}

function parseTags(raw) {
  if (Array.isArray(raw)) {
    return raw.map((x) => String(x).trim()).filter(Boolean);
  }
  if (typeof raw === 'string' && raw.trim()) {
    const t = raw.trim();
    if (t.startsWith('[')) {
      try {
        const arr = JSON.parse(t);
        if (Array.isArray(arr)) {
          return arr.map((x) => String(x).trim()).filter(Boolean);
        }
      } catch (_e) {
        /* fallthrough */
      }
    }
    return t
      .split(/[,，;；]+/)
      .map((s) => s.trim())
      .filter(Boolean);
  }
  return [];
}

function safeCoverUrl(url) {
  const u = String(url == null ? '' : url).trim();
  if (!u) return '';
  if (/^https?:\/\//i.test(u) || /^data:image\//i.test(u) || /^blob:/i.test(u) || /^asset:/i.test(u)) {
    return u;
  }
  return '';
}

function hashString(str) {
  let h = 0;
  const s = String(str || '');
  for (let i = 0; i < s.length; i += 1) {
    h = (h * 31 + s.charCodeAt(i)) >>> 0;
  }
  return h;
}

function coverGradient(item) {
  const idx = hashString(`${item.title}|${item.author}`) % COVER_GRADIENTS.length;
  return COVER_GRADIENTS[idx];
}

function coverInitials(title) {
  const s = String(title || '书').trim();
  if (!s) return '书';
  const chars = Array.from(s.replace(/^[《【\[]+|[》】\]]+$/g, ''));
  return chars.slice(0, 2).join('');
}

function fmtDuration(seconds) {
  const s = Math.max(0, Number(seconds) || 0);
  if (s <= 0) return '0 分钟';
  if (s < 60) return `${Math.round(s)} 秒`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m} 分钟`;
  const h = m / 60;
  return `${h >= 10 ? Math.round(h) : h.toFixed(1).replace(/\.0$/, '')} 小时`;
}

function normalizeItem(raw) {
  const r = raw && typeof raw === 'object' ? raw : {};
  let status = String(r.status || 'want');
  if (!STATUS_META[status]) status = 'want';
  const starredRaw = r.starred;
  const starred =
    starredRaw === true ||
    starredRaw === 1 ||
    starredRaw === '1' ||
    starredRaw === 'true';
  const rawFormat = String(r.format || '').toLowerCase();
  const format = rawFormat === 'source' ? 'online' : rawFormat;
  // 后端 percent / progress 约定为 0..1（fraction），页面统一换算成 0..100
  const progress = clamp((Number(r.progress) || 0) * 100, 0, 100);
  return {
    raw: r,
    id: r.id != null ? r.id : r.book_id != null ? r.book_id : r.book_key,
    book_key: r.book_key || '',
    title: r.title || '未命名',
    author: r.author || '',
    cover: r.cover || '',
    category: r.category || '',
    family: r.family || '',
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
    finished_at: Number(r.finished_at) || 0,
  };
}

function displayProgress(item) {
  let p = item.progress;
  if (item.format === 'online' && p <= 0 && item.total_chapters > 0 && item.current_chapter > 0) {
    p = (item.current_chapter / item.total_chapters) * 100;
  }
  return clamp(p, 0, 100);
}

const PAGE_STYLE = `
.bs-page{display:flex;flex-direction:column;gap:14px;max-width:1140px;margin:0 auto;color:var(--ink,#2e231c);font-family:inherit;}
.bs-head{display:flex;justify-content:space-between;align-items:flex-start;gap:16px;flex-wrap:wrap;}
.bs-h1{margin:0;font-size:25px;letter-spacing:.5px;color:var(--ink,#2e231c);font-family:"Songti SC","Noto Serif SC",Georgia,serif;}
.bs-sub{margin-top:5px;font-size:13px;color:var(--muted,#8a7a6b);}
.bs-head-actions{display:flex;gap:8px;flex-wrap:wrap;align-items:center;}
.bs-stats{display:flex;gap:8px;flex-wrap:wrap;}
.bs-stat{background:var(--panel,#fffdf9);border:1px solid var(--border,#eadfce);border-radius:10px;padding:7px 11px;font-size:12.5px;color:var(--muted,#8a7a6b);display:inline-flex;gap:5px;align-items:baseline;white-space:nowrap;}
.bs-stat b{color:var(--ink,#2e231c);font-size:15px;font-weight:600;}
.bs-stat.bs-stat-accent b{color:var(--accent,#b4552d);}
.bs-toolbar{display:flex;flex-direction:column;gap:10px;padding:12px 14px;border-radius:14px;background:var(--panel,#fffdf9);border:1px solid var(--border,#eadfce);}
.bs-row{display:flex;align-items:center;gap:8px;flex-wrap:wrap;}
.bs-chips{display:flex;gap:6px;flex-wrap:wrap;flex:1;min-width:180px;}
.bs-chip{border:1px solid var(--border,#eadfce);background:transparent;color:var(--ink,#2e231c);border-radius:99px;padding:5px 11px;font-size:12.5px;cursor:pointer;display:inline-flex;gap:5px;align-items:center;font-family:inherit;line-height:1.3;transition:all .12s;}
.bs-chip:hover{border-color:var(--accent,#b4552d);color:var(--accent,#b4552d);}
.bs-chip .count{font-size:11px;color:var(--muted,#8a7a6b);}
.bs-chip.active{background:var(--accent,#b4552d);border-color:var(--accent,#b4552d);color:#fff;}
.bs-chip.active .count{color:rgba(255,255,255,.82);}
.bs-search{position:relative;display:flex;align-items:center;flex:0 1 260px;min-width:190px;margin-left:auto;}
.bs-search-icon{position:absolute;left:9px;font-size:12px;opacity:.55;pointer-events:none;}
.bs-input,.bs-select{font-family:inherit;font-size:13px;color:var(--ink,#2e231c);background-color:#fffdf9;border:1px solid var(--border,#eadfce);border-radius:8px;padding:6px 9px;outline:none;box-sizing:border-box;transition:border-color .12s, box-shadow .12s;width:auto;}
.bs-select{padding-right:26px;}
.bs-input:focus,.bs-select:focus{border-color:var(--accent,#b4552d);box-shadow:0 0 0 2px rgba(180,85,45,.14);}
.bs-search .bs-input{width:100%;padding-left:27px;}
.bs-seg{display:inline-flex;background:#f3ece0;border:1px solid var(--border,#eadfce);border-radius:9px;padding:2px;gap:2px;}
.bs-seg button{border:0;background:transparent;color:var(--muted,#7f6f60);padding:5px 10px;border-radius:7px;font-size:12.5px;cursor:pointer;font-family:inherit;line-height:1.3;white-space:nowrap;}
.bs-seg button:hover{color:var(--accent,#b4552d);}
.bs-seg button.active{background:var(--panel,#fffdf9);color:var(--accent,#b4552d);font-weight:600;box-shadow:0 1px 3px rgba(60,40,20,.12);}
.bs-star-filter{border:1px solid var(--border,#eadfce);background:transparent;color:var(--muted,#7f6f60);border-radius:8px;padding:5px 9px;font-size:12.5px;cursor:pointer;font-family:inherit;line-height:1.3;white-space:nowrap;}
.bs-star-filter.active{background:#fff3d9;border-color:#e0b56a;color:#a46a14;font-weight:600;}
.bs-tools{display:flex;align-items:center;gap:7px;flex-wrap:wrap;margin-left:auto;}
.bs-viewtoggle{display:inline-flex;border:1px solid var(--border,#eadfce);border-radius:8px;overflow:hidden;background:#fffdf9;}
.bs-viewtoggle button{border:0;background:transparent;padding:5px 8px;cursor:pointer;color:var(--muted,#8a7a6b);font-size:13px;line-height:1.2;}
.bs-viewtoggle button.active{background:#f1e6d6;color:var(--accent,#b4552d);}
.bs-batch{display:flex;align-items:center;gap:7px;flex-wrap:wrap;padding-top:9px;border-top:1px dashed var(--border,#eadfce);font-size:12.5px;color:var(--muted,#8a7a6b);}
.bs-check{display:inline-flex;align-items:center;gap:5px;cursor:pointer;user-select:none;}
.bs-check input{accent-color:var(--accent,#b4552d);margin:0;cursor:pointer;}
.bs-batch-count b{color:var(--accent,#b4552d);}
.bs-batch-spacer{flex:1;}
.bs-btn{appearance:none;border:1px solid var(--border,#eadfce);background:var(--panel,#fffdf9);color:var(--ink,#2e231c);border-radius:8px;padding:5px 10px;font-size:12.5px;cursor:pointer;line-height:1.35;transition:all .12s;white-space:nowrap;font-family:inherit;}
.bs-btn:hover:not(:disabled){border-color:var(--accent,#b4552d);color:var(--accent,#b4552d);}
.bs-btn:disabled{opacity:.42;cursor:not-allowed;}
.bs-btn-primary{background:linear-gradient(180deg,#c06033 0%,#ad512a 100%);border-color:#a64d27;color:#fffaf5;box-shadow:0 6px 14px -8px rgba(160,72,32,.65);}
.bs-btn-primary:hover:not(:disabled){background:linear-gradient(180deg,#b8572c 0%,#984622 100%);border-color:#964420;color:#fffaf5;}
.bs-btn-danger{color:var(--danger,#b3402e);border-color:#e7c3b9;background:#fffaf7;}
.bs-btn-danger:hover:not(:disabled){background:#fbeee8;border-color:var(--danger,#b3402e);color:var(--danger,#b3402e);}
.bs-grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(330px,1fr));gap:13px;}
.bs-list{display:flex;flex-direction:column;gap:10px;}
.bs-card{position:relative;display:flex;gap:13px;background:var(--panel,#fffdf9);border:1px solid var(--border,#eadfce);border-radius:14px;padding:13px 13px 11px 14px;transition:box-shadow .15s,border-color .15s;box-shadow:0 1px 2px rgba(60,40,20,.04);min-width:0;}
.bs-card:hover{border-color:#d9bfa2;box-shadow:0 6px 18px rgba(60,40,20,.08);}
.bs-card.selected{border-color:var(--accent,#b4552d);box-shadow:0 0 0 2px rgba(180,85,45,.15);}
.bs-cover{position:relative;width:78px;height:108px;flex:none;border-radius:8px;overflow:hidden;display:flex;align-items:center;justify-content:center;color:#fff;box-shadow:inset 0 0 0 1px rgba(255,255,255,.18),0 4px 10px rgba(40,25,10,.14);}
.bs-cover-fallback{font-family:"Songti SC","Noto Serif SC",Georgia,serif;font-size:24px;font-weight:600;letter-spacing:1px;text-shadow:0 1px 3px rgba(0,0,0,.28);padding:0 6px;text-align:center;line-height:1.2;word-break:break-all;}
.bs-cover-img{position:absolute;inset:0;width:100%;height:100%;object-fit:cover;}
.bs-card-check{position:absolute;top:7px;left:7px;z-index:3;width:22px;height:22px;background:rgba(255,253,249,.94);border-radius:6px;display:flex;align-items:center;justify-content:center;border:1px solid var(--border,#eadfce);cursor:pointer;box-shadow:0 1px 3px rgba(40,25,10,.12);}
.bs-card-check input{margin:0;accent-color:var(--accent,#b4552d);width:15px;height:15px;cursor:pointer;}
.bs-info{flex:1;min-width:0;display:flex;flex-direction:column;gap:3px;}
.bs-title{font-weight:600;font-size:15px;line-height:1.35;color:var(--ink,#2e231c);display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden;word-break:break-word;}
.bs-author{font-size:12.5px;color:var(--muted,#8a7a6b);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;}
.bs-meta{display:flex;flex-wrap:wrap;gap:4px;align-items:center;margin-top:2px;}
.bs-tag{display:inline-flex;align-items:center;gap:3px;font-size:11px;line-height:1.4;padding:1px 6px;border-radius:5px;background:#f4ecdf;color:#7b6956;border:1px solid transparent;max-width:130px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;}
.bs-tag.bs-fmt{background:#f0e5d4;color:#8a5a35;font-weight:600;letter-spacing:.03em;}
.bs-tag.bs-group{background:#eef1ee;color:#4d6b5a;}
.bs-tag.bs-star{background:#fff3d9;color:#a46a14;}
.bs-tag.bs-rating{background:#fbf0e0;color:#a06a1e;}
.bs-st-want{background:#eaf0f6;color:#43627f;}
.bs-st-reading{background:#fbe9de;color:#b4552d;}
.bs-st-finished{background:#e8f2e6;color:#3f7343;}
.bs-st-dropped{background:#eeeae6;color:#7c736b;}
.bs-progress{margin-top:5px;}
.bs-progress-row{display:flex;align-items:center;gap:7px;font-size:11.5px;color:var(--muted,#8a7a6b);}
.bs-progress-track{flex:1;min-width:40px;height:5px;border-radius:99px;background:#eee4d6;overflow:hidden;}
.bs-progress-fill{height:100%;border-radius:99px;background:linear-gradient(90deg,var(--accent,#b4552d),#d7a45c);transition:width .25s;}
.bs-progress-text{white-space:nowrap;font-variant-numeric:tabular-nums;}
.bs-actions{display:flex;gap:6px;flex-wrap:wrap;margin-top:auto;padding-top:8px;}
.bs-tags-line{display:flex;flex-wrap:wrap;gap:4px;margin-top:1px;}
.bs-empty{padding:44px 20px;text-align:center;border-radius:16px;background:var(--panel,#fffdf9);border:1px dashed var(--border,#eadfce);}
.bs-empty-icon{font-size:38px;margin-bottom:8px;line-height:1;}
.bs-empty h3{margin:0 0 6px;font-size:17px;color:var(--ink,#2e231c);}
.bs-empty p{margin:0 0 14px;font-size:13px;color:var(--muted,#8a7a6b);}
.bs-empty-actions{display:flex;justify-content:center;gap:8px;flex-wrap:wrap;}
.bs-skeleton-grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(330px,1fr));gap:13px;}
.bs-skeleton{height:136px;border-radius:14px;background:linear-gradient(90deg,#f2eadf 25%,#faf5ec 37%,#f2eadf 63%);background-size:400% 100%;animation:bs-shimmer 1.4s ease infinite;}
@keyframes bs-shimmer{0%{background-position:100% 0}100%{background-position:0 0}}
.bs-inline-error{display:flex;align-items:center;justify-content:space-between;gap:10px;padding:9px 12px;border-radius:10px;background:#fdf0eb;border:1px solid #f0c9bb;color:#a63f2a;font-size:13px;}
.bs-modal-backdrop{position:fixed;inset:0;z-index:2000;background:rgba(35,24,16,.48);display:flex;align-items:center;justify-content:center;padding:24px;backdrop-filter:blur(2px);}
.bs-modal{width:100%;max-width:460px;max-height:88vh;display:flex;flex-direction:column;background:var(--panel,#fffdf9);border:1px solid var(--border,#eadfce);border-radius:16px;box-shadow:0 24px 60px rgba(30,20,10,.28);overflow:hidden;color:var(--ink,#2e231c);}
.bs-modal-head{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:14px 18px;border-bottom:1px solid var(--border,#eadfce);}
.bs-modal-head h3{margin:0;font-size:16px;font-family:"Songti SC","Noto Serif SC",Georgia,serif;color:var(--ink,#2e231c);}
.bs-modal-close{border:0;background:transparent;font-size:20px;line-height:1;color:var(--muted,#8a7a6b);cursor:pointer;padding:2px 6px;border-radius:6px;}
.bs-modal-close:hover{background:#f1e8db;color:var(--ink,#2e231c);}
.bs-modal-body{padding:16px 18px;overflow:auto;display:flex;flex-direction:column;gap:12px;}
.bs-modal-foot{display:flex;justify-content:flex-end;gap:8px;padding:12px 18px;border-top:1px solid var(--border,#eadfce);background:#fbf5ec;}
.bs-field{display:flex;flex-direction:column;gap:5px;}
.bs-field label{font-size:12.5px;color:var(--muted,#7f6f60);font-weight:600;}
.bs-field .bs-input,.bs-field .bs-select,.bs-field textarea{width:100%;}
.bs-field textarea{font-family:inherit;font-size:13px;color:var(--ink,#2e231c);background:#fffdf9;border:1px solid var(--border,#eadfce);border-radius:8px;padding:7px 9px;outline:none;resize:vertical;box-sizing:border-box;line-height:1.5;}
.bs-field textarea:focus{border-color:var(--accent,#b4552d);box-shadow:0 0 0 2px rgba(180,85,45,.14);}
.bs-field-hint{font-size:11.5px;color:var(--muted,#8a7a6b);line-height:1.5;}
.bs-field-row{display:flex;gap:10px;flex-wrap:wrap;}
.bs-field-row > .bs-field{flex:1;min-width:140px;}
.bs-stars{display:flex;align-items:center;gap:3px;flex-wrap:wrap;}
.bs-star-btn{border:0;background:transparent;font-size:23px;line-height:1;cursor:pointer;color:#d9c9b5;padding:0 1px;transition:transform .1s,color .1s;}
.bs-star-btn:hover{transform:scale(1.12);}
.bs-star-btn.on{color:#d99a2b;}
.bs-star-clear{border:0;background:transparent;color:var(--muted,#8a7a6b);font-size:12px;cursor:pointer;margin-left:6px;text-decoration:underline;font-family:inherit;}
.bs-form-error{font-size:12.5px;color:#b3402e;background:#fdf0eb;border:1px solid #f0c9bb;border-radius:8px;padding:7px 10px;display:none;}
.bs-form-error.show{display:block;}
.bs-modal .bs-btn{padding:7px 13px;font-size:13px;}
`;

function ensureStyles() {
  if (document.getElementById(STYLE_ID)) return;
  const style = document.createElement('style');
  style.id = STYLE_ID;
  style.textContent = PAGE_STYLE;
  document.head.appendChild(style);
}

export async function render(container, ctx = {}) {
  ensureStyles();

  const api = async (method, params = {}) => {
    try {
      if (typeof ctx.call === 'function') return await ctx.call(method, params);
      return { ok: false, error: '后端接口不可用' };
    } catch (err) {
      return { ok: false, error: (err && err.message) || '调用失败' };
    }
  };
  const toast = (msg, type = 'info') => {
    try {
      if (typeof ctx.toast === 'function') ctx.toast(msg, type);
    } catch (_e) {
      /* ignore */
    }
  };
  const go = (hash) => {
    try {
      if (typeof ctx.navigate === 'function') ctx.navigate(hash);
      else window.location.hash = hash;
    } catch (_e) {
      window.location.hash = hash;
    }
  };
  const confirm = async (message) => {
    if (typeof ctx.confirmDialog === 'function') {
      try {
        return !!(await ctx.confirmDialog(message));
      } catch (_e) {
        return false;
      }
    }
    return window.confirm(message);
  };

  const ui = {
    group: '',
    status: 'all',
    starredOnly: false,
    q: '',
    sort: 'updated',
    order: 'desc',
    view: 'grid',
    allItems: [],
    items: [],
    groups: [],
    stats: null,
    selected: new Set(),
    loadedOnce: false,
    loading: false,
    error: '',
  };

  try {
    const savedView = window.localStorage.getItem('db.bookshelf.view');
    if (savedView === 'list' || savedView === 'grid') ui.view = savedView;
  } catch (_e) {
    /* ignore */
  }

  const root = document.createElement('div');
  root.className = 'bs-page';
  root.innerHTML = `
    <div class="bs-head">
      <div>
        <h1 class="bs-h1">我的书架</h1>
        <div class="bs-sub" data-role="subtitle">本地文件与在线书籍，都在这里。</div>
      </div>
      <div class="bs-head-actions">
        <button type="button" class="btn bs-btn" data-action="import-local">＋ 导入本地文件</button>
        <button type="button" class="btn bs-btn" data-action="refresh">刷新</button>
      </div>
    </div>
    <div class="bs-stats" data-role="stats"></div>
    <div class="card bs-toolbar">
      <div class="bs-row">
        <div class="bs-chips" data-role="group-chips"></div>
        <label class="bs-search">
          <span class="bs-search-icon">🔍</span>
          <input class="input bs-input" type="search" data-role="search" placeholder="搜索书名、作者…" autocomplete="off" />
        </label>
      </div>
      <div class="bs-row">
        <div class="bs-seg" data-role="status-filter" role="group" aria-label="阅读状态">
          ${STATUS_FILTERS.map(
            (s) =>
              `<button type="button" data-status="${s.value}" class="${s.value === 'all' ? 'active' : ''}">${s.label}</button>`
          ).join('')}
        </div>
        <button type="button" class="bs-star-filter" data-action="toggle-star" title="只看星标书籍">★ 仅星标</button>
        <div class="bs-tools">
          <label class="bs-check" style="font-size:12.5px;color:var(--muted,#8a7a6b)">排序
            <select class="select bs-select" data-role="sort" aria-label="排序方式">
              ${SORTS.map((s) => `<option value="${s.value}">${s.label}</option>`).join('')}
            </select>
          </label>
          <div class="bs-viewtoggle" role="group" aria-label="视图切换">
            <button type="button" data-view="grid" title="网格视图">▦</button>
            <button type="button" data-view="list" title="列表视图">☰</button>
          </div>
        </div>
      </div>
      <div class="bs-batch" data-role="batch-bar">
        <label class="bs-check"><input type="checkbox" data-role="select-all" /> 全选</label>
        <button type="button" class="bs-btn" data-action="invert-select">反选</button>
        <span class="bs-batch-count">已选 <b data-role="selected-count">0</b> 本</span>
        <span class="bs-batch-spacer"></span>
        <button type="button" class="bs-btn" data-action="batch-group">改分组</button>
        <button type="button" class="bs-btn" data-action="batch-status">改状态</button>
        <button type="button" class="btn btn-danger bs-btn bs-btn-danger" data-action="batch-delete">批量删除</button>
      </div>
    </div>
    <div data-role="list"></div>
  `;
  container.innerHTML = '';
  container.appendChild(root);

  const els = {
    subtitle: root.querySelector('[data-role="subtitle"]'),
    stats: root.querySelector('[data-role="stats"]'),
    groupChips: root.querySelector('[data-role="group-chips"]'),
    search: root.querySelector('[data-role="search"]'),
    statusFilter: root.querySelector('[data-role="status-filter"]'),
    starBtn: root.querySelector('[data-action="toggle-star"]'),
    sort: root.querySelector('[data-role="sort"]'),
    viewGrid: root.querySelector('[data-view="grid"]'),
    viewList: root.querySelector('[data-view="list"]'),
    selectAll: root.querySelector('[data-role="select-all"]'),
    selectedCount: root.querySelector('[data-role="selected-count"]'),
    batchBar: root.querySelector('[data-role="batch-bar"]'),
    list: root.querySelector('[data-role="list"]'),
    importBtn: root.querySelector('[data-action="import-local"]'),
    refreshBtn: root.querySelector('[data-action="refresh"]'),
  };

  let listSeq = 0;
  let metaSeq = 0;
  let searchTimer = null;
  let destroyed = false;
  let activeModal = null;

  /* ----------------------------- 弹窗 ----------------------------- */

  function closeModal() {
    if (!activeModal) return;
    const m = activeModal;
    activeModal = null;
    document.removeEventListener('keydown', m.onKey, true);
    if (m.el && m.el.parentNode) m.el.parentNode.removeChild(m.el);
    if (typeof m.onClose === 'function') {
      try {
        m.onClose();
      } catch (_e) {
        /* ignore */
      }
    }
  }

  function openModal({ title, bodyHtml, footerHtml, maxWidth = 460, onMount, onClose }) {
    closeModal();
    const backdrop = document.createElement('div');
    backdrop.className = 'bs-modal-backdrop';
    backdrop.setAttribute('data-db-modal', '1');
    backdrop.innerHTML = `
      <div class="bs-modal" role="dialog" aria-modal="true" aria-label="${esc(title)}" style="max-width:${maxWidth}px">
        <div class="bs-modal-head">
          <h3>${esc(title)}</h3>
          <button type="button" class="bs-modal-close" data-modal-close aria-label="关闭">×</button>
        </div>
        <div class="bs-modal-body">${bodyHtml}</div>
        ${footerHtml ? `<div class="bs-modal-foot">${footerHtml}</div>` : ''}
      </div>
    `;
    const onKey = (e) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        closeModal();
      }
    };
    document.addEventListener('keydown', onKey, true);
    backdrop.addEventListener('mousedown', (e) => {
      if (e.target === backdrop) closeModal();
    });
    backdrop.querySelectorAll('[data-modal-close]').forEach((btn) => {
      btn.addEventListener('click', () => closeModal());
    });
    document.body.appendChild(backdrop);
    activeModal = { el: backdrop, onKey, onClose };
    if (typeof onMount === 'function') onMount(backdrop);
    const firstInput = backdrop.querySelector('input:not([type="checkbox"]):not([type="radio"]), textarea, select');
    if (firstInput) {
      setTimeout(() => {
        try {
          firstInput.focus();
          if (typeof firstInput.select === 'function' && firstInput.tagName === 'INPUT') firstInput.select();
        } catch (_e) {
          /* ignore */
        }
      }, 0);
    }
    return backdrop;
  }

  function showFormError(backdrop, message) {
    const el = backdrop.querySelector('.bs-form-error');
    if (!el) {
      toast(message, 'error');
      return;
    }
    el.textContent = message;
    el.classList.add('show');
  }

  function clearFormError(backdrop) {
    const el = backdrop.querySelector('.bs-form-error');
    if (el) {
      el.textContent = '';
      el.classList.remove('show');
    }
  }

  /* ----------------------------- 数据加载 ----------------------------- */

  function buildListParams() {
    const params = { sort: ui.sort, order: ui.order };
    if (ui.group) params.group = ui.group;
    if (ui.status !== 'all') params.status = ui.status;
    if (ui.starredOnly) params.starred = true;
    const q = ui.q.trim();
    if (q) params.q = q;
    return params;
  }

  function deriveGroups(items) {
    const map = new Map();
    for (const item of items) {
      const g = item.group_name || '默认';
      map.set(g, (map.get(g) || 0) + 1);
    }
    return Array.from(map.entries()).map(([name, count]) => ({ name, count }));
  }

  function computeStatsFallback(items) {
    const s = {
      total: items.length,
      want: 0,
      reading: 0,
      finished: 0,
      dropped: 0,
      total_seconds: 0,
      today_seconds: 0,
    };
    for (const item of items) {
      if (item.status === 'want') s.want += 1;
      else if (item.status === 'reading') s.reading += 1;
      else if (item.status === 'finished') s.finished += 1;
      else if (item.status === 'dropped') s.dropped += 1;
    }
    return s;
  }

  function applyView() {
    const q = ui.q.trim().toLowerCase();
    const list = ui.allItems.filter((item) => {
      if (ui.group && item.group_name !== ui.group) return false;
      if (ui.status !== 'all' && item.status !== ui.status) return false;
      if (ui.starredOnly && !item.starred) return false;
      if (q) {
        const hay = [
          item.title,
          item.author,
          item.category,
          item.family,
          item.group_name,
          item.tags.join(' '),
        ]
          .join(' ')
          .toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });

    const dir = ui.order === 'asc' ? 1 : -1;
    const sorter = (a, b) => {
      switch (ui.sort) {
        case 'title':
          return String(a.title).localeCompare(String(b.title), 'zh-Hans-CN') * dir;
        case 'author':
          return String(a.author || '').localeCompare(String(b.author || ''), 'zh-Hans-CN') * dir;
        case 'added':
          return ((a.added_at || 0) - (b.added_at || 0)) * dir;
        case 'progress':
          return (displayProgress(a) - displayProgress(b)) * dir;
        case 'updated':
        default:
          return ((a.updated_at || 0) - (b.updated_at || 0)) * dir;
      }
    };
    list.sort(sorter);
    ui.items = list;

    // 选中项只保留当前可见的
    const visibleIds = new Set(list.map((i) => String(i.id)));
    for (const id of Array.from(ui.selected)) {
      if (!visibleIds.has(id)) ui.selected.delete(id);
    }
    renderList();
    syncSelectionUI();
  }

  async function loadListOnly() {
    const seq = ++listSeq;
    const res = await api('bookshelf.list', buildListParams());
    if (destroyed || seq !== listSeq) return;
    if (!res || !res.ok) {
      ui.error = (res && res.error) || '加载书架失败';
      if (!ui.allItems.length) renderList();
      else toast(ui.error, 'error');
      return;
    }
    ui.error = '';
    const items = Array.isArray(res.items) ? res.items : [];
    ui.allItems = items.map(normalizeItem);
    ui.loadedOnce = true;
    // 列表加载后若还没有分组，补充一份
    if (!ui.groups.length) ui.groups = deriveGroups(ui.allItems);
    applyView();
  }

  async function loadData() {
    if (ui.loading) return;
    ui.loading = true;
    ui.error = '';
    syncLoadingUI();
    const seq = ++metaSeq;
    const params = buildListParams();
    const [statsRes, groupsRes, listRes] = await Promise.all([
      api('bookshelf.stats', {}),
      api('bookshelf.groups', {}),
      api('bookshelf.list', params),
    ]);
    if (destroyed || seq !== metaSeq) return;
    ui.loading = false;
    syncLoadingUI();

    if (listRes && listRes.ok) {
      ui.allItems = (Array.isArray(listRes.items) ? listRes.items : []).map(normalizeItem);
      ui.loadedOnce = true;
      ui.error = '';
    } else {
      ui.error = (listRes && listRes.error) || '加载书架失败';
      if (!ui.allItems.length) {
        ui.loadedOnce = true;
        renderStats();
        renderGroupChips();
        renderList();
        return;
      }
    }

    // 分组
    if (groupsRes && groupsRes.ok && Array.isArray(groupsRes.items)) {
      const seen = new Set();
      const groups = [];
      for (const g of groupsRes.items) {
        if (!g) continue;
        const name = String(g.name != null ? g.name : g.group_name || '').trim();
        if (!name || name === '全部' || seen.has(name)) continue;
        seen.add(name);
        groups.push({ name, count: Number(g.count) || 0 });
      }
      for (const g of deriveGroups(ui.allItems)) {
        if (!seen.has(g.name)) {
          seen.add(g.name);
          groups.push(g);
        }
      }
      ui.groups = groups;
    } else if (!ui.groups.length) {
      ui.groups = deriveGroups(ui.allItems);
    }
    if (ui.group && !ui.groups.some((g) => g.name === ui.group)) {
      ui.group = '';
    }

    // 统计
    if (statsRes && statsRes.ok) {
      ui.stats = {
        total: Number(statsRes.total) || 0,
        want: Number(statsRes.want) || 0,
        reading: Number(statsRes.reading) || 0,
        finished: Number(statsRes.finished) || 0,
        dropped: Number(statsRes.dropped) || 0,
        total_seconds: Number(statsRes.total_seconds) || 0,
        today_seconds: Number(statsRes.today_seconds) || 0,
      };
    } else if (!ui.stats) {
      ui.stats = computeStatsFallback(ui.allItems);
    }

    renderStats();
    renderGroupChips();
    applyView();
    syncToolbarUI();
  }

  /* ----------------------------- 渲染 ----------------------------- */

  function syncLoadingUI() {
    if (els.refreshBtn) {
      els.refreshBtn.disabled = ui.loading;
      els.refreshBtn.textContent = ui.loading ? '刷新中…' : '刷新';
    }
    if (els.importBtn) els.importBtn.disabled = ui.loading && !ui.loadedOnce;
    root.style.opacity = '';
  }

  function renderStats() {
    const s = ui.stats;
    if (!s) {
      els.stats.innerHTML = '';
      els.stats.style.display = 'none';
      els.subtitle.textContent = '本地文件与在线书籍，都在这里。';
      return;
    }
    els.stats.style.display = '';
    els.subtitle.textContent =
      s.total > 0
        ? `共 ${s.total} 本 · 今日已读 ${fmtDuration(s.today_seconds)} · 累计 ${fmtDuration(s.total_seconds)}`
        : '导入本地文件或从书源添加，开始你的阅读。';
    const stat = (label, value, accent) =>
      `<span class="bs-stat${accent ? ' bs-stat-accent' : ''}">${esc(label)} <b>${esc(value)}</b></span>`;
    els.stats.innerHTML = [
      stat('全部', s.total + ' 本', true),
      stat('想读', s.want),
      stat('在读', s.reading),
      stat('读完', s.finished),
      stat('搁置', s.dropped),
      stat('今日阅读', fmtDuration(s.today_seconds)),
    ].join('');
  }

  function renderGroupChips() {
    const total = ui.stats && Number.isFinite(Number(ui.stats.total)) ? Number(ui.stats.total) : ui.allItems.length;
    const chips = [
      `<button type="button" class="bs-chip${ui.group === '' ? ' active' : ''}" data-group="">全部 <span class="count">${total}</span></button>`,
    ];
    for (const g of ui.groups) {
      chips.push(
        `<button type="button" class="bs-chip${ui.group === g.name ? ' active' : ''}" data-group="${esc(g.name)}">${esc(g.name)} <span class="count">${Number(g.count) || 0}</span></button>`
      );
    }
    els.groupChips.innerHTML = chips.join('');
  }

  function syncToolbarUI() {
    els.statusFilter.querySelectorAll('[data-status]').forEach((btn) => {
      btn.classList.toggle('active', btn.dataset.status === ui.status);
    });
    els.starBtn.classList.toggle('active', ui.starredOnly);
    els.starBtn.textContent = ui.starredOnly ? '★ 仅星标（已开）' : '★ 仅星标';
    els.sort.value = ui.sort;
    els.viewGrid.classList.toggle('active', ui.view === 'grid');
    els.viewList.classList.toggle('active', ui.view === 'list');
    els.search.value = ui.q;
    renderGroupChips();
  }

  function selectedItems() {
    return ui.items.filter((item) => ui.selected.has(String(item.id)));
  }

  function syncSelectionUI() {
    const visible = ui.items;
    const selected = selectedItems();
    const count = selected.length;
    els.selectedCount.textContent = String(count);
    els.selectAll.disabled = visible.length === 0;
    els.selectAll.checked = visible.length > 0 && count === visible.length;
    els.selectAll.indeterminate = count > 0 && count < visible.length;
    els.batchBar.querySelectorAll('[data-action="batch-group"],[data-action="batch-status"],[data-action="batch-delete"]').forEach((btn) => {
      btn.disabled = count === 0;
    });
    root.querySelectorAll('.bs-card').forEach((card) => {
      const on = ui.selected.has(String(card.dataset.id));
      card.classList.toggle('selected', on);
      const cb = card.querySelector('.bs-item-check');
      if (cb) cb.checked = on;
    });
  }

  function cardHtml(item) {
    const id = esc(item.id);
    const dim = ui.selected.has(String(item.id));
    const gradient = coverGradient(item);
    const coverSrc = safeCoverUrl(item.cover);
    const fileKey = coverFileKey(item.cover);
    const st = STATUS_META[item.status] || STATUS_META.want;
    const pct = displayProgress(item);
    const fmtLabel =
      item.format === 'online'
        ? '在线'
        : item.format
          ? item.format.toUpperCase()
          : '本地';
    const chapterText =
      item.format === 'online' && item.total_chapters > 0
        ? `第 ${Math.min(item.total_chapters, item.current_chapter + 1)} / ${item.total_chapters} 章`
        : item.format === 'online' && item.current_chapter > 0
          ? `第 ${item.current_chapter + 1} 章`
          : '';
    const progressText = chapterText ? `${chapterText} · ${Math.round(pct)}%` : `${Math.round(pct)}%`;
    const tags = item.tags
      .slice(0, 2)
      .map((t) => `<span class="bs-tag">#${esc(t)}</span>`)
      .join('');
    const ratingHtml =
      item.rating > 0
        ? `<span class="bs-tag bs-rating" title="评分">${'★'.repeat(Math.round(item.rating))}${'☆'.repeat(
            Math.max(0, 5 - Math.round(item.rating))
          )} ${item.rating}</span>`
        : '';
    return `
      <article class="bs-card${dim ? ' selected' : ''}" data-id="${id}">
        <label class="bs-card-check" title="选择">
          <input type="checkbox" class="bs-item-check" data-role="select-item" data-id="${id}" ${dim ? 'checked' : ''} aria-label="选择《${esc(item.title)}》" />
        </label>
        <div class="bs-cover" style="background:linear-gradient(145deg, ${gradient[0]}, ${gradient[1]})">
          <span class="bs-cover-fallback" ${coverSrc ? '' : 'hidden'}>${esc(coverInitials(item.title))}</span>
          ${coverSrc || fileKey ? `<img class="bs-cover-img" ${coverSrc ? `src="${esc(coverSrc)}"` : ''} alt="" loading="lazy" ${fileKey ? `data-file-key="${esc(fileKey)}"` : ''} />` : ''}
        </div>
        <div class="bs-info">
          <div class="bs-title" title="${esc(item.title)}">${esc(item.title)}</div>
          <div class="bs-author">${esc(item.author || '未知作者')}</div>
          <div class="bs-meta">
            <span class="bs-tag bs-fmt">${esc(fmtLabel)}</span>
            <span class="bs-tag bs-group">${esc(item.group_name || '默认')}</span>
            <span class="bs-tag ${st.cls}">${st.label}</span>
            ${item.starred ? '<span class="bs-tag bs-star">★ 星标</span>' : ''}
            ${ratingHtml}
          </div>
          ${tags ? `<div class="bs-tags-line">${tags}</div>` : ''}
          <div class="bs-progress">
            <div class="bs-progress-row">
              <div class="bs-progress-track"><div class="bs-progress-fill" style="width:${pct}%"></div></div>
              <span class="bs-progress-text">${esc(progressText)}</span>
            </div>
          </div>
          <div class="bs-actions">
            <button type="button" class="btn btn-primary bs-btn bs-btn-primary" data-action="read" data-id="${id}">继续阅读</button>
            <button type="button" class="btn bs-btn" data-action="edit" data-id="${id}">编辑</button>
            <button type="button" class="btn btn-danger bs-btn bs-btn-danger" data-action="delete" data-id="${id}">删除</button>
          </div>
        </div>
      </article>
    `;
  }

  function bindCoverFallbacks() {
    root.querySelectorAll('.bs-cover-img').forEach((img) => {
      const fallback = img.closest('.bs-cover')?.querySelector('.bs-cover-fallback');
      const swap = () => {
        const title = img.closest('.bs-card')?.querySelector('.bs-title')?.textContent || '书';
        if (img.parentNode) img.parentNode.removeChild(img);
        if (fallback) {
          fallback.hidden = false;
          fallback.textContent = coverInitials(title);
        }
      };
      img.addEventListener('error', swap, { once: true });
      if (img.complete && img.naturalWidth === 0) swap();
    });
  }

  function renderList() {
    if (!ui.loadedOnce && !ui.error) {
      els.list.innerHTML = `
        <div class="bs-skeleton-grid">
          ${Array.from({ length: 6 })
            .map(() => '<div class="bs-skeleton"></div>')
            .join('')}
        </div>`;
      return;
    }
    if (ui.error && !ui.allItems.length) {
      els.list.innerHTML = `
        <div class="bs-empty">
          <div class="bs-empty-icon">⚠️</div>
          <h3>书架加载失败</h3>
          <p>${esc(ui.error)}</p>
          <div class="bs-empty-actions">
            <button type="button" class="btn btn-primary bs-btn bs-btn-primary" data-action="refresh">重试</button>
          </div>
        </div>`;
      return;
    }
    if (!ui.allItems.length) {
      els.list.innerHTML = `
        <div class="bs-empty">
          <div class="bs-empty-icon">📚</div>
          <h3>书架还是空的</h3>
          <p>导入本地的 TXT / EPUB / PDF 文件，或到书源、书库里挑一本加入书架。</p>
          <div class="bs-empty-actions">
            <button type="button" class="btn btn-primary bs-btn bs-btn-primary" data-action="import-local">导入本地文件</button>
            <button type="button" class="btn bs-btn" data-action="go-sources">去书源找书</button>
            <button type="button" class="btn bs-btn" data-action="go-catalog">去书库</button>
          </div>
        </div>`;
      return;
    }
    if (!ui.items.length) {
      els.list.innerHTML = `
        <div class="bs-empty">
          <div class="bs-empty-icon">🔎</div>
          <h3>没有符合条件的书</h3>
          <p>换个关键词，或清除当前的筛选条件再看看。</p>
          <div class="bs-empty-actions">
            <button type="button" class="btn btn-primary bs-btn bs-btn-primary" data-action="clear-filters">清除筛选</button>
          </div>
        </div>`;
      return;
    }
    const cls = ui.view === 'list' ? 'bs-list' : 'bs-grid';
    els.list.innerHTML = `<div class="${cls}">${ui.items.map(cardHtml).join('')}</div>`;
    bindCoverFallbacks();
    // file:<key> 的封面：异步取 base64 再填入（不阻塞首屏）
    for (const item of ui.items) {
      const img = els.list.querySelector(`.bs-card[data-id="${String(item.id).replace(/"/g, '\\"')}"] img[data-file-key]`);
      if (!img) continue;
      const key = img.getAttribute('data-file-key');
      coverDataUri(key, api).then((uri) => {
        if (!uri || !img.isConnected) return;
        img.src = uri;
      });
    }
  }

  /* ----------------------------- 操作 ----------------------------- */

  function findItem(id) {
    return ui.items.find((i) => String(i.id) === String(id)) || ui.allItems.find((i) => String(i.id) === String(id));
  }

  function goReader(item) {
    const isOnline =
      item.format === 'online' || (!item.file_path && item.source_id && item.source_url);
    if (isOnline) {
      if (!item.source_id || !item.source_url) {
        toast('这条在线书籍缺少书源信息，无法打开', 'error');
        return;
      }
      const chapter = Math.max(0, item.current_chapter || 0);
      go(
        `#/reader?source_id=${encodeURIComponent(item.source_id)}&book_url=${encodeURIComponent(
          item.source_url
        )}&chapter=${chapter}`
      );
      return;
    }
    if (!item.file_path) {
      toast('这本书没有关联本地文件路径，可删除后重新导入', 'error');
      return;
    }
    go(`#/reader?book_id=${encodeURIComponent(item.id)}`);
  }

  async function refreshAll() {
    await loadData();
  }

  function openEditModal(item) {
    const tagsText = item.tags.join(', ');
    const bodyHtml = `
      <div class="bs-field">
        <label>书名</label>
        <div style="font-size:14px;font-weight:600;color:var(--ink,#2e231c);word-break:break-word;">《${esc(item.title)}》</div>
      </div>
      <div class="bs-field-row">
        <div class="bs-field">
          <label for="bs-edit-group">分组</label>
          <input id="bs-edit-group" class="input bs-input" type="text" list="bs-edit-groups" value="${esc(
            item.group_name || '默认'
          )}" placeholder="默认" />
          <datalist id="bs-edit-groups">
            ${['默认', ...ui.groups.map((g) => g.name)]
              .filter((v, i, arr) => v && arr.indexOf(v) === i)
              .map((g) => `<option value="${esc(g)}"></option>`)
              .join('')}
          </datalist>
        </div>
        <div class="bs-field">
          <label for="bs-edit-status">阅读状态</label>
          <select id="bs-edit-status" class="select bs-select">
            ${Object.entries(STATUS_META)
              .map(([k, v]) => `<option value="${k}" ${item.status === k ? 'selected' : ''}>${v.label}</option>`)
              .join('')}
          </select>
        </div>
      </div>
      <div class="bs-field">
        <label>评分</label>
        <div class="bs-stars" data-role="stars">
          ${[1, 2, 3, 4, 5]
            .map(
              (n) =>
                `<button type="button" class="bs-star-btn${
                  n <= Math.round(item.rating) ? ' on' : ''
                }" data-star="${n}" aria-label="${n} 星">★</button>`
            )
            .join('')}
          <span class="muted" data-role="rating-text" style="font-size:12px;margin-left:4px;">${
            item.rating > 0 ? item.rating + ' 星' : '未评分'
          }</span>
          <button type="button" class="bs-star-clear" data-role="clear-rating">清除评分</button>
        </div>
      </div>
      <div class="bs-field">
        <label>标签</label>
        <input id="bs-edit-tags" class="input bs-input" type="text" value="${esc(tagsText)}" placeholder="用逗号分隔，例如：科幻, 经典" />
        <div class="bs-field-hint">多个标签用逗号分隔。</div>
      </div>
      <label class="bs-check" style="font-size:13px;color:var(--ink,#2e231c)">
        <input type="checkbox" id="bs-edit-starred" ${item.starred ? 'checked' : ''} /> 标为星标（置顶关注）
      </label>
      <div class="bs-form-error" role="alert"></div>
    `;
    const footerHtml = `
      <button type="button" class="btn bs-btn" data-modal-close>取消</button>
      <button type="button" class="btn btn-primary bs-btn bs-btn-primary" data-role="save-edit">保存</button>
    `;

    let rating = item.rating > 0 ? Number(item.rating) || 0 : 0;
    const backdrop = openModal({
      title: '编辑书籍信息',
      bodyHtml,
      footerHtml,
      maxWidth: 480,
      onMount: (el) => {
        const starsWrap = el.querySelector('[data-role="stars"]');
        const ratingText = el.querySelector('[data-role="rating-text"]');
        const renderStars = () => {
          starsWrap.querySelectorAll('[data-star]').forEach((b) => {
            b.classList.toggle('on', Number(b.dataset.star) <= rating);
          });
          ratingText.textContent = rating > 0 ? `${rating} 星` : '未评分';
        };
        starsWrap.addEventListener('click', (e) => {
          const star = e.target.closest('[data-star]');
          if (star) {
            rating = Number(star.dataset.star) || 0;
            renderStars();
            return;
          }
          if (e.target.closest('[data-role="clear-rating"]')) {
            rating = 0;
            renderStars();
          }
        });
        const saveBtn = el.querySelector('[data-role="save-edit"]');
        saveBtn.addEventListener('click', async () => {
          clearFormError(el);
          const groupName = (el.querySelector('#bs-edit-group').value || '').trim() || '默认';
          const status = el.querySelector('#bs-edit-status').value || 'want';
          const starred = el.querySelector('#bs-edit-starred').checked;
          const tags = Array.from(
            new Set(
              (el.querySelector('#bs-edit-tags').value || '')
                .split(/[,，;；]+/)
                .map((s) => s.trim())
                .filter(Boolean)
            )
          );
          saveBtn.disabled = true;
          const res = await api('bookshelf.update', {
            id: item.id,
            group_name: groupName,
            status,
            starred: starred ? 1 : 0,
            rating,
            tags,
          });
          saveBtn.disabled = false;
          if (!res || !res.ok) {
            showFormError(el, (res && res.error) || '保存失败，请重试');
            return;
          }
          closeModal();
          toast('已保存', 'success');
          await refreshAll();
        });
      },
    });
    // 弹窗内容点击错误提示时清除错误
    backdrop.addEventListener('input', () => clearFormError(backdrop));
  }

  function openImportModal() {
    const bodyHtml = `
      <div class="bs-field">
        <label for="bs-import-path">文件路径（必填）</label>
        <input id="bs-import-path" class="input bs-input" type="text" placeholder="例如 /Users/me/Books/三体.epub" autocomplete="off" />
        <div class="bs-field-hint">填写本机文件的完整绝对路径，支持 TXT、EPUB、PDF。文件会保留在原位置，不会被移动。</div>
      </div>
      <div class="bs-field-row">
        <div class="bs-field">
          <label for="bs-import-title">书名（可选）</label>
          <input id="bs-import-title" class="input bs-input" type="text" placeholder="留空则自动识别" />
        </div>
        <div class="bs-field">
          <label for="bs-import-author">作者（可选）</label>
          <input id="bs-import-author" class="input bs-input" type="text" placeholder="留空则留白" />
        </div>
      </div>
      <div class="bs-form-error" role="alert"></div>
    `;
    const footerHtml = `
      <button type="button" class="btn bs-btn" data-modal-close>取消</button>
      <button type="button" class="btn btn-primary bs-btn bs-btn-primary" data-role="do-import">导入书架</button>
    `;
    const backdrop = openModal({
      title: '导入本地文件',
      bodyHtml,
      footerHtml,
      maxWidth: 480,
      onMount: (el) => {
        const pathInput = el.querySelector('#bs-import-path');
        const titleInput = el.querySelector('#bs-import-title');
        const authorInput = el.querySelector('#bs-import-author');
        const btn = el.querySelector('[data-role="do-import"]');
        const submit = async () => {
          clearFormError(el);
          const path = (pathInput.value || '').trim();
          if (!path) {
            showFormError(el, '请填写文件的完整路径');
            pathInput.focus();
            return;
          }
          const params = { path };
          const title = (titleInput.value || '').trim();
          const author = (authorInput.value || '').trim();
          if (title) params.title = title;
          if (author) params.author = author;
          btn.disabled = true;
          btn.textContent = '导入中…';
          const res = await api('bookshelf.import_local', params);
          btn.disabled = false;
          btn.textContent = '导入书架';
          if (!res || !res.ok) {
            showFormError(el, (res && res.error) || '导入失败，请检查路径与文件格式');
            return;
          }
          const item = res.item || {};
          closeModal();
          toast(`已导入《${item.title || title || path.split('/').pop() || '本地文件'}》`, 'success');
          await refreshAll();
        };
        btn.addEventListener('click', submit);
        el.addEventListener('keydown', (e) => {
          if (e.key === 'Enter' && e.target && e.target.tagName === 'INPUT') {
            e.preventDefault();
            submit();
          }
        });
      },
    });
    backdrop.addEventListener('input', () => clearFormError(backdrop));
  }

  function openBatchGroupModal() {
    const selected = selectedItems();
    if (!selected.length) return;
    const defaultGroup = ui.groups.length ? ui.groups[0].name : '默认';
    const bodyHtml = `
      <div class="bs-field">
        <label for="bs-batch-group">移动到分组</label>
        <input id="bs-batch-group" class="input bs-input" type="text" list="bs-batch-groups" value="${esc(
          defaultGroup
        )}" placeholder="例如：想读、年度计划" />
        <datalist id="bs-batch-groups">
          ${['默认', ...ui.groups.map((g) => g.name)]
            .filter((v, i, arr) => v && arr.indexOf(v) === i)
            .map((g) => `<option value="${esc(g)}"></option>`)
            .join('')}
        </datalist>
        <div class="bs-field-hint">将选中的 ${selected.length} 本书移到这个分组。</div>
      </div>
      <div class="bs-form-error" role="alert"></div>
    `;
    const footerHtml = `
      <button type="button" class="btn bs-btn" data-modal-close>取消</button>
      <button type="button" class="btn btn-primary bs-btn bs-btn-primary" data-role="save-batch-group">确定</button>
    `;
    const backdrop = openModal({
      title: '批量修改分组',
      bodyHtml,
      footerHtml,
      maxWidth: 420,
      onMount: (el) => {
        const btn = el.querySelector('[data-role="save-batch-group"]');
        const submit = async () => {
          clearFormError(el);
          const groupName = (el.querySelector('#bs-batch-group').value || '').trim();
          if (!groupName) {
            showFormError(el, '请填写分组名称');
            return;
          }
          btn.disabled = true;
          const res = await api('bookshelf.batch', {
            ids: selected.map((i) => i.id),
            action: 'update',
            patch: { group_name: groupName },
          });
          btn.disabled = false;
          if (!res || !res.ok) {
            showFormError(el, (res && res.error) || '批量修改失败');
            return;
          }
          closeModal();
          ui.selected.clear();
          toast(`已把 ${res.affected != null ? res.affected : selected.length} 本书移到「${groupName}」`, 'success');
          await refreshAll();
        };
        btn.addEventListener('click', submit);
        el.addEventListener('keydown', (e) => {
          if (e.key === 'Enter' && e.target && e.target.tagName === 'INPUT') {
            e.preventDefault();
            submit();
          }
        });
      },
    });
    backdrop.addEventListener('input', () => clearFormError(backdrop));
  }

  function openBatchStatusModal() {
    const selected = selectedItems();
    if (!selected.length) return;
    const bodyHtml = `
      <div class="bs-field">
        <label for="bs-batch-status">设置阅读状态</label>
        <select id="bs-batch-status" class="select bs-select">
          ${Object.entries(STATUS_META)
            .map(([k, v]) => `<option value="${k}" ${k === 'reading' ? 'selected' : ''}>${v.label}</option>`)
            .join('')}
        </select>
        <div class="bs-field-hint">将选中的 ${selected.length} 本书统一标记为所选状态。</div>
      </div>
      <div class="bs-form-error" role="alert"></div>
    `;
    const footerHtml = `
      <button type="button" class="btn bs-btn" data-modal-close>取消</button>
      <button type="button" class="btn btn-primary bs-btn bs-btn-primary" data-role="save-batch-status">确定</button>
    `;
    const backdrop = openModal({
      title: '批量修改状态',
      bodyHtml,
      footerHtml,
      maxWidth: 400,
      onMount: (el) => {
        const btn = el.querySelector('[data-role="save-batch-status"]');
        btn.addEventListener('click', async () => {
          clearFormError(el);
          const status = el.querySelector('#bs-batch-status').value || 'want';
          btn.disabled = true;
          const res = await api('bookshelf.batch', {
            ids: selected.map((i) => i.id),
            action: 'update',
            patch: { status },
          });
          btn.disabled = false;
          if (!res || !res.ok) {
            showFormError(el, (res && res.error) || '批量修改失败');
            return;
          }
          closeModal();
          ui.selected.clear();
          toast(
            `已将 ${res.affected != null ? res.affected : selected.length} 本书标记为「${
              (STATUS_META[status] || STATUS_META.want).label
            }」`,
            'success'
          );
          await refreshAll();
        });
      },
    });
    backdrop.addEventListener('change', () => clearFormError(backdrop));
  }

  async function handleDelete(item) {
    const ok = await confirm(`确定将《${item.title}》移出书架吗？此操作不可恢复。`);
    if (!ok || destroyed) return;
    const res = await api('bookshelf.remove', { id: item.id });
    if (!res || !res.ok) {
      toast((res && res.error) || '删除失败', 'error');
      return;
    }
    ui.selected.delete(String(item.id));
    toast(`已移出《${item.title}》`, 'success');
    await refreshAll();
  }

  async function handleBatchDelete() {
    const selected = selectedItems();
    if (!selected.length) return;
    const ok = await confirm(`确定删除选中的 ${selected.length} 本书吗？此操作不可恢复。`);
    if (!ok || destroyed) return;
    const res = await api('bookshelf.batch', {
      ids: selected.map((i) => i.id),
      action: 'delete',
    });
    if (!res || !res.ok) {
      toast((res && res.error) || '批量删除失败', 'error');
      return;
    }
    ui.selected.clear();
    toast(`已删除 ${res.affected != null ? res.affected : selected.length} 本书`, 'success');
    await refreshAll();
  }

  function clearFilters() {
    ui.group = '';
    ui.status = 'all';
    ui.starredOnly = false;
    ui.q = '';
    ui.selected.clear();
    syncToolbarUI();
    loadData();
  }

  /* ----------------------------- 事件 ----------------------------- */

  function onClick(e) {
    const groupChip = e.target.closest('[data-group]');
    if (groupChip) {
      const g = groupChip.getAttribute('data-group') || '';
      if (ui.group === g) return;
      ui.group = g;
      ui.selected.clear();
      renderGroupChips();
      applyView();
      loadListOnly();
      return;
    }
    const statusBtn = e.target.closest('[data-status]');
    if (statusBtn) {
      const st = statusBtn.getAttribute('data-status') || 'all';
      if (ui.status === st) return;
      ui.status = st;
      ui.selected.clear();
      syncToolbarUI();
      applyView();
      loadListOnly();
      return;
    }
    const viewBtn = e.target.closest('[data-view]');
    if (viewBtn) {
      const v = viewBtn.getAttribute('data-view');
      if (v && v !== ui.view) {
        ui.view = v;
        try {
          window.localStorage.setItem('db.bookshelf.view', v);
        } catch (_e) {
          /* ignore */
        }
        syncToolbarUI();
        renderList();
      }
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
      case 'edit': {
        const item = findItem(id);
        if (item) openEditModal(item);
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
        go('#/sources');
        break;
      case 'go-catalog':
        go('#/catalog');
        break;
      case 'toggle-star': {
        ui.starredOnly = !ui.starredOnly;
        ui.selected.clear();
        syncToolbarUI();
        applyView();
        loadListOnly();
        break;
      }
      case 'clear-filters':
        clearFilters();
        break;
      case 'invert-select': {
        for (const item of ui.items) {
          const key = String(item.id);
          if (ui.selected.has(key)) ui.selected.delete(key);
          else ui.selected.add(key);
        }
        syncSelectionUI();
        break;
      }
      case 'batch-group':
        openBatchGroupModal();
        break;
      case 'batch-status':
        openBatchStatusModal();
        break;
      case 'batch-delete':
        handleBatchDelete();
        break;
      default:
        break;
    }
  }

  function onChange(e) {
    const t = e.target;
    if (!t) return;
    if (t.matches('[data-role="select-all"]')) {
      if (t.checked) {
        for (const item of ui.items) ui.selected.add(String(item.id));
      } else {
        for (const item of ui.items) ui.selected.delete(String(item.id));
      }
      syncSelectionUI();
      return;
    }
    if (t.matches('[data-role="select-item"]')) {
      const id = t.getAttribute('data-id');
      if (t.checked) ui.selected.add(String(id));
      else ui.selected.delete(String(id));
      syncSelectionUI();
      return;
    }
    if (t.matches('[data-role="sort"]')) {
      const sort = SORTS.find((s) => s.value === t.value) || SORTS[0];
      ui.sort = sort.value;
      ui.order = sort.order;
      ui.selected.clear();
      applyView();
      loadListOnly();
    }
  }

  function onInput(e) {
    const t = e.target;
    if (t && t.matches('[data-role="search"]')) {
      ui.q = t.value || '';
      ui.selected.clear();
      applyView();
      if (searchTimer) clearTimeout(searchTimer);
      searchTimer = setTimeout(() => {
        searchTimer = null;
        loadListOnly();
      }, 300);
    }
  }

  function onKeydown(e) {
    const t = e.target;
    if (t && t.matches('[data-role="search"]')) {
      if (e.key === 'Enter') {
        e.preventDefault();
        if (searchTimer) {
          clearTimeout(searchTimer);
          searchTimer = null;
        }
        ui.q = t.value || '';
        ui.selected.clear();
        loadListOnly();
      } else if (e.key === 'Escape' && t.value) {
        e.preventDefault();
        t.value = '';
        ui.q = '';
        ui.selected.clear();
        applyView();
        loadListOnly();
      }
    }
  }

  root.addEventListener('click', onClick);
  root.addEventListener('change', onChange);
  root.addEventListener('input', onInput);
  root.addEventListener('keydown', onKeydown);

  // 初始渲染（加载前）
  renderStats();
  renderGroupChips();
  syncToolbarUI();
  renderList();

  await loadData();

  return function cleanup() {
    destroyed = true;
    if (searchTimer) clearTimeout(searchTimer);
    if (activeModal) closeModal();
    root.removeEventListener('click', onClick);
    root.removeEventListener('change', onChange);
    root.removeEventListener('input', onInput);
    root.removeEventListener('keydown', onKeydown);
    ui.selected.clear();
    if (root.parentNode) root.parentNode.removeChild(root);
  };
}
