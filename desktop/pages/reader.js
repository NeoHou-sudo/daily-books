// desktop/pages/reader.js
// 阅读器页：本地 TXT / EPUB / PDF 与书源在线章节，含 TTS 工具条与进度保存。
import {
  readLocalFile,
  TxtReader,
  EpubReader,
  PdfReader,
  contentToParagraphs,
  READER_THEMES,
  getReaderTheme,
  inferFormat,
  isTypingTarget,
  hasOpenDialog,
} from '../lib/reader.js';
import { TtsController, TTS_STATE_LABELS } from '../lib/tts.js';

const THEME_ORDER = ['warm', 'light', 'sepia', 'dark'];
const FONT_MIN = 12;
const FONT_MAX = 36;
const LINE_MIN = 1.2;
const LINE_MAX = 2.6;

const STYLE_ID = 'reader-page-style';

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

const READER_STYLE = `
.reader-page{position:relative;box-sizing:border-box;display:flex;flex-direction:column;height:calc(100vh - 64px);min-height:520px;background:var(--rd-bg,#f6e7d7);color:var(--rd-ink,#4a2f20);border:1px solid var(--rd-border,#e3cdb4);border-radius:16px;overflow:hidden;box-shadow:0 8px 28px rgba(60,40,20,.08);font-family:inherit;transition:background .18s,color .18s,border-color .18s;}
.reader-page[data-theme="light"]{--rd-bg:#fffdf9;--rd-ink:#2e231c;--rd-muted:#8a7a6b;--rd-border:#eadfce;--rd-panel:#fff8ee;--rd-accent:#b4552d;--rd-soft:#f4eee4;}
.reader-page[data-theme="warm"]{--rd-bg:#f6e7d7;--rd-ink:#4a2f20;--rd-muted:#8f7059;--rd-border:#e3cdb4;--rd-panel:#fbf1e5;--rd-accent:#b4552d;--rd-soft:#f0e2d0;}
.reader-page[data-theme="sepia"]{--rd-bg:#f4ecd8;--rd-ink:#5b4636;--rd-muted:#8a7660;--rd-border:#e0d2b4;--rd-panel:#f8f1df;--rd-accent:#9c5a2f;--rd-soft:#ece1c7;}
.reader-page[data-theme="dark"]{--rd-bg:#1f1b17;--rd-ink:#d9cfc2;--rd-muted:#9a8f82;--rd-border:#3a322a;--rd-panel:#28231e;--rd-accent:#d98b5f;--rd-soft:#332d26;}
.reader-page [hidden]{display:none !important;}
.reader-page .rd-topbar{display:flex;align-items:center;justify-content:space-between;gap:14px;padding:9px 14px;background:var(--rd-panel);border-bottom:1px solid var(--rd-border);flex:none;}
.reader-page .rd-top-left{display:flex;align-items:center;gap:11px;min-width:0;flex:1;}
.reader-page .rd-back{border:1px solid var(--rd-border);background:transparent;color:var(--rd-ink);border-radius:8px;padding:5px 9px;font-size:12.5px;cursor:pointer;font-family:inherit;white-space:nowrap;line-height:1.35;flex:none;}
.reader-page .rd-back:hover{border-color:var(--rd-accent);color:var(--rd-accent);}
.reader-page .rd-heading{min-width:0;flex:1;}
.reader-page .rd-title{font-size:15px;font-weight:600;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;line-height:1.35;}
.reader-page .rd-sub{font-size:12px;color:var(--rd-muted);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;margin-top:1px;line-height:1.35;}
.reader-page .rd-progress-pill{font-size:12px;font-variant-numeric:tabular-nums;color:var(--rd-accent);background:var(--rd-soft);border:1px solid var(--rd-border);padding:3px 9px;border-radius:99px;white-space:nowrap;flex:none;}
.reader-page .rd-toolbar{display:flex;align-items:center;gap:9px;flex-wrap:wrap;padding:7px 12px;background:var(--rd-panel);border-bottom:1px solid var(--rd-border);flex:none;min-height:40px;box-sizing:border-box;}
.reader-page .rd-tool-group{display:inline-flex;align-items:center;gap:4px;font-size:12px;color:var(--rd-muted);}
.reader-page .rd-tool-group button{border:1px solid var(--rd-border);background:var(--rd-bg);color:var(--rd-ink);border-radius:7px;min-width:27px;padding:3px 7px;font-size:12px;cursor:pointer;font-family:inherit;line-height:1.35;}
.reader-page .rd-tool-group button:hover:not(:disabled){border-color:var(--rd-accent);color:var(--rd-accent);}
.reader-page .rd-tool-group button:disabled{opacity:.4;cursor:not-allowed;}
.reader-page .rd-tool-value{min-width:26px;text-align:center;font-variant-numeric:tabular-nums;color:var(--rd-ink);font-size:12px;}
.reader-page .rd-select,.reader-page .rd-input{font-family:inherit;font-size:12.5px;color:var(--rd-ink);background:var(--rd-bg);border:1px solid var(--rd-border);border-radius:7px;padding:3px 6px;outline:none;box-sizing:border-box;height:26px;}
.reader-page .rd-select:focus,.reader-page .rd-input:focus{border-color:var(--rd-accent);}
.reader-page .rd-btn{border:1px solid var(--rd-border);background:var(--rd-bg);color:var(--rd-ink);border-radius:8px;padding:4px 10px;font-size:12.5px;cursor:pointer;font-family:inherit;line-height:1.35;white-space:nowrap;}
.reader-page .rd-btn:hover:not(:disabled){border-color:var(--rd-accent);color:var(--rd-accent);}
.reader-page .rd-btn:disabled{opacity:.45;cursor:not-allowed;}
.reader-page .rd-btn-primary{background:var(--rd-accent);border-color:var(--rd-accent);color:#fff;}
.reader-page .rd-btn-primary:hover:not(:disabled){color:#fff;filter:brightness(.94);}
.reader-page .rd-tool-spacer{flex:1;min-width:4px;}
.reader-page .rd-page-box{display:inline-flex;align-items:center;gap:4px;font-size:12px;color:var(--rd-muted);font-variant-numeric:tabular-nums;}
.reader-page .rd-page-box input{width:46px;text-align:center;}
.reader-page .rd-progress-track{height:3px;background:var(--rd-soft);flex:none;overflow:hidden;}
.reader-page .rd-progress-fill{height:100%;width:0%;background:linear-gradient(90deg,var(--rd-accent),#d7a45c);transition:width .25s;}
.reader-page .rd-chapterbar{display:flex;align-items:center;justify-content:center;gap:14px;padding:6px 14px;background:var(--rd-panel);border-bottom:1px solid var(--rd-border);flex:none;font-size:12.5px;color:var(--rd-muted);}
.reader-page .rd-chapterbar button{border:1px solid var(--rd-border);background:var(--rd-bg);color:var(--rd-ink);border-radius:7px;padding:3px 10px;font-size:12.5px;cursor:pointer;font-family:inherit;line-height:1.35;}
.reader-page .rd-chapterbar button:hover:not(:disabled){border-color:var(--rd-accent);color:var(--rd-accent);}
.reader-page .rd-chapterbar button:disabled{opacity:.4;cursor:not-allowed;}
.reader-page .rd-chapter-label{font-variant-numeric:tabular-nums;min-width:110px;text-align:center;}
.reader-page .rd-main{flex:1;min-height:0;position:relative;overflow:hidden;background:var(--rd-bg);}
.reader-page .rd-content{position:relative;width:100%;height:100%;}
.reader-page .rd-main.rd-online{overflow-y:auto;overflow-x:hidden;}
.reader-page .rd-online-wrap{max-width:800px;margin:0 auto;padding:34px 40px 46px;box-sizing:border-box;}
.reader-page .rd-online-article h1{font-family:"Songti SC","Noto Serif SC",Georgia,serif;font-size:1.5em;line-height:1.45;margin:0 0 22px;font-weight:600;color:var(--rd-ink);text-align:center;word-break:break-word;}
.reader-page .rd-online-body{font-family:"Songti SC","Noto Serif SC","Source Han Serif SC","SimSun",Georgia,serif;font-size:var(--rd-font-size,18px);line-height:var(--rd-line-height,1.8);color:var(--rd-ink);}
.reader-page .rd-online-body p{margin:0 0 .72em;text-indent:2em;letter-spacing:.02em;word-break:break-word;overflow-wrap:anywhere;white-space:pre-wrap;}
.reader-page .rd-online-nav{display:flex;justify-content:space-between;gap:12px;margin-top:30px;padding-top:16px;border-top:1px dashed var(--rd-border);}
.reader-page .rd-online-nav .rd-btn{padding:6px 14px;font-size:13px;}
.reader-page .rd-state{height:100%;display:flex;flex-direction:column;align-items:center;justify-content:center;text-align:center;padding:40px 24px;box-sizing:border-box;overflow:auto;}
.reader-page .rd-state-icon{font-size:42px;margin-bottom:10px;line-height:1;}
.reader-page .rd-state h2{margin:0 0 8px;font-size:18px;font-family:"Songti SC","Noto Serif SC",Georgia,serif;color:var(--rd-ink);}
.reader-page .rd-state p{margin:0 0 16px;font-size:13px;color:var(--rd-muted);max-width:480px;line-height:1.75;word-break:break-word;}
.reader-page .rd-state-actions{display:flex;gap:8px;flex-wrap:wrap;justify-content:center;}
.reader-page .rd-spinner{width:22px;height:22px;border:2px solid var(--rd-border);border-top-color:var(--rd-accent);border-radius:50%;animation:rd-spin .8s linear infinite;margin-bottom:12px;}
@keyframes rd-spin{to{transform:rotate(360deg)}}
.reader-page .rd-tts{flex:none;display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap;padding:7px 12px;background:var(--rd-panel);border-top:1px solid var(--rd-border);}
.reader-page .rd-tts-main{display:flex;align-items:center;gap:5px;flex-wrap:wrap;min-width:0;}
.reader-page .rd-tts-btn{border:1px solid var(--rd-border);background:var(--rd-bg);color:var(--rd-ink);border-radius:8px;padding:4px 8px;font-size:12px;cursor:pointer;font-family:inherit;line-height:1.35;white-space:nowrap;}
.reader-page .rd-tts-btn:hover:not(:disabled){border-color:var(--rd-accent);color:var(--rd-accent);}
.reader-page .rd-tts-btn:disabled{opacity:.4;cursor:not-allowed;}
.reader-page .rd-tts-btn.rd-tts-play:not(:disabled){background:var(--rd-accent);border-color:var(--rd-accent);color:#fff;}
.reader-page .rd-tts-btn.rd-tts-play:hover:not(:disabled){color:#fff;filter:brightness(.94);}
.reader-page .rd-tts-status{font-size:12px;color:var(--rd-muted);margin-left:4px;max-width:240px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;}
.reader-page .rd-tts-opts{display:flex;align-items:center;gap:11px;flex-wrap:wrap;font-size:12px;color:var(--rd-muted);}
.reader-page .rd-tts-opt{display:inline-flex;align-items:center;gap:5px;white-space:nowrap;}
.reader-page .rd-tts-opt select{max-width:150px;font-family:inherit;font-size:12px;color:var(--rd-ink);background:var(--rd-bg);border:1px solid var(--rd-border);border-radius:7px;padding:3px 6px;outline:none;height:26px;}
.reader-page .rd-tts-opt input[type="range"]{width:92px;accent-color:var(--rd-accent);}
.reader-page .rd-tts-opt input[type="checkbox"]{accent-color:var(--rd-accent);margin:0;}
.reader-page .rd-tts-opt .rd-rate-val{min-width:26px;text-align:right;font-variant-numeric:tabular-nums;color:var(--rd-ink);}
.reader-page.rd-mode-loading .rd-toolbar,.reader-page.rd-mode-loading .rd-chapterbar,.reader-page.rd-mode-loading .rd-tts,.reader-page.rd-mode-loading .rd-progress-track,.reader-page.rd-mode-loading .rd-progress-pill,
.reader-page.rd-mode-error .rd-toolbar,.reader-page.rd-mode-error .rd-chapterbar,.reader-page.rd-mode-error .rd-tts,.reader-page.rd-mode-error .rd-progress-track,.reader-page.rd-mode-error .rd-progress-pill,
.reader-page.rd-mode-empty .rd-toolbar,.reader-page.rd-mode-empty .rd-chapterbar,.reader-page.rd-mode-empty .rd-tts,.reader-page.rd-mode-empty .rd-progress-track,.reader-page.rd-mode-empty .rd-progress-pill{display:none !important;}
.rd-modal-backdrop{position:fixed;inset:0;z-index:2100;background:rgba(30,22,15,.5);display:flex;align-items:center;justify-content:center;padding:24px;backdrop-filter:blur(2px);}
.rd-modal{width:100%;max-width:560px;max-height:82vh;background:#fffdf9;color:#2e231c;border-radius:16px;border:1px solid #eadfce;box-shadow:0 24px 60px rgba(20,14,8,.3);display:flex;flex-direction:column;overflow:hidden;}
.rd-modal-head{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:13px 16px;border-bottom:1px solid #eadfce;flex:none;}
.rd-modal-head h3{margin:0;font-size:16px;font-family:"Songti SC","Noto Serif SC",Georgia,serif;}
.rd-modal-close{border:0;background:transparent;font-size:20px;line-height:1;color:#8a7a6b;cursor:pointer;padding:2px 6px;border-radius:6px;}
.rd-modal-close:hover{background:#f1e8db;color:#2e231c;}
.rd-modal-body{overflow:auto;flex:1;min-height:80px;padding:8px;}
.rd-modal-hint{padding:8px 10px;font-size:12.5px;color:#8a7a6b;line-height:1.6;}
.rd-toc-item{display:flex;gap:8px;width:100%;text-align:left;border:0;background:transparent;padding:8px 10px;border-radius:8px;cursor:pointer;font-family:inherit;font-size:13.5px;color:#2e231c;line-height:1.45;box-sizing:border-box;}
.rd-toc-item:hover{background:#f4ece0;}
.rd-toc-item.active{background:#fbe9de;color:#b4552d;font-weight:600;}
.rd-toc-item.volume{color:#8a7a6b;font-weight:600;cursor:default;background:transparent;}
.rd-toc-item .rd-toc-idx{color:#b0a190;font-size:11.5px;min-width:32px;padding-top:1px;flex:none;font-variant-numeric:tabular-nums;}
.rd-toc-item .rd-toc-label{flex:1;word-break:break-word;}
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
  };

  let saveTimer = null;
  let readerSettingsTimer = null;
  let ttsRateTimer = null;
  let pendingTtsPatch = {};
  let lastSavedSig = '';
  let activeModal = null;

  const root = document.createElement('div');
  root.className = 'reader-page rd-mode-loading';
  root.dataset.theme = 'warm';
  root.innerHTML = `
    <header class="rd-topbar">
      <div class="rd-top-left">
        <button type="button" class="rd-back" data-action="back" title="返回书架">← 返回书架</button>
        <div class="rd-heading">
          <div class="rd-title" data-role="title">阅读器</div>
          <div class="rd-sub" data-role="subtitle">正在加载…</div>
        </div>
      </div>
      <span class="rd-progress-pill" data-role="progress-pill">0%</span>
    </header>
    <div class="rd-toolbar" data-role="toolbar">
      <div class="rd-tool-group">
        <span>主题</span>
        <select class="rd-select" data-role="theme-select" aria-label="阅读主题">
          ${THEME_ORDER.map(
            (name) =>
              `<option value="${name}">${esc((READER_THEMES[name] || {}).label || name)}</option>`
          ).join('')}
        </select>
      </div>
      <div class="rd-tool-group" data-group="font" data-role="font-group">
        <span>字号</span>
        <button type="button" data-action="font-down" title="减小字号">A-</button>
        <span class="rd-tool-value" data-role="font-size">18</span>
        <button type="button" data-action="font-up" title="增大字号">A+</button>
      </div>
      <div class="rd-tool-group" data-group="line" data-role="line-group">
        <span>行距</span>
        <button type="button" data-action="line-down" title="减小行距">−</button>
        <span class="rd-tool-value" data-role="line-height">1.8</span>
        <button type="button" data-action="line-up" title="增大行距">＋</button>
      </div>
      <div class="rd-tool-group" data-role="page-nav" hidden>
        <button type="button" data-action="page-prev" title="上一页（← / PageUp）">‹ 上一页</button>
        <button type="button" data-action="page-next" title="下一页（→ / PageDown）">下一页 ›</button>
      </div>
      <div class="rd-tool-group" data-role="pdf-tools" hidden>
        <button type="button" data-action="page-prev">‹ 上页</button>
        <span class="rd-page-box">
          <input class="rd-input" type="number" min="1" step="1" data-role="page-input" aria-label="页码" />
          <span>/</span>
          <span data-role="page-total">0</span>
        </span>
        <button type="button" data-action="page-next">下页 ›</button>
        <span style="width:4px"></span>
        <button type="button" data-action="zoom-out" title="缩小">−</button>
        <span class="rd-tool-value" data-role="zoom-val">100%</span>
        <button type="button" data-action="zoom-in" title="放大">＋</button>
      </div>
      <span class="rd-tool-value" data-role="page-info" style="min-width:auto;color:var(--rd-muted)"></span>
      <span class="rd-tool-spacer"></span>
      <button type="button" class="rd-btn" data-action="toc" data-role="toc-btn" hidden>目录</button>
      <button type="button" class="rd-btn rd-btn-primary" data-action="add-shelf" data-role="add-shelf" hidden>＋ 加入书架</button>
    </div>
    <div class="rd-progress-track"><div class="rd-progress-fill" data-role="progress-fill"></div></div>
    <div class="rd-chapterbar" data-role="chapterbar" hidden>
      <button type="button" data-action="prev-chapter" data-role="prev-chapter">‹ 上一章</button>
      <span class="rd-chapter-label" data-role="chapter-label">第 1 章</span>
      <button type="button" data-action="next-chapter" data-role="next-chapter">下一章 ›</button>
    </div>
    <main class="rd-main" data-role="main">
      <div class="rd-content" data-role="content"></div>
      <div class="rd-online-wrap" data-role="online-wrap" hidden>
        <article class="rd-online-article">
          <h1 data-role="chapter-title"></h1>
          <div class="rd-online-body" data-role="chapter-body"></div>
        </article>
        <div class="rd-online-nav">
          <button type="button" class="rd-btn" data-action="prev-chapter">‹ 上一章</button>
          <button type="button" class="rd-btn" data-action="next-chapter">下一章 ›</button>
        </div>
      </div>
    </main>
    <footer class="rd-tts" data-role="tts-bar">
      <div class="rd-tts-main">
        <button type="button" class="rd-tts-btn rd-tts-play" data-action="tts-play">▶ 播放</button>
        <button type="button" class="rd-tts-btn" data-action="tts-pause" disabled>⏸ 暂停</button>
        <button type="button" class="rd-tts-btn" data-action="tts-resume" disabled>⏯ 继续</button>
        <button type="button" class="rd-tts-btn" data-action="tts-stop" disabled>⏹ 停止</button>
        <span class="rd-tts-status" data-role="tts-status">语音朗读 · 未播放</span>
      </div>
      <div class="rd-tts-opts">
        <label class="rd-tts-opt">音色 <select data-role="tts-voice" aria-label="朗读音色"><option value="">默认音色</option></select></label>
        <label class="rd-tts-opt">语速 <input type="range" min="80" max="400" step="10" data-role="tts-rate" aria-label="语速" /><span class="rd-rate-val" data-role="tts-rate-val">180</span></label>
        <label class="rd-tts-opt rd-check"><input type="checkbox" data-role="tts-auto-next" checked /> 自动下一章</label>
      </div>
    </footer>
  `;
  container.innerHTML = '';
  container.appendChild(root);

  const els = {
    title: root.querySelector('[data-role="title"]'),
    subtitle: root.querySelector('[data-role="subtitle"]'),
    pill: root.querySelector('[data-role="progress-pill"]'),
    themeSelect: root.querySelector('[data-role="theme-select"]'),
    fontGroup: root.querySelector('[data-role="font-group"]'),
    lineGroup: root.querySelector('[data-role="line-group"]'),
    fontSize: root.querySelector('[data-role="font-size"]'),
    lineHeight: root.querySelector('[data-role="line-height"]'),
    pageNav: root.querySelector('[data-role="page-nav"]'),
    pdfTools: root.querySelector('[data-role="pdf-tools"]'),
    pageInput: root.querySelector('[data-role="page-input"]'),
    pageTotal: root.querySelector('[data-role="page-total"]'),
    zoomVal: root.querySelector('[data-role="zoom-val"]'),
    pageInfo: root.querySelector('[data-role="page-info"]'),
    tocBtn: root.querySelector('[data-role="toc-btn"]'),
    addShelfBtn: root.querySelector('[data-role="add-shelf"]'),
    progressFill: root.querySelector('[data-role="progress-fill"]'),
    chapterbar: root.querySelector('[data-role="chapterbar"]'),
    chapterLabel: root.querySelector('[data-role="chapter-label"]'),
    prevChapter: root.querySelector('[data-role="chapterbar"] [data-action="prev-chapter"]'),
    nextChapter: root.querySelector('[data-role="chapterbar"] [data-action="next-chapter"]'),
    main: root.querySelector('[data-role="main"]'),
    content: root.querySelector('[data-role="content"]'),
    onlineWrap: root.querySelector('[data-role="online-wrap"]'),
    chapterTitle: root.querySelector('[data-role="chapter-title"]'),
    chapterBody: root.querySelector('[data-role="chapter-body"]'),
    ttsBar: root.querySelector('[data-role="tts-bar"]'),
    ttsPlay: root.querySelector('[data-action="tts-play"]'),
    ttsPause: root.querySelector('[data-action="tts-pause"]'),
    ttsResume: root.querySelector('[data-action="tts-resume"]'),
    ttsStop: root.querySelector('[data-action="tts-stop"]'),
    ttsStatus: root.querySelector('[data-role="tts-status"]'),
    ttsVoice: root.querySelector('[data-role="tts-voice"]'),
    ttsRate: root.querySelector('[data-role="tts-rate"]'),
    ttsRateVal: root.querySelector('[data-role="tts-rate-val"]'),
    ttsAutoNext: root.querySelector('[data-role="tts-auto-next"]'),
  };

  root.querySelectorAll('[data-action="prev-chapter"]').forEach((btn) => {
    if (btn !== els.prevChapter) btn.dataset.secondaryPrev = '1';
  });

  /* ----------------------------- 布局与主题 ----------------------------- */

  function fitPageHeight() {
    if (page.destroyed) return;
    try {
      const rect = root.getBoundingClientRect();
      const parent = root.parentElement;
      const cs = parent ? getComputedStyle(parent) : null;
      const padBottom = cs ? parseFloat(cs.paddingBottom) || 0 : 0;
      const top = Math.max(0, rect.top);
      const h = Math.max(500, Math.floor(window.innerHeight - top - padBottom));
      root.style.height = `${h}px`;
    } catch (_e) {
      /* ignore */
    }
  }

  function applyThemeVars() {
    const theme = page.settings.theme;
    const t = getReaderTheme(theme);
    root.dataset.theme = t.name;
    root.style.setProperty('--rd-bg', t.bg);
    root.style.setProperty('--rd-ink', t.ink);
    root.style.setProperty('--rd-muted', t.muted);
    root.style.setProperty('--rd-border', t.border);
    root.style.setProperty('--rd-panel', t.panel);
    root.style.setProperty('--rd-accent', t.accent);
    root.style.setProperty('--rd-soft', theme === 'dark' ? '#332d26' : '#f0e2d0');
    root.style.setProperty('--rd-font-size', `${page.settings.fontSize}px`);
    root.style.setProperty('--rd-line-height', String(page.settings.lineHeight));
    els.themeSelect.value = t.name;
    els.fontSize.textContent = String(page.settings.fontSize);
    els.lineHeight.textContent = Number(page.settings.lineHeight).toFixed(1);
  }

  function applyThemeToReader() {
    const r = page.reader;
    if (!r) return;
    try {
      if (typeof r.setTheme === 'function') r.setTheme(page.settings.theme);
      if (typeof r.setFontSize === 'function') r.setFontSize(page.settings.fontSize);
      if (typeof r.setLineHeight === 'function') r.setLineHeight(page.settings.lineHeight);
    } catch (_e) {
      /* ignore */
    }
  }

  function setMode(mode) {
    page.mode = mode;
    root.className = `reader-page rd-mode-${mode}`;
    if (page.format) root.classList.add(`rd-fmt-${page.format}`);
    if (els.content) els.content.hidden = mode === 'online';
    updateControlVisibility();
    updateHeading();
  }

  function updateControlVisibility() {
    const isOnline = page.mode === 'online';
    const isLocal = page.mode === 'local';
    const isPdf = isLocal && page.format === 'pdf';
    const isPagedText = isLocal && (page.format === 'txt' || page.format === 'epub');
    els.fontGroup.hidden = !(isPagedText || (isOnline && page.format !== 'pdf'));
    els.lineGroup.hidden = !(isPagedText || (isOnline && page.format !== 'pdf'));
    els.pageNav.hidden = !isPagedText;
    els.pdfTools.hidden = !isPdf;
    els.tocBtn.hidden = !(isOnline || (isLocal && page.format === 'epub'));
    els.addShelfBtn.hidden = !isOnline;
    els.chapterbar.hidden = !isOnline;
    if (isPdf && page.reader && typeof page.reader.getState === 'function') {
      try {
        els.zoomVal.textContent = `${Math.round((page.reader.zoom || 1) * 100)}%`;
      } catch (_e) {
        /* ignore */
      }
    }
    updateChapterbar();
    updateAddShelfBtn();
    updateProgressUI();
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
        info.name || info.title || (page.shelfItem && page.shelfItem.title) || page.chapterTitle || '在线章节';
      const subs = [];
      if (page.chapterTitle) subs.push(page.chapterTitle);
      else subs.push(`第 ${page.chapterIndex + 1} 章`);
      if (info.author) subs.push(info.author);
      subs.push('在线章节');
      els.title.textContent = title;
      els.subtitle.textContent = subs.join(' · ');
    } else if (page.mode === 'local') {
      els.title.textContent = page.title || '未命名';
      const subs = [];
      if (page.author) subs.push(page.author);
      if (page.format) subs.push(String(page.format).toUpperCase());
      els.subtitle.textContent = subs.join(' · ') || '本地文件';
    }
    updateProgressUI();
  }

  function onlinePercent() {
    const total = page.totalChapters || page.chapters.length || 0;
    if (total > 0) {
      return Math.min(100, ((page.chapterIndex + 1) / total) * 100);
    }
    return clamp(page.progressState.percent || 0, 0, 100, 0);
  }

  function updateProgressUI() {
    let percent = 0;
    let pill = '—';
    let info = '';
    if (page.mode === 'online') {
      const total = page.totalChapters || page.chapters.length || 0;
      percent = onlinePercent();
      if (total > 0) {
        pill = `${Math.round(percent)}%`;
        info = `第 ${page.chapterIndex + 1} / ${total} 章`;
      } else {
        pill = `第 ${page.chapterIndex + 1} 章`;
        info = '';
      }
    } else if (page.mode === 'local') {
      percent = clamp(page.progressState.percent || 0, 0, 100, 0);
      pill = `${Math.round(percent)}%`;
      if (page.format === 'txt') {
        const tp = page.progressState.total_pages || 0;
        if (tp > 0) {
          info = `第 ${(page.progressState.page_index || 0) + 1} / ${tp} 页`;
        }
      } else if (page.format === 'pdf') {
        const tp = page.progressState.total_pages || 0;
        els.pageTotal.textContent = String(tp);
        if (tp > 0) els.pageInput.max = String(tp);
        if (document.activeElement !== els.pageInput) {
          els.pageInput.value = String((page.progressState.page_index || 0) + 1);
        }
      }
    }
    els.pill.textContent = pill;
    els.progressFill.style.width = `${Math.max(0, Math.min(100, percent))}%`;
    if (info) {
      els.pageInfo.textContent = info;
      els.pageInfo.hidden = false;
    } else {
      els.pageInfo.textContent = '';
      els.pageInfo.hidden = true;
    }
  }

  function updateChapterbar() {
    const isOnline = page.mode === 'online';
    els.chapterbar.hidden = !isOnline;
    if (!isOnline) return;
    const total = page.totalChapters || page.chapters.length || 0;
    els.chapterLabel.textContent =
      `第 ${page.chapterIndex + 1} 章` + (total > 0 ? ` / 共 ${total} 章` : '');
    els.prevChapter.disabled = page.loadingChapter || page.chapterIndex <= 0;
    els.nextChapter.disabled =
      page.loadingChapter || page.chapterAtEnd || (total > 0 && page.chapterIndex >= total - 1);
    root.querySelectorAll('[data-action="prev-chapter"]').forEach((b) => {
      if (b !== els.prevChapter) b.disabled = page.loadingChapter || page.chapterIndex <= 0;
    });
    root.querySelectorAll('[data-action="next-chapter"]').forEach((b) => {
      if (b !== els.nextChapter) b.disabled = els.nextChapter.disabled;
    });
  }

  function updateAddShelfBtn() {
    const isOnline = page.mode === 'online';
    els.addShelfBtn.hidden = !isOnline;
    if (!isOnline) return;
    const added = page.shelfId != null;
    els.addShelfBtn.disabled = added || page.addingShelf;
    els.addShelfBtn.textContent = added ? '已在书架' : page.addingShelf ? '加入中…' : '＋ 加入书架';
  }

  function updateTtsUi(state) {
    const s = (state && state.state) || 'idle';
    page.ttsState = s;
    els.ttsPlay.disabled = s !== 'idle';
    els.ttsPause.disabled = s !== 'speaking';
    els.ttsResume.disabled = s !== 'paused';
    els.ttsStop.disabled = s !== 'speaking' && s !== 'paused';
    let text = TTS_STATE_LABELS[s] || '未播放';
    if (s === 'speaking' || s === 'paused') {
      const title =
        (state && state.chapter_title) ||
        (page.mode === 'online' ? page.chapterTitle : '') ||
        '';
      if (title) text += ` · ${title}`;
      else if (state && state.chapter_index != null && page.mode === 'online') {
        text += ` · 第 ${Number(state.chapter_index) + 1} 章`;
      }
    }
    els.ttsStatus.textContent = `语音朗读 · ${text}`;
    els.ttsBar.dataset.state = s;
  }

  function renderVoices() {
    const tts = page.tts;
    const current = (tts && tts.settings.voice) || page.settings.ttsVoice || '';
    const voices = (tts && tts.voices) || page.voices || [];
    const list = voices.slice();
    if (current && !list.some((v) => v.id === current)) {
      list.unshift({ id: current, name: current, lang: '' });
    }
    els.ttsVoice.innerHTML =
      '<option value="">默认音色</option>' +
      list
        .map(
          (v) =>
            `<option value="${esc(v.id)}">${esc(v.name)}${v.lang ? ` · ${esc(v.lang)}` : ''}</option>`
        )
        .join('');
    els.ttsVoice.value = current || '';
    if (els.ttsVoice.value !== (current || '')) els.ttsVoice.value = '';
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
    if (els.content) {
      els.content.textContent = '';
      els.content.style.position = '';
    }
    els.main.classList.remove('rd-online');
    els.onlineWrap.hidden = true;
  }

  function renderStateView({ icon, title, desc, actions = [], spinner = false }) {
    els.main.classList.remove('rd-online');
    els.content.innerHTML = '';
    els.onlineWrap.hidden = true;
    const actionsHtml = actions
      .map(
        (a) =>
          `<button type="button" class="rd-btn${a.primary ? ' rd-btn-primary' : ''}" data-state-action="${esc(
            a.action
          )}">${esc(a.label)}</button>`
      )
      .join('');
    els.content.innerHTML = `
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
    if (page.destroyed) {
      return;
    }
    if (res && res.ok) {
      page.sessionId = res.session_id != null ? res.session_id : 'session';
      page.sessionStartedAt = Date.now();
    }
  }

  function endSession() {
    if (page.sessionId == null) return;
    const sid = page.sessionId;
    page.sessionId = null;
    const seconds = Math.max(0, Math.round((Date.now() - page.sessionStartedAt) / 1000));
    const params = { session_id: coerceId(sid), seconds, chapter_index: 0 };
    if (page.mode === 'online') params.chapter_index = page.chapterIndex;
    api('bookshelf.session.end', params);
  }

  function saveReaderSettingsNow() {
    if (readerSettingsTimer) {
      clearTimeout(readerSettingsTimer);
      readerSettingsTimer = null;
    }
    api('settings.update', {
      reader_theme: page.settings.theme,
      reader_font_size: page.settings.fontSize,
      reader_line_height: page.settings.lineHeight,
    });
  }

  function scheduleReaderSettingsSave() {
    if (readerSettingsTimer) clearTimeout(readerSettingsTimer);
    readerSettingsTimer = setTimeout(() => {
      readerSettingsTimer = null;
      saveReaderSettingsNow();
    }, 500);
  }

  /* ----------------------------- 阅读器回调 ----------------------------- */

  function handleReaderChange(state) {
    if (page.destroyed) return;
    const ps = page.progressState;
    ps.percent = clamp(state && state.percent != null ? state.percent : 0, 0, 100, 0);
    if (state && state.locator != null) ps.locator = String(state.locator);
    if (state && state.page_index != null) ps.page_index = Number(state.page_index) || 0;
    if (state && state.total_pages != null) ps.total_pages = Number(state.total_pages) || 0;
    if (state && state.char_offset != null) ps.char_offset = Number(state.char_offset) || 0;
    updateProgressUI();
    if (page.ready) {
      scheduleProgressSave();
      maybeMarkFinished();
    }
  }

  function syncProgressFromReader() {
    const r = page.reader;
    if (!r) return;
    try {
      const st =
        typeof r.getState === 'function'
          ? r.getState()
          : { percent: page.progressState.percent, locator: page.progressState.locator };
      const ps = page.progressState;
      ps.percent = clamp(st.percent != null ? st.percent : 0, 0, 100, 0);
      if (st.locator != null) ps.locator = String(st.locator);
      if (st.page_index != null) ps.page_index = Number(st.page_index) || 0;
      if (st.total_pages != null) ps.total_pages = Number(st.total_pages) || 0;
      if (st.char_offset != null) ps.char_offset = Number(st.char_offset) || 0;
      updateProgressUI();
    } catch (_e) {
      /* ignore */
    }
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
      showErrorState('暂不支持这种文件格式', `当前只支持 TXT、EPUB、PDF，这本书的格式是 ${String(
        page.format
      ).toUpperCase()}。`, { icon: '📄' });
      return;
    }
    updateHeading();
    startSession(page.bookId, 0);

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
      showErrorState('暂不支持这种文件格式', `当前只支持 TXT、EPUB、PDF。`, { icon: '📄' });
      return;
    }

    const prog = res.progress && typeof res.progress === 'object' ? res.progress : {};
    const progressLocator = prog.locator != null ? String(prog.locator) : '';
    const rawPct = prog.percent != null ? prog.percent : item.progress;
    const progressPercent = fromFraction(rawPct);
    const progressPageIndex =
      prog.page_index != null ? Number(prog.page_index) : item.page_index != null ? Number(item.page_index) : null;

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
        els.content.innerHTML = '';
        els.onlineWrap.hidden = true;
        els.main.classList.remove('rd-online');
        page.reader = new TxtReader(els.content, {
          fontSize: page.settings.fontSize,
          lineHeight: page.settings.lineHeight,
          theme: page.settings.theme,
          onChange: handleReaderChange,
        });
        const offsetMatch = /^(?:offset:)?(\d+)$/.exec(progressLocator);
        const numericLocator = offsetMatch ? Number(offsetMatch[1]) : null;
        page.reader.setText(file.text, {
          locator: numericLocator,
          percent: progressPercent,
        });
        page.ready = true;
        page.progressState.page_index = page.reader.getState().page_index || 0;
        page.progressState.total_pages = page.reader.getState().total_pages || 0;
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
        els.content.style.position = 'relative';
        els.content.innerHTML = '';
        const loadingEl = document.createElement('div');
        loadingEl.className = 'rd-state';
        loadingEl.style.cssText = 'position:absolute;inset:0;z-index:2;background:var(--rd-bg);';
        loadingEl.innerHTML =
          '<div class="rd-spinner" aria-hidden="true"></div><h2>正在解析 EPUB…</h2><p>首次打开会生成位置索引，稍等片刻。</p>';
        els.content.appendChild(loadingEl);
        const epubHost = document.createElement('div');
        epubHost.style.cssText = 'position:absolute;inset:0;';
        els.content.appendChild(epubHost);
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
        els.content.style.position = 'relative';
        els.content.innerHTML = '';
        const loadingEl = document.createElement('div');
        loadingEl.className = 'rd-state';
        loadingEl.style.cssText = 'position:absolute;inset:0;z-index:2;background:var(--rd-bg);';
        loadingEl.innerHTML =
          '<div class="rd-spinner" aria-hidden="true"></div><h2>正在解析 PDF…</h2><p>加载完成后即可翻页阅读。</p>';
        els.content.appendChild(loadingEl);
        const pdfHost = document.createElement('div');
        pdfHost.style.cssText = 'position:absolute;inset:0;';
        els.content.appendChild(pdfHost);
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
    els.chapterTitle.textContent = title || '';
    els.chapterBody.innerHTML = '';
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
    els.chapterBody.appendChild(frag);
  }

  async function loadChapter(index, opts = {}) {
    if (page.destroyed || page.route !== 'online') return false;
    const target = Math.max(0, Number(index) || 0);
    if (page.loadingChapter) return false;
    if (page.totalChapters > 0 && target >= page.totalChapters) {
      if (!opts.silent) toast('已经是最后一章了', 'info');
      page.chapterAtEnd = true;
      updateChapterbar();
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
    updateChapterbar();
    if (opts.initial) {
      showLoadingState(target === 0 ? '正在加载章节…' : `正在加载第 ${target + 1} 章…`);
    }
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
        showErrorState('章节加载失败', errorMsg, {
          icon: '📡',
          onRetry: () => openOnline(),
        });
      } else if (isLastChapterError(errorMsg)) {
        page.chapterAtEnd = true;
        toast('已经是最后一章了', 'info');
        updateChapterbar();
      } else {
        toast(errorMsg, 'error');
        updateChapterbar();
      }
      return false;
    }
    const actualIndex =
      res.chapter_index != null && Number.isFinite(Number(res.chapter_index))
        ? Number(res.chapter_index)
        : target;
    const paragraphs = contentToParagraphs(res.content || '');
    const tocTitle = page.chapters[actualIndex] && page.chapters[actualIndex].title;
    const title =
      (res.title && String(res.title).trim()) || tocTitle || `第 ${actualIndex + 1} 章`;
    page.chapterIndex = actualIndex;
    page.chapterTitle = title;
    page.paragraphs = paragraphs;
    page.currentText = paragraphs.join('\n');
    page.chapterAtEnd = false;
    page.loadingChapter = false;
    page.ready = true;

    renderArticle(title, paragraphs);
    els.onlineWrap.hidden = false;
    els.main.classList.add('rd-online');
    els.content.innerHTML = '';
    setMode('online');
    syncProgressFromReader();
    updateHeading();
    updateControlVisibility();
    try {
      els.main.scrollTop = 0;
    } catch (_e) {
      /* ignore */
    }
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
        if (!page.totalChapters && match.total_chapters) {
          page.totalChapters = Number(match.total_chapters) || 0;
        }
        if (match.progress != null && Number(match.progress) > 0) {
          page.progressState.percent = fromFraction(match.progress);
        }
        updateAddShelfBtn();
        updateChapterbar();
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
    // 书目信息
    api('sources.book_info', { source_id: page.sourceId, book_url: page.bookUrl }).then((res) => {
      if (page.destroyed || !res || !res.ok) return;
      const info = res.book && typeof res.book === 'object' ? res.book : res;
      page.bookInfo = info;
      if (page.shelfItem && !page.shelfItem.title && info && (info.name || info.title)) {
        page.shelfItem.title = info.name || info.title;
      }
      updateHeading();
    });
    // 目录（用于总章数与章节跳转）
    api('sources.toc', { source_id: page.sourceId, book_url: page.bookUrl }).then((res) => {
      if (page.destroyed || !res || !res.ok) return;
      const chapters = Array.isArray(res.chapters) ? res.chapters : Array.isArray(res.items) ? res.items : [];
      page.chapters = chapters;
      page.totalChapters = chapters.length;
      updateChapterbar();
      updateHeading();
      if (page.mode === 'online' && page.shelfId != null) scheduleProgressSave();
    });
    // 是否已在书架
    findShelfEntry().then((match) => {
      if (page.destroyed) return;
      if (match) {
        if (!page.totalChapters && match.total_chapters) {
          page.totalChapters = Number(match.total_chapters) || 0;
          updateChapterbar();
        }
        startSession(match.id, page.chapterIndex);
      }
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
      updateChapterbar();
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
    updateAddShelfBtn();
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
      updateAddShelfBtn();
      return;
    }
    const item = res.item || params;
    page.shelfItem = item;
    page.shelfId = item.id != null ? item.id : 'added';
    toast(`已将《${title}》加入书架`, 'success');
    updateAddShelfBtn();
    updateHeading();
    page.progressState.percent = onlinePercent();
    flushProgress({ force: true });
    if (item.id != null) startSession(item.id, page.chapterIndex);
  }

  /* ----------------------------- 弹窗 / 目录 ----------------------------- */

  function closeModal() {
    if (!activeModal) return;
    const m = activeModal;
    activeModal = null;
    document.removeEventListener('keydown', m.onKey, true);
    if (m.el && m.el.parentNode) m.el.parentNode.removeChild(m.el);
  }

  function openModal(title, bodyBuilder, maxWidth = 560) {
    closeModal();
    const backdrop = document.createElement('div');
    backdrop.className = 'rd-modal-backdrop';
    backdrop.setAttribute('data-db-modal', '1');
    backdrop.innerHTML = `
      <div class="rd-modal" role="dialog" aria-modal="true" aria-label="${esc(title)}" style="max-width:${maxWidth}px">
        <div class="rd-modal-head">
          <h3>${esc(title)}</h3>
          <button type="button" class="rd-modal-close" data-modal-close aria-label="关闭">×</button>
        </div>
        <div class="rd-modal-body" data-role="modal-body"></div>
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
    backdrop.querySelectorAll('[data-modal-close]').forEach((b) => b.addEventListener('click', () => closeModal()));
    document.body.appendChild(backdrop);
    activeModal = { el: backdrop, onKey };
    const body = backdrop.querySelector('[data-role="modal-body"]');
    if (typeof bodyBuilder === 'function') bodyBuilder(body, backdrop);
    return backdrop;
  }

  function showTocModalLoading() {
    openModal('目录', (body) => {
      body.innerHTML =
        '<div class="rd-modal-hint" style="display:flex;align-items:center;gap:8px"><span class="rd-spinner" style="width:16px;height:16px;margin:0"></span>正在获取目录…</div>';
    });
  }

  function renderTocModal(items, opts = {}) {
    // items: [{ key, label, level, active, volume }]
    openModal(opts.title || '目录', (body, backdrop) => {
      if (!items.length) {
        body.innerHTML = '<div class="rd-modal-hint">这本（章）书暂时没有可用的目录。</div>';
        return;
      }
      const list = document.createElement('div');
      list.className = 'rd-toc-list';
      items.forEach((item, idx) => {
        const btn = document.createElement('button');
        btn.type = 'button';
        btn.className = `rd-toc-item${item.active ? ' active' : ''}${item.volume ? ' volume' : ''}`;
        if (!item.volume) btn.dataset.tocIndex = String(idx);
        btn.style.paddingLeft = `${10 + Math.min(3, item.level || 0) * 16}px`;
        const idxSpan = document.createElement('span');
        idxSpan.className = 'rd-toc-idx';
        idxSpan.textContent = item.num != null ? String(item.num) : '';
        const labelSpan = document.createElement('span');
        labelSpan.className = 'rd-toc-label';
        labelSpan.textContent = item.label;
        btn.append(idxSpan, labelSpan);
        if (!item.volume) {
          btn.addEventListener('click', () => {
            closeModal();
            if (typeof opts.onSelect === 'function') opts.onSelect(item);
          });
        }
        list.appendChild(btn);
      });
      body.innerHTML = '';
      body.appendChild(list);
      const active = list.querySelector('.rd-toc-item.active');
      if (active && typeof active.scrollIntoView === 'function') {
        setTimeout(() => {
          try {
            active.scrollIntoView({ block: 'center' });
          } catch (_e) {
            /* ignore */
          }
        }, 30);
      }
    });
  }

  async function openToc() {
    if (page.mode === 'online') {
      if (page.chapters.length) {
        showOnlineTocFrom(page.chapters);
        return;
      }
      showTocModalLoading();
      const res = await api('sources.toc', { source_id: page.sourceId, book_url: page.bookUrl });
      if (page.destroyed) return;
      if (!res || !res.ok) {
        closeModal();
        toast((res && res.error) || '获取目录失败', 'error');
        return;
      }
      const chapters = Array.isArray(res.chapters) ? res.chapters : Array.isArray(res.items) ? res.items : [];
      page.chapters = chapters;
      page.totalChapters = chapters.length;
      updateChapterbar();
      updateHeading();
      if (page.shelfId != null) scheduleProgressSave();
      showOnlineTocFrom(chapters);
      return;
    }
    if (page.mode === 'local' && page.format === 'epub' && page.reader && typeof page.reader.getToc === 'function') {
      const toc = page.reader.getToc() || [];
      const items = toc.map((t, i) => ({
        key: t.href || `toc-${i}`,
        href: t.href,
        label: t.label || `章节 ${i + 1}`,
        level: t.level || 0,
        active: false,
      }));
      renderTocModal(items, {
        title: '目录',
        onSelect: (item) => {
          if (page.reader && item.href) {
            page.reader.goTo(item.href).then(() => syncProgressFromReader());
          }
        },
      });
    }
  }

  function showOnlineTocFrom(chapters) {
    let counter = 0;
    const items = chapters.map((ch, i) => {
      if (!ch || typeof ch !== 'object') return null;
      const index = ch.index != null && Number.isFinite(Number(ch.index)) ? Number(ch.index) : i;
      const isVolume = !!ch.is_volume || (ch.url == null && ch.is_volume);
      if (!isVolume) counter += 1;
      return {
        chapterIndex: index,
        label: ch.title || `第 ${index + 1} 章`,
        num: isVolume ? '' : String(counter),
        level: 0,
        active: !isVolume && index === page.chapterIndex,
        volume: isVolume,
      };
    }).filter(Boolean);
    renderTocModal(items, {
      title: '目录',
      onSelect: (item) => {
        if (item.chapterIndex != null && item.chapterIndex !== page.chapterIndex) {
          loadChapter(item.chapterIndex);
        } else if (item.chapterIndex === page.chapterIndex) {
          try {
            els.main.scrollTop = 0;
          } catch (_e) {
            /* ignore */
          }
        }
      },
    });
  }

  /* ----------------------------- TTS ----------------------------- */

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
      items = [
        {
          chapter_index: page.chapterIndex,
          title: page.chapterTitle || `第 ${page.chapterIndex + 1} 章`,
          text: page.currentText,
        },
      ];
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
        items = [
          {
            chapter_index: idx,
            title: `${page.title || 'PDF'} · 第 ${idx + 1} 页`,
            text,
          },
        ];
      }
    }
    if (!items.length) {
      toast('当前没有可朗读的内容', 'info');
      return;
    }
    const payload = {
      items,
      voice: els.ttsVoice.value || '',
      rate: Number(els.ttsRate.value) || page.settings.ttsRate || 180,
      auto_next: !!els.ttsAutoNext.checked,
    };
    if (page.mode === 'online') {
      payload.source = {
        source_id: page.sourceId,
        book_url: page.bookUrl,
        total_chapters: page.totalChapters || page.chapters.length || 0,
      };
    }
    if (!page.tts) return;
    els.ttsPlay.disabled = true;
    const res = await page.tts.play(payload);
    if (page.destroyed) return;
    if (!res || !res.ok) {
      // onError 已提示，恢复按钮状态
      updateTtsUi(page.tts.state);
    }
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

  /* ----------------------------- 事件 ----------------------------- */

  async function onToolbarClick(e) {
    const stateBtn = e.target.closest('[data-state-action]');
    if (stateBtn) {
      const act = stateBtn.getAttribute('data-state-action');
      if (act === 'retry' && typeof page.retryFn === 'function') {
        const fn = page.retryFn;
        page.retryFn = null;
        await fn();
      } else if (act === 'back') {
        go('#/bookshelf');
      } else if (act === 'go-sources') {
        go('#/sources');
      }
      return;
    }
    const actionEl = e.target.closest('[data-action]');
    if (!actionEl) return;
    const action = actionEl.getAttribute('data-action');
    switch (action) {
      case 'back':
        go('#/bookshelf');
        break;
      case 'font-down':
      case 'font-up': {
        const delta = action === 'font-up' ? 1 : -1;
        const next = clamp(page.settings.fontSize + delta, FONT_MIN, FONT_MAX, 18);
        if (next === page.settings.fontSize) return;
        page.settings.fontSize = next;
        applyThemeVars();
        applyThemeToReader();
        scheduleReaderSettingsSave();
        break;
      }
      case 'line-down':
      case 'line-up': {
        const delta = action === 'line-up' ? 0.1 : -0.1;
        const next = clamp(Math.round((page.settings.lineHeight + delta) * 10) / 10, LINE_MIN, LINE_MAX, 1.8);
        if (Math.abs(next - page.settings.lineHeight) < 0.001) return;
        page.settings.lineHeight = next;
        applyThemeVars();
        applyThemeToReader();
        scheduleReaderSettingsSave();
        break;
      }
      case 'toc':
        openToc();
        break;
      case 'add-shelf':
        addToShelf();
        break;
      case 'prev-chapter':
        goChapter(-1);
        break;
      case 'next-chapter':
        goChapter(1);
        break;
      case 'page-prev':
        if (page.reader && typeof page.reader.prev === 'function') {
          try {
            const ret = page.reader.prev();
            if (ret && typeof ret.catch === 'function') ret.catch(() => {});
          } catch (_e) {
            /* ignore */
          }
        }
        break;
      case 'page-next':
        if (page.reader && typeof page.reader.next === 'function') {
          try {
            const ret = page.reader.next();
            if (ret && typeof ret.catch === 'function') ret.catch(() => {});
          } catch (_e) {
            /* ignore */
          }
        }
        break;
      case 'zoom-out':
      case 'zoom-in': {
        if (!page.reader || typeof page.reader.setZoom !== 'function') return;
        const cur = Number(page.reader.zoom) || 1;
        const delta = action === 'zoom-in' ? 0.1 : -0.1;
        const next = clamp(Math.round((cur + delta) * 100) / 100, 0.5, 3, 1);
        page.reader.setZoom(next).then(() => {
          if (page.destroyed) return;
          els.zoomVal.textContent = `${Math.round(next * 100)}%`;
        }).catch((err) => toast((err && err.message) || '缩放失败', 'error'));
        break;
      }
      case 'tts-play':
        handleTtsPlay();
        break;
      case 'tts-pause':
        handleTtsAction('pause');
        break;
      case 'tts-resume':
        handleTtsAction('resume');
        break;
      case 'tts-stop':
        handleTtsAction('stop');
        break;
      default:
        break;
    }
  }

  function onChange(e) {
    const t = e.target;
    if (!t) return;
    if (t === els.themeSelect) {
      const theme = t.value;
      if (!READER_THEMES[theme]) return;
      page.settings.theme = theme;
      applyThemeVars();
      applyThemeToReader();
      scheduleReaderSettingsSave();
      return;
    }
    if (t === els.pageInput) {
      if (page.mode === 'local' && page.format === 'pdf' && page.reader) {
        const total = page.reader.getTotalPages ? page.reader.getTotalPages() : 0;
        let n = parseInt(t.value, 10);
        if (!Number.isFinite(n)) n = (page.progressState.page_index || 0) + 1;
        n = Math.max(1, Math.min(total || n, n));
        page.reader.goToPage(n - 1).catch((err) => toast((err && err.message) || '翻页失败', 'error'));
      }
      return;
    }
    if (t === els.ttsAutoNext) {
      page.settings.ttsAutoNext = !!t.checked;
      saveTtsSettingDebounced({ auto_next: !!t.checked });
      return;
    }
    if (t === els.ttsVoice) {
      page.settings.ttsVoice = t.value || '';
      saveTtsSettingDebounced({ voice: t.value || '' });
      return;
    }
    if (t === els.ttsRate) {
      const rate = Number(t.value) || 180;
      page.settings.ttsRate = rate;
      els.ttsRateVal.textContent = String(rate);
      saveTtsSettingDebounced({ rate });
    }
  }

  function onInput(e) {
    const t = e.target;
    if (t === els.ttsRate) {
      const rate = Number(t.value) || 180;
      els.ttsRateVal.textContent = String(rate);
      page.settings.ttsRate = rate;
      saveTtsSettingDebounced({ rate });
    }
  }

  function onKeydown(e) {
    if (page.destroyed) return;
    const t = e.target;
    if (t === els.pageInput && e.key === 'Enter') {
      e.preventDefault();
      els.pageInput.blur();
      onChange({ target: els.pageInput });
    }
  }

  function onWindowKeydown(e) {
    if (page.destroyed) return;
    if (page.mode !== 'online' || e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey) return;
    if (isTypingTarget(e.target) || hasOpenDialog()) return;
    if (e.key === 'ArrowLeft' && !els.prevChapter.disabled) {
      e.preventDefault();
      goChapter(-1);
    } else if (e.key === 'ArrowRight' && !els.nextChapter.disabled) {
      e.preventDefault();
      goChapter(1);
    }
  }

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

  root.addEventListener('click', onToolbarClick);
  root.addEventListener('change', onChange);
  root.addEventListener('input', onInput);
  root.addEventListener('keydown', onKeydown);
  window.addEventListener('keydown', onWindowKeydown);
  window.addEventListener('resize', fitPageHeight);
  window.addEventListener('beforeunload', onBeforeUnload);

  /* ----------------------------- 初始化 ----------------------------- */

  async function init() {
    fitPageHeight();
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
    const s = settingsRes && settingsRes.ok && settingsRes.settings && typeof settingsRes.settings === 'object'
      ? settingsRes.settings
      : {};
    page.settings.theme = READER_THEMES[s.reader_theme] ? s.reader_theme : 'warm';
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
    applyThemeVars();
    renderVoices();
    els.ttsRate.value = String(clamp(page.settings.ttsRate, 80, 400, 180));
    els.ttsRateVal.textContent = String(page.settings.ttsRate);
    els.ttsAutoNext.checked = page.settings.ttsAutoNext !== false;
    els.ttsVoice.value = page.settings.ttsVoice || '';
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
    if (readerSettingsTimer) {
      clearTimeout(readerSettingsTimer);
      readerSettingsTimer = null;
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
    if (activeModal) closeModal();
    root.removeEventListener('click', onToolbarClick);
    root.removeEventListener('change', onChange);
    root.removeEventListener('input', onInput);
    root.removeEventListener('keydown', onKeydown);
    window.removeEventListener('keydown', onWindowKeydown);
    window.removeEventListener('resize', fitPageHeight);
    window.removeEventListener('beforeunload', onBeforeUnload);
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
  if (!page.destroyed) fitPageHeight();
  return cleanup;
}
