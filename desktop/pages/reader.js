// desktop/pages/reader.js
// 阅读器页（开源阅读 / Legado 原版界面）：本地 TXT / EPUB / PDF 与书源在线章节。
//
// 交互（照搬开源阅读）：
//   点击左 1/3 上一页 · 右 1/3 下一页 · 中间呼出/收起菜单（带淡入淡出）；
//   顶部菜单（返回 / 书名 / 章节名 / 更多）+ 底部菜单（目录 / 进度 / 听书 / 夜间 / 设置）；
//   键盘 ←/→ 或 PageUp/PageDown 翻页，Esc 退出菜单，F11 全屏。
// 设置面板：字号、行距、段距、页边距、对齐、首行缩进、背景（纸黄/绿/灰/夜间/黑）、文字颜色、
//   亮度（CSS 遮罩）、翻页方式、自动阅读速度、屏幕方向提示。
// 目录：在线章节用 sources.toc；本地 TXT 按「第…章/卷/节」正则切章；当前章高亮，带搜索框。
// 书签：当前页添加/移除，按书 key 存 localStorage，点击跳转。
// 进度：显示「第 x / y 页」+ 百分比 + 时间，沿用 bookshelf.progress 上报。
// 听书（tts.*）、本地文件与书源在线章节数据流保持不变。
import {
  readLocalFile,
  TxtReader,
  EpubReader,
  PdfReader,
  contentToParagraphs,
  READER_THEMES,
  getReaderTheme,
  normalizeReaderTheme,
  inferFormat,
  isTypingTarget,
  hasOpenDialog,
  splitTxtChapters,
} from '../lib/reader.js';
import { createPageTurn, isScrollMode, PAGE_TURN_MODES } from '../lib/pageturn.js';
import { TtsController, TTS_STATE_LABELS } from '../lib/tts.js';

const FONT_MIN = 12;
const FONT_MAX = 36;
const LINE_MIN = 1.2;
const LINE_MAX = 2.6;
const PARA_MIN = 0;
const PARA_MAX = 3;
const MARGIN_MIN = 0;
const MARGIN_MAX = 12; // vw
const BRIGHT_MIN = 0.1;
const BRIGHT_MAX = 1.15;
const AUTO_MIN = 0.5; // 秒 / 页
const AUTO_MAX = 10;

const STYLE_ID = 'reader-page-style';
const LS_BOOKMARKS = 'dailybooks.bookmarks';

function esc(value) {
  return String(value == null ? '' : value)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

/** 页面内部用 0..100 表示百分比；后端约定用 0..1（fraction）。 */
function toFraction(pct) {
  const v = clamp(pct, 0, 100, 0);
  return Math.round((v / 100) * 1000) / 1000;
}

function fromFraction(frac) {
  const v = Number(frac);
  if (!Number.isFinite(v)) return 0;
  return clamp(v * 100, 0, 100, 0);
}

function clamp(n, min, max, fallback) {
  const v = Number(n);
  if (!Number.isFinite(v)) return fallback;
  return Math.min(max, Math.max(min, v));
}

function onlineBookKey(sourceId, bookUrl) {
  return `source:${String(sourceId || '')}:${String(bookUrl || '')}`;
}

function coerceId(value) {
  const s = String(value == null ? '' : value);
  return /^\d+$/.test(s) ? Number(s) : value;
}

function decodeSafe(s) {
  try {
    return decodeURIComponent(s);
  } catch (_e) {
    return s;
  }
}

function sameBookUrl(a, b) {
  const x = String(a || '').trim().replace(/\/+$/, '');
  const y = String(b || '').trim().replace(/\/+$/, '');
  if (!x || !y) return false;
  if (x === y) return true;
  if (decodeSafe(x) === decodeSafe(y)) return true;
  return false;
}

function isLastChapterError(error) {
  return /最后|没有下一|不存在|超出|找不到|无此|not found|404/i.test(String(error || ''));
}

function formatClock(ms) {
  const total = Math.max(0, Math.floor(Number(ms || 0) / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const p = (n) => String(n).padStart(2, '0');
  return h > 0 ? `${h}:${p(m)}:${p(s)}` : `${p(m)}:${p(s)}`;
}

/** 书签按书 key 存 localStorage（{[bookKey]: [{id,title,percent,locator,page_index,total_pages,created_at}]}）。 */
function loadBookmarks(bookKey) {
  try {
    const raw = localStorage.getItem(LS_BOOKMARKS);
    const all = raw ? JSON.parse(raw) : {};
    const list = Array.isArray(all[bookKey]) ? all[bookKey] : [];
    return list
      .filter((x) => x && typeof x === 'object')
      .sort((a, b) => (Number(b.created_at) || 0) - (Number(a.created_at) || 0));
  } catch (_e) {
    return [];
  }
}

function saveBookmarks(bookKey, list) {
  try {
    const raw = localStorage.getItem(LS_BOOKMARKS);
    const all = raw ? JSON.parse(raw) : {};
    all[bookKey] = list;
    localStorage.setItem(LS_BOOKMARKS, JSON.stringify(all));
  } catch (_e) {
    /* 隐私模式等场景写不进去，书签仅本次会话有效 */
  }
}

/** 书签 key：本地用 book_id，在线用书源+书籍地址。 */
function bookmarkKeyOf(route, bookId, sourceId, bookUrl) {
  if (route === 'online') return onlineBookKey(sourceId, bookUrl);
  return `book:${String(bookId || '')}`;
}

const READER_STYLE = `
.reader-page{position:relative;box-sizing:border-box;display:flex;flex-direction:column;height:calc(100vh - 64px);min-height:520px;background:var(--rd-bg,#F4EFE4);color:var(--rd-ink,#25322A);border:1px solid var(--rd-border,#E3D8C4);border-radius:16px;overflow:hidden;box-shadow:0 8px 28px rgba(60,40,20,.08);font-family:inherit;transition:background .2s,color .2s,border-color .2s;}
.reader-page [hidden]{display:none !important;}
/* ---- 阅读区（点击分区翻页 + 菜单浮层） ---- */
.reader-page .rd-stage{position:relative;flex:1;min-height:0;overflow:hidden;background:var(--rd-bg);}
.reader-page .rd-stage[data-menu="open"] .rd-menu{opacity:1;pointer-events:auto;transform:none;}
.reader-page .rd-page-box2{position:absolute;inset:0;overflow:hidden;}
.reader-page .rd-layer{position:absolute;inset:0;overflow:hidden;will-change:transform;display:block;}
.reader-page .rd-layer > *{position:absolute;inset:0;width:100%;height:100%;}
.reader-page .rd-surface{position:absolute;inset:0;overflow-y:auto;overflow-x:hidden;display:block;}
.reader-page .rd-surface > *{width:100%;}
.reader-page .rd-page-layer{position:absolute;inset:0;overflow:hidden;will-change:transform,opacity;}
.reader-page .rd-tap{position:absolute;top:0;bottom:0;width:33.4%;z-index:5;}
.reader-page .rd-tap-left{left:0;}
.reader-page .rd-tap-right{right:0;}
.reader-page .rd-tap-center{left:33.3%;width:33.4%;z-index:4;}
/* 章节内的「上一章 / 下一章」按钮要能点：点击分区不遮挡它们 */
.reader-page .rd-online-nav{position:relative;z-index:6;}
/* 菜单呼出后，点击分区退到菜单下层，避免挡住顶部/底部菜单 */
.reader-page .rd-stage[data-menu="open"] .rd-tap{z-index:3;}
.reader-page .rd-brightness{position:absolute;inset:0;z-index:6;pointer-events:none;background:#000;opacity:0;}
.reader-page .rd-edge{position:absolute;top:0;bottom:0;width:70px;z-index:3;pointer-events:none;opacity:0;transition:opacity .18s;}
.reader-page .rd-edge.left{left:0;background:linear-gradient(90deg,rgba(0,0,0,.22),transparent);}
.reader-page .rd-edge.right{right:0;background:linear-gradient(270deg,rgba(0,0,0,.22),transparent);}
.reader-page .rd-stage[data-turning="left"] .rd-edge.left,.reader-page .rd-stage[data-turning="right"] .rd-edge.right{opacity:1;}
/* ---- 顶部菜单 ---- */
.reader-page .rd-menu{position:absolute;left:0;right:0;z-index:20;opacity:0;pointer-events:none;transition:opacity .22s ease,transform .22s ease;background:var(--rd-panel,#FBF7EE);color:var(--rd-ink,#25322A);border-bottom:1px solid var(--rd-border,#E3D8C4);}
.reader-page .rd-menu-top{top:0;transform:translateY(-8px);display:flex;align-items:center;gap:12px;padding:11px 14px;}
.reader-page .rd-menu-bottom{bottom:0;transform:translateY(8px);border-bottom:0;border-top:1px solid var(--rd-border,#E3D8C4);display:flex;align-items:stretch;justify-content:space-around;padding:0;}
.reader-page .rd-back{border:0;background:transparent;color:inherit;font-size:13.5px;cursor:pointer;font-family:inherit;line-height:1.4;padding:5px 8px;border-radius:8px;flex:none;}
.reader-page .rd-back:hover{background:rgba(120,90,60,.12);}
.reader-page .rd-head{min-width:0;flex:1;text-align:center;}
.reader-page .rd-head-title{font-size:14.5px;font-weight:600;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;line-height:1.4;}
.reader-page .rd-head-sub{font-size:11.5px;color:var(--rd-muted,#6B746C);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;margin-top:1px;line-height:1.35;}
.reader-page .rd-more{border:0;background:transparent;color:inherit;font-size:13px;cursor:pointer;padding:5px 8px;border-radius:8px;flex:none;line-height:1.4;}
.reader-page .rd-more:hover{background:rgba(120,90,60,.12);}
.reader-page .rd-menu-item{display:flex;flex-direction:column;align-items:center;justify-content:center;gap:4px;flex:1;min-width:0;border:0;background:transparent;color:inherit;font-family:inherit;font-size:11.5px;cursor:pointer;padding:8px 2px;line-height:1.3;border-radius:8px;}
.reader-page .rd-menu-item:hover{background:rgba(120,90,60,.1);}
.reader-page .rd-menu-item .rd-menu-ico{font-size:17px;line-height:1;}
.reader-page .rd-menu-item.active{color:var(--rd-accent,#9c5a2f);}
/* ---- 状态视图（加载 / 错误 / 空） ---- */
.reader-page .rd-state{height:100%;display:flex;flex-direction:column;align-items:center;justify-content:center;text-align:center;padding:40px 24px;box-sizing:border-box;overflow:auto;}
.reader-page .rd-state-icon{font-size:42px;margin-bottom:10px;line-height:1;}
.reader-page .rd-state h2{margin:0 0 8px;font-size:18px;font-family:"Songti SC","Noto Serif SC",Georgia,serif;color:var(--rd-ink);}
.reader-page .rd-state p{margin:0 0 16px;font-size:13px;color:var(--rd-muted);max-width:480px;line-height:1.75;word-break:break-word;}
.reader-page .rd-state-actions{display:flex;gap:8px;flex-wrap:wrap;justify-content:center;}
.reader-page .rd-btn{border:1px solid var(--rd-border);background:var(--rd-panel);color:var(--rd-ink);border-radius:8px;padding:6px 14px;font-size:13px;cursor:pointer;font-family:inherit;line-height:1.35;white-space:nowrap;}
.reader-page .rd-btn:hover:not(:disabled){border-color:var(--rd-accent);color:var(--rd-accent);}
.reader-page .rd-btn:disabled{opacity:.45;cursor:not-allowed;}
.reader-page .rd-btn-primary{background:var(--rd-accent);border-color:var(--rd-accent);color:#fff;}
.reader-page .rd-btn-primary:hover:not(:disabled){color:#fff;filter:brightness(.94);}
.reader-page .rd-spinner{width:22px;height:22px;border:2px solid var(--rd-border);border-top-color:var(--rd-accent);border-radius:50%;animation:rd-spin .8s linear infinite;margin-bottom:12px;}
@keyframes rd-spin{to{transform:rotate(360deg)}}
/* ---- 在线章节正文 ---- */
.reader-page .rd-online-wrap{max-width:860px;margin:0 auto;padding:34px 40px 46px;box-sizing:border-box;}
.reader-page .rd-online-nav{display:flex;justify-content:space-between;gap:12px;margin-top:28px;padding-top:14px;border-top:1px dashed var(--rd-border);position:sticky;bottom:0;}
.reader-page .rd-online-article h1{font-family:"Songti SC","Noto Serif SC",Georgia,serif;font-size:1.5em;line-height:1.45;margin:0 0 22px;font-weight:600;color:var(--rd-ink);text-align:center;word-break:break-word;}
.reader-page .rd-online-body{font-family:"Songti SC","Noto Serif SC","Source Han Serif SC","SimSun",Georgia,serif;font-size:var(--rd-font-size,18px);line-height:var(--rd-line-height,1.8);color:var(--rd-ink);}
.reader-page .rd-online-body p{margin:0 0 var(--rd-para-spacing,.52em);text-indent:var(--rd-indent,2em);text-align:var(--rd-align,left);letter-spacing:.02em;word-break:break-word;overflow-wrap:anywhere;white-space:pre-wrap;padding:0 var(--rd-margin,0px);}
/* ---- 设置 / 目录 / 进度 / 书签 / 听书 浮层 ---- */
.rd-sheet-backdrop{position:fixed;inset:0;z-index:2100;background:rgba(30,22,15,.42);display:flex;align-items:center;justify-content:center;padding:20px;backdrop-filter:blur(2px);}
.rd-sheet{width:100%;max-width:520px;max-height:86vh;background:var(--rd-panel,#FBF7EE);color:var(--rd-ink,#25322A);border:1px solid var(--rd-border,#E3D8C4);border-radius:16px;box-shadow:0 24px 60px rgba(20,14,8,.3);display:flex;flex-direction:column;overflow:hidden;}
.rd-sheet-head{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:12px 16px;border-bottom:1px solid var(--rd-border);flex:none;}
.rd-sheet-head h3{margin:0;font-size:15.5px;font-family:"Songti SC","Noto Serif SC",Georgia,serif;}
.rd-sheet-close{border:0;background:transparent;font-size:20px;line-height:1;color:var(--rd-muted,#6B746C);cursor:pointer;padding:2px 6px;border-radius:6px;}
.rd-sheet-close:hover{background:rgba(120,90,60,.12);color:var(--rd-ink);}
.rd-sheet-body{overflow:auto;flex:1;min-height:60px;padding:10px 16px 14px;}
.rd-sheet-foot{display:flex;gap:8px;justify-content:flex-end;padding:10px 16px;border-top:1px solid var(--rd-border);flex:none;}
.rd-set-row{display:flex;align-items:center;gap:10px;padding:7px 0;border-bottom:1px dashed var(--rd-border);}
.rd-set-row:last-child{border-bottom:0;}
.rd-set-key{flex:0 0 86px;font-size:12.5px;color:var(--rd-muted);}
.rd-set-val{flex:1;min-width:0;display:flex;align-items:center;gap:8px;font-size:12.5px;}
.rd-set-val output{font-variant-numeric:tabular-nums;color:var(--rd-ink);min-width:34px;text-align:right;}
.rd-set-val input[type="range"]{flex:1;accent-color:var(--rd-accent,#9c5a2f);min-width:0;}
.rd-set-val select,.rd-set-val .rd-in{font-family:inherit;font-size:12.5px;color:var(--rd-ink);background:var(--rd-bg);border:1px solid var(--rd-border);border-radius:7px;padding:3px 7px;outline:none;box-sizing:border-box;height:28px;flex:1;min-width:0;}
.rd-seg{display:inline-flex;gap:2px;background:var(--rd-bg);border:1px solid var(--rd-border);border-radius:8px;padding:2px;}
.rd-seg button{border:0;background:transparent;color:var(--rd-muted);padding:4px 9px;border-radius:6px;font-size:12px;cursor:pointer;font-family:inherit;line-height:1.3;white-space:nowrap;}
.rd-seg button.active{background:var(--rd-accent,#9c5a2f);color:#fff;}
.rd-swatches{display:flex;gap:6px;flex-wrap:wrap;}
.rd-swatch{width:26px;height:26px;border-radius:50%;border:2px solid var(--rd-border);cursor:pointer;padding:0;line-height:0;}
.rd-swatch.active{border-color:var(--rd-accent,#9c5a2f);box-shadow:0 0 0 2px rgba(156,90,47,.28);}
.rd-swatch-ink{width:18px;height:18px;border-radius:50%;border:1px solid var(--rd-border);cursor:pointer;padding:0;}
.rd-swatch-ink.active{border-color:var(--rd-accent,#9c5a2f);box-shadow:0 0 0 2px rgba(156,90,47,.28);}
.rd-toc-search{display:flex;gap:6px;margin-bottom:8px;}
.rd-toc-search input{flex:1;min-width:0;font-family:inherit;font-size:13px;color:var(--rd-ink);background:var(--rd-bg);border:1px solid var(--rd-border);border-radius:8px;padding:6px 9px;outline:none;}
.rd-toc-search input:focus{border-color:var(--rd-accent);}
.rd-toc-list{display:flex;flex-direction:column;gap:1px;max-height:52vh;overflow:auto;}
.rd-toc-item{display:flex;gap:8px;width:100%;text-align:left;border:0;background:transparent;padding:8px 10px;border-radius:8px;cursor:pointer;font-family:inherit;font-size:13px;color:var(--rd-ink);line-height:1.45;box-sizing:border-box;}
.rd-toc-item:hover{background:rgba(120,90,60,.1);}
.rd-toc-item.active{background:rgba(156,90,47,.14);color:var(--rd-accent,#9c5a2f);font-weight:600;}
.rd-toc-item.volume{color:var(--rd-muted);font-weight:600;cursor:default;background:transparent;}
.rd-toc-idx{color:var(--rd-muted);font-size:11.5px;min-width:30px;padding-top:1px;flex:none;font-variant-numeric:tabular-nums;}
.rd-toc-label{flex:1;word-break:break-word;}
.rd-toc-empty{padding:18px 8px;font-size:12.5px;color:var(--rd-muted);text-align:center;}
.rd-prog-line{font-size:12.5px;color:var(--rd-muted);display:flex;justify-content:space-between;padding:6px 0;}
.rd-prog-line b{color:var(--rd-ink);font-variant-numeric:tabular-nums;}
.rd-bm-item{display:flex;align-items:center;gap:8px;width:100%;text-align:left;border:0;background:transparent;padding:9px 10px;border-radius:8px;cursor:pointer;font-family:inherit;font-size:13px;color:var(--rd-ink);line-height:1.45;box-sizing:border-box;}
.rd-bm-item:hover{background:rgba(120,90,60,.1);}
.rd-bm-item .rd-bm-title{flex:1;min-width:0;word-break:break-word;}
.rd-bm-item .rd-bm-meta{font-size:11.5px;color:var(--rd-muted);white-space:nowrap;}
.rd-tts-line{display:flex;align-items:center;gap:6px;flex-wrap:wrap;padding:6px 0;}
.rd-tts-line .rd-btn{padding:5px 10px;font-size:12px;}
.rd-tts-status{font-size:12px;color:var(--rd-muted);flex-basis:100%;margin-top:2px;}
.rd-orient-note{margin-top:8px;font-size:11.5px;color:var(--rd-muted);line-height:1.6;}
`;

function ensureStyles() {
  if (document.getElementById(STYLE_ID)) return;
  const style = document.createElement('style');
  style.id = STYLE_ID;
  style.textContent = READER_STYLE;
  document.head.appendChild(style);
}

function readHashParams(ctx) {
  const keys = ['book_id', 'source_id', 'book_url', 'chapter'];
  const out = {};
  let got = false;
  const sp = ctx && ctx.params && typeof ctx.params.get === 'function' ? ctx.params : null;
  if (sp) {
    for (const k of keys) {
      const v = sp.get(k);
      out[k] = v == null ? '' : String(v);
      if (v != null && v !== '') got = true;
    }
  }
  if (got) return out;
  const hash = typeof location !== 'undefined' ? String(location.hash || '') : '';
  const idx = hash.indexOf('?');
  const qp = new URLSearchParams(idx >= 0 ? hash.slice(idx + 1) : '');
  for (const k of keys) out[k] = qp.get(k) || '';
  if (out.book_id || out.source_id) return out;
  // 兼容共享状态传参
  const ob = ctx && ctx.state && ctx.state.openBook;
  if (ob && typeof ob === 'object') {
    return {
      book_id: ob.book_id != null ? String(ob.book_id) : '',
      source_id: ob.source_id != null ? String(ob.source_id) : '',
      book_url: ob.book_url != null ? String(ob.book_url) : '',
      chapter: ob.chapter != null ? String(ob.chapter) : '',
    };
  }
  return out;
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

  const params = readHashParams(ctx);
  const bookIdParam = params.book_id || '';
  const sourceIdParam = params.source_id || '';
  const bookUrlParam = params.book_url || '';
  const chapterParam = params.chapter || '';

  const page = {
    mode: 'loading',
    route: bookIdParam ? 'local' : sourceIdParam ? 'online' : 'empty',
    bookId: bookIdParam || null,
    shelfItem: null,
    format: '',
    filePath: '',
    title: '',
    author: '',
    sourceId: sourceIdParam,
    bookUrl: bookUrlParam,
    chapterIndex: Math.max(0, parseInt(chapterParam, 10) || 0),
    chapterTitle: '',
    totalChapters: 0,
    chapters: [],
    chapterAtEnd: false,
    bookInfo: null,
    shelfId: null,
    addingShelf: false,
    paragraphs: [],
    currentText: '',
    reader: null,
    tts: null,
    voices: [],
    settings: {
      theme: 'warm',
      fontSize: 18,
      lineHeight: 1.8,
      paraSpacing: 0.52,
      margin: 4,
      indent: 2,
      alignment: 'left',
      ink: '',
      brightness: 1,
      pageTurn: 'cover',
      autoSpeed: 3,
      ttsVoice: '',
      ttsRate: 180,
      ttsAutoNext: true,
    },
    progressState: {
      percent: 0,
      locator: '',
      page_index: 0,
      total_pages: 0,
      char_offset: 0,
    },
    ready: false,
    loadingChapter: false,
    finishedMarked: false,
    sessionId: null,
    sessionStartedAt: 0,
    destroyed: false,
    ttsState: 'idle',
    retryFn: null,
    menuOpen: false,
    autoTimer: null,
    autoPaused: false,
    fullscreen: false,
    turn: null,
    prevNode: null,
    bookmarks: [],
    bookmarked: false,
    sessionElapsed: 0,
  };

  let saveTimer = null;
  let settingsTimer = null;
  let ttsRateTimer = null;
  let pendingTtsPatch = {};
  let lastSavedSig = '';
  let activeSheet = null;
  let scrollEmitTimer = null;

  const root = document.createElement('div');
  root.className = 'reader-page';
  root.dataset.theme = 'warm';
  root.innerHTML = `
    <div class="rd-stage" data-role="stage">
      <div class="rd-menu rd-menu-top" data-role="menu-top">
        <button type="button" class="rd-back" data-action="back" title="返回书架">← 返回</button>
        <div class="rd-head">
          <div class="rd-head-title" data-role="title">阅读器</div>
          <div class="rd-head-sub" data-role="subtitle">正在加载…</div>
        </div>
        <button type="button" class="rd-more" data-action="more" title="更多">⋯</button>
      </div>
      <div class="rd-edge left" aria-hidden="true"></div>
      <div class="rd-edge right" aria-hidden="true"></div>
      <div class="rd-page-box2" data-role="page-box">
        <div class="rd-layer" data-role="layer"></div>
        <div class="rd-surface" data-role="surface"></div>
      </div>
      <div class="rd-tap rd-tap-left" data-role="tap-left" aria-label="上一页"></div>
      <div class="rd-tap rd-tap-center" data-role="tap-center" aria-label="呼出菜单"></div>
      <div class="rd-tap rd-tap-right" data-role="tap-right" aria-label="下一页"></div>
      <div class="rd-brightness" data-role="brightness"></div>
      <div class="rd-menu rd-menu-bottom" data-role="menu-bottom">
        <button type="button" class="rd-menu-item" data-action="toc"><span class="rd-menu-ico" aria-hidden="true">☰</span>目录</button>
        <button type="button" class="rd-menu-item" data-action="progress"><span class="rd-menu-ico" aria-hidden="true">◔</span>进度</button>
        <button type="button" class="rd-menu-item" data-action="tts"><span class="rd-menu-ico" aria-hidden="true">🔊</span>听书</button>
        <button type="button" class="rd-menu-item" data-action="night"><span class="rd-menu-ico" aria-hidden="true">☾</span>夜间</button>
        <button type="button" class="rd-menu-item" data-action="reader-settings"><span class="rd-menu-ico" aria-hidden="true">⚙</span>设置</button>
      </div>
    </div>
  `;
  container.innerHTML = '';
  container.appendChild(root);

  const els = {
    stage: root.querySelector('[data-role="stage"]'),
    menuTop: root.querySelector('[data-role="menu-top"]'),
    title: root.querySelector('[data-role="title"]'),
    subtitle: root.querySelector('[data-role="subtitle"]'),
    pageBox: root.querySelector('[data-role="page-box"]'),
    layer: root.querySelector('[data-role="layer"]'),
    surface: root.querySelector('[data-role="surface"]'),
    tapLeft: root.querySelector('[data-role="tap-left"]'),
    tapCenter: root.querySelector('[data-role="tap-center"]'),
    tapRight: root.querySelector('[data-role="tap-right"]'),
    brightness: root.querySelector('[data-role="brightness"]'),
    menuBottom: root.querySelector('[data-role="menu-bottom"]'),
  };
  /* ----------------------------- 布局 / 主题 / 排版 ----------------------------- */

  function applyTheme() {
    const key = normalizeReaderTheme(page.settings.theme);
    const t = getReaderTheme(key);
    root.dataset.theme = key;
    root.style.setProperty('--rd-bg', t.bg);
    root.style.setProperty('--rd-ink', page.settings.ink || t.ink);
    root.style.setProperty('--rd-muted', t.muted);
    root.style.setProperty('--rd-border', t.border);
    root.style.setProperty('--rd-panel', t.panel);
    root.style.setProperty('--rd-accent', t.accent);
    root.style.setProperty('--rd-font-size', `${page.settings.fontSize}px`);
    root.style.setProperty('--rd-line-height', String(page.settings.lineHeight));
    root.style.setProperty('--rd-para-spacing', `${page.settings.paraSpacing}em`);
    root.style.setProperty('--rd-indent', `${page.settings.indent}em`);
    root.style.setProperty('--rd-align', page.settings.alignment === 'justify' || page.settings.alignment === 'center' ? page.settings.alignment : 'left');
    root.style.setProperty('--rd-margin', `${page.settings.margin}vw`);
    els.brightness.style.opacity = String(clamp(1 - page.settings.brightness, 0, 0.92));
    root.style.color = page.settings.ink || t.ink;
  }

  function applyToReader() {
    const r = page.reader;
    if (!r) return;
    try {
      if (typeof r.setTheme === 'function') r.setTheme(page.settings.theme);
      if (typeof r.setFontSize === 'function') r.setFontSize(page.settings.fontSize);
      if (typeof r.setLineHeight === 'function') r.setLineHeight(page.settings.lineHeight);
      if (typeof r.setFirstLineIndent === 'function') r.setFirstLineIndent(page.settings.indent);
      if (typeof r.setParaSpacing === 'function') r.setParaSpacing(page.settings.paraSpacing);
      if (typeof r.setAlignment === 'function') r.setAlignment(page.settings.alignment);
    } catch (_e) {
      /* ignore */
    }
  }

  function setMode(mode) {
    page.mode = mode;
    root.dataset.mode = mode;
    if (page.format) root.classList.add(`rd-fmt-${page.format}`);
    updateControlVisibility();
    updateHeading();
  }

  function updateControlVisibility() {
    const online = page.mode === 'online';
    const local = page.mode === 'local';
    const paged = local && (page.format === 'txt' || page.format === 'epub' || page.format === 'pdf');
    const scroll = isScrollMode(page.settings.pageTurn);
    els.tapLeft.hidden = !(paged || online);
    els.tapRight.hidden = !(paged || online);
    // 在线章节走滚动容器（surface）；本地 TXT/EPUB/PDF 的分页与页面渲染在 layer 里
    const useSurface = page.route === 'online';
    els.surface.style.display = useSurface ? 'block' : 'none';
    els.layer.style.display = useSurface ? 'none' : 'block';
    if (local && page.format === 'txt' && page.reader) {
      try {
        page.reader.setScrollMode(scroll);
      } catch (_e) {
        /* ignore */
      }
    }
    updateHeading();
  }

  function updateHeading() {
    if (page.mode === 'loading') {
      els.title.textContent = page.title || '阅读器';
      els.subtitle.textContent = page.route === 'online' ? '正在加载章节…' : '正在加载书籍…';
    } else if (page.mode === 'error') {
      els.title.textContent = page.title || '阅读器';
      els.subtitle.textContent = '无法打开';
    } else if (page.mode === 'empty') {
      els.title.textContent = '阅读器';
      els.subtitle.textContent = '还没有选择要读的书';
    } else if (page.mode === 'online') {
      const info = page.bookInfo || {};
      const title =
        info.name || info.title || info.book_title || (page.shelfItem && page.shelfItem.title) || page.chapterTitle || '在线章节';
      els.title.textContent = title;
      els.subtitle.textContent = page.chapterTitle || `第 ${page.chapterIndex + 1} 章`;
    } else if (page.mode === 'local') {
      els.title.textContent = page.title || '未命名';
      els.subtitle.textContent = page.chapterTitle || `${page.author || '本地文件'} · ${String(page.format || '').toUpperCase()}`;
    }
    updateProgressUI();
  }

  function onlinePercent() {
    const total = page.totalChapters || page.chapters.length || 0;
    if (total > 0) return Math.min(100, ((page.chapterIndex + 1) / total) * 100);
    return clamp(page.progressState.percent || 0, 0, 100, 0);
  }

  /** 当前阅读时长（本次会话累计）。 */
  function sessionMs() {
    return page.sessionStartedAt ? Date.now() - page.sessionStartedAt + page.sessionElapsed : 0;
  }

  function updateProgressUI() {
    const ps = page.progressState;
    let percent = 0;
    let pageText = '';
    if (page.mode === 'online') {
      const total = page.totalChapters || page.chapters.length || 0;
      percent = onlinePercent();
      pageText = total > 0 ? `第 ${page.chapterIndex + 1} / ${total} 章` : `第 ${page.chapterIndex + 1} 章`;
    } else if (page.mode === 'local') {
      percent = clamp(ps.percent || 0, 0, 100, 0);
      const tp = ps.total_pages || 0;
      if (tp > 0) pageText = `第 ${(ps.page_index || 0) + 1} / ${tp} 页`;
    }
    page.progressState.percent = percent;
    page.progressUI = { percent: Math.round(percent), pageText, time: formatClock(sessionMs()) };
  }

  /* ----------------------------- 翻页动画 ----------------------------- */

  function ensureTurn() {
    if (!page.turn || page.turn.mode !== page.settings.pageTurn) {
      page.turn = createPageTurn({ mode: page.settings.pageTurn });
    }
    return page.turn;
  }

  function makeLayer(node) {
    const layer = document.createElement('div');
    layer.className = 'rd-page-layer';    if (node) layer.appendChild(node);
    return layer;
  }

  /** 把新页节点渲染进阅读面（在线章节走滚动容器，其余走分页容器）。 */
  function mountNode(node) {
    const surface = els.surface;
    if (!node) return;
    // 注意：调用时机可能早于 setMode，所以按 route / 翻页方式判断，不看 page.mode
    const useSurface = isScrollMode(page.settings.pageTurn) || page.route === 'online';
    if (useSurface) {
      surface.innerHTML = '';
      surface.appendChild(node);
    } else {
      els.layer.innerHTML = '';
      els.layer.appendChild(node);
    }
  }

  /* ----------------------------- 状态视图 ----------------------------- */

  function disposeReader() {
    if (page.reader) {
      try {
        page.reader.destroy();
      } catch (_e) {
        /* ignore */
      }
      page.reader = null;
    }
    if (els.surface) els.surface.innerHTML = '';
    if (els.layer) els.layer.innerHTML = '';
    page.prevNode = null;
  }

  function renderStateView({ icon, title, desc, actions = [], spinner = false }) {
    disposeReader();
    const actionsHtml = actions
      .map(
        (a) =>
          `<button type="button" class="rd-btn${a.primary ? ' rd-btn-primary' : ''}" data-state-action="${esc(
            a.action,
          )}">${esc(a.label)}</button>`,
      )
      .join('');
    els.layer.innerHTML = `
      <div class="rd-state">
        ${spinner ? '<div class="rd-spinner" aria-hidden="true"></div>' : `<div class="rd-state-icon" aria-hidden="true">${icon || '📖'}</div>`}
        <h2>${esc(title || '')}</h2>
        ${desc ? `<p>${esc(desc)}</p>` : ''}
        ${actionsHtml ? `<div class="rd-state-actions">${actionsHtml}</div>` : ''}
      </div>`;
  }

  function showLoadingState(text) {
    setMode('loading');
    renderStateView({ spinner: true, title: text || '正在加载…', desc: '' });
  }

  function showErrorState(title, message, opts = {}) {
    disposeReader();
    page.ready = false;
    page.title = opts.headingTitle || page.title || '阅读器';
    setMode('error');
    const actions = [];
    if (typeof opts.onRetry === 'function') {
      page.retryFn = opts.onRetry;
      actions.push({ action: 'retry', label: opts.retryText || '重试', primary: true });
    } else {
      page.retryFn = null;
    }
    if (opts.back !== false) actions.push({ action: 'back', label: '返回书架' });
    renderStateView({
      icon: opts.icon || '⚠️',
      title: title || '无法打开',
      desc: message || '请稍后再试',
      actions,
    });
    updateHeading();
    updateControlVisibility();
  }

  function showEmptyState() {
    disposeReader();
    page.title = '阅读器';
    setMode('empty');
    renderStateView({
      icon: '📖',
      title: '还没有选择要读的书',
      desc: '从书架里挑一本书继续阅读，或者到书源里搜索想看的章节。',
      actions: [
        { action: 'back', label: '去书架', primary: true },
        { action: 'go-sources', label: '去书源找书' },
      ],
    });
    updateHeading();
    updateControlVisibility();
  }

  /* ----------------------------- 进度与会话 ----------------------------- */

  function buildProgressParams() {
    if (page.mode === 'local' && page.bookId != null) {
      const ps = page.progressState;
      const params = {
        book_id: coerceId(page.bookId),
        percent: toFraction(ps.percent || 0),
      };
      if (page.format === 'txt') {
        params.locator = String(ps.locator || '0');
        params.page_index = Number(ps.page_index) || 0;
        params.total_pages = Number(ps.total_pages) || 0;
      } else if (page.format === 'epub') {
        params.locator = String(ps.locator || '');
      } else if (page.format === 'pdf') {
        params.page_index = Number(ps.page_index) || 0;
        params.total_pages = Number(ps.total_pages) || 0;
        params.locator = String(ps.page_index || 0);
      }
      params.chapter_index = 0;
      return params;
    }
    if (page.mode === 'online' && page.shelfId != null) {
      const total = page.totalChapters || page.chapters.length || 0;
      const percent = total > 0 ? Math.round(((page.chapterIndex + 1) / total) * 1000) / 1000 : toFraction(onlinePercent());
      return {
        book_id: coerceId(page.shelfId),
        chapter_index: page.chapterIndex,
        chapter_title: page.chapterTitle || '',
        percent,
        locator: String(page.chapterIndex),
      };
    }
    return null;
  }

  function flushProgress(opts = {}) {
    const params = buildProgressParams();
    if (!params) return;
    const sig = JSON.stringify(params);
    if (!opts.force && sig === lastSavedSig) return;
    lastSavedSig = sig;
    api('bookshelf.progress', params).then((res) => {
      if (!opts.silent && res && !res.ok) {
        console.warn('[reader] 保存进度失败', res.error);
      }
    });
  }

  function scheduleProgressSave(immediate = false) {
    if (page.mode !== 'local' && page.mode !== 'online') return;
    if (page.mode === 'online' && page.shelfId == null) return;
    if (immediate) {
      if (saveTimer) {
        clearTimeout(saveTimer);
        saveTimer = null;
      }
      flushProgress();
      return;
    }
    if (saveTimer) return;
    saveTimer = setTimeout(() => {
      saveTimer = null;
      flushProgress();
    }, 2000);
  }

  function maybeMarkFinished() {
    if (page.mode !== 'local' || page.finishedMarked) return;
    if (page.format !== 'txt' && page.format !== 'epub' && page.format !== 'pdf') return;
    if ((page.progressState.percent || 0) < 99.9) return;
    if (!page.shelfItem || page.shelfItem.status === 'finished') return;
    page.finishedMarked = true;
    const item = page.shelfItem;
    item.status = 'finished';
    api('bookshelf.update', { id: item.id != null ? item.id : page.bookId, status: 'finished' }).then((res) => {
      if (res && res.ok) toast('已读完，已自动标记为「读完」', 'success');
    });
  }

  async function startSession(bookId, chapterIndex) {
    if (page.sessionId != null || page.sessionStarting || bookId == null) return;
    page.sessionStarting = true;
    const res = await api('bookshelf.session.start', {
      book_id: coerceId(bookId),
      chapter_index: Number(chapterIndex) || 0,
    });
    page.sessionStarting = false;
    if (page.destroyed) return;
    if (res && res.ok) {
      page.sessionId = res.session_id != null ? res.session_id : 'session';
      page.sessionStartedAt = Date.now();
    }
  }

  function endSession() {
    if (page.sessionId == null) return;
    const sid = page.sessionId;
    page.sessionId = null;
    page.sessionElapsed += Date.now() - (page.sessionStartedAt || Date.now());
    page.sessionStartedAt = 0;
    const seconds = Math.max(0, Math.round(page.sessionElapsed / 1000));
    const params = { session_id: coerceId(sid), seconds, chapter_index: 0 };
    if (page.mode === 'online') params.chapter_index = page.chapterIndex;
    api('bookshelf.session.end', params);
  }

  function saveReaderSettingsNow() {
    if (settingsTimer) {
      clearTimeout(settingsTimer);
      settingsTimer = null;
    }
    api('settings.update', {
      reader_theme: page.settings.theme,
      reader_font_size: page.settings.fontSize,
      reader_line_height: page.settings.lineHeight,
    });
  }

  function scheduleReaderSettingsSave() {
    if (settingsTimer) clearTimeout(settingsTimer);
    settingsTimer = setTimeout(() => {
      settingsTimer = null;
      saveReaderSettingsNow();
    }, 500);
  }

  /* ----------------------------- 阅读器回调 / 翻页 ----------------------------- */

  function handleReaderChange(state) {
    if (page.destroyed) return;
    const ps = page.progressState;
    ps.percent = clamp(state && state.percent != null ? state.percent : 0, 0, 100, 0);
    if (state && state.locator != null) ps.locator = String(state.locator);
    if (state && state.page_index != null) ps.page_index = Number(state.page_index) || 0;
    if (state && state.total_pages != null) ps.total_pages = Number(state.total_pages) || 0;
    if (state && state.char_offset != null) ps.char_offset = Number(state.char_offset) || 0;
    if (page.route === 'local' && page.format === 'txt') updateTxtChapterTitle();
    updateProgressUI();
    if (page.ready) {
      scheduleProgressSave();
      maybeMarkFinished();
    }
  }

  /** TXT：按当前字符偏移反查所在章节，更新顶栏章节名。 */
  function updateTxtChapterTitle() {
    const chapters = page.chapters || [];
    if (!chapters.length) return;
    const offset = page.progressState.char_offset || 0;
    let nearest = 0;
    for (let i = 0; i < chapters.length; i += 1) {
      if (chapters[i].start <= offset) nearest = i;
    }
    const title = chapters[nearest] ? chapters[nearest].title : '';
    if (title && title !== page.chapterTitle) {
      page.chapterTitle = title;
      updateHeading();
    }
  }

  function syncProgressFromReader() {
    const r = page.reader;
    if (!r) return;
    try {
      const st = typeof r.getState === 'function' ? r.getState() : { percent: page.progressState.percent, locator: page.progressState.locator };
      const ps = page.progressState;
      ps.percent = clamp(st.percent != null ? st.percent : 0, 0, 100, 0);
      if (st.locator != null) ps.locator = String(st.locator);
      if (st.page_index != null) ps.page_index = Number(st.page_index) || 0;
      if (st.total_pages != null) ps.total_pages = Number(st.total_pages) || 0;
      if (st.char_offset != null) ps.char_offset = Number(st.char_offset) || 0;
    } catch (_e) {
      /* ignore */
    }
    updateProgressUI();
  }

  /** 当前是「分页」还是「整本滚动」，决定翻页/菜单怎么走。 */
  function isScrolling() {
    return isScrollMode(page.settings.pageTurn) || page.mode === 'online' || page.format === 'epub' || page.format === 'pdf';
  }

  function turnIndicator(dir) {
    const stage = els.stage;
    if (!stage) return;
    stage.dataset.turning = dir;
    setTimeout(() => {
      delete stage.dataset.turning;
    }, 300);
  }

  /** 上一页 / 下一页（分页模式）。返回是否翻动成功。 */
  async function step(delta) {
    if (page.destroyed) return false;
    const dir = delta > 0 ? 'next' : 'prev';
    if (isScrolling()) {
      if (page.format === 'pdf' && page.reader) {
        const moved = delta > 0 ? await page.reader.next() : await page.reader.prev();
        if (moved) updateProgressUI();
        return !!moved;
      }
      if (page.format === 'epub' && page.reader) {
        const moved = delta > 0 ? await page.reader.next() : await page.reader.prev();
        if (moved) updateProgressUI();
        return !!moved;
      }
      // 上下滚动 / 在线章节：按视口高度滚动一屏
      const scroller = els.surface;
      if (!scroller || !scroller.scrollHeight) return false;
      const stepH = Math.max(120, scroller.clientHeight * 0.9);
      if (delta > 0) {
        if (scroller.scrollTop + scroller.clientHeight >= scroller.scrollHeight - 2) return false;
      } else if (scroller.scrollTop <= 0) return false;
      scroller.scrollTop += delta * stepH;
      return true;
    }
    if (!page.reader || typeof page.reader[delta > 0 ? 'next' : 'prev'] !== 'function') return false;
    turnIndicator(dir);
    // 动画：把当前页内容先复制一份当「上一页」，翻页后新内容由 reader 自己渲进 layer
    const current = els.layer.firstElementChild;
    const prev = current ? makeLayer(current.cloneNode(true)) : null;
    let moved;
    try {
      moved = await page.reader[delta > 0 ? 'next' : 'prev']();
    } catch (_e) {
      return false;
    }
    if (!moved) return false;
    const next = els.layer.firstElementChild;
    if (next && prev) {
      els.layer.innerHTML = '';
      els.layer.appendChild(next);
      await ensureTurn().play(prev, next, dir);
    }
    page.prevNode = next;
    return true;
  }

  /* ----------------------------- 本地文件 ----------------------------- */

  async function openLocal(bookId) {
    page.route = 'local';
    setMode('loading');
    showLoadingState('正在打开书籍…');
    let res;
    try {
      res = await api('bookshelf.get', { id: coerceId(bookId) });
    } catch (err) {
      showErrorState('无法打开这本书', (err && err.message) || '读取书架信息失败', {
        onRetry: () => openLocal(bookId),
      });
      return;
    }
    if (page.destroyed) return;
    if (!res || !res.ok || !res.item) {
      showErrorState('没有找到这本书', (res && res.error) || '书架里可能已经删除了这条记录。', {
        onRetry: () => openLocal(bookId),
      });
      return;
    }
    const item = res.item;
    page.shelfItem = item;
    page.bookId = item.id != null ? item.id : bookId;
    page.title = item.title || '未命名书籍';
    page.author = item.author || '';
    page.filePath = item.file_path || '';
    page.format = String(item.format || '').toLowerCase();
    if (!page.format) page.format = inferFormat(page.filePath);
    if (!page.filePath) {
      showErrorState('这本书没有关联本地文件', '请回到书架删除后，用「导入本地文件」重新指定文件路径。', {
        icon: '📄',
        onRetry: null,
      });
      return;
    }
    if (page.format && !['txt', 'epub', 'pdf'].includes(page.format)) {
      showErrorState('暂不支持这种文件格式', `当前只支持 TXT、EPUB、PDF，这本书的格式是 ${String(page.format).toUpperCase()}。`, {
        icon: '📄',
      });
      return;
    }
    updateHeading();
    startSession(page.bookId, 0);
    restoreBookmarks(bookmarkKeyOf('local', page.bookId));

    let file;
    try {
      file = await readLocalFile(page.filePath);
    } catch (err) {
      if (page.destroyed) return;
      showErrorState('读取文件失败', (err && err.message) || '无法读取本地文件，请确认文件仍然存在。', {
        icon: '📄',
        onRetry: () => openLocal(bookId),
      });
      return;
    }
    if (page.destroyed) return;
    const fmt = String((file && file.format) || page.format || '').toLowerCase();
    page.format = fmt;
    if (file && file.title && !page.title) page.title = file.title;
    if (!['txt', 'epub', 'pdf'].includes(fmt)) {
      showErrorState('暂不支持这种文件格式', '当前只支持 TXT、EPUB、PDF。', { icon: '📄' });
      return;
    }

    const prog = res.progress && typeof res.progress === 'object' ? res.progress : {};
    const progressLocator = prog.locator != null ? String(prog.locator) : '';
    const rawPct = prog.percent != null ? prog.percent : item.progress;
    const progressPercent = fromFraction(rawPct);
    const progressPageIndex = prog.page_index != null ? Number(prog.page_index) : item.page_index != null ? Number(item.page_index) : null;

    disposeReader();
    page.loadingChapter = false;
    page.ready = false;
    page.finishedMarked = item.status === 'finished';
    page.progressState = {
      percent: progressPercent || 0,
      locator: progressLocator,
      page_index: Number.isFinite(progressPageIndex) ? progressPageIndex : 0,
      total_pages: Number(prog.total_pages) || 0,
      char_offset: 0,
    };

    try {
      if (fmt === 'txt') {
        if (!file || typeof file.text !== 'string' || !file.text.trim()) {
          showErrorState('文件内容为空', '这个 TXT 文件里没有可显示的文字。', { icon: '📄', onRetry: () => openLocal(bookId) });
          return;
        }
        disposeReader();
        setMode('local');
        root.classList.add('rd-fmt-txt');
        els.layer.innerHTML = '';
        page.reader = new TxtReader(els.layer, {
          fontSize: page.settings.fontSize,
          lineHeight: page.settings.lineHeight,
          firstLineIndent: page.settings.indent,
          paraSpacing: page.settings.paraSpacing,
          alignment: page.settings.alignment,
          theme: page.settings.theme,
          onChange: handleReaderChange,
          onTurn: (dir) => turnIndicator(dir),
        });
        const offsetMatch = /^(?:offset:)?(\d+)$/.exec(progressLocator);
        const numericLocator = offsetMatch ? Number(offsetMatch[1]) : null;
        page.reader.setText(file.text, {
          locator: numericLocator,
          percent: progressPercent,
        });
        page.reader.setScrollMode(isScrollMode(page.settings.pageTurn));
        page.ready = true;
        page.progressState.page_index = page.reader.getState().page_index || 0;
        page.progressState.total_pages = page.reader.getState().total_pages || 0;
        page.chapters = page.reader.getChapters ? page.reader.getChapters() : [];
        page.totalChapters = page.chapters.length;
        updateTxtChapterTitle();
        syncProgressFromReader();
        updateControlVisibility();
        updateHeading();
        maybeMarkFinished();
      } else if (fmt === 'epub') {
        if (!file || !file.base64) {
          showErrorState('EPUB 文件内容为空', '没有读到 EPUB 数据，请确认文件完整。', {
            icon: '📄',
            onRetry: () => openLocal(bookId),
          });
          return;
        }
        disposeReader();
        setMode('loading');
        const loadingEl = document.createElement('div');
        loadingEl.className = 'rd-state';
        loadingEl.style.cssText = 'height:100%;';
        loadingEl.innerHTML =
          '<div class="rd-spinner" aria-hidden="true"></div><h2>正在解析 EPUB…</h2><p>首次打开会生成位置索引，稍等片刻。</p>';
        els.layer.appendChild(loadingEl);
        const epubHost = document.createElement('div');
        epubHost.style.cssText = 'position:absolute;inset:0;';
        els.layer.appendChild(epubHost);
        const epubReader = new EpubReader(epubHost, {
          fontSize: page.settings.fontSize,
          lineHeight: page.settings.lineHeight,
          theme: page.settings.theme,
          onChange: handleReaderChange,
        });
        page.reader = epubReader;
        try {
          await epubReader.open(file.base64, { locator: progressLocator, percent: progressPercent });
        } catch (err) {
          if (page.destroyed) return;
          showErrorState('EPUB 打开失败', (err && err.message) || '文件可能已损坏，或不是有效的 EPUB。', {
            icon: '📄',
            onRetry: () => openLocal(bookId),
          });
          return;
        }
        if (page.destroyed) return;
        loadingEl.remove();
        setMode('local');
        page.ready = true;
        syncProgressFromReader();
        updateControlVisibility();
        updateHeading();
        maybeMarkFinished();
        // 工具栏/TTS 条显示后正文区域高度会变化，等布局稳定后让 EPUB 重新排版
        requestAnimationFrame(() => {
          if (!page.destroyed && page.reader === epubReader) epubReader.resize();
        });
        setTimeout(() => {
          if (!page.destroyed && page.reader === epubReader) epubReader.resize();
        }, 80);
      } else if (fmt === 'pdf') {
        if (!file || !file.base64) {
          showErrorState('PDF 文件内容为空', '没有读到 PDF 数据，请确认文件完整。', {
            icon: '📄',
            onRetry: () => openLocal(bookId),
          });
          return;
        }
        disposeReader();
        setMode('loading');
        const loadingEl = document.createElement('div');
        loadingEl.className = 'rd-state';
        loadingEl.style.cssText = 'height:100%;';
        loadingEl.innerHTML = '<div class="rd-spinner" aria-hidden="true"></div><h2>正在解析 PDF…</h2><p>加载完成后即可翻页阅读。</p>';
        els.layer.appendChild(loadingEl);
        const pdfHost = document.createElement('div');
        pdfHost.style.cssText = 'position:absolute;inset:0;';
        els.layer.appendChild(pdfHost);
        const pdfReader = new PdfReader(pdfHost, {
          theme: page.settings.theme,
          onChange: handleReaderChange,
        });
        page.reader = pdfReader;
        try {
          await pdfReader.open(file.base64, {
            page_index: progressPageIndex != null && Number.isFinite(progressPageIndex) ? progressPageIndex : null,
            locator: progressLocator,
            percent: progressPercent,
          });
        } catch (err) {
          if (page.destroyed) return;
          showErrorState('PDF 打开失败', (err && err.message) || '文件可能已损坏，或不是有效的 PDF。', {
            icon: '📄',
            onRetry: () => openLocal(bookId),
          });
          return;
        }
        if (page.destroyed) return;
        loadingEl.remove();
        setMode('local');
        page.ready = true;
        syncProgressFromReader();
        updateControlVisibility();
        updateHeading();
        maybeMarkFinished();
      }
    } catch (err) {
      if (page.destroyed) return;
      showErrorState('打开文件失败', (err && err.message) || '阅读器初始化失败。', {
        icon: '⚠️',
        onRetry: () => openLocal(bookId),
      });
    }
  }

  /* ----------------------------- 在线章节 ----------------------------- */

  function renderArticle(title, paragraphs) {
    const wrap = document.createElement('div');
    wrap.className = 'rd-online-wrap';
    wrap.innerHTML = `
      <article class="rd-online-article">
        <h1 data-role="chapter-title">${esc(title || '')}</h1>
        <div class="rd-online-body" data-role="chapter-body"></div>
      </article>
      <div class="rd-online-nav">
        <button type="button" class="rd-btn" data-action="prev-chapter">‹ 上一章</button>
        <button type="button" class="rd-btn" data-action="next-chapter">下一章 ›</button>
      </div>`;
    const body = wrap.querySelector('[data-role="chapter-body"]');
    const frag = document.createDocumentFragment();
    for (const text of paragraphs) {
      const p = document.createElement('p');
      p.textContent = text;
      frag.appendChild(p);
    }
    if (!paragraphs.length) {
      const p = document.createElement('p');
      p.style.textIndent = '0';
      p.style.color = 'var(--rd-muted)';
      p.textContent = '（本章没有正文内容）';
      frag.appendChild(p);
    }
    body.appendChild(frag);
    mountNode(wrap);
    try {
      els.surface.scrollTop = 0;
    } catch (_e) {
      /* ignore */
    }
  }
  async function loadChapter(index, opts = {}) {
    if (page.destroyed || page.route !== 'online') return false;
    const target = Math.max(0, Number(index) || 0);
    if (page.loadingChapter) return false;
    if (page.totalChapters > 0 && target >= page.totalChapters) {
      if (!opts.silent) toast('已经是最后一章了', 'info');
      page.chapterAtEnd = true;
      return false;
    }
    if (!opts.fromTts && page.tts && page.tts.isActive()) {
      try {
        await page.tts.stop();
      } catch (_e) {
        /* ignore */
      }
    }
    page.loadingChapter = true;
    if (opts.initial) showLoadingState(target === 0 ? '正在加载章节…' : `正在加载第 ${target + 1} 章…`);
    const res = await api('sources.content', {
      source_id: page.sourceId,
      book_url: page.bookUrl,
      chapter_index: target,
    });
    if (page.destroyed) return false;
    if (!res || !res.ok) {
      page.loadingChapter = false;
      page.ready = false;
      const errorMsg = (res && res.error) || '加载章节失败';
      if (opts.initial) {
        showErrorState('章节加载失败', errorMsg, { icon: '📡', onRetry: () => openOnline() });
      } else if (isLastChapterError(errorMsg)) {
        page.chapterAtEnd = true;
        toast('已经是最后一章了', 'info');
      } else {
        toast(errorMsg, 'error');
      }
      return false;
    }
    const actualIndex = res.chapter_index != null && Number.isFinite(Number(res.chapter_index)) ? Number(res.chapter_index) : target;
    const paragraphs = contentToParagraphs(res.content || '');
    const tocTitle = page.chapters[actualIndex] && page.chapters[actualIndex].title;
    const title = (res.title && String(res.title).trim()) || tocTitle || `第 ${actualIndex + 1} 章`;
    page.chapterIndex = actualIndex;
    page.chapterTitle = title;
    page.paragraphs = paragraphs;
    page.currentText = paragraphs.join('\n');
    page.chapterAtEnd = false;
    page.loadingChapter = false;
    page.ready = true;

    renderArticle(title, paragraphs);
    setMode('online');
    updateHeading();
    updateControlVisibility();
    if (page.shelfId != null) {
      page.progressState.percent = onlinePercent();
      scheduleProgressSave();
    } else {
      updateProgressUI();
    }
    startSession(page.shelfId, page.chapterIndex);
    return true;
  }

  async function findShelfEntry() {
    if (page.shelfId != null) return page.shelfItem;
    try {
      const res = await api('bookshelf.list', {});
      if (!res || !res.ok) return null;
      const items = Array.isArray(res.items) ? res.items : [];
      const match = items.find((it) => {
        if (!it) return false;
        if (String(it.source_id || '') !== String(page.sourceId)) return false;
        if (sameBookUrl(it.source_url, page.bookUrl)) return true;
        const key = String(it.book_key || '');
        return (
          (key && key === onlineBookKey(page.sourceId, page.bookUrl)) ||
          key === `${page.sourceId}:${page.bookUrl}` ||
          key === `${page.sourceId}|${page.bookUrl}`
        );
      });
      if (match) {
        page.shelfItem = match;
        page.shelfId = match.id;
        if (!page.title) page.title = match.title || '';
        if (!page.totalChapters && match.total_chapters) page.totalChapters = Number(match.total_chapters) || 0;
        if (match.progress != null && Number(match.progress) > 0) page.progressState.percent = fromFraction(match.progress);
        updateHeading();
        updateProgressUI();
        if (page.mode === 'online') scheduleProgressSave();
        return match;
      }
    } catch (_e) {
      /* ignore */
    }
    return null;
  }

  async function loadOnlineMeta() {
    api('sources.book_info', { source_id: page.sourceId, book_url: page.bookUrl }).then((res) => {
      if (page.destroyed || !res || !res.ok) return;
      const info = res.book && typeof res.book === 'object' ? res.book : res;
      page.bookInfo = info;
      if (page.shelfItem && !page.shelfItem.title && info && (info.name || info.title)) {
        page.shelfItem.title = info.name || info.title;
      }
      updateHeading();
    });
    api('sources.toc', { source_id: page.sourceId, book_url: page.bookUrl }).then((res) => {
      if (page.destroyed || !res || !res.ok) return;
      const chapters = Array.isArray(res.chapters) ? res.chapters : Array.isArray(res.items) ? res.items : [];
      page.chapters = chapters;
      page.totalChapters = chapters.length;
      updateHeading();
      if (page.mode === 'online' && page.shelfId != null) scheduleProgressSave();
    });
    findShelfEntry().then((match) => {
      if (page.destroyed) return;
      if (match) startSession(match.id, page.chapterIndex);
      restoreBookmarks(bookmarkKeyOf('online', page.sourceId, page.bookUrl));
    });
  }

  async function openOnline() {
    if (!page.sourceId || !page.bookUrl) {
      showErrorState('缺少在线章节参数', '在线阅读需要同时提供书源 ID 和书籍地址，请从书源搜索或书架重新进入。', {
        icon: '📡',
        onRetry: null,
      });
      return;
    }
    page.route = 'online';
    page.mode = 'loading';
    showLoadingState('正在加载章节…');
    loadOnlineMeta();
    await loadChapter(page.chapterIndex, { initial: true });
  }

  async function goChapter(delta) {
    if (page.route !== 'online' || page.loadingChapter) return;
    const target = page.chapterIndex + delta;
    if (target < 0) {
      toast('已经是第一章了', 'info');
      return;
    }
    const total = page.totalChapters || page.chapters.length || 0;
    if (total > 0 && target >= total) {
      page.chapterAtEnd = true;
      toast('已经是最后一章了', 'info');
      return;
    }
    await loadChapter(target);
  }

  async function addToShelf() {
    if (page.route !== 'online' || page.mode !== 'online') return;
    if (page.addingShelf) return;
    if (page.shelfId != null) {
      toast('这本书已经在书架里了', 'info');
      return;
    }
    page.addingShelf = true;
    let info = page.bookInfo;
    if (!info) {
      try {
        const r = await api('sources.book_info', { source_id: page.sourceId, book_url: page.bookUrl });
        if (r && r.ok) {
          info = r.book && typeof r.book === 'object' ? r.book : r;
          page.bookInfo = info;
        }
      } catch (_e) {
        /* ignore */
      }
    }
    if (page.destroyed) return;
    const infoObj = info || {};
    const title = infoObj.name || infoObj.title || (page.shelfItem && page.shelfItem.title) || page.chapterTitle || '在线书籍';
    const chaptersCount = page.totalChapters || page.chapters.length || 0;
    const params = {
      title,
      author: infoObj.author || '',
      cover: infoObj.cover || '',
      category: infoObj.kind || infoObj.category || '',
      format: 'online',
      source_id: page.sourceId,
      source_url: page.bookUrl,
      key: onlineBookKey(page.sourceId, page.bookUrl),
      total_chapters: chaptersCount,
    };
    const res = await api('bookshelf.add', params);
    page.addingShelf = false;
    if (!res || !res.ok) {
      toast((res && res.error) || '加入书架失败', 'error');
      return;
    }
    const item = res.item || params;
    page.shelfItem = item;
    page.shelfId = item.id != null ? item.id : 'added';
    toast(`已将《${title}》加入书架`, 'success');
    updateHeading();
    page.progressState.percent = onlinePercent();
    flushProgress({ force: true });
    if (item.id != null) startSession(item.id, page.chapterIndex);
  }

  /* ----------------------------- 浮层（设置 / 目录 / 进度 / 书签 / 听书） ----------------------------- */

  function closeSheet() {
    if (!activeSheet) return;
    const s = activeSheet;
    activeSheet = null;
    if (s.onKey) document.removeEventListener('keydown', s.onKey, true);
    if (s.el && s.el.parentNode) s.el.parentNode.removeChild(s.el);
  }

  function openSheet({ title, bodyHtml = '', footHtml = '', width = 520, onReady = null }) {
    closeSheet();
    const backdrop = document.createElement('div');
    backdrop.className = 'rd-sheet-backdrop';
    backdrop.setAttribute('data-db-modal', '1');
    backdrop.innerHTML = `
      <div class="rd-sheet" role="dialog" aria-modal="true" aria-label="${esc(title)}" style="max-width:${width}px">
        <div class="rd-sheet-head">
          <h3>${esc(title)}</h3>
          <button type="button" class="rd-sheet-close" data-sheet-close aria-label="关闭">×</button>
        </div>
        <div class="rd-sheet-body" data-role="sheet-body">${bodyHtml}</div>
        ${footHtml ? `<div class="rd-sheet-foot">${footHtml}</div>` : ''}
      </div>`;
    const onKey = (e) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        closeSheet();
      }
    };
    document.addEventListener('keydown', onKey, true);
    backdrop.addEventListener('mousedown', (e) => {
      if (e.target === backdrop) closeSheet();
    });
    backdrop.querySelectorAll('[data-sheet-close]').forEach((b) => b.addEventListener('click', closeSheet));
    document.body.appendChild(backdrop);
    activeSheet = { el: backdrop, onKey };
    if (typeof onReady === 'function') onReady(backdrop);
    return backdrop;
  }

  /* ---- 目录 ---- */

  function tocRows() {
    const list = [];
    if (page.route === 'online' && page.chapters.length) {
      let counter = 0;
      for (const ch of page.chapters) {
        if (!ch || typeof ch !== 'object') continue;
        const index = ch.index != null && Number.isFinite(Number(ch.index)) ? Number(ch.index) : list.length;
        const isVolume = !!ch.is_volume;
        if (!isVolume) counter += 1;
        list.push({
          label: ch.title || `第 ${index + 1} 章`,
          num: isVolume ? '' : String(counter),
          active: !isVolume && index === page.chapterIndex,
          volume: isVolume,
          onSelect: isVolume ? null : () => loadChapter(index),
        });
      }
    } else if (page.route === 'local' && page.format === 'txt' && page.reader && page.reader.getChapters) {
      const chs = page.reader.getChapters() || [];
      const curIdx = typeof page.reader.getCurrentChapterIndex === 'function'
        ? page.reader.getCurrentChapterIndex()
        : -1;
      for (let i = 0; i < chs.length; i += 1) {
        list.push({
          label: chs[i].title || `第 ${i + 1} 章`,
          num: String(i + 1),
          active: i === curIdx,
          volume: false,
          onSelect: () => page.reader.goToChapter(i),
        });
      }
    } else if (page.route === 'local' && page.format === 'epub' && page.reader && typeof page.reader.getToc === 'function') {
      const toc = page.reader.getToc() || [];
      for (let i = 0; i < toc.length; i += 1) {
        const t = toc[i] || {};
        list.push({
          label: t.label || `章节 ${i + 1}`,
          num: String(i + 1),
          active: false,
          volume: false,
          level: t.level || 0,
          onSelect: t.href ? () => page.reader.goTo(t.href).then(() => syncProgressFromReader()) : null,
        });
      }
    }
    return list;
  }

  function openToc() {
    const rows = tocRows();
    openSheet({
      title: '目录',
      width: 480,
      bodyHtml: `<div class="rd-toc-search"><input type="search" data-role="toc-search" placeholder="搜索章节…" autocomplete="off" /></div><div class="rd-toc-list" data-role="toc-list"></div>`,
      onReady: (backdrop) => {
        const list = backdrop.querySelector('[data-role="toc-list"]');
        const input = backdrop.querySelector('[data-role="toc-search"]');
        function draw(filter) {
          const q = String(filter || '').trim().toLowerCase();
          const shown = rows.filter((r) => (q ? r.label.toLowerCase().includes(q) : true));
          if (!shown.length) {
            list.innerHTML = `<div class="rd-toc-empty">${q ? '没有匹配的章节' : '这本书暂时没有可用的目录。'}</div>`;
            return;
          }
          list.innerHTML = shown
            .map((r) => {
              const idx = rows.indexOf(r);
              return `<button type="button" class="rd-toc-item${r.active ? ' active' : ''}${r.volume ? ' volume' : ''}" data-toc-idx="${idx}"${
                r.level ? ` style="padding-left:${10 + Math.min(3, r.level) * 14}px"` : ''
              }><span class="rd-toc-idx">${esc(r.num)}</span><span class="rd-toc-label">${esc(r.label)}</span></button>`;
            })
            .join('');
        }
        draw('');
        input.addEventListener('input', () => draw(input.value));
        list.addEventListener('click', (e) => {
          const btn = e.target.closest('[data-toc-idx]');
          if (!btn) return;
          const r = rows[Number(btn.getAttribute('data-toc-idx'))] || null;
          if (!r || !r.onSelect) return;
          closeSheet();
          r.onSelect();
        });
      },
    });
  }

  /* ---- 进度 ---- */

  function openProgressSheet() {
    const ui = page.progressUI || { percent: 0, pageText: '', time: '00:00' };
    openSheet({
      title: '进度',
      width: 420,
      bodyHtml: `
        <div class="rd-prog-line"><span>位置</span><b>${esc(ui.pageText || '—')}</b></div>
        <div class="rd-prog-line"><span>全书进度</span><b>${ui.percent}%</b></div>
        <div class="rd-prog-line"><span>本次阅读</span><b>${esc(ui.time)}</b></div>
        <input type="range" min="0" max="100" step="0.5" value="${ui.percent}" data-role="prog-range" style="width:100%;accent-color:var(--rd-accent);" aria-label="调整进度" />
        <p class="rd-orient-note" style="padding:8px 0 0">拖动滑块可跳转到对应进度位置。</p>`,
      onReady: (backdrop) => {
        const range = backdrop.querySelector('[data-role="prog-range"]');
        if (!range) return;
        range.addEventListener('input', () => {
          const pct = Number(range.value) || 0;
          if (page.route === 'online') {
            const total = page.totalChapters || page.chapters.length || 0;
            if (!total) return;
            const idx = Math.min(total - 1, Math.max(0, Math.round((pct / 100) * total) - 1));
            loadChapter(idx);
          } else if (page.format === 'txt' && page.reader) {
            const total = page.reader.getTotalPages ? page.reader.getTotalPages() : 0;
            if (!total) return;
            page.reader.goToPage(Math.min(total - 1, Math.max(0, Math.round((pct / 100) * total) - 1)));
          } else if (page.format === 'pdf' && page.reader) {
            const total = page.reader.getTotalPages ? page.reader.getTotalPages() : 0;
            if (!total) return;
            page.reader.goToPage(Math.min(total - 1, Math.max(0, Math.round((pct / 100) * total) - 1))).catch(() => {});
          }
        });
      },
    });
  }

  /* ---- 书签 ---- */

  function currentBookmarkMeta() {
    const ui = page.progressUI || { percent: 0, pageText: '', time: '00:00' };
    return {
      percent: ui.percent,
      pageText: ui.pageText,
      locator: page.progressState.locator || '',
      page_index: page.progressState.page_index || 0,
      total_pages: page.progressState.total_pages || 0,
      chapter: page.chapterTitle || '',
    };
  }

  function toggleBookmark() {
    const key = bookmarkKeyOf(page.route === 'online' ? 'online' : 'local', page.bookId, page.sourceId, page.bookUrl);
    const ui = page.progressUI || { percent: 0, pageText: '' };
    if (page.bookmarked) {
      page.bookmarks = page.bookmarks.filter((b) => b.id !== page.bookmarkId);
      page.bookmarked = false;
      page.bookmarkId = null;
      saveBookmarks(key, page.bookmarks);
      toast('已移除书签', 'success');
    } else {
      const meta = currentBookmarkMeta();
      const bm = {
        id: `bm-${Date.now()}`,
        title: meta.pageText || `第 ${meta.percent}%`,
        percent: meta.percent,
        locator: meta.locator,
        page_index: meta.page_index,
        total_pages: meta.total_pages,
        chapter: meta.chapter,
        created_at: Date.now(),
      };
      page.bookmarks = [bm, ...page.bookmarks].slice(0, 300);
      page.bookmarked = true;
      page.bookmarkId = bm.id;
      saveBookmarks(key, page.bookmarks);
      toast('已添加书签', 'success');
    }
    updateBookmarkUI();
  }

  function restoreBookmarks(key) {
    page.bookmarks = loadBookmarks(key);
    page.bookmarked = false;
    page.bookmarkId = null;
    updateBookmarkUI();
  }

  function updateBookmarkUI() {
    const btn = root.querySelector('[data-action="bookmark"]');
    if (!btn) return;
    btn.classList.toggle('active', !!page.bookmarked);
    btn.querySelector('.rd-menu-ico').textContent = page.bookmarked ? '★' : '☆';
  }

  function jumpToBookmark(bm) {
    if (!bm) return;
    if (page.route === 'online') {
      closeSheet();
      return;
    }
    if (page.format === 'txt' && page.reader) {
      if (bm.page_index != null && page.reader.goToPage) page.reader.goToPage(bm.page_index);
      else if (bm.locator) page.reader.goToChar(Number(bm.locator) || 0);
    } else if (page.format === 'pdf' && page.reader) {
      page.reader.goToPage(bm.page_index || 0).catch(() => {});
    }
    closeSheet();
  }

  function openBookmarks() {
    const rows = page.bookmarks.slice();
    openSheet({
      title: '书签',
      width: 440,
      bodyHtml: rows.length
        ? `<div class="rd-toc-list">${rows
            .map(
              (b) => `
              <button type="button" class="rd-bm-item" data-bm="${esc(b.id)}">
                <span class="rd-bm-title">${esc(b.title || '书签')}</span>
                <span class="rd-bm-meta">${b.chapter ? esc(b.chapter) : `${b.percent || 0}%`}</span>
              </button>`,
            )
            .join('')}</div>`
        : '<div class="rd-toc-empty">还没有书签，阅读时在设置面板里点「书签」即可添加当前位置。</div>',
      onReady: (backdrop) => {
        backdrop.addEventListener('click', (e) => {
          const btn = e.target.closest('[data-bm]');
          if (!btn) return;
          const bm = page.bookmarks.find((x) => x.id === btn.getAttribute('data-bm'));
          jumpToBookmark(bm);
        });
      },
    });
  }

  /* ---- 夜间 / 设置 ---- */

  function toggleNight() {
    page.settings.theme = page.settings.theme === 'dark' || page.settings.theme === 'black' ? 'warm' : 'dark';
    applyTheme();
    applyToReader();
    scheduleReaderSettingsSave();
    toast(page.settings.theme === 'warm' ? '已切换到日间主题' : '已切换到夜间主题', 'info');
  }

  function segHtml(rows, activeKey, name) {
    return `<div class="rd-seg" role="group">${rows
      .map((r) => `<button type="button" data-seg="${name}" data-value="${esc(r.id)}" class="${r.id === activeKey ? 'active' : ''}">${esc(r.label)}</button>`)
      .join('')}</div>`;
  }

  function openReaderSettings() {
    const s = page.settings;
    const swatches = Object.keys(READER_THEMES)
      .map((k) => READER_THEMES[k])
      .filter((t) => ['white', 'warm', 'sepia', 'green', 'grey', 'dark', 'black'].includes(t.name));
    const bodyHtml = `
      <div class="rd-set-row">
        <span class="rd-set-key">字号</span>
        <span class="rd-set-val">
          <input type="range" min="${FONT_MIN}" max="${FONT_MAX}" step="1" value="${s.fontSize}" data-set="fontSize" aria-label="字号" />
          <output data-role="val-fontSize">${s.fontSize}</output>
        </span>
      </div>
      <div class="rd-set-row">
        <span class="rd-set-key">行距</span>
        <span class="rd-set-val">
          <input type="range" min="${LINE_MIN}" max="${LINE_MAX}" step="0.1" value="${s.lineHeight}" data-set="lineHeight" aria-label="行距" />
          <output data-role="val-lineHeight">${Number(s.lineHeight).toFixed(1)}</output>
        </span>
      </div>
      <div class="rd-set-row">
        <span class="rd-set-key">段距</span>
        <span class="rd-set-val">
          <input type="range" min="${PARA_MIN}" max="${PARA_MAX}" step="0.05" value="${s.paraSpacing}" data-set="paraSpacing" aria-label="段间距" />
          <output data-role="val-paraSpacing">${Number(s.paraSpacing).toFixed(2)}</output>
        </span>
      </div>
      <div class="rd-set-row">
        <span class="rd-set-key">页边距</span>
        <span class="rd-set-val">
          <input type="range" min="${MARGIN_MIN}" max="${MARGIN_MAX}" step="0.5" value="${s.margin}" data-set="margin" aria-label="页边距" />
          <output data-role="val-margin">${Number(s.margin).toFixed(1)}</output>
        </span>
      </div>
      <div class="rd-set-row">
        <span class="rd-set-key">首行缩进</span>
        <span class="rd-set-val">
          <input type="range" min="0" max="4" step="0.5" value="${s.indent}" data-set="indent" aria-label="首行缩进" />
          <output data-role="val-indent">${Number(s.indent).toFixed(1)} em</output>
        </span>
      </div>
      <div class="rd-set-row">
        <span class="rd-set-key">对齐</span>
        <span class="rd-set-val">${segHtml(
          [
            { id: 'left', label: '左对齐' },
            { id: 'justify', label: '两端对齐' },
            { id: 'center', label: '居中' },
          ],
          s.alignment,
          'alignment',
        )}</span>
      </div>
      <div class="rd-set-row">
        <span class="rd-set-key">背景</span>
        <span class="rd-set-val">
          <span class="rd-swatches">
            ${swatches
              .map(
                (t) =>
                  `<button type="button" class="rd-swatch${t.name === s.theme ? ' active' : ''}" data-set="theme" data-value="${t.name}" style="background:${t.bg}" title="${esc(t.label)}" aria-label="${esc(t.label)}"></button>`,
              )
              .join('')}
          </span>
          <output data-role="val-theme">${esc(s.theme)}</output>
        </span>
      </div>
      <div class="rd-set-row">
        <span class="rd-set-key">文字颜色</span>
        <span class="rd-set-val">
          <span class="rd-swatches">
            <button type="button" class="rd-swatch-ink${!s.ink ? ' active' : ''}" data-set="ink" data-value="" title="跟随背景" aria-label="跟随背景">
              <span style="display:block;width:100%;height:100%;border-radius:50%;background:repeating-conic-gradient(#999 0 25%,#fff 0 50%) 50%/10px 10px"></span>
            </button>
            ${['#25322A', '#1F1F1F', '#5B4636', '#2E3A2B'].map((c) => `<button type="button" class="rd-swatch-ink${s.ink === c ? ' active' : ''}" data-set="ink" data-value="${c}" style="background:${c}" title="${c}" aria-label="文字颜色 ${c}"></button>`).join('')}
          </span>
        </span>
      </div>
      <div class="rd-set-row">
        <span class="rd-set-key">亮度</span>
        <span class="rd-set-val">
          <input type="range" min="${BRIGHT_MIN}" max="${BRIGHT_MAX}" step="0.05" value="${s.brightness}" data-set="brightness" aria-label="亮度" />
          <output data-role="val-brightness">${Math.round(Number(s.brightness) * 100)}%</output>
        </span>
      </div>
      <div class="rd-set-row">
        <span class="rd-set-key">翻页方式</span>
        <span class="rd-set-val">${segHtml(PAGE_TURN_MODES, s.pageTurn, 'pageTurn')}</span>
      </div>
      <div class="rd-set-row">
        <span class="rd-set-key">自动阅读</span>
        <span class="rd-set-val">
          <input type="range" min="${AUTO_MIN}" max="${AUTO_MAX}" step="0.5" value="${s.autoSpeed}" data-set="autoSpeed" aria-label="自动阅读速度" />
          <output data-role="val-autoSpeed">${Number(s.autoSpeed).toFixed(1)} 秒/页</output>
        </span>
      </div>
      <div class="rd-set-row">
        <span class="rd-set-key">书签</span>
        <span class="rd-set-val">
          <button type="button" class="rd-btn" data-set-act="bookmark">${page.bookmarked ? '★ 已添加书签' : '☆ 添加书签'}</button>
          <button type="button" class="rd-btn" data-set-act="bookmarks">书签列表（${page.bookmarks.length}）</button>
        </span>
      </div>
      <p class="rd-orient-note">提示：桌面端请横屏或最大化窗口阅读；点屏幕左 1/3 上一页、右 1/3 下一页、中间呼出菜单；← / → 或 PageUp / PageDown 翻页，Esc 收起菜单，F11 全屏。</p>`;

    openSheet({
      title: '阅读设置',
      width: 520,
      bodyHtml,
      onReady: (backdrop) => {
        const out = (name, val) => {
          const el = backdrop.querySelector(`[data-role="val-${name}"]`);
          if (el) el.textContent = val;
        };
        const fmt = { fontSize: (v) => v, lineHeight: (v) => Number(v).toFixed(1), paraSpacing: (v) => Number(v).toFixed(2), margin: (v) => Number(v).toFixed(1), indent: (v) => `${Number(v).toFixed(1)} em`, brightness: (v) => `${Math.round(Number(v) * 100)}%`, autoSpeed: (v) => `${Number(v).toFixed(1)} 秒/页` };
        backdrop.querySelectorAll('input[data-set]').forEach((input) => {
          input.addEventListener('input', () => {
            const key = input.getAttribute('data-set');
            const value = Number(input.value);
            page.settings[key] = value;
            out(key, fmt[key] ? fmt[key](value) : value);
            if (key === 'pageTurn') return;
            if (key === 'autoSpeed') {
              applyAutoSpeed();
              return;
            }
            applyTheme();
            applyToReader();
            if (['fontSize', 'lineHeight', 'paraSpacing', 'indent', 'alignment'].includes(key)) scheduleReaderSettingsSave();
          });
        });
        backdrop.querySelectorAll('[data-set="theme"]').forEach((btn) => {
          btn.addEventListener('click', () => {
            const theme = btn.getAttribute('data-value');
            if (!READER_THEMES[theme]) return;
            page.settings.theme = theme;
            backdrop.querySelectorAll('.rd-swatch').forEach((b) => b.classList.toggle('active', b.getAttribute('data-value') === theme));
            out('theme', READER_THEMES[theme].label);
            applyTheme();
            applyToReader();
            scheduleReaderSettingsSave();
          });
        });
        backdrop.querySelectorAll('[data-set="ink"]').forEach((btn) => {
          btn.addEventListener('click', () => {
            page.settings.ink = btn.getAttribute('data-value') || '';
            backdrop.querySelectorAll('.rd-swatch-ink').forEach((b) => b.classList.toggle('active', b === btn));
            applyTheme();
            applyToReader();
          });
        });
        backdrop.querySelectorAll('.rd-seg [data-value]').forEach((btn) => {
          btn.addEventListener('click', () => {
            const name = btn.getAttribute('data-seg');
            const value = btn.getAttribute('data-value');
            page.settings[name] = value;
            backdrop.querySelectorAll(`.rd-seg [data-seg="${name}"]`).forEach((b) => b.classList.toggle('active', b === btn));
            if (name === 'pageTurn') {
              applyTheme();
              updateControlVisibility();
              return;
            }
            applyTheme();
            applyToReader();
            scheduleReaderSettingsSave();
          });
        });
        // 书签：添加/移除当前位置，或打开书签列表
        backdrop.querySelectorAll('[data-set-act]').forEach((btn) => {
          btn.addEventListener('click', () => {
            const act = btn.getAttribute('data-set-act');
            if (act === 'bookmark') {
              toggleBookmark();
              btn.textContent = page.bookmarked ? '★ 已添加书签' : '☆ 添加书签';
            } else if (act === 'bookmarks') {
              closeSheet();
              openBookmarks();
            }
          });
        });
      },
    });
  }

  function applyAutoSpeed() {
    stopAuto();
    if (page.settings.autoSpeed > 0 && page.ready) startAuto();
  }

  /* ---- 听书浮层 ---- */

  function updateTtsUi(state) {
    const s = (state && state.state) || 'idle';
    page.ttsState = s;
    const label = TTS_STATE_LABELS[s] || '未播放';
    const btn = root.querySelector('[data-action="tts"]');
    if (btn) btn.classList.toggle('active', s === 'speaking' || s === 'paused');
    const status = root.querySelector('[data-role="tts-status"]');
    if (status) status.textContent = `语音朗读 · ${label}`;
  }

  function renderVoices() {
    const tts = page.tts;
    const current = (tts && tts.settings.voice) || page.settings.ttsVoice || '';
    const voices = (tts && tts.voices) || page.voices || [];
    const list = voices.slice();
    if (current && !list.some((v) => v.id === current)) list.unshift({ id: current, name: current, lang: '' });
    const select = root.querySelector('[data-role="tts-voice"]');
    if (!select) return;
    select.innerHTML =
      '<option value="">默认音色</option>' +
      list.map((v) => `<option value="${esc(v.id)}">${esc(v.name)}${v.lang ? ` · ${esc(v.lang)}` : ''}</option>`).join('');
    select.value = current || '';
    if (select.value !== (current || '')) select.value = '';
  }

  async function handleTtsPlay() {
    if (page.mode !== 'local' && page.mode !== 'online') {
      toast('当前没有可朗读的内容', 'info');
      return;
    }
    if (page.loadingChapter) {
      toast('章节还在加载中，请稍候', 'info');
      return;
    }
    let items = [];
    if (page.mode === 'online') {
      if (!page.currentText.trim()) {
        toast('当前章节没有可朗读的文字', 'info');
        return;
      }
      items = [{ chapter_index: page.chapterIndex, title: page.chapterTitle || `第 ${page.chapterIndex + 1} 章`, text: page.currentText }];
    } else if (page.reader) {
      if (page.format === 'txt') {
        const full = page.reader.getText ? page.reader.getText() : '';
        const st = page.reader.getState ? page.reader.getState() : {};
        const offset = Number(st.char_offset) || 0;
        const text = full.slice(offset);
        if (!text.trim()) {
          toast('后面已经没有可朗读的文字了', 'info');
          return;
        }
        items = [{ chapter_index: 0, title: page.title || '正文', text }];
      } else if (page.format === 'epub') {
        const text = page.reader.getCurrentText ? page.reader.getCurrentText() : '';
        if (!text.trim()) {
          toast('当前页面没有可朗读的文字', 'info');
          return;
        }
        items = [{ chapter_index: 0, title: page.chapterTitle || page.title || '正文', text }];
      } else if (page.format === 'pdf') {
        let text = '';
        try {
          text = await page.reader.getCurrentPageText();
        } catch (_e) {
          text = '';
        }
        if (!text.trim()) {
          toast('当前页没有可朗读的文字（可能是扫描版 PDF）', 'info');
          return;
        }
        const idx = page.reader.getPageIndex ? page.reader.getPageIndex() : 0;
        items = [{ chapter_index: idx, title: `${page.title || 'PDF'} · 第 ${idx + 1} 页`, text }];
      }
    }
    if (!items.length) {
      toast('当前没有可朗读的内容', 'info');
      return;
    }
    const payload = {
      items,
      voice: page.settings.ttsVoice || '',
      rate: page.settings.ttsRate || 180,
      auto_next: page.settings.ttsAutoNext !== false,
    };
    if (page.mode === 'online') {
      payload.source = {
        source_id: page.sourceId,
        book_url: page.bookUrl,
        total_chapters: page.totalChapters || page.chapters.length || 0,
      };
    }
    if (!page.tts) return;
    const res = await page.tts.play(payload);
    if (page.destroyed) return;
    if (!res || !res.ok) updateTtsUi(page.tts.state);
  }

  async function handleTtsAction(kind) {
    if (!page.tts) return;
    try {
      if (kind === 'pause') await page.tts.pause();
      else if (kind === 'resume') await page.tts.resume();
      else if (kind === 'stop') await page.tts.stop();
    } catch (_e) {
      /* onError handles */
    }
  }

  function saveTtsSettingDebounced(patch) {
    if (!page.tts) return;
    page.tts.settings = { ...page.tts.settings, ...patch };
    pendingTtsPatch = { ...pendingTtsPatch, ...patch };
    if (ttsRateTimer) {
      clearTimeout(ttsRateTimer);
      ttsRateTimer = null;
    }
    ttsRateTimer = setTimeout(() => {
      ttsRateTimer = null;
      const toSave = pendingTtsPatch;
      pendingTtsPatch = {};
      if (page.tts && Object.keys(toSave).length) page.tts.saveSettings(toSave);
    }, 450);
  }

  function openTtsSheet() {
    const speaking = page.ttsState === 'speaking';
    const paused = page.ttsState === 'paused';
    openSheet({
      title: '听书',
      width: 440,
      bodyHtml: `
        <div class="rd-tts-line">
          <button type="button" class="rd-btn rd-btn-primary" data-tts="play">▶ 播放</button>
          <button type="button" class="rd-btn" data-tts="pause" ${speaking ? '' : 'disabled'}>⏸ 暂停</button>
          <button type="button" class="rd-btn" data-tts="resume" ${paused ? '' : 'disabled'}>⏯ 继续</button>
          <button type="button" class="rd-btn" data-tts="stop" ${speaking || paused ? '' : 'disabled'}>⏹ 停止</button>
        </div>
        <div class="rd-tts-line">
          <span style="font-size:12.5px;color:var(--rd-muted)">音色</span>
          <select data-role="tts-voice" aria-label="朗读音色"><option value="">默认音色</option></select>
          <span style="font-size:12.5px;color:var(--rd-muted);margin-left:10px">语速</span>
          <input type="range" min="80" max="400" step="10" value="${page.settings.ttsRate}" data-role="tts-rate" aria-label="语速" />
          <output data-role="tts-rate-val" style="font-size:12.5px">${page.settings.ttsRate}</output>
          <label style="display:inline-flex;align-items:center;gap:5px;font-size:12.5px;color:var(--rd-muted)">
            <input type="checkbox" data-role="tts-auto-next" ${page.settings.ttsAutoNext !== false ? 'checked' : ''} /> 自动下一章
          </label>
        </div>
        <div class="rd-tts-status" data-role="tts-status">语音朗读 · ${TTS_STATE_LABELS[page.ttsState] || '未播放'}</div>`,
      onReady: (backdrop) => {
        renderVoices();
        const voice = backdrop.querySelector('[data-role="tts-voice"]');
        const rate = backdrop.querySelector('[data-role="tts-rate"]');
        const rateVal = backdrop.querySelector('[data-role="tts-rate-val"]');
        const autoNext = backdrop.querySelector('[data-role="tts-auto-next"]');
        if (voice) voice.addEventListener('change', () => {
          page.settings.ttsVoice = voice.value || '';
          saveTtsSettingDebounced({ voice: voice.value || '' });
        });
        if (rate) rate.addEventListener('input', () => {
          const v = Number(rate.value) || 180;
          page.settings.ttsRate = v;
          if (rateVal) rateVal.textContent = String(v);
          saveTtsSettingDebounced({ rate: v });
        });
        if (autoNext) autoNext.addEventListener('change', () => {
          page.settings.ttsAutoNext = !!autoNext.checked;
          saveTtsSettingDebounced({ auto_next: !!autoNext.checked });
        });
        backdrop.addEventListener('click', (e) => {
          const btn = e.target.closest('[data-tts]');
          if (!btn) return;
          const act = btn.getAttribute('data-tts');
          if (act === 'play') handleTtsPlay();
          else if (act === 'pause') handleTtsAction('pause');
          else if (act === 'resume') handleTtsAction('resume');
          else if (act === 'stop') handleTtsAction('stop');
        });
      },
    });
  }

  /* ----------------------------- 自动阅读 ----------------------------- */

  function stopAuto() {
    if (page.autoTimer) {
      clearTimeout(page.autoTimer);
      page.autoTimer = null;
    }
  }

  function startAuto() {
    stopAuto();
    const speed = clamp(page.settings.autoSpeed, AUTO_MIN, AUTO_MAX, 3);
    if (speed <= 0) return;
    const tick = async () => {
      if (page.destroyed) return;
      if (page.autoPaused) {
        page.autoTimer = setTimeout(tick, 250);
        return;
      }
      const moved = await step(1);
      if (!moved) {
        // 到底了：停止自动翻页
        stopAuto();
        return;
      }
      page.autoTimer = setTimeout(tick, speed * 1000);
    };
    page.autoTimer = setTimeout(tick, speed * 1000);
  }

  function toggleAuto() {
    if (page.autoTimer) {
      stopAuto();
      toast('自动阅读已停止', 'info');
    } else {
      startAuto();
      toast(`自动阅读开始，每 ${Number(page.settings.autoSpeed).toFixed(1)} 秒翻一页；点屏幕暂停`, 'info');
    }
  }

  /* ----------------------------- 菜单 ----------------------------- */

  function setMenu(open) {
    page.menuOpen = !!open;
    const stage = els.stage;
    if (!stage) return;
    if (open) stage.setAttribute('data-menu', 'open');
    else delete stage.dataset.menu;
  }

  /* ----------------------------- 事件 ----------------------------- */

  async function onStageClick(e) {
    if (e.target.closest('.rd-menu') || e.target.closest('[data-role="menu-top"]') || e.target.closest('[data-role="menu-bottom"]')) return;
    if (hasOpenDialog()) return;
    if (page.autoTimer) {
      page.autoPaused = true;
      toast('已暂停自动阅读，点屏幕继续', 'info');
      return;
    }
    const rect = els.stage.getBoundingClientRect();
    if (!rect.width) return;
    const x = (e.clientX - rect.left) / rect.width;
    if (x < 0.34) await step(-1);
    else if (x > 0.66) await step(1);
    else setMenu(!page.menuOpen);
  }

  function onStateAction(e) {
    const btn = e.target.closest('[data-state-action]');
    if (!btn) return;
    const act = btn.getAttribute('data-state-action');
    if (act === 'retry' && typeof page.retryFn === 'function') {
      const fn = page.retryFn;
      page.retryFn = null;
      fn();
    } else if (act === 'back') go('#/bookshelf');
    else if (act === 'go-sources') go('#/settings?tab=sources');
  }

  async function onMenuAction(e) {
    const actionEl = e.target.closest('[data-action]');
    if (!actionEl) return;
    onStateAction(e);
    const action = actionEl.getAttribute('data-action');
    switch (action) {
      case 'back':
        go('#/bookshelf');
        break;
      case 'toc':
        openToc();
        break;
      case 'progress':
        openProgressSheet();
        break;
      case 'tts':
        openTtsSheet();
        break;
      case 'night':
        toggleNight();
        break;
      case 'reader-settings':
        openReaderSettings();
        break;
      case 'add-shelf':
        addToShelf();
        break;
      case 'prev-chapter':
        if (page.route === 'online') goChapter(-1);
        else if (page.format === 'txt' && page.reader) step(-1);
        break;
      case 'next-chapter':
        if (page.route === 'online') goChapter(1);
        else if (page.format === 'txt' && page.reader) step(1);
        break;
      case 'bookmark':
        toggleBookmark();
        break;
      case 'bookmarks':
        openBookmarks();
        break;
      default:
        break;
    }
  }

  function onWindowKeydown(e) {
    if (page.destroyed) return;
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.key === 'Escape') {
      if (hasOpenDialog()) return; // 弹窗自己处理 Esc
      if (page.menuOpen) {
        e.preventDefault();
        setMenu(false);
      }
      return;
    }
    if (e.key === 'F11') {
      e.preventDefault();
      toggleFullscreen();
      return;
    }
    if (isTypingTarget(e.target) || hasOpenDialog()) return;
    if (e.key === 'ArrowLeft' || e.key === 'PageUp') {
      e.preventDefault();
      step(-1);
    } else if (e.key === 'ArrowRight' || e.key === 'PageDown') {
      e.preventDefault();
      step(1);
    }
  }

  function onScroll() {
    if (scrollEmitTimer) return;
    scrollEmitTimer = setTimeout(() => {
      scrollEmitTimer = null;
      if (page.destroyed || page.mode !== 'online') return;
      const scroller = els.surface;
      const total = scroller.scrollHeight - scroller.clientHeight;
      if (!total) return;
      const pct = Math.round((scroller.scrollTop / total) * 100);
      page.progressState.percent = clamp(onlinePercent(), 0, 100, 0);
      page.chapterTitle = page.chapterTitle || '';
      updateProgressUI();
      page.progressState.percent = page.progressUI ? page.progressUI.percent : 0;
      scheduleProgressSave();
      toastSilentScroll = pct;
    }, 400);
  }

  let toastSilentScroll = 0;

  function onBeforeUnload() {
    if (saveTimer) {
      clearTimeout(saveTimer);
      saveTimer = null;
    }
    flushProgress({ force: true, silent: true });
    endSession();
    if (page.tts && page.tts.isActive()) {
      try {
        page.tts.stop();
      } catch (_e) {
        /* ignore */
      }
    }
  }

  function toggleFullscreen() {
    try {
      if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
      else if (document.documentElement.requestFullscreen) document.documentElement.requestFullscreen().catch(() => {});
      else if (root.requestFullscreen) root.requestFullscreen().catch(() => {});
      else toast('当前浏览器不支持全屏', 'info');
    } catch (_e) {
      toast('全屏切换失败', 'error');
    }
  }

  function onFullscreenChange() {
    page.fullscreen = !!document.fullscreenElement;
  }

  els.stage.addEventListener('click', onStageClick);
  root.addEventListener('click', onMenuAction);
  els.surface.addEventListener('scroll', onScroll, { passive: true });
  window.addEventListener('keydown', onWindowKeydown);
  window.addEventListener('beforeunload', onBeforeUnload);
  document.addEventListener('fullscreenchange', onFullscreenChange);

  /* ----------------------------- 初始化 ----------------------------- */

  function initTts() {
    const tts = new TtsController({
      call: (method, p) => api(method, p),
      onState: handleTtsState,
      onError: (msg) => {
        if (!page.destroyed) toast(msg, 'error');
      },
    });
    tts.settings = {
      voice: page.settings.ttsVoice || '',
      rate: page.settings.ttsRate || 180,
      auto_next: page.settings.ttsAutoNext !== false,
    };
    page.tts = tts;
  }

  function handleTtsState(state) {
    if (page.destroyed) return;
    updateTtsUi(state);
    if (
      page.mode === 'online' &&
      (state.state === 'speaking' || state.state === 'paused') &&
      state.chapter_index != null &&
      Number.isFinite(Number(state.chapter_index)) &&
      Number(state.chapter_index) !== page.chapterIndex &&
      !page.loadingChapter
    ) {
      loadChapter(Number(state.chapter_index), { fromTts: true });
    }
  }

  async function init() {
    if (page.route === 'empty') {
      showEmptyState();
      return;
    }
    if (page.route === 'online' && (!sourceIdParam || !bookUrlParam)) {
      showErrorState('缺少在线章节参数', '在线阅读需要同时提供书源 ID 和书籍地址，请从书源搜索或书架重新进入。', {
        icon: '📡',
      });
      return;
    }
    setMode('loading');
    renderStateView({ spinner: true, title: '正在准备阅读器…', desc: '' });
    initTts();

    // 设置与音色（并行，失败则使用默认值）
    const [settingsRes, voices] = await Promise.all([
      api('settings.get', {}),
      page.tts ? page.tts.loadVoices().catch(() => []) : Promise.resolve([]),
    ]);
    if (page.destroyed) return;
    const s =
      settingsRes && settingsRes.ok && settingsRes.settings && typeof settingsRes.settings === 'object' ? settingsRes.settings : {};
    page.settings.theme = normalizeReaderTheme(s.reader_theme);
    page.settings.fontSize = clamp(s.reader_font_size, FONT_MIN, FONT_MAX, 18);
    page.settings.lineHeight = clamp(s.reader_line_height, LINE_MIN, LINE_MAX, 1.8);
    page.settings.ttsVoice = typeof s.tts_voice === 'string' ? s.tts_voice : '';
    page.settings.ttsRate = Number.isFinite(Number(s.tts_rate)) && Number(s.tts_rate) > 0 ? Number(s.tts_rate) : 180;
    page.settings.ttsAutoNext = s.tts_auto_next !== false;
    page.voices = Array.isArray(voices) ? voices : [];
    if (page.tts) {
      page.tts.voices = page.voices;
      page.tts.settings = {
        voice: page.settings.ttsVoice || '',
        rate: page.settings.ttsRate || 180,
        auto_next: page.settings.ttsAutoNext !== false,
      };
    }
    applyTheme();
    renderVoices();
    updateTtsUi({ state: 'idle' });

    if (bookIdParam) {
      await openLocal(bookIdParam);
    } else if (sourceIdParam) {
      page.route = 'online';
      page.sourceId = sourceIdParam;
      page.bookUrl = bookUrlParam;
      await openOnline();
    }
  }

  function cleanup() {
    if (page.destroyed) return;
    page.destroyed = true;
    page.ready = false;
    if (saveTimer) {
      clearTimeout(saveTimer);
      saveTimer = null;
    }
    if (settingsTimer) {
      clearTimeout(settingsTimer);
      settingsTimer = null;
      // 尽力保存一次
      api('settings.update', {
        reader_theme: page.settings.theme,
        reader_font_size: page.settings.fontSize,
        reader_line_height: page.settings.lineHeight,
      });
    }
    if (ttsRateTimer) {
      clearTimeout(ttsRateTimer);
      ttsRateTimer = null;
    }
    if (page.tts && Object.keys(pendingTtsPatch).length) {
      const toSave = pendingTtsPatch;
      pendingTtsPatch = {};
      page.tts.saveSettings(toSave);
    }
    stopAuto();
    flushProgress({ force: true, silent: true });
    endSession();
    if (page.tts) {
      const tts = page.tts;
      page.tts = null;
      try {
        if (tts.isActive()) tts.stop();
      } catch (_e) {
        /* ignore */
      }
      tts.destroy();
    }
    disposeReader();
    if (activeSheet) closeSheet();
    els.stage.removeEventListener('click', onStageClick);
    root.removeEventListener('click', onMenuAction);
    els.surface.removeEventListener('scroll', onScroll);
    window.removeEventListener('keydown', onWindowKeydown);
    window.removeEventListener('beforeunload', onBeforeUnload);
    document.removeEventListener('fullscreenchange', onFullscreenChange);
    if (root.parentNode) root.parentNode.removeChild(root);
  }

  try {
    await init();
  } catch (err) {
    console.error('[reader] 初始化失败', err);
    if (!page.destroyed) {
      showErrorState('阅读器初始化失败', (err && err.message) || '发生未知错误，请稍后重试。', {
        icon: '⚠️',
        onRetry: () => {
          if (bookIdParam) openLocal(bookIdParam);
          else if (sourceIdParam) openOnline();
        },
      });
    }
  }
  return cleanup;
}
