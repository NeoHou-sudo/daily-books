// 设计封面（前端兜底层）：当封面 URL 缺失或加载失败时生成 SVG 数据 URI，保证不出现空白封面。
// 说明：真实后端（Rust）也会生成同款设计封面；这里供瀑布流/书架在浏览器演示模式下即时兜底。

const FAMILY_THEMES = [
  { ink: '#2b3a55', deep: '#17202f', soft: '#f2f5fa', line: '#8fa5c4', text: '#f7fafd' }, // literature
  { ink: '#1f3f5c', deep: '#0e2033', soft: '#eaf2f8', line: '#7fa8c6', text: '#f4fafe' }, // scifi
  { ink: '#5a3a22', deep: '#33200f', soft: '#f8f2ea', line: '#c08a5a', text: '#fdf7ef' }, // history
  { ink: '#31421f', deep: '#1b2712', soft: '#f3f7ee', line: '#93a878', text: '#f8fbf3' }, // suspense
  { ink: '#5c2438', deep: '#33121d', soft: '#faf1f4', line: '#c67f95', text: '#fdf6f8' }, // psychology
  { ink: '#2f4a2c', deep: '#182b17', soft: '#f0f6f0', line: '#88a884', text: '#f6faf5' }, // business
  { ink: '#6a4318', deep: '#3d2410', soft: '#fbf4ec', line: '#cfa26a', text: '#fef9f3' }, // learning
  { ink: '#1c3d4d', deep: '#0c1f27', soft: '#ecf4f7', line: '#79a3b5', text: '#f5fbfd' }, // webnovel
  { ink: '#4a3556', deep: '#2a1b33', soft: '#f5f1f8', line: '#ab90c0', text: '#faf7fc' }, // other
];

const PATTERNS = 4; // 4 种纹样：圆弧 / 格子 / 波浪 / 书页条

function escapeXml(value) {
  return String(value ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&apos;');
}

function hashString(str) {
  let h = 2166136261 >>> 0;
  const s = String(str || '');
  for (let i = 0; i < s.length; i += 1) {
    h = (h ^ s.charCodeAt(i)) >>> 0;
    h = Math.imul(h, 16777619) >>> 0;
  }
  return h;
}

function themeFor(category) {
  const key = String(category || '').trim();
  const map = {
    经典文学: 0,
    literature: 0,
    科幻: 1,
    scifi: 1,
    历史社科: 2,
    history: 2,
    悬疑盗墓推理: 3,
    suspense: 3,
    心理学自助: 4,
    psychology: 4,
    商业财会: 5,
    business: 5,
    学习考证: 6,
    learning: 6,
    男频网文: 7,
    webnovel: 7,
  };
  const idx = map[key] ?? 8;
  return FAMILY_THEMES[Math.max(0, Math.min(FAMILY_THEMES.length - 1, idx))];
}

/** 书名折行：按字符数估算（最多 3 行，超出加省略号） */
function wrapTitle(title, maxChars, maxLines) {
  const raw = String(title || '未命名').trim().replace(/\s+/g, ' ');
  const chars = Array.from(raw || '未命名');
  const lines = [];
  let rest = chars;
  while (rest.length > 0 && lines.length < maxLines) {
    lines.push(rest.slice(0, maxChars).join(''));
    rest = rest.slice(maxChars);
  }
  if (rest.length > 0) {
    const last = lines[lines.length - 1];
    lines[lines.length - 1] = `${last.slice(0, maxChars - 1)}…`;
  }
  return lines.length ? lines : ['未命名'];
}

/**
 * 生成设计封面 SVG 字符串（768×1152，即 2:3）。
 * @param {object} book {title, author, category}
 */
export function designCoverSvg(book = {}) {
  const title = String(book.title || '未命名').trim() || '未命名';
  const author = String(book.author || '').trim();
  const category = String(book.category || '').trim();
  const theme = themeFor(book.category || book.family);
  const h = hashString(`${title}|${author}`);
  const pattern = h % PATTERNS;

  const lines = wrapTitle(title, 9, 3);
  const titleY = 620;
  const lineHeight = 62;
  const titleSvg = lines
    .map(
      (line, i) =>
        `<text x="384" y="${titleY + i * lineHeight}" text-anchor="middle" fill="${theme.text}" font-size="52" font-family="Songti SC, Noto Serif SC, serif" font-weight="700" letter-spacing="2">${escapeXml(line)}</text>`,
    )
    .join('\n  ');

  let patternSvg = '';
  if (pattern === 0) {
    patternSvg = `
    <g fill="none" stroke="${theme.line}" stroke-width="2" opacity="0.5">
      <circle cx="384" cy="360" r="150"/><circle cx="384" cy="360" r="110"/><circle cx="384" cy="360" r="70"/>
    </g>`;
  } else if (pattern === 1) {
    patternSvg = `
    <g fill="none" stroke="${theme.line}" stroke-width="2" opacity="0.42">
      ${Array.from({ length: 7 }, (_, i) => `<line x1="96" y1="${200 + i * 34}" x2="672" y2="${200 + i * 34}"/>`).join('')}
    </g>`;
  } else if (pattern === 2) {
    patternSvg = `
    <g fill="none" stroke="${theme.line}" stroke-width="2" opacity="0.5">
      ${Array.from({ length: 4 }, (_, i) => `<path d="M96 ${232 + i * 46} q 86 -30 172 0 t 172 0 t 172 0"/>`).join('')}
    </g>`;
  } else {
    patternSvg = `
    <g fill="${theme.line}" opacity="0.34">
      ${Array.from({ length: 9 }, (_, i) => `<rect x="${96 + i * 64}" y="200" width="16" height="170" rx="8"/>`).join('')}
    </g>`;
  }

  const authorY = titleY + lines.length * lineHeight + 6;
  const footer = category ? `<text x="384" y="1060" text-anchor="middle" fill="${theme.line}" font-size="26" font-family="PingFang SC, sans-serif" letter-spacing="6">${escapeXml(category)}</text>` : '';

  return `<svg xmlns="http://www.w3.org/2000/svg" width="768" height="1152" viewBox="0 0 768 1152">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="${theme.ink}"/>
      <stop offset="1" stop-color="${theme.deep}"/>
    </linearGradient>
  </defs>
  <rect width="768" height="1152" fill="url(#bg)"/>
  <rect x="0" y="0" width="30" height="1152" fill="rgba(0,0,0,0.22)"/>
  <rect x="30" y="0" width="10" height="1152" fill="rgba(255,255,255,0.16)"/>
  <rect x="48" y="52" width="672" height="1048" fill="none" stroke="${theme.line}" stroke-width="2" opacity="0.45" rx="4"/>
  ${patternSvg}
  <line x1="224" y1="${titleY - 74}" x2="544" y2="${titleY - 74}" stroke="${theme.line}" stroke-width="2" opacity="0.7"/>
  ${titleSvg}
  ${author ? `<text x="384" y="${authorY}" text-anchor="middle" fill="${theme.soft}" font-size="28" font-family="PingFang SC, sans-serif" opacity="0.82">${escapeXml(author)}</text>` : ''}
  ${footer}
</svg>`;
}

/** 设计封面的 data URI（data:image/svg+xml;base64,…），可直接放进 <img src>。 */
export function designCoverDataUri(book = {}) {
  const svg = designCoverSvg(book);
  // 浏览器对 base64 的 SVG data URI 处理最稳（含中文时避免 URL 编码坑）
  return `data:image/svg+xml;base64,${btoa(unescape(encodeURIComponent(svg)))}`;
}

/** 归一化封面地址：https / data / blob / asset 直接返回；file: 与非安全协议返回 ''（由调用方走 covers.get）。 */
export function resolveCoverSrc(cover) {
  const u = String(cover ?? '').trim();
  if (!u) return '';
  if (/^(https?:|data:|blob:|asset:)/i.test(u)) return u;
  return '';
}

/** file:<key> → key（供 covers.get 使用） */
export function coverFileKey(cover) {
  const u = String(cover ?? '').trim();
  const m = /^file:(.+)$/i.exec(u);
  return m ? m[1] : '';
}
