// desktop/pages/sources.js
// 书源管理：书源列表 / 新增编辑校验 / 导入 / 启停删除 / 在线搜索 / 目录 / 详情 / 加入书架
const STYLE_ID = 'sources-page-style';

const NEW_SOURCE_TEMPLATE = {
  name: '我的书源',
  group: '默认',
  enabled: true,
  base_url: 'https://example.com',
  charset: 'utf-8',
  headers: { 'User-Agent': 'DailyBooks/3.0' },
  search: {
    url: '{{base}}/search?q={{key}}&page={{page}}',
    method: 'GET',
    list: 'css:.book-list li',
    name: 'css:h3 a@text',
    author: 'css:.author@text',
    cover: 'css:img@src',
    intro: 'css:.intro@text',
    kind: 'css:.tag@text',
    last_chapter: 'css:.latest@text',
    book_url: 'css:h3 a@href',
  },
  book: {
    name: 'css:h1@text',
    author: 'css:.author@text',
    cover: 'css:.cover@src',
    intro: 'css:.intro@text',
    kind: 'css:.kind@text',
    last_chapter: 'css:.latest@text',
  },
  toc: {
    url: '{{base}}{{book_url}}',
    list: 'css:#list dd a',
    chapter_name: 'css:@text',
    chapter_url: 'css:@href',
    is_volume: 'css:.volume@text',
  },
  content: {
    url: '{{base}}{{chapter_url}}',
    content: 'css:#content@html',
    next_url: 'css:a.next@href',
    replace_regex: ['广告.*?请收藏', '<br\\s*/?>\\n'],
    purify: true,
  },
};

function makeDraftRule() {
  return {
    ...NEW_SOURCE_TEMPLATE,
    id: `my-source-${Date.now().toString(36)}`,
    name: '我的书源',
    group: '默认',
    enabled: true,
  };
}

const GRADIENTS = [
  ['#cb7650', '#8f3f23'],
  ['#527f72', '#2a4c43'],
  ['#8b6b9e', '#523a62'],
  ['#bd9245', '#806020'],
  ['#54738f', '#2c455c'],
  ['#b26370', '#753744'],
];

function esc(value) {
  return String(value == null ? '' : value)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

function hashNum(str) {
  let h = 0;
  const s = String(str || '');
  for (let i = 0; i < s.length; i += 1) h = (h * 31 + s.charCodeAt(i)) >>> 0;
  return h;
}

function gradientFor(text) {
  return GRADIENTS[hashNum(text) % GRADIENTS.length];
}

function safeCoverUrl(url) {
  const u = String(url == null ? '' : url).trim();
  if (!u) return '';
  if (/^https?:\/\//i.test(u) || /^data:image\//i.test(u) || /^blob:/i.test(u)) return u;
  return '';
}

function onlineBookKey(sourceId, bookUrl) {
  return `source:${String(sourceId || '')}:${String(bookUrl || '')}`;
}

function normalizeUrl(u) {
  let s = String(u || '').trim();
  try {
    s = decodeURIComponent(s);
  } catch (_e) {
    /* ignore */
  }
  return s.replace(/\/+$/, '');
}

function shelfKeyOf(sourceId, sourceUrl) {
  return `${String(sourceId || '')}|${normalizeUrl(sourceUrl)}`;
}

function fmtTime(ts) {
  const n = Number(ts);
  if (!Number.isFinite(n) || n <= 0) return '';
  const d = new Date(n < 1e12 ? n * 1000 : n);
  if (Number.isNaN(d.getTime())) return '';
  const p = (x) => String(x).padStart(2, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

function prettyJson(value) {
  try {
    return JSON.stringify(typeof value === 'string' ? JSON.parse(value) : value, null, 2);
  } catch (_e) {
    return String(value == null ? '' : value);
  }
}

function ruleTextFromResponse(res) {
  const r = res && typeof res === 'object' ? res : {};
  const src = r.source && typeof r.source === 'object' ? r.source : r;
  const candidates = [r.raw, src.raw, src.rule_json, r.rule_json];
  for (const c of candidates) {
    if (typeof c === 'string' && c.trim()) return prettyJson(c);
  }
  const copy = { ...src };
  delete copy.raw;
  delete copy.rule_json;
  delete copy.updated_at;
  delete copy.created_at;
  delete copy.group_name;
  if (!copy.group && src.group_name) copy.group = src.group_name;
  return prettyJson(copy);
}

function normalizeSourceRow(raw) {
  const r = raw && typeof raw === 'object' ? raw : {};
  if (r.id == null) return null;
  const enabledRaw = r.enabled;
  const enabled =
    enabledRaw === true ||
    enabledRaw === 1 ||
    enabledRaw === '1' ||
    enabledRaw === 'true' ||
    (enabledRaw === undefined && r.disabled === false);
  return {
    raw: r,
    id: r.id,
    sid: String(r.id),
    name: r.name || '未命名书源',
    group_name: r.group_name || r.group || '默认',
    enabled,
    updated_at: Number(r.updated_at) || 0,
  };
}

function normalizeSearchItem(raw, fallbackSourceId) {
  const r = raw && typeof raw === 'object' ? raw : {};
  return {
    raw: r,
    title: r.title || r.name || '未命名',
    author: r.author || '',
    cover: r.cover || '',
    intro: r.intro || '',
    kind: r.kind || '',
    last_chapter: r.last_chapter || '',
    book_url: r.book_url || r.url || '',
    source_id: r.source_id != null ? String(r.source_id) : String(fallbackSourceId || ''),
  };
}

const PAGE_STYLE = `
.src-page{display:flex;flex-direction:column;gap:14px;color:var(--ink,#2e231c);font-family:inherit;}
.src-head{display:flex;justify-content:space-between;align-items:flex-start;gap:16px;flex-wrap:wrap;}
.src-h1{margin:0;font-size:25px;letter-spacing:.5px;color:var(--ink,#2e231c);font-family:"Songti SC","Noto Serif SC",Georgia,serif;}
.src-sub{margin-top:5px;font-size:13px;color:var(--muted,#8a7a6b);line-height:1.6;}
.src-head-actions{display:flex;gap:8px;flex-wrap:wrap;align-items:center;}
.src-btn{appearance:none;border:1px solid var(--border,#eadfce);background:var(--panel,#fffdf9);color:var(--ink,#2e231c);border-radius:8px;padding:5px 11px;font-size:12.5px;cursor:pointer;line-height:1.35;transition:all .12s;white-space:nowrap;font-family:inherit;display:inline-flex;align-items:center;gap:4px;justify-content:center;}
.src-btn:hover:not(:disabled){border-color:var(--accent,#b4552d);color:var(--accent,#b4552d);}
.src-btn:disabled{opacity:.45;cursor:not-allowed;}
.src-btn-primary{background:linear-gradient(180deg,#c06033 0%,#ad512a 100%);border-color:#a64d27;color:#fffaf5;box-shadow:0 6px 14px -8px rgba(160,72,32,.65);}
.src-btn-primary:hover:not(:disabled){background:linear-gradient(180deg,#b8572c 0%,#984622 100%);border-color:#964420;color:#fffaf5;}
.src-btn-danger{color:var(--danger,#b3402e);border-color:#e7c3b9;background:#fffaf7;}
.src-btn-danger:hover:not(:disabled){background:#fbeee8;border-color:var(--danger,#b3402e);color:var(--danger,#b3402e);}
.src-btn-sm{padding:4px 9px;font-size:12px;}
.src-card{background:var(--panel,#fffdf9);border:1px solid var(--border,#eadfce);border-radius:14px;padding:14px 16px;box-shadow:0 1px 2px rgba(60,40,20,.04);}
.src-card-head{display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap;margin-bottom:10px;}
.src-card-title{font-size:15px;font-weight:600;color:var(--ink,#2e231c);display:inline-flex;align-items:center;gap:7px;font-family:"Songti SC","Noto Serif SC",Georgia,serif;}
.src-card-title .src-count{font-size:11.5px;font-weight:500;color:var(--muted,#8a7a6b);background:#f3ebdf;border-radius:99px;padding:1px 8px;font-family:inherit;}
.src-card-sub{font-size:12px;color:var(--muted,#8a7a6b);font-weight:400;font-family:inherit;}
.src-search-form{display:flex;align-items:center;gap:8px;flex-wrap:wrap;}
.src-input,.src-select{font-family:inherit;font-size:13px;color:var(--ink,#2e231c);background-color:#fffdf9;border:1px solid var(--border,#eadfce);border-radius:8px;padding:6px 9px;outline:none;box-sizing:border-box;height:34px;transition:border-color .12s, box-shadow .12s;width:auto;}
.src-select{padding-right:28px;}
.src-input:focus,.src-select:focus{border-color:var(--accent,#b4552d);box-shadow:0 0 0 2px rgba(180,85,45,.14);}
.src-search-form .src-select{min-width:190px;max-width:260px;flex:0 1 230px;}
.src-search-form .src-keyword{flex:1 1 220px;min-width:170px;}
.src-page-label{display:inline-flex;align-items:center;gap:5px;font-size:12px;color:var(--muted,#8a7a6b);white-space:nowrap;}
.src-page-input{width:64px;text-align:center;}
.src-search-status{margin-top:9px;font-size:12.5px;color:var(--muted,#8a7a6b);min-height:18px;line-height:1.6;display:flex;align-items:center;gap:6px;flex-wrap:wrap;}
.src-results{display:flex;flex-direction:column;gap:10px;margin-top:8px;}
.src-result{display:flex;gap:13px;background:#fffdf9;border:1px solid var(--border,#eadfce);border-radius:12px;padding:12px 13px;transition:border-color .15s, box-shadow .15s;min-width:0;}
.src-result:hover{border-color:#d9bfa2;box-shadow:0 4px 14px rgba(60,40,20,.06);}
.src-cover{position:relative;width:64px;height:90px;flex:none;border-radius:7px;overflow:hidden;display:flex;align-items:center;justify-content:center;color:#fff;box-shadow:inset 0 0 0 1px rgba(255,255,255,.18),0 3px 8px rgba(40,25,10,.14);}
.src-cover-fallback{font-family:"Songti SC","Noto Serif SC",Georgia,serif;font-weight:600;font-size:19px;line-height:1.2;text-align:center;padding:0 4px;word-break:break-all;text-shadow:0 1px 3px rgba(0,0,0,.25);}
.src-cover-img{position:absolute;inset:0;width:100%;height:100%;object-fit:cover;}
.src-result-main{flex:1;min-width:0;display:flex;flex-direction:column;gap:3px;}
.src-result-title{font-size:15px;font-weight:600;color:var(--ink,#2e231c);line-height:1.4;word-break:break-word;}
.src-result-meta{display:flex;flex-wrap:wrap;gap:5px;align-items:center;font-size:12px;color:var(--muted,#8a7a6b);}
.src-tag{display:inline-flex;align-items:center;font-size:11px;line-height:1.4;padding:1px 7px;border-radius:5px;background:#f4ecdf;color:#7b6956;white-space:nowrap;}
.src-tag.src-tag-kind{background:#eef1ee;color:#4d6b5a;}
.src-tag.src-tag-chapter{background:#fbf0e0;color:#9a6622;max-width:260px;overflow:hidden;text-overflow:ellipsis;}
.src-tag.src-tag-ok{background:#e8f2e6;color:#3f7343;}
.src-tag.src-tag-group{background:#f1e9dc;color:#7f6a52;}
.src-result-intro{font-size:12.5px;line-height:1.65;color:#6f6053;display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden;margin-top:2px;word-break:break-word;}
.src-result-actions{display:flex;gap:6px;flex-wrap:wrap;margin-top:6px;align-items:center;}
.src-empty-sm{padding:26px 14px;text-align:center;font-size:13px;color:var(--muted,#8a7a6b);line-height:1.7;}
.src-empty-box{padding:36px 18px;text-align:center;border:1px dashed var(--border,#eadfce);border-radius:14px;background:#fffdf9;}
.src-empty-icon{font-size:34px;line-height:1;margin-bottom:8px;}
.src-empty-box h3{margin:0 0 5px;font-size:15.5px;color:var(--ink,#2e231c);}
.src-empty-box p{margin:0 0 12px;font-size:12.5px;color:var(--muted,#8a7a6b);line-height:1.65;}
.src-empty-actions{display:flex;justify-content:center;gap:8px;flex-wrap:wrap;}
.src-error-box{padding:22px 16px;text-align:center;border:1px solid #f0c9bb;border-radius:12px;background:#fdf5f1;color:#a63f2a;font-size:13px;line-height:1.7;}
.src-error-box .src-btn{margin-top:10px;}
.src-row{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:11px 12px;border:1px solid var(--border,#eadfce);border-radius:11px;background:#fffdf9;flex-wrap:wrap;transition:border-color .12s;}
.src-row + .src-row{margin-top:8px;}
.src-row:hover{border-color:#d9bfa2;}
.src-row.off{background:#fbf7f1;}
.src-row.off .src-row-name{color:var(--muted,#8a7a6b);}
.src-row-main{min-width:0;flex:1 1 280px;}
.src-row-title-line{display:flex;align-items:center;flex-wrap:wrap;gap:6px;}
.src-row-name{font-size:14px;font-weight:600;color:var(--ink,#2e231c);word-break:break-word;}
.src-state{font-size:11px;padding:1px 7px;border-radius:99px;line-height:1.5;}
.src-state.on{background:#e8f2e6;color:#3f7343;}
.src-state.off{background:#eeeae6;color:#7c736b;}
.src-row-meta{font-size:11.5px;color:var(--muted,#8a7a6b);margin-top:3px;word-break:break-all;line-height:1.5;}
.src-row-actions{display:flex;align-items:center;gap:6px;flex-wrap:wrap;flex:none;}
.src-switch{position:relative;display:inline-flex;width:36px;height:20px;cursor:pointer;flex:none;}
.src-switch input{position:absolute;inset:0;opacity:0;margin:0;cursor:pointer;z-index:1;width:100%;height:100%;}
.src-switch-track{width:100%;height:100%;border-radius:99px;background:#d8cec0;transition:background .15s;position:relative;}
.src-switch-track::after{content:"";position:absolute;top:2px;left:2px;width:16px;height:16px;border-radius:50%;background:#fff;box-shadow:0 1px 2px rgba(40,25,10,.25);transition:transform .15s;}
.src-switch input:checked + .src-switch-track{background:var(--accent,#b4552d);}
.src-switch input:checked + .src-switch-track::after{transform:translateX(16px);}
.src-switch input:disabled + .src-switch-track{opacity:.55;}
.src-switch input:focus-visible + .src-switch-track{box-shadow:0 0 0 2px rgba(180,85,45,.3);}
.src-skeleton{height:62px;border-radius:11px;background:linear-gradient(90deg,#f2eadf 25%,#faf5ec 37%,#f2eadf 63%);background-size:400% 100%;animation:src-shimmer 1.4s ease infinite;}
.src-skeleton + .src-skeleton{margin-top:8px;}
@keyframes src-shimmer{0%{background-position:100% 0}100%{background-position:0 0}}
.src-inline-error{font-size:12.5px;color:#a63f2a;background:#fdf0eb;border:1px solid #f0c9bb;border-radius:8px;padding:8px 10px;line-height:1.65;}
.src-inline-error ul{margin:4px 0 0;padding-left:18px;}
.src-inline-ok{font-size:12.5px;color:#3f7343;background:#edf6eb;border:1px solid #cfe3cc;border-radius:8px;padding:8px 10px;line-height:1.65;}
.src-inline-ok ul{margin:4px 0 0;padding-left:18px;}
.src-spinner{display:inline-block;width:14px;height:14px;border:2px solid var(--border,#eadfce);border-top-color:var(--accent,#b4552d);border-radius:50%;animation:src-spin .8s linear infinite;vertical-align:-2px;}
@keyframes src-spin{to{transform:rotate(360deg)}}
.src-modal-backdrop{position:fixed;inset:0;z-index:2100;background:rgba(35,24,16,.5);display:flex;align-items:center;justify-content:center;padding:24px;backdrop-filter:blur(2px);}
.src-modal{width:100%;max-width:560px;max-height:88vh;display:flex;flex-direction:column;background:var(--panel,#fffdf9);border:1px solid var(--border,#eadfce);border-radius:16px;box-shadow:0 24px 60px rgba(30,20,10,.3);overflow:hidden;color:var(--ink,#2e231c);}
.src-modal-head{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:13px 17px;border-bottom:1px solid var(--border,#eadfce);flex:none;}
.src-modal-head h3{margin:0;font-size:16px;font-family:"Songti SC","Noto Serif SC",Georgia,serif;color:var(--ink,#2e231c);word-break:break-word;}
.src-modal-close{border:0;background:transparent;font-size:20px;line-height:1;color:var(--muted,#8a7a6b);cursor:pointer;padding:2px 6px;border-radius:6px;flex:none;}
.src-modal-close:hover{background:#f1e8db;color:var(--ink,#2e231c);}
.src-modal-body{padding:14px 17px;overflow:auto;flex:1;min-height:70px;display:flex;flex-direction:column;gap:10px;}
.src-modal-foot{display:flex;justify-content:flex-end;gap:8px;padding:11px 17px;border-top:1px solid var(--border,#eadfce);background:#fbf5ec;flex:none;flex-wrap:wrap;}
.src-modal-foot .src-btn{padding:7px 14px;font-size:13px;}
.src-modal-loading{display:flex;align-items:center;justify-content:center;gap:8px;padding:34px 10px;color:var(--muted,#8a7a6b);font-size:13px;}
.src-editor-tip{font-size:12px;color:var(--muted,#8a7a6b);line-height:1.65;}
.src-json-editor{width:100%;min-height:320px;resize:vertical;font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,"Liberation Mono",monospace;font-size:12px;line-height:1.55;color:#2e231c;background:#fffdf9;border:1px solid var(--border,#eadfce);border-radius:9px;padding:10px;outline:none;box-sizing:border-box;tab-size:2;white-space:pre;}
.src-json-editor:focus{border-color:var(--accent,#b4552d);box-shadow:0 0 0 2px rgba(180,85,45,.14);}
.src-editor-toolbar{display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap;font-size:12px;color:var(--muted,#8a7a6b);}
.src-link-btn{border:0;background:transparent;color:var(--accent,#b4552d);font-size:12px;cursor:pointer;font-family:inherit;padding:0;text-decoration:underline;}
.src-editor-result{font-size:12.5px;line-height:1.65;border-radius:8px;padding:8px 10px;display:none;word-break:break-word;}
.src-editor-result.show{display:block;}
.src-editor-result.ok{color:#3f7343;background:#edf6eb;border:1px solid #cfe3cc;}
.src-editor-result.err{color:#a63f2a;background:#fdf0eb;border:1px solid #f0c9bb;}
.src-editor-result ul{margin:4px 0 0;padding-left:18px;}
.src-file-row{display:flex;align-items:center;gap:8px;flex-wrap:wrap;font-size:12.5px;color:var(--muted,#8a7a6b);}
.src-file-row input[type="file"]{font-size:12px;max-width:100%;color:var(--ink,#2e231c);}
.src-import-editor{min-height:220px;}
.src-toc-top{font-size:12px;color:var(--muted,#8a7a6b);padding:2px 4px 6px;}
.src-toc-list{display:flex;flex-direction:column;gap:2px;}
.src-toc-item{display:flex;gap:9px;align-items:flex-start;width:100%;text-align:left;border:0;background:transparent;padding:8px 10px;border-radius:8px;cursor:pointer;font-family:inherit;font-size:13.5px;color:var(--ink,#2e231c);line-height:1.5;box-sizing:border-box;}
.src-toc-item:hover{background:#f4ece0;}
.src-toc-item .src-toc-idx{color:#b0a190;font-size:11.5px;min-width:32px;padding-top:1px;flex:none;font-variant-numeric:tabular-nums;text-align:right;}
.src-toc-item .src-toc-label{flex:1;word-break:break-word;}
.src-toc-volume{padding:8px 10px 4px;font-size:12.5px;font-weight:600;color:var(--muted,#8a7a6b);}
.src-detail-top{display:flex;gap:14px;}
.src-detail-cover{position:relative;width:94px;height:132px;flex:none;border-radius:8px;overflow:hidden;display:flex;align-items:center;justify-content:center;color:#fff;box-shadow:inset 0 0 0 1px rgba(255,255,255,.18),0 4px 12px rgba(40,25,10,.16);}
.src-detail-cover .src-cover-fallback{font-size:26px;}
.src-detail-info{flex:1;min-width:0;display:flex;flex-direction:column;gap:5px;}
.src-detail-title{font-size:18px;font-weight:600;font-family:"Songti SC","Noto Serif SC",Georgia,serif;line-height:1.4;word-break:break-word;}
.src-detail-author{font-size:13px;color:var(--muted,#8a7a6b);}
.src-detail-tags{display:flex;gap:5px;flex-wrap:wrap;}
.src-detail-rows{display:flex;flex-direction:column;gap:5px;margin-top:4px;font-size:12.5px;color:var(--muted,#8a7a6b);}
.src-detail-row{display:flex;gap:8px;line-height:1.55;word-break:break-word;}
.src-detail-row b{color:var(--ink,#2e231c);font-weight:600;flex:none;min-width:54px;}
.src-detail-section{border-top:1px dashed var(--border,#eadfce);padding-top:10px;}
.src-detail-section h4{margin:0 0 6px;font-size:13px;color:var(--ink,#2e231c);}
.src-detail-section p{margin:0;font-size:13px;line-height:1.8;color:#5b4b3e;white-space:pre-wrap;word-break:break-word;}
.src-detail-actions{display:flex;gap:7px;flex-wrap:wrap;margin-top:2px;}
@media (max-width: 720px){.src-detail-top{flex-direction:row;}.src-row-actions{width:100%;justify-content:flex-end;}}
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
    sources: [],
    sourcesLoaded: false,
    sourcesLoading: false,
    sourcesError: '',
    searchSourceId: '',
    searchKeyword: '',
    searchPage: 1,
    results: [],
    searchLoading: false,
    searchError: '',
    searched: false,
    resultSourceName: '',
    addingSet: new Set(),
    shelfKeys: new Set(),
    shelfLoaded: false,
    demoRunning: false,
  };

  let destroyed = false;
  let activeModal = null;
  let sourcesSeq = 0;
  let searchSeq = 0;

  const root = document.createElement('div');
  root.className = 'page src-page';
  root.innerHTML = `
    <div class="src-head">
      <div>
        <h1 class="src-h1">书源</h1>
        <div class="src-sub">管理在线书源规则，直接搜索书籍、查看目录并加入书架。</div>
      </div>
      <div class="src-head-actions">
        <button type="button" class="btn btn-primary src-btn src-btn-primary" data-action="new-source">＋ 新增书源</button>
        <button type="button" class="btn src-btn" data-action="import-source">导入书源</button>
        <button type="button" class="btn src-btn" data-action="demo-source" data-role="demo-btn">⚡ 一键试用示例书源</button>
        <button type="button" class="btn src-btn" data-action="refresh" data-role="refresh-btn">刷新</button>
      </div>
    </div>

    <section class="src-card" data-role="search-card" aria-label="在线搜索">
      <div class="src-card-head">
        <div class="src-card-title">在线搜索 <span class="src-card-sub">选择书源，输入关键词找书</span></div>
        <span class="src-card-sub" data-role="search-hint"></span>
      </div>
      <form class="src-search-form" data-role="search-form" autocomplete="off">
        <select class="select src-select" data-role="search-source" aria-label="选择书源"></select>
        <input class="input src-input src-keyword" type="search" data-role="search-keyword" placeholder="输入书名或作者，例如：星海" aria-label="搜索关键词" />
        <label class="src-page-label">页码
          <input class="input src-input src-page-input" type="number" min="1" max="999" step="1" value="1" data-role="search-page" aria-label="页码" />
        </label>
        <button type="submit" class="btn btn-primary src-btn src-btn-primary" data-role="search-submit">搜索</button>
      </form>
      <div class="src-search-status" data-role="search-status" aria-live="polite"></div>
      <div class="src-results" data-role="search-results"></div>
    </section>

    <section class="src-card" aria-label="书源列表">
      <div class="src-card-head">
        <div class="src-card-title">书源列表 <span class="src-count" data-role="source-count">0</span> <span class="src-card-sub" data-role="source-summary"></span></div>
        <button type="button" class="src-btn src-btn-sm" data-action="refresh">刷新列表</button>
      </div>
      <div data-role="source-list"></div>
    </section>
  `;
  container.innerHTML = '';
  container.appendChild(root);

  const els = {
    demoBtn: root.querySelector('[data-role="demo-btn"]'),
    refreshBtn: root.querySelector('[data-role="refresh-btn"]'),
    searchForm: root.querySelector('[data-role="search-form"]'),
    searchSource: root.querySelector('[data-role="search-source"]'),
    searchKeyword: root.querySelector('[data-role="search-keyword"]'),
    searchPage: root.querySelector('[data-role="search-page"]'),
    searchSubmit: root.querySelector('[data-role="search-submit"]'),
    searchStatus: root.querySelector('[data-role="search-status"]'),
    searchResults: root.querySelector('[data-role="search-results"]'),
    searchHint: root.querySelector('[data-role="search-hint"]'),
    sourceCount: root.querySelector('[data-role="source-count"]'),
    sourceSummary: root.querySelector('[data-role="source-summary"]'),
    sourceList: root.querySelector('[data-role="source-list"]'),
  };

  /* ----------------------------- 弹窗 ----------------------------- */

  function closeModal() {
    if (!activeModal) return;
    const m = activeModal;
    activeModal = null;
    document.removeEventListener('keydown', m.onKey, true);
    if (m.el && m.el.parentNode) m.el.parentNode.removeChild(m.el);
  }

  function openModal({ title, bodyHtml = '', footerHtml = '', maxWidth = 560 }) {
    closeModal();
    const backdrop = document.createElement('div');
    backdrop.className = 'src-modal-backdrop';
    backdrop.setAttribute('data-db-modal', '1');
    backdrop.innerHTML = `
      <div class="src-modal" role="dialog" aria-modal="true" aria-label="${esc(title)}" style="max-width:${maxWidth}px">
        <div class="src-modal-head">
          <h3>${esc(title)}</h3>
          <button type="button" class="src-modal-close" data-modal-close aria-label="关闭">×</button>
        </div>
        <div class="src-modal-body" data-role="modal-body">${bodyHtml}</div>
        ${footerHtml ? `<div class="src-modal-foot">${footerHtml}</div>` : ''}
      </div>`;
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
    const controller = {
      el: backdrop,
      onKey,
      body: backdrop.querySelector('[data-role="modal-body"]'),
      foot: backdrop.querySelector('.src-modal-foot'),
      close: closeModal,
    };
    activeModal = controller;
    return controller;
  }

  /* ----------------------------- 书源列表 ----------------------------- */

  function findSource(id) {
    return ui.sources.find((s) => String(s.id) === String(id)) || null;
  }

  function updateDemoBtn() {
    els.demoBtn.disabled = ui.demoRunning;
    els.demoBtn.textContent = ui.demoRunning ? '正在试用…' : '⚡ 一键试用示例书源';
  }

  function syncSearchSourceSelect() {
    const enabled = ui.sources.filter((s) => s.enabled);
    if (ui.searchSourceId && !enabled.some((s) => String(s.id) === String(ui.searchSourceId))) {
      ui.searchSourceId = enabled.length ? String(enabled[0].id) : '';
    }
    if (!enabled.length) {
      els.searchSource.innerHTML = '<option value="">（暂无可用书源）</option>';
      els.searchSource.disabled = true;
    } else {
      els.searchSource.disabled = false;
      els.searchSource.innerHTML = enabled
        .map(
          (s) =>
            `<option value="${esc(String(s.id))}">${esc(s.name)}${s.group_name ? ` · ${esc(s.group_name)}` : ''}</option>`
        )
        .join('');
      els.searchSource.value = ui.searchSourceId;
      if (els.searchSource.value !== ui.searchSourceId && enabled.length) {
        ui.searchSourceId = String(enabled[0].id);
        els.searchSource.value = ui.searchSourceId;
      }
    }
    updateSearchControls();
  }

  function updateSearchControls() {
    const enabledCount = ui.sources.filter((s) => s.enabled).length;
    els.searchSubmit.disabled = ui.searchLoading || !enabledCount;
    if (!enabledCount) {
      els.searchHint.textContent = ui.sourcesLoaded ? '还没有启用的书源' : '';
    } else {
      els.searchHint.textContent = `${enabledCount} 个书源可用`;
    }
  }

  function renderSourceList() {
    const total = ui.sources.length;
    const enabledCount = ui.sources.filter((s) => s.enabled).length;
    els.sourceCount.textContent = String(total);
    els.sourceSummary.textContent = total ? `已启用 ${enabledCount} 个` : '';
    if (ui.sourcesLoading && !ui.sourcesLoaded) {
      els.sourceList.innerHTML = '<div class="src-skeleton"></div><div class="src-skeleton"></div>';
      return;
    }
    if (ui.sourcesError && !ui.sources.length) {
      els.sourceList.innerHTML = `
        <div class="src-error-box">
          书源列表加载失败：${esc(ui.sourcesError)}
          <div><button type="button" class="src-btn" data-action="refresh">重试</button></div>
        </div>`;
      return;
    }
    if (!total) {
      els.sourceList.innerHTML = `
        <div class="src-empty-box">
          <div class="src-empty-icon" aria-hidden="true">🌐</div>
          <h3>还没有书源</h3>
          <p>可以新增一个书源规则、导入 JSON，或者直接点「一键试用示例书源」体验在线搜索。</p>
          <div class="src-empty-actions">
            <button type="button" class="btn btn-primary src-btn src-btn-primary" data-action="demo-source">⚡ 一键试用示例书源</button>
            <button type="button" class="btn src-btn" data-action="new-source">＋ 新增书源</button>
            <button type="button" class="btn src-btn" data-action="import-source">导入书源</button>
          </div>
        </div>`;
      return;
    }
    els.sourceList.innerHTML = ui.sources
      .map((s) => {
        const updated = fmtTime(s.updated_at);
        return `
          <div class="src-row${s.enabled ? '' : ' off'}" data-id="${esc(s.sid)}">
            <div class="src-row-main">
              <div class="src-row-title-line">
                <span class="src-row-name">${esc(s.name)}</span>
                <span class="src-tag src-tag-group">${esc(s.group_name || '默认')}</span>
                <span class="src-state ${s.enabled ? 'on' : 'off'}">${s.enabled ? '已启用' : '已停用'}</span>
              </div>
              <div class="src-row-meta">ID：${esc(s.sid)}${updated ? ` · 更新于 ${esc(updated)}` : ''}</div>
            </div>
            <div class="src-row-actions">
              <label class="src-switch" title="${s.enabled ? '点击停用' : '点击启用'}">
                <input type="checkbox" class="src-toggle" data-role="source-toggle" data-id="${esc(s.sid)}" ${s.enabled ? 'checked' : ''} aria-label="启用书源 ${esc(s.name)}" />
                <span class="src-switch-track" aria-hidden="true"></span>
              </label>
              <button type="button" class="src-btn src-btn-sm" data-action="search-source" data-id="${esc(s.sid)}">搜索</button>
              <button type="button" class="src-btn src-btn-sm" data-action="edit-source" data-id="${esc(s.sid)}">编辑</button>
              <button type="button" class="src-btn src-btn-sm src-btn-danger" data-action="delete-source" data-id="${esc(s.sid)}">删除</button>
            </div>
          </div>`;
      })
      .join('');
  }

  async function loadSources() {
    const seq = ++sourcesSeq;
    ui.sourcesLoading = true;
    if (!ui.sourcesLoaded) renderSourceList();
    updateSearchControls();
    const res = await api('sources.list', {});
    if (destroyed || seq !== sourcesSeq) return;
    ui.sourcesLoading = false;
    if (!res || !res.ok) {
      ui.sourcesError = (res && res.error) || '加载书源失败';
      if (!ui.sources.length) {
        renderSourceList();
        syncSearchSourceSelect();
        updateSearchControls();
      } else {
        toast(ui.sourcesError, 'error');
      }
      return;
    }
    ui.sourcesError = '';
    ui.sourcesLoaded = true;
    ui.sources = (Array.isArray(res.items) ? res.items : [])
      .map(normalizeSourceRow)
      .filter(Boolean);
    renderSourceList();
    syncSearchSourceSelect();
    updateDemoBtn();
  }

  async function loadShelfKeys() {
    const res = await api('bookshelf.list', {});
    if (destroyed) return;
    if (res && res.ok) {
      const set = new Set();
      for (const it of Array.isArray(res.items) ? res.items : []) {
        if (!it) continue;
        if (it.source_url) set.add(shelfKeyOf(it.source_id, it.source_url));
        if (it.book_key) set.add(`key:${String(it.book_key)}`);
      }
      ui.shelfKeys = set;
      ui.shelfLoaded = true;
      if (ui.results.length) renderResults();
    }
  }

  function isInShelf(book, fallbackSid) {
    if (!book || !book.book_url) return false;
    const sid = book.source_id || fallbackSid || ui.searchSourceId;
    if (ui.shelfKeys.has(shelfKeyOf(sid, book.book_url))) return true;
    if (ui.shelfKeys.has(`key:${onlineBookKey(sid, book.book_url)}`)) return true;
    return false;
  }

  function addShelfKey(sourceId, bookUrl) {
    ui.shelfKeys.add(shelfKeyOf(sourceId, bookUrl));
    ui.shelfKeys.add(`key:${onlineBookKey(sourceId, bookUrl)}`);
  }

  /* ----------------------------- 搜索 ----------------------------- */

  function sourceNameById(id) {
    const s = findSource(id);
    return s ? s.name : String(id || '');
  }

  function renderSearchStatus() {
    if (ui.searchLoading) {
      els.searchStatus.innerHTML = `<span class="src-spinner" aria-hidden="true"></span><span>正在「${esc(
        sourceNameById(ui.searchSourceId)
      )}」搜索「${esc(ui.searchKeyword)}」…</span>`;
      return;
    }
    if (ui.searchError) {
      els.searchStatus.innerHTML = `<span style="color:#a63f2a">搜索失败：${esc(ui.searchError)}</span>`;
      return;
    }
    if (ui.searched) {
      if (ui.results.length) {
        els.searchStatus.textContent = `在「${ui.resultSourceName || sourceNameById(
          ui.searchSourceId
        )}」找到 ${ui.results.length} 本 · 关键词「${ui.searchKeyword}」· 第 ${ui.searchPage} 页`;
      } else {
        els.searchStatus.textContent = `在「${ui.resultSourceName || sourceNameById(
          ui.searchSourceId
        )}」没有找到「${ui.searchKeyword}」（第 ${ui.searchPage} 页）`;
      }
      return;
    }
    els.searchStatus.textContent = ui.sources.some((s) => s.enabled)
      ? '提示：可以先点「一键试用示例书源」，或输入书名后回车搜索。'
      : '';
  }

  function resultCardHtml(book, idx) {
    const sid = book.source_id || ui.searchSourceId;
    const added = isInShelf(book, sid);
    const adding = ui.addingSet.has(idx);
    const gradient = gradientFor(book.title + book.author);
    const cover = safeCoverUrl(book.cover);
    const initials = Array.from(String(book.title || '书')).slice(0, 2).join('');
    return `
      <article class="src-result" data-result-idx="${idx}">
        <div class="src-cover" style="background:linear-gradient(145deg, ${gradient[0]}, ${gradient[1]})">
          <span class="src-cover-fallback">${esc(initials)}</span>
          ${cover ? `<img class="src-cover-img" src="${esc(cover)}" alt="" loading="lazy" />` : ''}
        </div>
        <div class="src-result-main">
          <div class="src-result-title">${esc(book.title)}</div>
          <div class="src-result-meta">
            <span>${esc(book.author || '未知作者')}</span>
            ${book.kind ? `<span class="src-tag src-tag-kind">${esc(book.kind)}</span>` : ''}
            ${added ? '<span class="src-tag src-tag-ok">已在书架</span>' : ''}
          </div>
          ${book.last_chapter ? `<div class="src-result-meta"><span class="src-tag src-tag-chapter">最新：${esc(book.last_chapter)}</span></div>` : ''}
          ${book.intro ? `<div class="src-result-intro">${esc(book.intro)}</div>` : ''}
          <div class="src-result-actions">
            <button type="button" class="btn btn-primary src-btn src-btn-sm src-btn-primary" data-action="add-shelf" data-idx="${idx}" ${added || adding ? 'disabled' : ''}>${
              adding ? '加入中…' : added ? '已在书架' : '加入书架'
            }</button>
            <button type="button" class="src-btn src-btn-sm" data-action="view-toc" data-idx="${idx}">查看目录</button>
            <button type="button" class="src-btn src-btn-sm" data-action="book-info" data-idx="${idx}">详情</button>
          </div>
        </div>
      </article>`;
  }

  function bindCoverFallbacks(scope) {
    scope.querySelectorAll('.src-cover-img').forEach((img) => {
      const remove = () => {
        if (img && img.parentNode) img.parentNode.removeChild(img);
      };
      img.addEventListener('error', remove, { once: true });
      if (img.complete && img.naturalWidth === 0) remove();
    });
  }

  function renderResults() {
    renderSearchStatus();
    if (ui.searchLoading) {
      els.searchResults.innerHTML = '<div class="src-skeleton"></div><div class="src-skeleton"></div>';
      return;
    }
    if (ui.searchError) {
      els.searchResults.innerHTML = `
        <div class="src-error-box">
          ${esc(ui.searchError)}
          <div><button type="button" class="src-btn" data-action="retry-search">重新搜索</button></div>
        </div>`;
      return;
    }
    if (!ui.searched) {
      els.searchResults.innerHTML = '';
      return;
    }
    if (!ui.results.length) {
      els.searchResults.innerHTML = `
        <div class="src-empty-box">
          <div class="src-empty-icon" aria-hidden="true">🔎</div>
          <h3>没有找到相关书籍</h3>
          <p>可以换个关键词，或检查页码是否过大。也可以试试切换其他书源。</p>
          <div class="src-empty-actions">
            <button type="button" class="src-btn" data-action="retry-search">重新搜索</button>
          </div>
        </div>`;
      return;
    }
    els.searchResults.innerHTML = ui.results.map((b, i) => resultCardHtml(b, i)).join('');
    bindCoverFallbacks(els.searchResults);
  }

  function syncSearchForm() {
    if (els.searchKeyword.value !== ui.searchKeyword) els.searchKeyword.value = ui.searchKeyword;
    els.searchPage.value = String(ui.searchPage || 1);
    if (ui.searchSourceId && els.searchSource.value !== ui.searchSourceId) {
      const has = Array.from(els.searchSource.options).some((o) => o.value === ui.searchSourceId);
      if (has) els.searchSource.value = ui.searchSourceId;
    }
    updateSearchControls();
  }

  async function runSearch(opts = {}) {
    const sid = String(opts.sourceId != null ? opts.sourceId : ui.searchSourceId || '');
    const keyword = String(opts.keyword != null ? opts.keyword : ui.searchKeyword || '').trim();
    let page = parseInt(opts.page != null ? opts.page : ui.searchPage, 10);
    if (!Number.isFinite(page) || page < 1) page = 1;
    if (page > 999) page = 999;
    if (!sid) {
      toast('还没有可用的书源，请先新增、导入或试用示例书源', 'info');
      return;
    }
    if (!keyword) {
      toast('请输入搜索关键词', 'info');
      els.searchKeyword.focus();
      return;
    }
    const src = findSource(sid);
    if (src && !src.enabled) {
      toast('这个书源已停用，请先启用后再搜索', 'info');
      return;
    }
    ui.searchSourceId = sid;
    ui.searchKeyword = keyword;
    ui.searchPage = page;
    syncSearchForm();
    const seq = ++searchSeq;
    ui.searchLoading = true;
    ui.searchError = '';
    ui.searched = true;
    ui.results = [];
    ui.resultSourceName = src ? src.name : sid;
    renderResults();
    updateSearchControls();
    const res = await api('sources.search', { source_id: src ? src.id : sid, keyword, page });
    if (destroyed || seq !== searchSeq) return;
    ui.searchLoading = false;
    if (!res || !res.ok) {
      ui.searchError = (res && res.error) || '搜索失败，请稍后重试';
      ui.results = [];
      renderResults();
      updateSearchControls();
      return;
    }
    ui.searchError = '';
    ui.results = (Array.isArray(res.items) ? res.items : []).map((it) => normalizeSearchItem(it, sid));
    renderResults();
    updateSearchControls();
  }

  /* ----------------------------- 加入书架 / 目录 / 详情 ----------------------------- */

  async function addBookToShelf(book) {
    if (!book || !book.book_url) return { ok: false, error: '这条结果缺少书籍地址，无法加入书架' };
    const sid = book.source_id || ui.searchSourceId;
    if (!sid) return { ok: false, error: '缺少书源信息，无法加入书架' };
    if (isInShelf(book, sid)) return { ok: true, already: true };
    const res = await api('bookshelf.add', {
      title: book.title || '未命名',
      author: book.author || '',
      cover: book.cover || '',
      category: book.kind || '',
      format: 'online',
      source_id: sid,
      source_url: book.book_url,
      key: onlineBookKey(sid, book.book_url),
    });
    if (!res || !res.ok) return { ok: false, error: (res && res.error) || '加入书架失败' };
    addShelfKey(sid, book.book_url);
    return { ok: true, already: false, item: res.item };
  }

  function updateResultCard(idx) {
    const book = ui.results[idx];
    if (!book) return;
    const card = els.searchResults.querySelector(`[data-result-idx="${idx}"]`);
    if (!card) return;
    const btn = card.querySelector('[data-action="add-shelf"]');
    if (!btn) return;
    const added = isInShelf(book);
    const adding = ui.addingSet.has(idx);
    btn.disabled = added || adding;
    btn.textContent = adding ? '加入中…' : added ? '已在书架' : '加入书架';
    const meta = card.querySelector('.src-result-meta');
    if (added && meta && !card.querySelector('.src-tag-ok')) {
      const tag = document.createElement('span');
      tag.className = 'src-tag src-tag-ok';
      tag.textContent = '已在书架';
      meta.appendChild(tag);
    }
  }

  async function handleAddResult(idx) {
    const book = ui.results[idx];
    if (!book || ui.addingSet.has(idx)) return;
    if (isInShelf(book)) {
      toast('这本书已经在书架里了', 'info');
      updateResultCard(idx);
      return;
    }
    ui.addingSet.add(idx);
    updateResultCard(idx);
    const res = await addBookToShelf(book);
    if (destroyed) return;
    ui.addingSet.delete(idx);
    if (!res.ok) {
      toast(res.error || '加入书架失败', 'error');
      updateResultCard(idx);
      return;
    }
    toast(res.already ? '这本书已经在书架里了' : `已将《${book.title}》加入书架`, res.already ? 'info' : 'success');
    updateResultCard(idx);
  }

  function buildReaderUrl(sourceId, bookUrl, chapterIndex) {
    return `#/reader?source_id=${encodeURIComponent(sourceId)}&book_url=${encodeURIComponent(
      bookUrl
    )}&chapter=${Number(chapterIndex) || 0}`;
  }

  function renderTocModal(modal, chapters, book) {
    const sid = book.source_id || ui.searchSourceId;
    const bookUrl = book.book_url;
    if (!chapters.length) {
      modal.body.innerHTML = '<div class="src-empty-sm">这个书源暂时没有返回章节目录。</div>';
      return;
    }
    const wrap = document.createElement('div');
    const top = document.createElement('div');
    top.className = 'src-toc-top';
    const chaptersOnly = chapters.filter((c) => c && !c.is_volume).length;
    top.textContent = `共 ${chapters.length} 章${chaptersOnly !== chapters.length ? '（含分卷）' : ''} · 点击章节开始阅读`;
    wrap.appendChild(top);
    const list = document.createElement('div');
    list.className = 'src-toc-list';
    let num = 0;
    chapters.forEach((ch, i) => {
      if (!ch || typeof ch !== 'object') return;
      if (ch.is_volume) {
        const vol = document.createElement('div');
        vol.className = 'src-toc-volume';
        vol.textContent = ch.title || `第 ${i + 1} 卷`;
        list.appendChild(vol);
        return;
      }
      num += 1;
      const idx = ch.index != null && Number.isFinite(Number(ch.index)) ? Number(ch.index) : i;
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'src-toc-item';
      btn.dataset.chapterIndex = String(idx);
      const idxSpan = document.createElement('span');
      idxSpan.className = 'src-toc-idx';
      idxSpan.textContent = String(num);
      const label = document.createElement('span');
      label.className = 'src-toc-label';
      label.textContent = ch.title || `第 ${idx + 1} 章`;
      btn.append(idxSpan, label);
      list.appendChild(btn);
    });
    list.addEventListener('click', (e) => {
      const btn = e.target.closest('[data-chapter-index]');
      if (!btn) return;
      const idx = Number(btn.dataset.chapterIndex);
      if (!Number.isFinite(idx)) return;
      closeModal();
      go(buildReaderUrl(sid, bookUrl, idx));
    });
    wrap.appendChild(list);
    modal.body.innerHTML = '';
    modal.body.appendChild(wrap);
  }

  async function openTocFor(book) {
    const sid = book.source_id || ui.searchSourceId;
    const bookUrl = book.book_url || '';
    if (!sid || !bookUrl) {
      toast('缺少书源或书籍地址，无法查看目录', 'error');
      return;
    }
    const modal = openModal({
      title: `目录 · ${book.title || '在线书籍'}`,
      bodyHtml: '<div class="src-modal-loading"><span class="src-spinner" aria-hidden="true"></span><span>正在获取目录…</span></div>',
      maxWidth: 580,
    });
    const res = await api('sources.toc', { source_id: sid, book_url: bookUrl });
    if (destroyed || activeModal !== modal) return;
    if (!res || !res.ok) {
      modal.body.innerHTML = `
        <div class="src-error-box">
          获取目录失败：${esc((res && res.error) || '请稍后重试')}
          <div>
            <button type="button" class="src-btn" data-role="toc-retry">重试</button>
            <button type="button" class="src-btn" data-modal-close>关闭</button>
          </div>
        </div>`;
      const retry = modal.body.querySelector('[data-role="toc-retry"]');
      if (retry) retry.addEventListener('click', () => openTocFor(book));
      modal.body.querySelectorAll('[data-modal-close]').forEach((b) => b.addEventListener('click', () => closeModal()));
      return;
    }
    const chapters = Array.isArray(res.chapters) ? res.chapters : Array.isArray(res.items) ? res.items : [];
    renderTocModal(modal, chapters, { ...book, source_id: sid, book_url: bookUrl });
  }

  function openDetailFor(book) {
    const sid = book.source_id || ui.searchSourceId;
    const bookUrl = book.book_url || '';
    if (!sid || !bookUrl) {
      toast('缺少书源或书籍地址，无法查看详情', 'error');
      return;
    }
    const modal = openModal({
      title: '书籍详情',
      bodyHtml: '<div class="src-modal-loading"><span class="src-spinner" aria-hidden="true"></span><span>正在获取书籍信息…</span></div>',
      footerHtml: '<button type="button" class="btn src-btn" data-modal-close>关闭</button>',
      maxWidth: 540,
    });
    modal.body.parentElement.querySelectorAll('[data-modal-close]').forEach((btn) => {
      btn.addEventListener('click', () => closeModal());
    });

    const loadInfo = async () => {
      modal.body.innerHTML =
        '<div class="src-modal-loading"><span class="src-spinner" aria-hidden="true"></span><span>正在获取书籍信息…</span></div>';
      const res = await api('sources.book_info', { source_id: sid, book_url: bookUrl });
      if (destroyed || activeModal !== modal) return;
      if (!res || !res.ok) {
        modal.body.innerHTML = `
          <div class="src-error-box">
            获取详情失败：${esc((res && res.error) || '请稍后重试')}
            <div><button type="button" class="src-btn" data-role="detail-retry">重试</button></div>
          </div>`;
        const retry = modal.body.querySelector('[data-role="detail-retry"]');
        if (retry) retry.addEventListener('click', loadInfo);
        return;
      }
      const info = res.book && typeof res.book === 'object' ? res.book : res;
      const title = info.title || info.name || book.title || '未命名';
      const author = info.author || book.author || '未知作者';
      const kind = info.kind || book.kind || '';
      const lastChapter = info.last_chapter || book.last_chapter || '';
      const intro = info.intro || book.intro || '（这本书暂时没有简介）';
      const finalUrl = info.book_url || bookUrl;
      const mergedBook = {
        ...book,
        title,
        author,
        kind,
        last_chapter: lastChapter,
        book_url: finalUrl,
        source_id: info.source_id || sid,
      };
      const gradient = gradientFor(title + author);
      const cover = safeCoverUrl(info.cover || book.cover);
      const initials = Array.from(String(title || '书')).slice(0, 2).join('');
      const added = isInShelf(mergedBook, sid);
      modal.body.innerHTML = `
        <div class="src-detail-top">
          <div class="src-detail-cover" style="background:linear-gradient(145deg, ${gradient[0]}, ${gradient[1]})">
            <span class="src-cover-fallback">${esc(initials)}</span>
            ${cover ? `<img class="src-cover-img" src="${esc(cover)}" alt="" loading="lazy" />` : ''}
          </div>
          <div class="src-detail-info">
            <div class="src-detail-title">${esc(title)}</div>
            <div class="src-detail-author">${esc(author)}</div>
            <div class="src-detail-tags">
              ${kind ? `<span class="src-tag src-tag-kind">${esc(kind)}</span>` : ''}
              <span class="src-tag src-tag-group">书源：${esc(sourceNameById(sid))}</span>
              ${added ? '<span class="src-tag src-tag-ok">已在书架</span>' : ''}
            </div>
            <div class="src-detail-rows">
              ${lastChapter ? `<div class="src-detail-row"><b>最新章</b><span>${esc(lastChapter)}</span></div>` : ''}
              <div class="src-detail-row"><b>地址</b><span>${esc(finalUrl)}</span></div>
            </div>
          </div>
        </div>
        <div class="src-detail-section">
          <h4>内容简介</h4>
          <p>${esc(intro)}</p>
        </div>
        <div class="src-detail-actions">
          <button type="button" class="btn btn-primary src-btn src-btn-primary" data-detail-action="add" ${added ? 'disabled' : ''}>${
            added ? '已在书架' : '加入书架'
          }</button>
          <button type="button" class="src-btn" data-detail-action="toc">查看目录</button>
        </div>`;
      bindCoverFallbacks(modal.body);

      const addBtn = modal.body.querySelector('[data-detail-action="add"]');
      const tocBtn = modal.body.querySelector('[data-detail-action="toc"]');
      if (addBtn) {
        addBtn.addEventListener('click', async () => {
          if (addBtn.disabled) return;
          addBtn.disabled = true;
          addBtn.textContent = '加入中…';
          const result = await addBookToShelf(mergedBook);
          if (destroyed || activeModal !== modal) return;
          if (!result.ok) {
            addBtn.disabled = false;
            addBtn.textContent = '加入书架';
            toast(result.error || '加入书架失败', 'error');
            return;
          }
          addBtn.disabled = true;
          addBtn.textContent = '已在书架';
          const tags = modal.body.querySelector('.src-detail-tags');
          if (tags && !tags.querySelector('.src-tag-ok')) {
            const tag = document.createElement('span');
            tag.className = 'src-tag src-tag-ok';
            tag.textContent = '已在书架';
            tags.appendChild(tag);
          }
          toast(result.already ? '这本书已经在书架里了' : `已将《${title}》加入书架`, result.already ? 'info' : 'success');
          if (ui.results.length) {
            const idx = ui.results.findIndex(
              (b) =>
                String(b.book_url) === String(finalUrl) &&
                String(b.source_id || ui.searchSourceId) === String(mergedBook.source_id)
            );
            if (idx >= 0) updateResultCard(idx);
          }
        });
      }
      if (tocBtn) {
        tocBtn.addEventListener('click', () => {
          closeModal();
          openTocFor(mergedBook);
        });
      }
    };
    loadInfo();
  }

  /* ----------------------------- 新增 / 编辑书源 ----------------------------- */

  function parseErrors(res) {
    const errors = [];
    if (res && Array.isArray(res.errors)) {
      for (const e of res.errors) {
        if (typeof e === 'string' && e.trim()) errors.push(e.trim());
        else if (e && typeof e === 'object' && e.message) errors.push(String(e.message));
      }
    }
    if (!errors.length && res && res.error) errors.push(String(res.error));
    return errors;
  }

  function mountEditor(modal, initialText, sourceId, isEdit) {
    modal.body.innerHTML = `
      <div class="src-editor-tip">直接编辑书源规则 JSON：需要包含 name、base_url 以及 search / toc / content 规则。点「校验」查看问题，确认无误后保存。</div>
      <textarea class="src-json-editor" data-role="rule-json" spellcheck="false" wrap="off" placeholder="在这里粘贴书源 JSON…"></textarea>
      <div class="src-editor-toolbar">
        <button type="button" class="src-link-btn" data-role="fill-template">填入示例模板</button>
        <span>JSON 格式，留空将无法保存</span>
      </div>
      <div class="src-editor-result" data-role="editor-result" aria-live="polite"></div>
    `;
    const textarea = modal.body.querySelector('[data-role="rule-json"]');
    const resultEl = modal.body.querySelector('[data-role="editor-result"]');
    const fillBtn = modal.body.querySelector('[data-role="fill-template"]');
    const validateBtn = modal.foot ? modal.foot.querySelector('[data-role="validate"]') : null;
    const saveBtn = modal.foot ? modal.foot.querySelector('[data-role="save"]') : null;
    textarea.value = initialText;
    if (validateBtn) validateBtn.disabled = false;
    if (saveBtn) saveBtn.disabled = false;

    const clearResult = () => {
      resultEl.className = 'src-editor-result';
      resultEl.innerHTML = '';
    };
    const showResult = (kind, title, errors) => {
      resultEl.className = `src-editor-result show ${kind}`;
      const list = Array.isArray(errors) && errors.length
        ? `<ul>${errors.map((e) => `<li>${esc(e)}</li>`).join('')}</ul>`
        : '';
      resultEl.innerHTML = `${esc(title || '')}${list}`;
    };
    textarea.addEventListener('input', clearResult);
    if (fillBtn) {
      fillBtn.addEventListener('click', () => {
        textarea.value = prettyJson(makeDraftRule());
        clearResult();
        textarea.focus();
      });
    }

    const getText = () => textarea.value.trim();

    const doValidate = async () => {
      const text = getText();
      if (!text) {
        showResult('err', '请先填写书源规则 JSON。', []);
        textarea.focus();
        return { ok: false };
      }
      const res = await api('sources.validate', { rule_json: text });
      if (destroyed) return { ok: false };
      const errors = parseErrors(res || {});
      if (res && res.ok && !errors.length) {
        showResult('ok', '校验通过，可以保存这个书源。', []);
        return { ok: true };
      }
      showResult('err', '校验未通过，请修正以下问题：', errors.length ? errors : ['书源规则不合法']);
      return { ok: false };
    };

    const setBusy = (busy, which) => {
      if (validateBtn) validateBtn.disabled = busy;
      if (saveBtn) saveBtn.disabled = busy;
      if (saveBtn) saveBtn.textContent = busy && which === 'save' ? '保存中…' : '保存';
      if (validateBtn) validateBtn.textContent = busy && which === 'validate' ? '校验中…' : '校验';
    };

    if (validateBtn) {
      validateBtn.addEventListener('click', async () => {
        setBusy(true, 'validate');
        clearResult();
        await doValidate();
        setBusy(false, 'validate');
      });
    }
    if (saveBtn) {
      saveBtn.addEventListener('click', async () => {
        setBusy(true, 'save');
        clearResult();
        const valid = await doValidate();
        if (!valid.ok) {
          setBusy(false, 'save');
          return;
        }
        const text = getText();
        const res = await api('sources.save', { rule_json: text });
        if (destroyed) return;
        setBusy(false, 'save');
        if (!res || !res.ok) {
          const errors = parseErrors(res || {});
          showResult('err', '保存失败：', errors.length ? errors : ['请检查书源 JSON']);
          return;
        }
        const savedId = res.id != null ? res.id : sourceId;
        closeModal();
        toast(isEdit ? '书源已保存' : '书源已添加', 'success');
        await loadSources();
        if (savedId != null) {
          const target = findSource(savedId);
          if (target && target.enabled) {
            ui.searchSourceId = target.sid;
            syncSearchSourceSelect();
            syncSearchForm();
          }
        }
      });
    }
  }

  async function openSourceEditor(sourceId) {
    const isEdit = sourceId != null && sourceId !== '';
    const modal = openModal({
      title: isEdit ? '编辑书源' : '新增书源',
      bodyHtml: `<div class="src-modal-loading"><span class="src-spinner" aria-hidden="true"></span><span>${
        isEdit ? '正在读取书源规则…' : '正在准备编辑器…'
      }</span></div>`,
      footerHtml: `
        <button type="button" class="btn src-btn" data-modal-close>取消</button>
        <button type="button" class="btn src-btn" data-role="validate" ${isEdit ? 'disabled' : ''}>校验</button>
        <button type="button" class="btn btn-primary src-btn src-btn-primary" data-role="save" ${isEdit ? 'disabled' : ''}>保存</button>`,
      maxWidth: 720,
    });
    modal.foot.querySelectorAll('[data-modal-close]').forEach((btn) => {
      btn.addEventListener('click', () => closeModal());
    });
    let text = '';
    if (isEdit) {
      const res = await api('sources.get', { id: sourceId });
      if (destroyed || activeModal !== modal) return;
      if (!res || !res.ok) {
        modal.body.innerHTML = `<div class="src-error-box">读取书源失败：${esc(
          (res && res.error) || '书源可能已被删除'
        )}</div>`;
        return;
      }
      text = ruleTextFromResponse(res);
    } else {
      text = prettyJson(makeDraftRule());
    }
    mountEditor(modal, text, isEdit ? sourceId : null, isEdit);
  }

  /* ----------------------------- 导入书源 ----------------------------- */

  function openImportModal() {
    const modal = openModal({
      title: '导入书源',
      bodyHtml: `
        <div class="src-editor-tip">粘贴单个书源对象或书源数组（JSON），也可以从本地选择 .json 文件读取内容。已存在的同 ID 书源会被跳过。</div>
        <div class="src-file-row">
          <input type="file" accept=".json,application/json,text/plain" data-role="import-file" aria-label="选择 JSON 文件" />
          <span data-role="import-file-name"></span>
        </div>
        <textarea class="src-json-editor src-import-editor" data-role="import-json" spellcheck="false" wrap="off" placeholder='例如：[{"name": "我的书源", "base_url": "https://example.com", "search": {...}, "toc": {...}, "content": {...}}]'></textarea>
        <div class="src-editor-result" data-role="import-result" aria-live="polite"></div>
      `,
      footerHtml: `
        <button type="button" class="btn src-btn" data-modal-close>关闭</button>
        <button type="button" class="btn btn-primary src-btn src-btn-primary" data-role="do-import">导入</button>`,
      maxWidth: 660,
    });
    modal.foot.querySelectorAll('[data-modal-close]').forEach((btn) => {
      btn.addEventListener('click', () => closeModal());
    });
    const fileInput = modal.body.querySelector('[data-role="import-file"]');
    const fileName = modal.body.querySelector('[data-role="import-file-name"]');
    const textarea = modal.body.querySelector('[data-role="import-json"]');
    const resultEl = modal.body.querySelector('[data-role="import-result"]');
    const importBtn = modal.foot ? modal.foot.querySelector('[data-role="do-import"]') : null;

    const clearResult = () => {
      resultEl.className = 'src-editor-result';
      resultEl.innerHTML = '';
    };
    textarea.addEventListener('input', clearResult);

    if (fileInput) {
      fileInput.addEventListener('change', async () => {
        const file = fileInput.files && fileInput.files[0];
        if (!file) return;
        fileName.textContent = `已选择：${file.name}`;
        clearResult();
        try {
          let text = '';
          if (typeof file.text === 'function') text = await file.text();
          else {
            text = await new Promise((resolve, reject) => {
              const reader = new FileReader();
              reader.onload = () => resolve(String(reader.result || ''));
              reader.onerror = () => reject(new Error('读取文件失败'));
              reader.readAsText(file);
            });
          }
          if (destroyed) return;
          textarea.value = text;
          fileName.textContent = `已读取：${file.name}`;
          toast(`已读取文件「${file.name}」`, 'success');
        } catch (err) {
          if (destroyed) return;
          resultEl.className = 'src-editor-result show err';
          resultEl.textContent = `读取文件失败：${(err && err.message) || err}`;
        }
      });
    }

    if (importBtn) {
      importBtn.addEventListener('click', async () => {
        clearResult();
        const text = textarea.value.trim();
        if (!text) {
          resultEl.className = 'src-editor-result show err';
          resultEl.textContent = '请粘贴 JSON 内容，或先选择一个 JSON 文件。';
          textarea.focus();
          return;
        }
        importBtn.disabled = true;
        importBtn.textContent = '导入中…';
        const res = await api('sources.import', { rule_json: text });
        if (destroyed) return;
        importBtn.disabled = false;
        importBtn.textContent = '导入';
        if (!res || !res.ok) {
          const errors = parseErrors(res || {});
          resultEl.className = 'src-editor-result show err';
          resultEl.innerHTML = `导入失败：${errors.length ? `<ul>${errors.map((e) => `<li>${esc(e)}</li>`).join('')}</ul>` : '请检查 JSON 格式'}`;
          return;
        }
        const imported = Number(res.imported) || 0;
        const skipped = Number(res.skipped) || 0;
        const errs = Array.isArray(res.errors) ? res.errors.map((e) => (typeof e === 'string' ? e : String(e && e.message ? e.message : e))) : [];
        if (imported > 0) {
          await loadSources();
          if (destroyed || activeModal !== modal) return;
        }
        if (errs.length) {
          resultEl.className = 'src-editor-result show err';
          resultEl.innerHTML = `成功导入 ${imported} 个书源${skipped ? `，跳过 ${skipped} 个` : ''}；以下条目未能导入：<ul>${errs
            .map((e) => `<li>${esc(e)}</li>`)
            .join('')}</ul>`;
          toast(`已导入 ${imported} 个书源，另有 ${errs.length} 条失败`, imported > 0 ? 'success' : 'error');
          return;
        }
        closeModal();
        toast(
          `成功导入 ${imported} 个书源${skipped ? `（跳过已存在的 ${skipped} 个）` : ''}`,
          'success'
        );
      });
    }
  }

  /* ----------------------------- 一键试用示例书源 ----------------------------- */

  function isDemoSource(s) {
    return /示例|demo|example|内置/i.test(`${s.name || ''} ${s.id || ''} ${s.group_name || ''}`);
  }

  async function runDemo() {
    if (ui.demoRunning) return;
    ui.demoRunning = true;
    updateDemoBtn();
    try {
      if (!ui.sourcesLoaded) await loadSources();
      if (destroyed) return;
      let src = ui.sources.find((s) => s.enabled && isDemoSource(s));
      if (!src) src = ui.sources.find((s) => isDemoSource(s));
      if (src && !src.enabled) {
        const res = await api('sources.toggle', { id: src.id, enabled: true });
        if (destroyed) return;
        if (!res || !res.ok) {
          toast((res && res.error) || '启用示例书源失败', 'error');
          return;
        }
        src.enabled = true;
        renderSourceList();
      }
      if (!src) {
        const rule = {
          ...NEW_SOURCE_TEMPLATE,
          id: 'builtin-example-source',
          name: '内置示例书源',
          group: '示例书源',
          enabled: true,
          base_url: 'https://example.com',
        };
        const res = await api('sources.save', { rule_json: JSON.stringify(rule) });
        if (destroyed) return;
        if (!res || !res.ok) {
          toast((res && res.error) || '创建示例书源失败', 'error');
          return;
        }
        await loadSources();
        if (destroyed) return;
        const newId = res.id != null ? res.id : rule.id;
        src = findSource(newId);
        if (!src) src = { id: newId, sid: String(newId), name: rule.name, group_name: rule.group, enabled: true };
      }
      if (!src) {
        toast('没有可用的示例书源', 'error');
        return;
      }
      ui.searchSourceId = String(src.id);
      syncSearchSourceSelect();
      ui.searchKeyword = '星海';
      ui.searchPage = 1;
      syncSearchForm();
      await runSearch({ sourceId: src.id, keyword: '星海', page: 1 });
      if (destroyed) return;
      if (ui.searchError) {
        toast(`已启用「${src.name}」，但示例搜索没有成功：${ui.searchError}`, 'error');
      } else {
        toast(`已用「${src.name}」完成示例搜索`, 'success');
      }
    } finally {
      ui.demoRunning = false;
      if (!destroyed) updateDemoBtn();
    }
  }

  /* ----------------------------- 事件 ----------------------------- */

  async function handleDeleteSource(id) {
    const src = findSource(id);
    if (!src) return;
    const ok = await confirm(`确定删除书源「${src.name}」吗？删除后无法再用它搜索和抓取章节。`);
    if (!ok || destroyed) return;
    const wasSelected = ui.searchSourceId === src.sid;
    const res = await api('sources.delete', { id: src.id });
    if (destroyed) return;
    if (!res || !res.ok) {
      toast((res && res.error) || '删除书源失败', 'error');
      return;
    }
    toast(`已删除书源「${src.name}」`, 'success');
    await loadSources();
    if (destroyed) return;
    if (wasSelected || (ui.searched && ui.resultSourceName === src.name)) {
      // 当前选中的书源被删了，清空旧结果避免误解
      ui.searched = false;
      ui.results = [];
      ui.searchError = '';
      renderResults();
    }
  }

  async function handleToggleSource(id, checkbox) {
    const src = findSource(id);
    if (!src) return;
    const next = !!checkbox.checked;
    checkbox.disabled = true;
    const res = await api('sources.toggle', { id: src.id, enabled: next });
    if (destroyed) return;
    if (!res || !res.ok) {
      checkbox.disabled = false;
      checkbox.checked = !next;
      toast((res && res.error) || '切换书源状态失败', 'error');
      return;
    }
    src.enabled = next;
    toast(`已${next ? '启用' : '停用'}「${src.name}」`, 'success');
    renderSourceList();
    syncSearchSourceSelect();
  }

  function onClick(e) {
    const actionEl = e.target.closest('[data-action]');
    if (!actionEl) return;
    const action = actionEl.getAttribute('data-action');
    const id = actionEl.getAttribute('data-id');
    const idx = Number(actionEl.getAttribute('data-idx'));
    switch (action) {
      case 'new-source':
        openSourceEditor(null);
        break;
      case 'import-source':
        openImportModal();
        break;
      case 'demo-source':
        runDemo();
        break;
      case 'refresh':
        loadSources().then(() => {
          if (!destroyed) loadShelfKeys();
        });
        break;
      case 'edit-source':
        if (id != null) openSourceEditor(id);
        break;
      case 'delete-source':
        if (id != null) handleDeleteSource(id);
        break;
      case 'search-source': {
        if (id != null) {
          const src = findSource(id);
          if (src && !src.enabled) {
            toast('这个书源已停用，请先启用后再搜索', 'info');
            break;
          }
          ui.searchSourceId = String(id);
          syncSearchSourceSelect();
          if (ui.searchKeyword.trim()) {
            runSearch({ sourceId: String(id), keyword: ui.searchKeyword, page: ui.searchPage });
          } else {
            const card = root.querySelector('[data-role="search-card"]');
            if (card && typeof card.scrollIntoView === 'function') {
              try {
                card.scrollIntoView({ behavior: 'smooth', block: 'start' });
              } catch (_e) {
                /* ignore */
              }
            }
            els.searchKeyword.focus();
          }
        }
        break;
      }
      case 'retry-search':
        if (ui.searchKeyword) {
          runSearch({ sourceId: ui.searchSourceId, keyword: ui.searchKeyword, page: ui.searchPage });
        } else {
          els.searchKeyword.focus();
        }
        break;
      case 'add-shelf':
        if (Number.isFinite(idx)) handleAddResult(idx);
        break;
      case 'view-toc':
        if (Number.isFinite(idx) && ui.results[idx]) openTocFor(ui.results[idx]);
        break;
      case 'book-info':
        if (Number.isFinite(idx) && ui.results[idx]) openDetailFor(ui.results[idx]);
        break;
      default:
        break;
    }
  }

  function onChange(e) {
    const t = e.target;
    if (!t) return;
    if (t === els.searchSource) {
      ui.searchSourceId = t.value || '';
      updateSearchControls();
      return;
    }
    if (t === els.searchPage) {
      let n = parseInt(t.value, 10);
      if (!Number.isFinite(n) || n < 1) n = 1;
      if (n > 999) n = 999;
      ui.searchPage = n;
      return;
    }
    if (t.matches && t.matches('[data-role="source-toggle"]')) {
      handleToggleSource(t.getAttribute('data-id'), t);
      return;
    }
  }

  function onInput(e) {
    const t = e.target;
    if (!t) return;
    if (t === els.searchKeyword) {
      ui.searchKeyword = t.value || '';
    }
  }

  function onSearchSubmit(e) {
    e.preventDefault();
    const sid = els.searchSource.value || '';
    const kw = (els.searchKeyword.value || '').trim();
    let pg = parseInt(els.searchPage.value, 10);
    if (!Number.isFinite(pg) || pg < 1) pg = 1;
    if (pg > 999) pg = 999;
    els.searchPage.value = String(pg);
    if (!sid) {
      toast('还没有可用的书源，请先新增、导入或试用示例书源', 'info');
      return;
    }
    if (!kw) {
      toast('请输入搜索关键词', 'info');
      els.searchKeyword.focus();
      return;
    }
    ui.searchSourceId = sid;
    ui.searchKeyword = kw;
    ui.searchPage = pg;
    runSearch({ sourceId: sid, keyword: kw, page: pg });
  }

  root.addEventListener('click', onClick);
  root.addEventListener('change', onChange);
  root.addEventListener('input', onInput);
  if (els.searchForm) els.searchForm.addEventListener('submit', onSearchSubmit);

  /* ----------------------------- 初始化 ----------------------------- */

  syncSearchSourceSelect();
  updateDemoBtn();
  renderSearchStatus();
  renderResults();
  await loadSources();
  if (!destroyed) loadShelfKeys();

  return function cleanup() {
    destroyed = true;
    sourcesSeq += 1;
    searchSeq += 1;
    if (activeModal) closeModal();
    root.removeEventListener('click', onClick);
    root.removeEventListener('change', onChange);
    root.removeEventListener('input', onInput);
    if (els.searchForm) els.searchForm.removeEventListener('submit', onSearchSubmit);
    if (root.parentNode) root.parentNode.removeChild(root);
  };
}
