// desktop/lib/reader.js
// 本地文件读取 + TXT 自绘分页 / EPUB.js / PDF.js 阅读器封装（原生 ES Modules）
import { call } from './api.js';

const VENDOR_BASE = new URL('../vendor/', import.meta.url);

function vendorUrl(name) {
  return new URL(name, VENDOR_BASE).href;
}

/* ------------------------------------------------------------------ *
 * 通用工具
 * ------------------------------------------------------------------ */

// 开源阅读（Legado）原版背景：纸白 / 米黄 / 羊皮纸 / 淡绿 / 浅灰 / 夜间黑 / 纯黑。
// 旧的 light / warm / sepia / dark 键保留，供已存设置兼容映射。
export const READER_THEMES = {
  white: {
    name: 'white',
    label: '纸白',
    bg: '#FCFCFC',
    ink: '#1F1F1F',
    muted: '#777777',
    border: '#E4E4E4',
    accent: '#b4552d',
    panel: '#F5F5F5',
  },
  warm: {
    name: 'warm',
    label: '米黄',
    bg: '#F4EFE4',
    ink: '#25322A',
    muted: '#6B746C',
    border: '#E3D8C4',
    accent: '#9c5a2f',
    panel: '#FBF7EE',
  },
  sepia: {
    name: 'sepia',
    label: '羊皮纸',
    bg: '#F0E6D2',
    ink: '#4A3B2A',
    muted: '#7A6A55',
    border: '#D8C7A4',
    accent: '#9c5a2f',
    panel: '#E9DCC0',
  },
  green: {
    name: 'green',
    label: '淡绿',
    bg: '#EFF1E4',
    ink: '#2E3A2B',
    muted: '#6E7A6B',
    border: '#D6DBC6',
    accent: '#5d7a4a',
    panel: '#F7F8F0',
  },
  grey: {
    name: 'grey',
    label: '浅灰',
    bg: '#EDEDED',
    ink: '#262626',
    muted: '#767676',
    border: '#DBDBDB',
    accent: '#6a6a6a',
    panel: '#F6F6F6',
  },
  dark: {
    name: 'dark',
    label: '夜间黑',
    bg: '#151614',
    ink: '#C9C6BC',
    muted: '#8E8C84',
    border: '#33352F',
    accent: '#d98b5f',
    panel: '#1F201D',
  },
  black: {
    name: 'black',
    label: '纯黑',
    bg: '#000000',
    ink: '#B0B0B0',
    muted: '#7D7D7D',
    border: '#2A2A2A',
    accent: '#B0B0B0',
    panel: '#141414',
  },
  // ---- 旧键兼容（已存设置读取后原样可用） ----
  light: {
    name: 'light',
    label: '明亮',
    bg: '#fffdf9',
    ink: '#2e231c',
    muted: '#8a7a6b',
    border: '#eadfce',
    accent: '#b4552d',
    panel: '#fff8ee',
  },
};

/** 旧主题键 → Legado 主题键。 */
export function normalizeReaderTheme(name) {
  const map = { light: 'white', warm: 'warm', sepia: 'sepia', dark: 'dark' };
  const key = String(name || '').trim();
  if (READER_THEMES[key]) return key;
  return map[key] || 'warm';
}

export function getReaderTheme(name) {
  const key = normalizeReaderTheme(name);
  return READER_THEMES[key];
}

export function clampNumber(value, min, max, fallback) {
  const n = Number(value);
  if (!Number.isFinite(n)) return fallback;
  return Math.min(max, Math.max(min, n));
}

export function normalizeText(text) {
  return String(text == null ? '' : text)
    .replace(/^﻿/, '')
    .replace(/\r\n?/g, '\n');
}

export function inferFormat(path) {
  const m = /\.([a-zA-Z0-9]+)(?:[?#].*)?$/.exec(String(path || ''));
  return m ? m[1].toLowerCase() : '';
}

export function isTypingTarget(target) {
  if (!target || !target.tagName) return false;
  const tag = target.tagName;
  return (
    tag === 'INPUT' ||
    tag === 'TEXTAREA' ||
    tag === 'SELECT' ||
    target.isContentEditable === true
  );
}

export function hasOpenDialog() {
  try {
    return !!document.querySelector(
      '[data-db-modal="1"], .modal-backdrop, .modal-overlay, .dialog-backdrop, ' +
        '.bs-modal-backdrop, .src-modal-backdrop, .reader-modal-backdrop, [role="dialog"]'
    );
  } catch (_e) {
    return false;
  }
}

function debounce(fn, wait) {
  let timer = null;
  const wrapped = (...args) => {
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => {
      timer = null;
      fn(...args);
    }, wait);
  };
  wrapped.cancel = () => {
    if (timer) clearTimeout(timer);
    timer = null;
  };
  return wrapped;
}

export function base64ToUint8Array(base64) {
  const clean = String(base64 || '')
    .replace(/^data:[^,]*,/, '')
    .replace(/\s+/g, '')
    .replace(/-/g, '+')
    .replace(/_/g, '/');
  const padded = clean + '='.repeat((4 - (clean.length % 4)) % 4);
  const bin = atob(padded);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i += 1) bytes[i] = bin.charCodeAt(i);
  return bytes;
}

export function base64ToArrayBuffer(base64) {
  const bytes = base64ToUint8Array(base64);
  return bytes.buffer;
}

/* ------------------------------------------------------------------ *
 * TXT 分章：按「第…章 / 第…卷 / 第…节 / 序章 / 楔子」等标题行切章
 * 标题行判定：位于行首、与上一个标题之间间隔不小于 200 字（避免把正文里的「第七章」误当标题）。
 * 返回的偏移区间覆盖全文，不丢字符。
 * ------------------------------------------------------------------ */

const TXT_TITLE_STRICT =
  /^[ \t　]*(?:(?:第[0-9０-９一二三四五六七八九十百千万零两〇]+[章节回卷部篇集条])|(?:序[章幕]?|楔子|引子|开篇|正文|终章|番外|后记|尾声|附录|结语))[ \t：:·、,.—\-]*([^\n\r]*)[ \t　]*$/;

const TXT_TITLE_LOOSE = /^[ \t　]*第[0-9０-９一二三四五六七八九十百千万零两〇]+[^\n\r]{0,40}$/;

const TXT_CHAPTER_MIN_GAP = 200;

/** 把 TXT 全文切成章节列表：[{ index, title, start, end }]。 */
export function splitTxtChapters(text, bookTitle = '') {
  const full = normalizeText(text);
  if (!full.trim()) return [];
  const lines = full.split('\n');
  const candidates = [];
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    const m = TXT_TITLE_STRICT.exec(line) || TXT_TITLE_LOOSE.exec(line);
    if (!m) continue;
    const title = (m[1] != null && m[1].trim()) ? m[1].trim() : line.trim();
    if (!title) continue;
    const offset = line ? full.indexOf(line, 0) : 0;
    candidates.push({ title, offset: offset >= 0 ? offset : 0 });
  }
  const kept = [];
  for (const c of candidates) {
    if (kept.length && c.offset - kept[kept.length - 1].offset < TXT_CHAPTER_MIN_GAP) continue;
    kept.push(c);
  }
  const starts = kept.length ? kept : [{ title: String(bookTitle || '').trim() || '正文', offset: 0 }];
  return starts.map((c, i) => ({
    index: i,
    title: c.title,
    start: c.offset,
    end: i + 1 < starts.length ? starts[i + 1].offset : full.length,
  }));
}

/* ------------------------------------------------------------------ *
 * reader.read_file 封装
 * ------------------------------------------------------------------ */

/**
 * 读取本地文件（txt 返回 text，epub/pdf 返回 base64）。
 * 失败时抛出带中文说明的 Error。
 */
export async function readLocalFile(path, callFn = call) {
  if (!path) throw new Error('缺少本地文件路径');
  const res = await callFn('reader.read_file', { path });
  if (!res || !res.ok) {
    throw new Error((res && res.error) || '读取本地文件失败');
  }
  const fmt = String(res.format || inferFormat(path) || '').toLowerCase();
  if (!fmt) throw new Error('无法识别文件格式（仅支持 TXT / EPUB / PDF）');
  if (fmt !== 'txt' && fmt !== 'epub' && fmt !== 'pdf') {
    throw new Error(`暂不支持阅读 ${fmt.toUpperCase()} 格式（支持 TXT / EPUB / PDF）`);
  }
  return {
    format: fmt,
    title: res.title || '',
    text: res.text,
    base64: res.base64,
  };
}

/* ------------------------------------------------------------------ *
 * 文本辅助：把一段文字切成段落（TXT / 在线章节共用）
 * ------------------------------------------------------------------ */

const HTML_ENTITIES = {
  amp: '&',
  lt: '<',
  gt: '>',
  quot: '"',
  apos: "'",
  nbsp: ' ',
  ldquo: '“',
  rdquo: '”',
  lsquo: '‘',
  rsquo: '’',
  hellip: '…',
  mdash: '—',
  ndash: '–',
  middot: '·',
};

function decodeEntitiesBasic(str) {
  return String(str || '').replace(/&(#x?[0-9a-fA-F]+|[a-zA-Z]+);/g, (m, name) => {
    if (name[0] === '#') {
      const isHex = name[1] === 'x' || name[1] === 'X';
      const code = parseInt(name.slice(isHex ? 2 : 1), isHex ? 16 : 10);
      if (!Number.isFinite(code) || code <= 0 || code > 0x10ffff) return m;
      try {
        return String.fromCodePoint(code);
      } catch (_e) {
        return m;
      }
    }
    const key = name.toLowerCase();
    return Object.prototype.hasOwnProperty.call(HTML_ENTITIES, key) ? HTML_ENTITIES[key] : m;
  });
}

/**
 * 把在线章节的 content（可能是 HTML 或纯文本）转为安全的段落数组。
 * 绝不保留任何 HTML 标签，最终用 textContent 渲染以避免 XSS。
 */
export function contentToParagraphs(raw) {
  let text = normalizeText(raw);
  if (!text.trim()) return [];
  if (/<[a-zA-Z][^>]*>/.test(text)) {
    text = text
      .replace(/<!--[\s\S]*?-->/g, '\n')
      .replace(/<(script|style|noscript|iframe|object|embed|template|svg|canvas)\b[\s\S]*?<\/\1>/gi, '\n')
      .replace(/<\/?(script|style|noscript|iframe|object|embed|template|svg|canvas)\b[^>]*>/gi, '\n')
      .replace(/<br\s*\/?>/gi, '\n')
      .replace(/<\/?(p|div|section|article|header|footer|aside|main|h[1-6]|li|ul|ol|dl|dt|dd|blockquote|pre|tr|table|hr)\b[^>]*>/gi, '\n')
      .replace(/<[^>]*>/g, '');
    text = decodeEntitiesBasic(text);
  }
  text = text.replace(/ /g, ' ');
  const paragraphs = [];
  const lines = text.split('\n');
  for (const line of lines) {
    const cleaned = line.replace(/^[\s　]+/, '').replace(/[\s　]+$/, '');
    if (cleaned) paragraphs.push(cleaned);
  }
  return paragraphs;
}

/* ------------------------------------------------------------------ *
 * TXT 自绘分页阅读器
 * ------------------------------------------------------------------ */

const TXT_FONT_FAMILY =
  '"Songti SC", "Noto Serif SC", "Source Han Serif SC", "SimSun", Georgia, serif';

function renderParagraphs(el, chunk, opts = {}) {
  const { indent = 2, paraSpacing = 0.52, align = 'left' } = opts;
  el.textContent = '';
  const lines = String(chunk || '').split('\n');
  const frag = document.createDocumentFragment();
  let count = 0;
  for (let i = 0; i < lines.length; i += 1) {
    const cleaned = lines[i]
      .replace(/^[\s　]+/, '')
      .replace(/[\s　]+$/, '');
    if (!cleaned) continue;
    const p = document.createElement('p');
    p.style.cssText =
      `margin:0 0 ${paraSpacing}em 0;padding:0;text-indent:${indent}em;text-align:${align};` +
      'white-space:pre-wrap;overflow-wrap:anywhere;word-break:break-word;';
    p.textContent = cleaned;
    frag.appendChild(p);
    count += 1;
  }
  if (count === 0 && chunk) {
    // 只有空白的分片：不渲染（避免出现空白页）
    el.appendChild(document.createTextNode(''));
    return;
  }
  el.appendChild(frag);
}

export class TxtReader {
  constructor(container, options = {}) {
    if (!container) throw new Error('TxtReader 缺少容器');
    this.container = container;
    this.options = options;
    this.fontSize = clampNumber(options.fontSize, 12, 40, 18);
    this.lineHeight = clampNumber(options.lineHeight, 1.1, 3, 1.8);
    this.letterSpacing = clampNumber(options.letterSpacing, 0, 4, 0);
    // 开源阅读（Legado）排版项：首行缩进（em）、段间距（em）、对齐（left/justify/center）
    this.firstLineIndent = clampNumber(options.firstLineIndent, 0, 8, 2);
    this.paraSpacing = clampNumber(options.paraSpacing, 0, 3, 0.52);
    this.alignment = options.alignment === 'justify' || options.alignment === 'center' ? options.alignment : 'left';
    this.fontFamily = options.fontFamily || TXT_FONT_FAMILY;
    this.theme = options.theme || 'warm';
    this.text = '';
    this.pages = [];
    this.chapters = [];
    this.pageIndex = 0;
    this.chapterIndex = 0;
    this.scrollOffset = 0;
    this.destroyed = false;
    this._lastWheelAt = 0;
    this._relayoutQueued = false;
    this._lastSize = { w: 0, h: 0 };

    this._onKeyDown = (e) => this._handleKey(e);
    this._onWheel = (e) => this._handleWheel(e);
    this._onResize = debounce(() => this._handleResize(), 240);

    this._buildDom();

    if (options.bindKeys !== false) window.addEventListener('keydown', this._onKeyDown);
    window.addEventListener('resize', this._onResize);
    this.root.addEventListener('wheel', this._onWheel, { passive: false });
  }

  _buildDom() {
    this.root = document.createElement('div');
    this.root.className = 'txt-reader-root';
    this.root.style.cssText =
      'position:relative;width:100%;height:100%;max-width:860px;margin:0 auto;' +
      'box-sizing:border-box;padding:28px 44px;overflow:hidden;';
    this.viewport = document.createElement('div');
    this.viewport.className = 'txt-reader-viewport';
    this.viewport.style.cssText =
      'position:relative;width:100%;height:100%;overflow:hidden;box-sizing:border-box;';
    this.root.appendChild(this.viewport);

    this.measure = document.createElement('div');
    this.measure.className = 'txt-reader-measure';
    this.measure.setAttribute('aria-hidden', 'true');
    this.measure.style.cssText =
      'position:absolute;left:-99999px;top:0;visibility:hidden;pointer-events:none;' +
      'box-sizing:border-box;margin:0;padding:0;height:auto;';
    this.root.appendChild(this.measure);

    this.container.innerHTML = '';
    this.container.appendChild(this.root);
    this._applyStyles();
  }

  _applyStyles() {
    const t = getReaderTheme(this.theme);
    this.root.style.background = t.bg;
    this.viewport.style.color = t.ink;
    for (const el of [this.viewport, this.measure]) {
      el.style.fontSize = `${this.fontSize}px`;
      el.style.lineHeight = String(this.lineHeight);
      el.style.letterSpacing = `${this.letterSpacing}px`;
      el.style.fontFamily = this.fontFamily;
      el.style.color = t.ink;
    }
  }

  _availableSize() {
    const w = Math.floor(this.viewport.clientWidth || this.root.clientWidth - 80);
    const h = Math.floor(this.viewport.clientHeight || this.root.clientHeight - 48);
    return { w: Math.max(80, w), h: Math.max(60, h) };
  }

  _fits(chunk, width, height) {
    this.measure.style.width = `${width}px`;
    renderParagraphs(this.measure, chunk, this._typo());
    const rect = this.measure.getBoundingClientRect();
    return rect.height <= height + 0.5;
  }

  _typo() {
    return {
      indent: this.firstLineIndent,
      paraSpacing: this.paraSpacing,
      align: this.alignment,
    };
  }

  _paginateAll() {
    const { w, h } = this._availableSize();
    const text = this.text;
    const len = text.length;
    const pages = [];
    if (!len) return pages;
    let start = 0;
    // 跳过开头的空白/换行，避免产生只有空白的页
    while (start < len && /\s/.test(text[start])) start += 1;
    if (start >= len) return pages;

    let guard = 0;
    while (start < len && guard < 200000) {
      guard += 1;
      // 上限：按字数估算，避免一整页取太多
      let hi = Math.min(len - start, 3600);
      let lo = 1;
      // 二分查找能放进页面的最大字符数
      while (lo < hi) {
        const mid = Math.ceil((lo + hi) / 2);
        if (this._fits(text.slice(start, start + mid), w, h)) lo = mid;
        else hi = mid - 1;
      }
      let count = Math.max(1, lo);
      let end = start + count;
      if (end < len) {
        // 不切断代理对（emoji 等）
        const lastCode = text.charCodeAt(end - 1);
        if (lastCode >= 0xd800 && lastCode <= 0xdbff) end = Math.min(len, end + 1);
      }
      if (end < len && count > 180) {
        // 尽量在接近页尾的换行处断页，阅读更自然
        const chunk = text.slice(start, end);
        const nl = chunk.lastIndexOf('\n');
        if (nl > chunk.length * 0.62) end = start + nl + 1;
      }
      pages.push({ start, end });
      start = end;
      // 下一页开头跳过纯换行/空白
      while (start < len && (text[start] === '\n' || text[start] === '\r')) start += 1;
    }
    return pages;
  }

  _findPageForOffset(offset) {
    if (!this.pages.length) return -1;
    const off = Math.max(0, Math.min(this.text.length, Number(offset) || 0));
    for (let i = 0; i < this.pages.length; i += 1) {
      if (off < this.pages[i].end) return i;
    }
    return this.pages.length - 1;
  }

  _layout(anchorOffset) {
    if (this.destroyed) return;
    const { w, h } = this._availableSize();
    this._lastSize = { w, h };
    this.pages = this._paginateAll();
    this.chapters = splitTxtChapters(this.text, '');
    if (!this.pages.length) {
      this.pageIndex = 0;
      this.viewport.textContent = '';
      const empty = document.createElement('div');
      empty.style.cssText = 'padding:48px 16px;text-align:center;opacity:.65;';
      empty.textContent = '（文件内容为空）';
      this.viewport.appendChild(empty);
      return;
    }
    let idx = this._findPageForOffset(anchorOffset);
    if (idx < 0) idx = 0;
    this.pageIndex = idx;
    this._render();
    this._emit();
  }

  setText(text, opts = {}) {
    this.text = normalizeText(text);
    let anchor = opts.locator != null ? Number(opts.locator) : 0;
    if (!Number.isFinite(anchor)) anchor = 0;
    if (opts.percent != null && this.text.length) {
      const pct = clampNumber(opts.percent, 0, 100, 0);
      // 仅在未提供 locator 时按百分比估算位置
      if (opts.locator == null || opts.locator === '') {
        anchor = Math.floor((this.text.length * pct) / 100);
      }
    }
    this._layout(anchor);
  }

  relayout(opts = {}) {
    if (this.destroyed) return;
    const anchor =
      opts.locator != null
        ? opts.locator
        : this.pages[this.pageIndex]
          ? this.pages[this.pageIndex].start
          : 0;
    this._layout(anchor);
  }

  _handleResize() {
    if (this.destroyed) return;
    const { w, h } = this._availableSize();
    if (Math.abs(w - this._lastSize.w) < 2 && Math.abs(h - this._lastSize.h) < 2) return;
    this.relayout();
  }

  _render() {
    const page = this.pages[this.pageIndex];
    this.viewport.textContent = '';
    if (!page) return;
    this.chapterIndex = this._chapterForOffset(page.start);
    const pageEl = document.createElement('div');
    pageEl.className = 'txt-reader-page';
    pageEl.style.cssText = 'width:100%;height:100%;overflow:hidden;box-sizing:border-box;';
    renderParagraphs(pageEl, this.text.slice(page.start, page.end), this._typo());
    this.viewport.appendChild(pageEl);
  }

  /** 上下滚动模式：整本书连续渲染成一段，由滚动条接管位置。 */
  _renderScroll() {
    this.viewport.textContent = '';
    const pageEl = document.createElement('div');
    pageEl.className = 'txt-reader-page';
    pageEl.style.cssText = 'width:100%;box-sizing:border-box;';
    if (!this.text.trim()) {
      pageEl.appendChild(document.createElement('p'));
    } else {
      renderParagraphs(pageEl, this.text, this._typo());
    }
    this.viewport.appendChild(pageEl);
    this.root.style.overflow = 'auto';
    this.viewport.style.height = 'auto';
    this.root.scrollTop = this.scrollOffset;
  }

  getScrollHeight() {
    return this.viewport.scrollHeight || 0;
  }

  getScrollTop() {
    return this.root.scrollTop || 0;
  }

  scrollToPercent(pct) {
    const max = (this.viewport.scrollHeight || 0) - (this.viewport.clientHeight || 0);
    if (!Number.isFinite(max) || max <= 0) return;
    this.root.scrollTop = Math.max(0, Math.min(max, (max * clampNumber(pct, 0, 100, 0)) / 100));
  }

  _state() {
    const page = this.pages[this.pageIndex];
    const total = this.text.length;
    const start = page ? page.start : 0;
    const end = page ? page.end : 0;
    const percent = total ? Math.round((end / total) * 1000) / 10 : 0;
    return {
      page_index: this.pageIndex,
      total_pages: this.pages.length,
      percent: Math.min(100, Math.max(0, percent)),
      locator: String(start),
      char_offset: start,
    };
  }

  _emit() {
    if (typeof this.options.onChange === 'function') {
      try {
        this.options.onChange(this._state());
      } catch (_e) {
        /* UI 回调异常不影响阅读 */
      }
    }
  }

  _beforeTurn(_dir) {
    if (typeof this.options.onBeforeTurn === 'function') {
      try {
        this.options.onBeforeTurn(_dir);
      } catch (_e) {
        /* ignore */
      }
    }
  }

  _afterTurn(dir) {
    if (typeof this.options.onTurn === 'function') {
      try {
        this.options.onTurn(dir, this._state());
      } catch (_e) {
        /* ignore */
      }
    }
  }

  getState() {
    return this._state();
  }

  getText() {
    return this.text;
  }

  getCurrentPageText() {
    const page = this.pages[this.pageIndex];
    return page ? this.text.slice(page.start, page.end) : '';
  }

  getCurrentPageIndex() {
    return this.pageIndex;
  }

  getTotalPages() {
    return this.pages.length;
  }

  prev() {
    if (this.pageIndex <= 0) return false;
    this._beforeTurn('prev');
    this.pageIndex -= 1;
    this._render();
    this._emit();
    this._afterTurn('prev');
    return true;
  }

  next() {
    if (this.pageIndex >= this.pages.length - 1) return false;
    this._beforeTurn('next');
    this.pageIndex += 1;
    this._render();
    this._emit();
    this._afterTurn('next');
    return true;
  }

  goToPage(index) {
    if (!this.pages.length) return;
    const i = clampNumber(index, 0, this.pages.length - 1, 0);
    if (i === this.pageIndex) return;
    const dir = i > this.pageIndex ? 'next' : 'prev';
    this._beforeTurn(dir);
    this.pageIndex = i;
    this._render();
    this._emit();
    this._afterTurn(dir);
  }

  goToChar(offset) {
    if (!this.pages.length) return;
    const i = this._findPageForOffset(offset);
    if (i < 0) return;
    this.pageIndex = i;
    this._render();
    this._emit();
  }

  setTheme(theme) {
    this.theme = getReaderTheme(theme).name;
    this._applyStyles();
  }

  setFontSize(px) {
    const next = clampNumber(px, 12, 40, this.fontSize);
    if (next === this.fontSize) return;
    this.fontSize = next;
    this._applyStyles();
    this.relayout();
  }

  setLineHeight(value) {
    const next = clampNumber(value, 1.1, 3, this.lineHeight);
    if (Math.abs(next - this.lineHeight) < 0.001) return;
    this.lineHeight = next;
    this._applyStyles();
    this.relayout();
  }

  setLetterSpacing(px) {
    const next = clampNumber(px, 0, 4, this.letterSpacing);
    if (Math.abs(next - this.letterSpacing) < 0.001) return;
    this.letterSpacing = next;
    this._applyStyles();
    this.relayout();
  }

  /** 首行缩进（em，0 = 不缩进）。 */
  setFirstLineIndent(em) {
    const next = clampNumber(em, 0, 8, this.firstLineIndent);
    if (Math.abs(next - this.firstLineIndent) < 0.001) return;
    this.firstLineIndent = next;
    this.relayout();
  }

  /** 段间距（em）。 */
  setParaSpacing(em) {
    const next = clampNumber(em, 0, 3, this.paraSpacing);
    if (Math.abs(next - this.paraSpacing) < 0.001) return;
    this.paraSpacing = next;
    this.relayout();
  }

  /** 对齐：left | center | justify。 */
  setAlignment(align) {
    const next = align === 'center' || align === 'justify' ? align : 'left';
    if (next === this.alignment) return;
    this.alignment = next;
    this.relayout();
  }

  /** 上下滚动模式：整本连续渲染。返回是否切换成功。 */
  setScrollMode(on) {
    if (this.destroyed) return false;
    if (on) {
      this.scrollOffset = this.root.scrollTop || 0;
      this.root.style.overflow = 'auto';
      this._renderScroll();
      return true;
    }
    this.root.style.overflow = 'hidden';
    this.viewport.style.height = '100%';
    this.relayout();
    return true;
  }

  /** 本章目录（按「第…章/卷/节」标题行切出）。 */
  getChapters() {
    return this.chapters.slice();
  }

  /** 当前所在章节下标（chapterIndex 为 splitTxtChapters 的下标）；找不到返回 -1。 */
  getCurrentChapterIndex() {
    if (!this.chapters.length) return -1;
    if (this.root && this.root.style.overflow === 'auto' && this.root.scrollTop != null) {
      const total = this.root.scrollHeight || 1;
      const offset = Math.round((this.root.scrollTop / total) * this.text.length);
      return this._chapterForOffset(offset);
    }
    return this.chapterIndex;
  }

  _chapterForOffset(offset) {
    const off = Math.max(0, Number(offset) || 0);
    for (let i = this.chapters.length - 1; i >= 0; i -= 1) {
      if (off >= this.chapters[i].start) return i;
    }
    return 0;
  }

  /** 跳到某章节起始处（chapterIndex 为 splitTxtChapters 的下标）。 */
  goToChapter(index) {
    const ch = this.chapters[Number(index) || 0];
    if (!ch) return;
    if (this.root.scrollTop != null && this.root.style.overflow === 'auto') {
      this.viewport.scrollTop = 0;
      return;
    }
    this.goToChar(ch.start);
    // 跳到某章时该章往往从页中间开始，按页首算会落在上一章；这里以跳转目标为准。
    this.chapterIndex = Number(index) || 0;
  }

  _handleWheel(e) {
    if (this.destroyed) return;
    const dy = e.deltaY || 0;
    const dx = e.deltaX || 0;
    if (Math.abs(dy) < 8 && Math.abs(dx) < 8) return;
    if (Math.abs(dy) < Math.abs(dx)) return;
    const now = Date.now();
    // 阻止页面整体滚动（TXT 由分页器接管）
    if (e.cancelable) e.preventDefault();
    if (now - this._lastWheelAt < 320) return;
    this._lastWheelAt = now;
    if (dy > 0) this.next();
    else this.prev();
  }

  _handleKey(e) {
    if (this.destroyed || e.defaultPrevented) return;
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    if (isTypingTarget(e.target) || hasOpenDialog()) return;
    if (e.key === 'ArrowLeft' || e.key === 'PageUp') {
      e.preventDefault();
      this.prev();
    } else if (e.key === 'ArrowRight' || e.key === 'PageDown') {
      e.preventDefault();
      this.next();
    }
  }

  destroy() {
    if (this.destroyed) return;
    this.destroyed = true;
    window.removeEventListener('keydown', this._onKeyDown);
    window.removeEventListener('resize', this._onResize);
    this._onResize.cancel();
    if (this.root && this.root.parentNode) this.root.parentNode.removeChild(this.root);
    this.pages = [];
    this.text = '';
    this.viewport = null;
    this.measure = null;
    this.root = null;
  }
}

/* ------------------------------------------------------------------ *
 * EPUB.js 封装
 * ------------------------------------------------------------------ */

const scriptPromises = new Map();

function loadScriptOnce(url) {
  if (scriptPromises.has(url)) return scriptPromises.get(url);
  const p = new Promise((resolve, reject) => {
    if (typeof document === 'undefined') {
      reject(new Error('当前环境不支持加载脚本'));
      return;
    }
    const s = document.createElement('script');
    s.src = url;
    s.async = true;
    s.onload = () => resolve();
    s.onerror = () => reject(new Error('EPUB 引擎脚本加载失败'));
    document.head.appendChild(s);
  });
  scriptPromises.set(url, p);
  p.catch(() => scriptPromises.delete(url));
  return p;
}

export async function ensureEpubEngine() {
  if (typeof window !== 'undefined' && window.ePub) return window.ePub;
  if (!window.JSZip) await loadScriptOnce(vendorUrl('jszip.min.js'));
  if (!window.ePub) await loadScriptOnce(vendorUrl('epub.min.js'));
  if (!window.ePub) throw new Error('EPUB 引擎未加载（请检查 vendor/epub.min.js）');
  return window.ePub;
}

function flattenToc(items, level = 0, out = []) {
  if (!Array.isArray(items)) return out;
  for (const item of items) {
    if (!item) continue;
    const label = String(item.label || item.title || '').trim();
    const href = String(item.href || '').trim();
    if (label || href) out.push({ label: label || '未命名章节', href, level });
    if (Array.isArray(item.subitems) && item.subitems.length) {
      flattenToc(item.subitems, level + 1, out);
    }
  }
  return out;
}

export class EpubReader {
  constructor(container, options = {}) {
    if (!container) throw new Error('EpubReader 缺少容器');
    this.container = container;
    this.options = options;
    this.fontSize = clampNumber(options.fontSize, 12, 40, 18);
    this.lineHeight = clampNumber(options.lineHeight, 1.1, 3, 1.8);
    this.letterSpacing = clampNumber(options.letterSpacing, 0, 4, 0);
    this.theme = options.theme || 'warm';
    this.book = null;
    this.rendition = null;
    this.locator = '';
    this.percent = 0;
    this.toc = [];
    this.destroyed = false;
    this._openDone = false;
    this._emitTimer = null;
    this._lastLocation = null;

    this._onKeyDown = (e) => this._handleKey(e);
    this._onResize = debounce(() => {
      if (this.destroyed || !this.rendition) return;
      try {
        this.rendition.resize();
      } catch (_e) {
        /* ignore */
      }
    }, 240);

    this._buildDom();
  }

  _buildDom() {
    this.container.innerHTML = '';
    this.container.style.overflow = 'hidden';
    this.host = document.createElement('div');
    this.host.className = 'epub-reader-host';
    this.host.style.cssText = 'position:relative;width:100%;height:100%;overflow:hidden;';
    this.container.appendChild(this.host);
  }

  async open(base64, opts = {}) {
    if (this.destroyed) return;
    if (!base64) throw new Error('EPUB 文件内容为空');
    const ePub = await ensureEpubEngine();
    if (this.destroyed) return;

    this.locator = String(opts.locator || '');
    this.percent = clampNumber(opts.percent, 0, 100, 0);

    const buf = base64ToArrayBuffer(base64);
    this.book = ePub(buf);

    this.rendition = this.book.renderTo(this.host, {
      width: '100%',
      height: '100%',
      flow: 'paginated',
      spread: 'none',
      allowScriptedContent: false,
    });

    // 让 iframe 内也能用左右方向键翻页
    try {
      this.rendition.hooks.content.register((contents) => {
        if (contents && contents.document) {
          contents.document.addEventListener('keydown', this._onKeyDown);
        }
      });
    } catch (_e) {
      /* 老版本没有 hooks.content 时忽略 */
    }

    this.rendition.on('relocated', (location) => this._handleRelocated(location));

    this._applyTheme();
    this._applyTypography();

    try {
      await this.book.ready;
    } catch (_e) {
      /* 有些版本 ready 可能 reject，继续尝试 display */
    }
    if (this.destroyed) return;

    let displayed = false;
    if (this.locator) {
      try {
        await this.rendition.display(this.locator);
        displayed = true;
      } catch (_e) {
        displayed = false;
      }
    }
    if (!displayed) {
      try {
        await this.rendition.display();
      } catch (err) {
        throw new Error(`EPUB 打开失败：${(err && err.message) || err}`);
      }
    }
    if (this.destroyed) return;

    window.addEventListener('keydown', this._onKeyDown);
    window.addEventListener('resize', this._onResize);

    // 目录
    try {
      if (this.book.loaded && this.book.loaded.navigation) await this.book.loaded.navigation;
      const nav = this.book.navigation || {};
      this.toc = flattenToc(nav.toc || []);
    } catch (_e) {
      this.toc = [];
    }

    // 生成 locations（用于百分比与 CFI 定位），生成后校正百分比
    try {
      if (this.book.locations && typeof this.book.locations.generate === 'function') {
        await this.book.locations.generate(1600);
        if (!this.destroyed && this.locator) {
          try {
            const pct = this.book.locations.percentageFromCfi(this.locator);
            if (typeof pct === 'number' && !Number.isNaN(pct)) {
              this.percent = Math.round(pct * 1000) / 10;
            }
          } catch (_e2) {
            /* ignore */
          }
        }
      }
    } catch (_e) {
      /* locations 生成失败不影响阅读 */
    }
    if (this.destroyed) return;
    this._openDone = true;
    this._emit();
  }

  _handleRelocated(location) {
    if (this.destroyed || !location) return;
    this._lastLocation = location;
    const start = location.start || {};
    if (start.cfi) this.locator = start.cfi;
    let pct =
      typeof start.percentage === 'number' && !Number.isNaN(start.percentage)
        ? start.percentage
        : null;
    if (pct == null && this.book && this.book.locations) {
      try {
        const p = this.book.locations.percentageFromCfi(this.locator);
        if (typeof p === 'number' && !Number.isNaN(p)) pct = p;
      } catch (_e) {
        /* ignore */
      }
    }
    if (pct != null) {
      this.percent = Math.min(100, Math.max(0, Math.round(pct * 1000) / 10));
    }
    // CFI 持久化：relocated 可能连续触发，做 debounce 再通知 UI
    if (this._emitTimer) clearTimeout(this._emitTimer);
    this._emitTimer = setTimeout(() => {
      this._emitTimer = null;
      if (!this.destroyed) this._emit();
    }, 600);
  }

  _emit() {
    if (typeof this.options.onChange !== 'function') return;
    try {
      this.options.onChange({
        locator: this.locator || '',
        percent: Math.min(100, Math.max(0, this.percent || 0)),
      });
    } catch (_e) {
      /* ignore */
    }
  }

  _themeRules() {
    const t = getReaderTheme(this.theme);
    return {
      'html, body': {
        background: `${t.bg} !important`,
        color: `${t.ink} !important`,
      },
      body: {
        'padding-left': '6px !important',
        'padding-right': '6px !important',
        'line-height': `${this.lineHeight} !important`,
      },
      p: {
        color: `${t.ink} !important`,
        'line-height': `${this.lineHeight} !important`,
        margin: '0 0 0.52em 0 !important',
        'text-indent': '2em !important',
      },
      a: { color: `${t.accent} !important` },
      img: { 'max-width': '100% !important', height: 'auto !important' },
      '::selection': { background: `${t.accent} !important`, color: '#fff !important' },
    };
  }

  _applyTheme() {
    const t = getReaderTheme(this.theme);
    if (this.host) this.host.style.background = t.bg;
    if (!this.rendition || !this.rendition.themes) return;
    try {
      this.rendition.themes.register(this.theme, this._themeRules());
      this.rendition.themes.select(this.theme);
    } catch (_e) {
      try {
        this.rendition.themes.default(this._themeRules());
        this.rendition.themes.select('default');
      } catch (_e2) {
        /* ignore */
      }
    }
  }

  _applyTypography() {
    if (!this.rendition || !this.rendition.themes) return;
    const themes = this.rendition.themes;
    try {
      themes.fontSize(`${this.fontSize}px`);
      themes.override('line-height', String(this.lineHeight), true);
      themes.override('letter-spacing', `${this.letterSpacing}px`, true);
      themes.font(TXT_FONT_FAMILY);
    } catch (_e) {
      /* ignore */
    }
  }

  async prev() {
    if (!this.rendition || this.destroyed) return false;
    try {
      const moved = await this.rendition.prev();
      return moved !== false;
    } catch (_e) {
      return false;
    }
  }

  async next() {
    if (!this.rendition || this.destroyed) return false;
    try {
      const moved = await this.rendition.next();
      return moved !== false;
    } catch (_e) {
      return false;
    }
  }

  async goTo(target) {
    if (!this.rendition || this.destroyed || !target) return;
    try {
      await this.rendition.display(target);
    } catch (_e) {
      /* ignore */
    }
  }

  /** 容器尺寸变化后重新排版（如工具栏显示/隐藏、窗口缩放）。 */
  resize() {
    if (this.destroyed || !this.rendition) return;
    try {
      this.rendition.resize();
    } catch (_e) {
      /* ignore */
    }
  }

  getToc() {
    return this.toc.slice();
  }

  getState() {
    return { locator: this.locator || '', percent: Math.min(100, Math.max(0, this.percent || 0)) };
  }

  getPercent() {
    return this.getState().percent;
  }

  getLocator() {
    return this.locator || '';
  }

  /** 读取当前渲染内容中的文字（供 TTS 使用） */
  getCurrentText() {
    if (!this.rendition) return '';
    const parts = [];
    try {
      const contents = this.rendition.getContents() || [];
      for (const c of contents) {
        const doc = c && c.document;
        if (!doc) continue;
        const text = (doc.body && (doc.body.innerText || doc.body.textContent)) || '';
        if (text && text.trim()) parts.push(text.trim());
      }
    } catch (_e) {
      /* ignore */
    }
    return parts.join('\n\n').replace(/\n{3,}/g, '\n\n').trim();
  }

  setTheme(theme) {
    this.theme = getReaderTheme(theme).name;
    this._applyTheme();
    this._applyTypography();
  }

  setFontSize(px) {
    const next = clampNumber(px, 12, 40, this.fontSize);
    if (next === this.fontSize) return;
    this.fontSize = next;
    this._applyTypography();
  }

  setLineHeight(value) {
    const next = clampNumber(value, 1.1, 3, this.lineHeight);
    if (Math.abs(next - this.lineHeight) < 0.001) return;
    this.lineHeight = next;
    this._applyTheme();
    this._applyTypography();
  }

  setLetterSpacing(px) {
    const next = clampNumber(px, 0, 4, this.letterSpacing);
    if (Math.abs(next - this.letterSpacing) < 0.001) return;
    this.letterSpacing = next;
    this._applyTypography();
  }

  _handleKey(e) {
    if (this.destroyed || e.defaultPrevented) return;
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    if (isTypingTarget(e.target) || hasOpenDialog()) return;
    if (e.key === 'ArrowLeft' || e.key === 'PageUp') {
      e.preventDefault();
      this.prev();
    } else if (e.key === 'ArrowRight' || e.key === 'PageDown') {
      e.preventDefault();
      this.next();
    }
  }

  destroy() {
    if (this.destroyed) return;
    this.destroyed = true;
    if (this._emitTimer) clearTimeout(this._emitTimer);
    this._emitTimer = null;
    this._onResize.cancel();
    window.removeEventListener('keydown', this._onKeyDown);
    window.removeEventListener('resize', this._onResize);
    try {
      if (this.rendition) this.rendition.destroy();
    } catch (_e) {
      /* ignore */
    }
    try {
      if (this.book) this.book.destroy();
    } catch (_e) {
      /* ignore */
    }
    this.rendition = null;
    this.book = null;
    if (this.host) this.host.textContent = '';
    this.host = null;
  }
}

/* ------------------------------------------------------------------ *
 * PDF.js 封装
 * ------------------------------------------------------------------ */

let pdfModulePromise = null;

export function loadPdfJs() {
  if (!pdfModulePromise) {
    pdfModulePromise = (async () => {
      const mod = await import(/* @vite-ignore */ vendorUrl('pdf.min.mjs'));
      const pdfjs = mod && mod.getDocument ? mod : (mod && mod.default) || mod;
      if (!pdfjs || typeof pdfjs.getDocument !== 'function') {
        throw new Error('PDF 引擎未加载（请检查 vendor/pdf.min.mjs）');
      }
      if (pdfjs.GlobalWorkerOptions) {
        pdfjs.GlobalWorkerOptions.workerSrc = vendorUrl('pdf.worker.min.mjs');
      }
      return pdfjs;
    })();
    pdfModulePromise.catch(() => {
      pdfModulePromise = null;
    });
  }
  return pdfModulePromise;
}

export class PdfReader {
  constructor(container, options = {}) {
    if (!container) throw new Error('PdfReader 缺少容器');
    this.container = container;
    this.options = options;
    this.zoom = clampNumber(options.zoom, 0.5, 3, 1);
    this.theme = options.theme || 'warm';
    this.doc = null;
    this.loadingTask = null;
    this.pageIndex = 0;
    this.totalPages = 0;
    this.destroyed = false;
    this._renderTask = null;
    this._renderToken = 0;
    this._onKeyDown = (e) => this._handleKey(e);
    this._onResize = debounce(() => {
      if (this.destroyed || !this.doc) return;
      this.renderCurrent().catch(() => {});
    }, 240);
    this._buildDom();
  }

  _buildDom() {
    const t = getReaderTheme(this.theme);
    this.container.innerHTML = '';
    this.scroll = document.createElement('div');
    this.scroll.className = 'pdf-reader-scroll';
    this.scroll.style.cssText =
      'width:100%;height:100%;overflow:auto;box-sizing:border-box;padding:16px;' +
      `background:${t.bg};text-align:center;`;
    this.canvas = document.createElement('canvas');
    this.canvas.className = 'pdf-reader-canvas';
    this.canvas.style.cssText =
      'display:block;margin:0 auto;background:#fff;box-shadow:0 4px 18px rgba(40,25,10,.18);' +
      'border-radius:2px;';
    this.scroll.appendChild(this.canvas);
    this.container.appendChild(this.scroll);
  }

  async open(base64, opts = {}) {
    if (this.destroyed) return;
    if (!base64) throw new Error('PDF 文件内容为空');
    const pdfjs = await loadPdfJs();
    if (this.destroyed) return;
    this.pdfjs = pdfjs;
    const data = base64ToUint8Array(base64);
    this.loadingTask = pdfjs.getDocument({ data, isEvalSupported: false });
    try {
      this.doc = await this.loadingTask.promise;
    } catch (err) {
      throw new Error(`PDF 打开失败：${(err && err.message) || err}`);
    }
    if (this.destroyed) return;
    this.totalPages = this.doc.numPages || 0;
    if (!this.totalPages) throw new Error('PDF 文件没有页面');

    let start = 0;
    let hasExplicit = false;
    if (opts.page_index != null && Number.isFinite(Number(opts.page_index))) {
      start = Number(opts.page_index);
      hasExplicit = true;
    } else if (opts.locator != null && /^\d+$/.test(String(opts.locator))) {
      start = Number(opts.locator);
      hasExplicit = true;
    }
    if (!hasExplicit && opts.percent != null && Number.isFinite(Number(opts.percent)) && Number(opts.percent) > 0) {
      const pct = clampNumber(opts.percent, 0, 100, 0);
      start = Math.floor((pct / 100) * this.totalPages);
    }
    this.pageIndex = Math.max(0, Math.min(this.totalPages - 1, Math.floor(start)));

    window.addEventListener('keydown', this._onKeyDown);
    window.addEventListener('resize', this._onResize);
    await this.renderCurrent();
  }

  async renderCurrent() {
    if (this.destroyed || !this.doc) return;
    const token = ++this._renderToken;
    if (this._renderTask) {
      try {
        this._renderTask.cancel();
      } catch (_e) {
        /* ignore */
      }
      this._renderTask = null;
    }
    const page = await this.doc.getPage(this.pageIndex + 1);
    if (this.destroyed || token !== this._renderToken) return;

    const baseViewport = page.getViewport({ scale: 1 });
    const availWidth = Math.max(240, this.scroll.clientWidth - 32);
    const fitScale = availWidth / Math.max(1, baseViewport.width);
    const viewport = page.getViewport({ scale: fitScale * this.zoom });
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const cssW = Math.max(1, Math.round(viewport.width));
    const cssH = Math.max(1, Math.round(viewport.height));

    this.canvas.width = Math.round(cssW * dpr);
    this.canvas.height = Math.round(cssH * dpr);
    this.canvas.style.width = `${cssW}px`;
    this.canvas.style.height = `${cssH}px`;

    const ctx = this.canvas.getContext('2d', { alpha: false });
    if (ctx) {
      ctx.setTransform(1, 0, 0, 1, 0, 0);
      ctx.fillStyle = '#ffffff';
      ctx.fillRect(0, 0, this.canvas.width, this.canvas.height);
    }

    const renderContext = {
      canvasContext: ctx,
      viewport,
      transform: dpr !== 1 ? [dpr, 0, 0, dpr, 0, 0] : null,
    };
    try {
      this._renderTask = page.render(renderContext);
      await this._renderTask.promise;
    } catch (err) {
      if (err && (err.name === 'RenderingCancelledException' || err.code === 6)) return;
      throw new Error(`PDF 页面渲染失败：${(err && err.message) || err}`);
    } finally {
      if (token === this._renderToken) this._renderTask = null;
    }
    if (this.destroyed || token !== this._renderToken) return;
    try {
      this.scroll.scrollTop = 0;
    } catch (_e) {
      /* ignore */
    }
    this._emit();
  }

  _state() {
    const percent = this.totalPages
      ? Math.round(((this.pageIndex + 1) / this.totalPages) * 1000) / 10
      : 0;
    return {
      page_index: this.pageIndex,
      total_pages: this.totalPages,
      percent: Math.min(100, Math.max(0, percent)),
      locator: String(this.pageIndex),
    };
  }

  _emit() {
    if (typeof this.options.onChange !== 'function') return;
    try {
      this.options.onChange(this._state());
    } catch (_e) {
      /* ignore */
    }
  }

  getState() {
    return this._state();
  }

  getTotalPages() {
    return this.totalPages;
  }

  getPageIndex() {
    return this.pageIndex;
  }

  async prev() {
    if (this.pageIndex <= 0) return false;
    this.pageIndex -= 1;
    await this.renderCurrent();
    return true;
  }

  async next() {
    if (this.pageIndex >= this.totalPages - 1) return false;
    this.pageIndex += 1;
    await this.renderCurrent();
    return true;
  }

  async goToPage(index) {
    const i = clampNumber(index, 0, Math.max(0, this.totalPages - 1), 0);
    if (i === this.pageIndex) {
      this._emit();
      return;
    }
    this.pageIndex = i;
    await this.renderCurrent();
  }

  async setZoom(zoom) {
    const next = clampNumber(zoom, 0.5, 3, this.zoom);
    if (Math.abs(next - this.zoom) < 0.001) return;
    this.zoom = Math.round(next * 100) / 100;
    await this.renderCurrent();
  }

  setTheme(theme) {
    this.theme = getReaderTheme(theme).name;
    if (this.scroll) this.scroll.style.background = getReaderTheme(this.theme).bg;
  }

  async getCurrentPageText() {
    if (!this.doc) return '';
    try {
      const page = await this.doc.getPage(this.pageIndex + 1);
      const tc = await page.getTextContent();
      let out = '';
      for (const item of tc.items || []) {
        out += item.str || '';
        if (item.hasEOL) out += '\n';
      }
      return out
        .replace(/[ \t]+\n/g, '\n')
        .replace(/\n{3,}/g, '\n\n')
        .trim();
    } catch (_e) {
      return '';
    }
  }

  _handleKey(e) {
    if (this.destroyed || e.defaultPrevented) return;
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    if (isTypingTarget(e.target) || hasOpenDialog()) return;
    if (e.key === 'ArrowLeft' || e.key === 'PageUp') {
      e.preventDefault();
      this.prev().catch(() => {});
    } else if (e.key === 'ArrowRight' || e.key === 'PageDown') {
      e.preventDefault();
      this.next().catch(() => {});
    }
  }

  destroy() {
    if (this.destroyed) return;
    this.destroyed = true;
    this._renderToken += 1;
    this._onResize.cancel();
    window.removeEventListener('keydown', this._onKeyDown);
    window.removeEventListener('resize', this._onResize);
    try {
      if (this._renderTask) this._renderTask.cancel();
    } catch (_e) {
      /* ignore */
    }
    this._renderTask = null;
    try {
      if (this.loadingTask) this.loadingTask.destroy();
    } catch (_e) {
      /* ignore */
    }
    try {
      if (this.doc) this.doc.destroy();
    } catch (_e) {
      /* ignore */
    }
    this.doc = null;
    this.loadingTask = null;
    if (this.scroll && this.scroll.parentNode) this.scroll.parentNode.removeChild(this.scroll);
    this.scroll = null;
    this.canvas = null;
  }
}
