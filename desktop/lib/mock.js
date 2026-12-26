// 浏览器演示模式内存数据（mock）。覆盖桌面端 UI 会用到的全部后端方法。
// 约定与 docs/API_V3.md 一致：成功 {ok:true,...}，失败 {ok:false,error:"中文"}。
// 数据只在当前页面会话内保存（刷新后重置）。

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const NOW = () => Math.floor(Date.now() / 1000);

function pad2(n) {
  return String(n).padStart(2, '0');
}
function todayStr(date = new Date()) {
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}`;
}
function dateStrCompact(date = new Date()) {
  return `${date.getFullYear()}${pad2(date.getMonth() + 1)}${pad2(date.getDate())}`;
}
function fmtDateTime(ts) {
  const d = new Date(typeof ts === 'number' && ts < 1e12 ? ts * 1000 : ts);
  if (Number.isNaN(d.getTime())) return String(ts ?? '');
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
}
function normKey(title) {
  return String(title ?? '').trim().replace(/[《》〈〉\s·:：\-—_]/g, '').toLowerCase();
}
function fail(error, extra = {}) {
  return { ok: false, error: String(error || '操作失败'), ...extra };
}
function intParam(value, fallback, min, max) {
  const n = Number.parseInt(value, 10);
  if (!Number.isFinite(n)) return fallback;
  return Math.max(min, Math.min(max, n));
}
function numParam(value, fallback, min, max) {
  const n = Number(value);
  if (!Number.isFinite(n)) return fallback;
  return Math.max(min, Math.min(max, n));
}
function clone(value) {
  return JSON.parse(JSON.stringify(value));
}
function matchId(a, b) {
  return String(a) === String(b);
}

const DATA_HOME = '/Users/reader/Library/Application Support/com.neohou.dailybooks';
const MOCK_FILENAME = '/mock/books/shanhai-xiaoji.txt';
const MOCK_EPUB_PATH = '/mock/books/shanhai-xiaoji.epub';
const MOCK_PDF_PATH = '/mock/books/shanhai-xiaoji.pdf';

// ------------------------------------------------------------------ 设置

let settings = {
  book_count: 5,
  zlib_base: '',
  download_dir: '',
  format_priority: ['epub', 'azw3', 'mobi', 'pdf', 'fb2', 'rtf', 'docx', 'txt'],
  format_disabled: [],
  explore_ratio: 0.2,
  auto_refill: true,
  theme: 'warm',
  llm_enabled: true,
  llm_provider_id: 'llm-1',
  catalog_page_size: 24,
  reader_theme: 'warm',
  reader_font_size: 18,
  reader_line_height: 1.8,
  reader_font_family: '',
  reader_page_mode: 'paged',
  tts_enabled: false,
  tts_voice: '',
  tts_rate: 180,
  tts_auto_next: true,
  tts_backend: 'auto',
  webdav_url: 'https://dav.example.com/remote.php/dav/files/reader',
  webdav_username: 'reader',
  webdav_dir: '/daily-books/',
  webdav_auto_sync: false,
  webdav_sync_mode: 'upload',
  backup_enabled: true,
  backup_keep_days: 7,
  backup_include_db: true,
  bookshelf_default_group: '默认',
  source_auto_cache: true,
  source_timeout_secs: 15,
  feed_layout: 'waterfall',
  shelf_view: 'ibooks',
  feed_page_size: 12,
};

const SETTING_KEYS = Object.keys(settings);

function validateSettingValue(key, value) {
  switch (key) {
    case 'book_count':
      return Number.isFinite(Number(value)) ? intParam(value, 10, 1, 50) : undefined;
    case 'catalog_page_size':
      return Number.isFinite(Number(value)) ? intParam(value, 24, 6, 120) : undefined;
    case 'explore_ratio': {
      const n = Number(value);
      return Number.isFinite(n) ? Math.round(Math.max(0, Math.min(0.5, n)) * 100) / 100 : undefined;
    }
    case 'reader_font_size': {
      const n = Number(value);
      return Number.isFinite(n) ? Math.max(12, Math.min(40, n)) : undefined;
    }
    case 'reader_line_height': {
      const n = Number(value);
      return Number.isFinite(n) ? Math.round(Math.max(1.2, Math.min(3.0, n)) * 100) / 100 : undefined;
    }
    case 'tts_rate': {
      const n = Number(value);
      return Number.isFinite(n) ? Math.max(80, Math.min(400, n)) : undefined;
    }
    case 'backup_keep_days':
      return Number.isFinite(Number(value)) ? intParam(value, 7, 1, 90) : undefined;
    case 'source_timeout_secs':
      return Number.isFinite(Number(value)) ? intParam(value, 15, 3, 120) : undefined;
    case 'feed_page_size':
      return Number.isFinite(Number(value)) ? intParam(value, 12, 4, 60) : undefined;
    case 'feed_layout':
      return ['waterfall', 'cards'].includes(value) ? value : undefined;
    case 'shelf_view':
      return ['ibooks', 'list'].includes(value) ? value : undefined;
    case 'format_priority':
    case 'format_disabled': {
      if (!Array.isArray(value)) return undefined;
      return value
        .map((x) => String(x ?? '').trim().toLowerCase().replace(/^\./, ''))
        .filter((x) => x.length > 0);
    }
    case 'reader_theme':
      return ['light', 'sepia', 'dark', 'warm'].includes(value) ? value : undefined;
    case 'reader_page_mode':
      return ['paged', 'scroll'].includes(value) ? value : undefined;
    case 'tts_backend':
      return ['auto', 'say', 'sapi', 'spd', 'mock'].includes(value) ? value : undefined;
    case 'webdav_sync_mode':
      return ['upload', 'sync'].includes(value) ? value : undefined;
    default:
      if (typeof value === 'boolean' || typeof value === 'string') return value;
      return undefined;
  }
}

function mergeSettings(patch) {
  if (!patch || typeof patch !== 'object' || Array.isArray(patch)) return settings;
  for (const [key, value] of Object.entries(patch)) {
    if (!SETTING_KEYS.includes(key)) continue;
    const clean = validateSettingValue(key, value);
    if (clean !== undefined) settings[key] = clean;
  }
  return settings;
}

// ------------------------------------------------------------------ 基础数据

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

const CATEGORY_FAMILY = {
  男频网文: 'webnovel',
  无限流惊悚: 'webnovel',
  悬疑盗墓推理: 'suspense',
  心理学自助: 'psychology',
  历史社科: 'history',
  经典文学: 'literature',
  科幻: 'scifi',
  商业财会: 'business',
  学习考证: 'learning',
};

function familyOf(category) {
  return CATEGORY_FAMILY[String(category || '').trim()] || 'other';
}

function zlibBase() {
  return String(settings.zlib_base || '').trim().replace(/\/+$/, '') || 'https://z-lib.gs';
}

function zlibSearchUrl(title) {
  return `${zlibBase()}/s/${encodeURIComponent(title)}?`;
}

function buildBuyLinks(title) {
  const q = encodeURIComponent(title);
  return [
    { name: '豆瓣', url: `https://search.douban.com/book/subject_search?search_text=${q}` },
    { name: '京东', url: `https://search.jd.com/Search?keyword=${q}&enc=utf-8` },
    { name: '当当', url: `https://search.dangdang.com/?key=${q}` },
    { name: '多抓鱼', url: `https://www.duozhuayu.com/search/book/${q}` },
  ];
}

// 今日书单候选池（8 本，含推荐理由/评分/链接）
const BOOK_POOL = [
  {
    key: 'shanchawenjudian',
    title: '山茶文具店',
    author: '小川糸',
    source: 'douban',
    source_label: '豆瓣',
    category: '经典文学',
    family: 'literature',
    tags: [
      { dim: 'genre', tag: '经典文学', w: 0.9 },
      { dim: 'tone', tag: '治愈', w: 0.85 },
      { dim: 'pace', tag: '慢节奏', w: 0.8 },
      { dim: 'era', tag: '现代', w: 0.6 },
      { dim: 'audience', tag: '大众', w: 0.7 },
      { dim: 'theme', tag: '日常', w: 0.8 },
    ],
    rating: 8.6,
    rating_scale: 10,
    composite: 8.42,
    votes: 56321,
    note: '豆瓣「治愈系」书单前列；对口方向：经典文学',
    why: '你最近常给治愈、日常类标签正面反馈，这本慢节奏的镰仓小店故事正好接住。',
    meta: '豆瓣 8.6 · 5.6 万人评价 · 2018 出版 · 湖南文艺出版社',
    ratings: [
      { source: 'douban', label: '豆瓣', score: 8.6, scale: 10, raw: 8.6, votes: 56321, url: 'https://book.douban.com/subject/30220624/' },
    ],
  },
  {
    key: 'shenkonghuisheng',
    title: '深空回声',
    author: '顾遥',
    source: 'qidian',
    source_label: '起点',
    category: '科幻',
    family: 'scifi',
    tags: [
      { dim: 'genre', tag: '科幻', w: 0.95 },
      { dim: 'tone', tag: '冷峻', w: 0.75 },
      { dim: 'pace', tag: '中速', w: 0.65 },
      { dim: 'era', tag: '未来', w: 0.85 },
      { dim: 'audience', tag: '大众', w: 0.7 },
      { dim: 'theme', tag: '探索', w: 0.85 },
    ],
    rating: 4.6,
    rating_scale: 5,
    composite: 8.15,
    votes: 18320,
    note: '起点科幻月票榜第 4；对口方向：科幻',
    why: '家族权重向科幻倾斜，且「探索」「未来」正是你近期点过赞的方向。',
    meta: '起点 4.6/5（1.8 万评价）· 42 万字 · 连载中',
    ratings: [
      { source: 'qidian', label: '起点', score: 4.6, scale: 5, raw: 4.6, votes: 18320, url: 'https://www.qidian.com/search?kw=%E6%B7%B1%E7%A9%BA%E5%9B%9E%E5%A3%B0' },
    ],
  },
  {
    key: 'changanlizhi',
    title: '长安的荔枝',
    author: '马伯庸',
    source: 'douban',
    source_label: '豆瓣',
    category: '历史社科',
    family: 'history',
    tags: [
      { dim: 'genre', tag: '历史社科', w: 0.9 },
      { dim: 'tone', tag: '幽默', w: 0.8 },
      { dim: 'pace', tag: '快节奏', w: 0.75 },
      { dim: 'era', tag: '古代', w: 0.85 },
      { dim: 'audience', tag: '大众', w: 0.75 },
      { dim: 'theme', tag: '职场', w: 0.7 },
    ],
    rating: 8.5,
    rating_scale: 10,
    composite: 8.3,
    votes: 48210,
    note: '豆瓣历史小说热门榜；对口方向：历史社科',
    why: '历史家族权重稳定，「小人物办大事」的职场隐喻读起来轻快不费劲。',
    meta: '豆瓣 8.5 · 4.8 万人评价 · 2022 出版 · 湖南文艺出版社',
    ratings: [
      { source: 'douban', label: '豆瓣', score: 8.5, scale: 10, raw: 8.5, votes: 48210, url: 'https://book.douban.com/subject/35902231/' },
    ],
  },
  {
    key: 'zhishenshinei',
    title: '置身事内：中国政府与经济发展',
    author: '兰小欢',
    source: 'douban',
    source_label: '豆瓣',
    category: '商业财会',
    family: 'business',
    tags: [
      { dim: 'genre', tag: '商业财会', w: 0.9 },
      { dim: 'tone', tag: '理性', w: 0.8 },
      { dim: 'pace', tag: '慢节奏', w: 0.7 },
      { dim: 'era', tag: '当代', w: 0.85 },
      { dim: 'audience', tag: '专业', w: 0.75 },
      { dim: 'theme', tag: '经济', w: 0.9 },
    ],
    rating: 9.1,
    rating_scale: 10,
    composite: 8.72,
    votes: 39210,
    note: '豆瓣年度高分商业书籍；对口方向：商业财会',
    why: '综合分排在前列，且「理性」「经济」标签与你点过赞的社科类口味接近。',
    meta: '豆瓣 9.1 · 3.9 万人评价 · 2021 出版 · 上海人民出版社',
    ratings: [
      { source: 'douban', label: '豆瓣', score: 9.1, scale: 10, raw: 9.1, votes: 39210, url: 'https://book.douban.com/subject/35546622/' },
    ],
  },
  {
    key: 'yehangchuan',
    title: '夜航船',
    author: '张岱',
    source: 'zlib',
    source_label: 'Z-Library',
    category: '经典文学',
    family: 'literature',
    tags: [
      { dim: 'genre', tag: '经典文学', w: 0.85 },
      { dim: 'tone', tag: '闲适', w: 0.9 },
      { dim: 'pace', tag: '慢节奏', w: 0.85 },
      { dim: 'era', tag: '古代', w: 0.8 },
      { dim: 'audience', tag: '大众', w: 0.65 },
      { dim: 'theme', tag: '博物', w: 0.9 },
    ],
    rating: 4.7,
    rating_scale: 5,
    composite: 8.05,
    votes: 2310,
    note: 'Z-Library 古典文学热借榜；对口方向：经典文学',
    why: '探索位：为你补一本平时少碰的古典笔记，碎片时间随手翻。',
    meta: 'Z-Library 4.7/5 · 2,310 次下载 · 明代笔记小品',
    ratings: [
      { source: 'zlib', label: 'Z-Library', score: 4.7, scale: 5, raw: 4.7, votes: 2310, url: '' },
    ],
  },
  {
    key: 'kanbujiandechengshi',
    title: '看不见的城市',
    author: '伊塔洛·卡尔维诺',
    source: 'douban',
    source_label: '豆瓣',
    category: '经典文学',
    family: 'literature',
    tags: [
      { dim: 'genre', tag: '经典文学', w: 0.9 },
      { dim: 'tone', tag: '想象', w: 0.9 },
      { dim: 'pace', tag: '慢节奏', w: 0.75 },
      { dim: 'era', tag: '现代', w: 0.7 },
      { dim: 'audience', tag: '大众', w: 0.7 },
      { dim: 'theme', tag: '城市', w: 0.8 },
    ],
    rating: 8.9,
    rating_scale: 10,
    composite: 8.5,
    votes: 41020,
    note: '豆瓣外国文学 top 榜；对口方向：经典文学',
    why: '文学家族权重最高，这本短章体的城市幻想适合睡前读两页。',
    meta: '豆瓣 8.9 · 4.1 万人评价 · 译林出版社',
    ratings: [
      { source: 'douban', label: '豆瓣', score: 8.9, scale: 10, raw: 8.9, votes: 41020, url: 'https://book.douban.com/subject/26965147/' },
    ],
  },
  {
    key: 'wurenshenghuan',
    title: '无人生还',
    author: '阿加莎·克里斯蒂',
    source: 'douban',
    source_label: '豆瓣',
    category: '悬疑盗墓推理',
    family: 'suspense',
    tags: [
      { dim: 'genre', tag: '悬疑盗墓推理', w: 0.95 },
      { dim: 'tone', tag: '紧张', w: 0.9 },
      { dim: 'pace', tag: '快节奏', w: 0.9 },
      { dim: 'era', tag: '近代', w: 0.7 },
      { dim: 'audience', tag: '大众', w: 0.8 },
      { dim: 'theme', tag: '推理', w: 0.9 },
    ],
    rating: 8.9,
    rating_scale: 10,
    composite: 8.46,
    votes: 156000,
    note: '豆瓣推理小说榜常青树；对口方向：悬疑盗墓推理',
    why: '悬疑家族有基础权重，这本孤岛密室开篇三页就能入戏。',
    meta: '豆瓣 8.9 · 15.6 万人评价 · 新星出版社',
    ratings: [
      { source: 'douban', label: '豆瓣', score: 8.9, scale: 10, raw: 8.9, votes: 156000, url: 'https://book.douban.com/subject/3006581/' },
    ],
  },
  {
    key: 'hamaxiansheng',
    title: '蛤蟆先生去看心理医生',
    author: '罗伯特·戴博德',
    source: 'douban',
    source_label: '豆瓣',
    category: '心理学自助',
    family: 'psychology',
    tags: [
      { dim: 'genre', tag: '心理学自助', w: 0.9 },
      { dim: 'tone', tag: '温和', w: 0.85 },
      { dim: 'pace', tag: '慢节奏', w: 0.7 },
      { dim: 'era', tag: '当代', w: 0.7 },
      { dim: 'audience', tag: '大众', w: 0.8 },
      { dim: 'theme', tag: '成长', w: 0.85 },
    ],
    rating: 8.3,
    rating_scale: 10,
    composite: 7.9,
    votes: 78000,
    note: '豆瓣心理学畅销榜；对口方向：心理学自助',
    why: '心理学家族近期反馈偏正，这本把咨询过程写成童话，门槛很低。',
    meta: '豆瓣 8.3 · 7.8 万人评价 · 天津人民出版社',
    ratings: [
      { source: 'douban', label: '豆瓣', score: 8.3, scale: 10, raw: 8.3, votes: 78000, url: 'https://book.douban.com/subject/35324940/' },
    ],
  },
];

const BOOK_BY_TITLE = new Map(BOOK_POOL.map((b) => [b.title, b]));

// ------------------------------------------------------------------ 书库目录

let catalogSeq = 0;
function makeCatalogBook(def) {
  catalogSeq += 1;
  const category = def.category || '未分类';
  return {
    id: catalogSeq,
    title: def.title,
    author: def.author || '',
    category,
    year: String(def.year ?? ''),
    publisher: def.publisher || '',
    language: def.language || '中文',
    extension: String(def.extension || 'epub').toLowerCase().replace(/^\./, ''),
    rating: Number(def.rating) || 0,
    filesize: def.filesize || '',
    book_id: def.book_id || `cat-${1000 + catalogSeq}`,
    origin: def.origin || 'library',
    tags: Array.isArray(def.tags) ? def.tags.slice() : [category],
  };
}

const catalog = [
  makeCatalogBook({ title: '山茶文具店', author: '小川糸', category: '经典文学', year: 2018, publisher: '湖南文艺出版社', extension: 'epub', rating: 8.6, filesize: '1.1 MB', book_id: 'zlib-880101' }),
  makeCatalogBook({ title: '深空回声', author: '顾遥', category: '科幻', year: 2024, publisher: '星海文艺出版社', extension: 'epub', rating: 8.2, filesize: '1.6 MB', book_id: 'qd-772001', origin: 'downloads' }),
  makeCatalogBook({ title: '长安的荔枝', author: '马伯庸', category: '历史社科', year: 2022, publisher: '湖南文艺出版社', extension: 'epub', rating: 8.5, filesize: '1.3 MB', book_id: 'zlib-880102' }),
  makeCatalogBook({ title: '置身事内：中国政府与经济发展', author: '兰小欢', category: '商业财会', year: 2021, publisher: '上海人民出版社', extension: 'pdf', rating: 9.1, filesize: '14.8 MB', book_id: 'zlib-880103' }),
  makeCatalogBook({ title: '夜航船', author: '张岱', category: '经典文学', year: 2016, publisher: '浙江古籍出版社', extension: 'azw3', rating: 8.8, filesize: '2.4 MB', book_id: 'zlib-880104' }),
  makeCatalogBook({ title: '看不见的城市', author: '伊塔洛·卡尔维诺', category: '经典文学', year: 2012, publisher: '译林出版社', extension: 'epub', rating: 8.9, filesize: '0.9 MB', book_id: 'zlib-880105' }),
  makeCatalogBook({ title: '无人生还', author: '阿加莎·克里斯蒂', category: '悬疑盗墓推理', year: 2013, publisher: '新星出版社', extension: 'mobi', rating: 8.9, filesize: '1.0 MB', book_id: 'zlib-880106' }),
  makeCatalogBook({ title: '蛤蟆先生去看心理医生', author: '罗伯特·戴博德', category: '心理学自助', year: 2020, publisher: '天津人民出版社', extension: 'epub', rating: 8.3, filesize: '0.8 MB', book_id: 'zlib-880107' }),
  makeCatalogBook({ title: '活着', author: '余华', category: '经典文学', year: 1993, publisher: '作家出版社', extension: 'epub', rating: 9.4, filesize: '0.7 MB', book_id: 'zlib-880108' }),
  makeCatalogBook({ title: '三体', author: '刘慈欣', category: '科幻', year: 2008, publisher: '重庆出版社', extension: 'epub', rating: 8.8, filesize: '2.1 MB', book_id: 'zlib-880109' }),
  makeCatalogBook({ title: '人类简史', author: '尤瓦尔·赫拉利', category: '历史社科', year: 2014, publisher: '中信出版社', extension: 'pdf', rating: 9.1, filesize: '18.6 MB', book_id: 'zlib-880110' }),
  makeCatalogBook({ title: '白夜行', author: '东野圭吾', category: '悬疑盗墓推理', year: 2013, publisher: '南海出版公司', extension: 'azw3', rating: 9.2, filesize: '1.8 MB', book_id: 'zlib-880111' }),
  makeCatalogBook({ title: '小王子', author: '安托万·德·圣-埃克苏佩里', category: '经典文学', year: 2003, publisher: '人民文学出版社', extension: 'mobi', rating: 9.1, filesize: '420 KB', book_id: 'zlib-880112' }),
  makeCatalogBook({ title: '被讨厌的勇气', author: '岸见一郎', category: '心理学自助', year: 2015, publisher: '机械工业出版社', extension: 'epub', rating: 8.6, filesize: '1.1 MB', book_id: 'zlib-880113' }),
  makeCatalogBook({ title: '明朝那些事儿', author: '当年明月', category: '历史社科', year: 2009, publisher: '中国海关出版社', extension: 'txt', rating: 9.2, filesize: '3.4 MB', book_id: 'zlib-880114', origin: 'downloads' }),
  makeCatalogBook({ title: '原则', author: '瑞·达利欧', category: '商业财会', year: 2018, publisher: '中信出版社', extension: 'pdf', rating: 8.4, filesize: '12.9 MB', book_id: 'zlib-880115' }),
  makeCatalogBook({ title: '嫌疑人 X 的献身', author: '东野圭吾', category: '悬疑盗墓推理', year: 2008, publisher: '南海出版公司', extension: 'epub', rating: 9.0, filesize: '1.5 MB', book_id: 'zlib-880116' }),
  makeCatalogBook({ title: '月亮与六便士', author: '威廉·萨默塞特·毛姆', category: '经典文学', year: 2017, publisher: '浙江文艺出版社', extension: 'epub', rating: 9.0, filesize: '1.3 MB', book_id: 'zlib-880117' }),
  makeCatalogBook({ title: '诡秘之主', author: '爱潜水的乌贼', category: '男频网文', year: 2020, publisher: '起点中文网', extension: 'epub', rating: 9.0, filesize: '4.2 MB', book_id: 'qd-772002', origin: 'downloads' }),
  makeCatalogBook({ title: '考试脑科学', author: '池谷裕二', category: '学习考证', year: 2019, publisher: '人民邮电出版社', extension: 'pdf', rating: 8.2, filesize: '6.8 MB', book_id: 'zlib-880118' }),
];

let lastImportAt = fmtDateTime(NOW() - 5 * 86400);

function decorateCatalogBook(row) {
  return { ...row, zlib_url: zlibSearchUrl(row.title) };
}

// ------------------------------------------------------------------ 口味反馈 / 反馈偏置

const seedFeedback = [
  { title: '活着', verdict: 'like', family: 'literature', created_at: NOW() - 3 * 86400 },
  { title: '三体', verdict: 'like', family: 'scifi', created_at: NOW() - 2 * 86400 },
  { title: '小时代', verdict: 'dislike', family: 'webnovel', created_at: NOW() - 86400 },
];

function makeFeedbackRow(r) {
  return {
    title_key: r.title_key || normKey(r.title),
    title: r.title,
    verdict: r.verdict === 'dislike' ? 'dislike' : 'like',
    family: r.family || '',
    created_at: Number(r.created_at) || NOW(),
  };
}

let feedback = seedFeedback.map(makeFeedbackRow);

const DEFAULT_TASTE = [
  { tag_key: 'genre:经典文学', alpha: 4.2, beta: 1.6 },
  { tag_key: 'tone:治愈', alpha: 3.1, beta: 1.2 },
  { tag_key: 'genre:科幻', alpha: 2.6, beta: 1.6 },
  { tag_key: 'genre:历史社科', alpha: 3.4, beta: 1.8 },
  { tag_key: 'pace:慢节奏', alpha: 2.9, beta: 1.5 },
  { tag_key: 'tone:紧张', alpha: 1.8, beta: 2.2 },
  { tag_key: 'genre:男频网文', alpha: 1.5, beta: 2.4 },
  { tag_key: 'audience:专业', alpha: 2.2, beta: 2.0 },
];

function tasteRows() {
  return DEFAULT_TASTE.map((t) => ({
    tag_key: t.tag_key,
    alpha: t.alpha,
    beta: t.beta,
    bias: Math.round((t.alpha / (t.alpha + t.beta)) * 100) / 100,
  }));
}

function dislikedKeySet() {
  return new Set(feedback.filter((f) => f.verdict === 'dislike').map((f) => f.title_key));
}

function familyBias() {
  const map = {};
  for (const row of feedback) {
    const fam = row.family || 'other';
    if (!map[fam]) map[fam] = { likes: 0, dislikes: 0 };
    if (row.verdict === 'like') map[fam].likes += 1;
    else map[fam].dislikes += 1;
  }
  const family_bias = {};
  for (const [fam, c] of Object.entries(map)) {
    const raw = 1 + 0.12 * c.likes - 0.18 * c.dislikes;
    family_bias[fam] = Math.round(Math.max(0.5, Math.min(1.5, raw)) * 100) / 100;
  }
  return { family_bias, disliked: feedback.filter((f) => f.verdict === 'dislike').length };
}

// ------------------------------------------------------------------ 今日书单状态

let todayState = null;
let batchSeed = 0;

function buildBook(raw, llmWhyMap) {
  const base = clone(raw);
  base.zlib_url = zlibSearchUrl(base.title);
  base.buy_links = buildBuyLinks(base.title);
  base.why_source = 'template';
  if (llmWhyMap && llmWhyMap.has(raw.key)) {
    base.why = llmWhyMap.get(raw.key);
    base.why_source = 'llm';
  }
  return base;
}

const llmWhys = new Map();

function familyScoreBoost(family) {
  const { family_bias } = familyBias();
  const bias = family_bias[family];
  if (!bias) return 0;
  return (bias - 1) * 1.6;
}

function poolBatch(count, seed) {
  const disliked = dislikedKeySet();
  const pool = BOOK_POOL.filter((b) => !disliked.has(normKey(b.title)));
  if (!pool.length) return [];
  const start = ((seed * 3) % pool.length + pool.length) % pool.length;
  const ranked = pool.map((raw, i) => {
    const idx = (i + start) % pool.length;
    const jitter = 0.9 * Math.sin((idx + 1) * 1.9 + seed * 1.7);
    return { raw, score: raw.composite + jitter + familyScoreBoost(raw.family) };
  });
  ranked.sort((a, b) => b.score - a.score || a.raw.title.localeCompare(b.raw.title, 'zh'));
  return ranked.slice(0, Math.max(0, count)).map((x) => buildBook(x.raw, llmWhys));
}

function ensureToday() {
  const day = todayStr();
  if (!todayState || todayState.day !== day) {
    const targetCount = intParam(settings.book_count, 5, 1, 50);
    todayState = { day, targetCount, books: poolBatch(targetCount, batchSeed) };
  }
  return todayState;
}

function normalizeTodayCount() {
  const st = ensureToday();
  const available = BOOK_POOL.filter((b) => !dislikedKeySet().has(normKey(b.title))).length;
  st.targetCount = Math.min(st.targetCount, available);
  return st;
}

// ------------------------------------------------------------------ 书源（含章节示例文本）

function makeRule(id, name, baseUrl) {
  return {
    id,
    name,
    group: '示例书源',
    enabled: true,
    base_url: baseUrl,
    charset: 'utf-8',
    headers: { 'User-Agent': 'DailyBooks/3.0 (mock)' },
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
}

function seedSources() {
  return [
    { id: 'src-demo-1', name: '墨香书阁（示例）', group_name: '示例书源', enabled: true, updated_at: NOW() - 86400, rule: makeRule('src-demo-1', '墨香书阁（示例）', 'https://demo-moxiang.example.org') },
    { id: 'src-demo-2', name: '星河文库（示例）', group_name: '示例书源', enabled: true, updated_at: NOW() - 3600, rule: makeRule('src-demo-2', '星河文库（示例）', 'https://demo-xinghe.example.org') },
  ];
}

let sources = seedSources();
const chapterCache = new Map();
const dynamicSourceBooks = new Map();
let sourceSeq = 1;
const SOURCE_BASE = {
  'src-demo-1': 'https://demo-moxiang.example.org',
  'src-demo-2': 'https://demo-xinghe.example.org',
};

const SOURCE_BOOKS = {
  'src-demo-1': [
    {
      book_url: 'https://demo-moxiang.example.org/book/1001',
      title: '星海拾遗',
      author: '顾遥',
      cover: '',
      intro: '一艘退役的测绘船，在废弃星港捡到一封来自五十年前的求救信。',
      kind: '科幻',
      last_chapter: '第 2 章 潮汐信标',
      chapters: [
        {
          title: '第 1 章 启航',
          paragraphs: [
            '清晨的星港还浸在蓝色雾气里，林渡把最后一箱补给推进货舱，回头看了一眼停泊区。那艘编号 K-27 的测绘船已经停了七年，船身上落着一层薄薄的金属灰。',
            '「真的要走？」轮机长周遥靠在舱门口，手里转着一只旧茶杯，「航线图还是五十年前的版本，连导航卫星都换过三代了。」',
            '林渡没有回答。他把那封泛黄的信从贴身口袋里摸出来，信封右下角盖着一枚早已停用的邮戳：潮汐信标站，第七码头发。',
            '引擎点火时，整座星港的灯依次亮起又熄灭。船体轻轻一震，脱开系泊臂，像一枚被松开的纽扣，缓缓滑进航道。',
          ],
        },
        {
          title: '第 2 章 潮汐信标',
          paragraphs: [
            '进入第三航道后的第九天，测绘仪终于捕捉到一段异常回波。它不是陨石，也不是失联的货运舱，而是一串极有规律的短脉冲——三长，两短，再停四秒。',
            '「摩斯码？」周遥皱眉，「五十年前没人会在深空里发摩斯码。」',
            '林渡调出航线图的旧版本，把脉冲间隔一条条对照上去。屏幕上的红点慢慢汇聚，最后停在图外一片空白处，那里原本只标着一个手写的名字：潮汐信标。',
            '「信上写的地方。」他关掉引擎，让船顺着惯性滑过去，「准备出舱，我们去找那个写信的人。」',
            '舷窗外，一团银白色的光从黑暗里浮出来，像是谁在深海里点亮了一盏很旧的灯。',
          ],
        },
      ],
    },
    {
      book_url: 'https://demo-moxiang.example.org/book/1002',
      title: '雾港来信',
      author: '沈青禾',
      cover: '',
      intro: '每周三清晨，老邮局都会收到一封没有寄件人的信，收信人却是早已搬走的灯塔看守。',
      kind: '悬疑',
      last_chapter: '第 2 章 灯塔下的名字',
      chapters: [
        {
          title: '第 1 章 第七封信',
          paragraphs: [
            '雾港的春天来得慢。四月的海风还带着铁锈味，把邮局门上的铜铃吹得叮当乱响。',
            '阿栀拉开卷帘门的时候，台阶上已经躺着一只灰蓝色信封，边角被雾气濡湿，邮戳模糊得只剩一个「港」字。这是这个月的第七封，收信人一栏永远写着同一个名字：周望川。',
            '镇上的人都知道，周望川早在十一年前就离开了雾港。灯塔拆掉的那天，他拎着一只帆布包上了渡轮，没有回头。',
            '阿栀把信举到窗边看。信纸很薄，透出几行钢笔字，开头写着：「潮水退到第三级台阶时，请替我看一眼灯塔的灯。」',
          ],
        },
        {
          title: '第 2 章 灯塔下的名字',
          paragraphs: [
            '傍晚，阿栀沿着废弃的防波堤走到旧灯塔的基座。塔身只剩半截，水泥缝里长满青苔，台阶一级级没入海水。',
            '她数着台阶往下走。一级，二级，到第三级时潮水刚好漫过鞋面，冰凉的海浪把一个生了锈的铁皮盒推到脚边。',
            '盒盖一掀就掉，里面放着一沓用麻绳捆好的信，最早的一封写于十一年前。每一封的落款都是同一个名字——周望川。',
            '阿栀忽然明白了什么。她抬头看向镇上邮局的方向，雾正一层层散开，最后一班渡轮的汽笛声从很远的海面传过来。',
          ],
        },
      ],
    },
  ],
  'src-demo-2': [
    {
      book_url: 'https://demo-xinghe.example.org/book/2001',
      title: '长夜行舟',
      author: '陆见川',
      cover: '',
      intro: '大雪封江的冬夜，一条渡船载着七个各怀心事的旅人，驶向对岸未亮的灯。',
      kind: '文学',
      last_chapter: '第 2 章 渡口',
      chapters: [
        {
          title: '第 1 章 夜渡',
          paragraphs: [
            '雪是从午后开始下的。到掌灯时分，江面已经白茫茫一片，只有渡口那盏风灯还亮着，在风里一摇一晃。',
            '船老大老陈把缆绳最后一圈缠紧，回头招呼岸上的人：「再等一刻钟，雪大了就不好走了。」',
            '七个人陆续上了船。有赶着回家过年的货郎，有抱着琴的年轻先生，也有两个谁都不认识、只顾缩在船尾打盹的老人。',
            '船离岸时几乎没有声响。桨声被雪吞掉大半，江对岸的灯火隔着雾，像一串悬在半空的星子。',
          ],
        },
        {
          title: '第 2 章 渡口',
          paragraphs: [
            '行到江心，风忽然停了。船像被谁轻轻按住，稳稳停在白茫茫的水面上。',
            '「各位，」船老大把桨搁下，声音不高，「今夜雪大，船走不动。不如趁这工夫，每人讲一件今年最想忘掉的事，讲完了，雪大概也就停了。」',
            '船舱里静了好一会儿。货郎先开了口，说他今年赔光了两车布；抱琴的先生笑了笑，说他没赶上见母亲最后一面。',
            '轮到船尾的老人时，他睁开眼，慢慢抬起手，指向对岸那一点灯火：「那就忘掉——我为什么非要过这条江吧。」',
            '雪果然小了。老陈重新握住桨，轻轻一推，船身滑开，朝着渡口那盏灯去了。',
          ],
        },
      ],
    },
    {
      book_url: 'https://demo-xinghe.example.org/book/2002',
      title: '纸上星河',
      author: '苏晚',
      cover: '',
      intro: '一位旧书修复师在修补民国星图时，发现页边写满了另一个人夜晚的批注。',
      kind: '散文',
      last_chapter: '第 2 章 灯下抄书',
      chapters: [
        {
          title: '第 1 章 旧星图',
          paragraphs: [
            '旧书铺后间的工作台上，摊着一册民国二十三年的手绘星图。纸张已经发脆，蓝晒的底色像退潮后的海水。',
            '我用镊子把卷起的页角一点点展平，忽然看见页边空白处有一行极细的铅笔字：「今夜猎户座偏西，檐下风铃响了两声。」',
            '再翻一页，又是一行：「暴雨，星不可见。煮茶，读《赤壁赋》。」字迹娟秀，墨色却淡，像是怕惊动谁似的。',
            '原主人也许只是个爱看星星的普通人。我忽然生出一种念头：把这些散落在星图边上的话，替他一页一页抄下来。',
          ],
        },
        {
          title: '第 2 章 灯下抄书',
          paragraphs: [
            '入秋之后，夜来得早。我每晚只抄三页，抄完便把台灯调暗一档，留一点暖黄的光对着窗。',
            '星图上的批注并不全是天气。有一页写着：「小满，给阿蘅寄信，未回。」旁边画了一颗很小的、缺了一角的星。',
            '我不知道阿蘅是谁，也不知道那封信后来有没有寄到。但每翻过一页，就好像替一个陌生人守了一夜的灯。',
            '最后一页的空白处只有四个字，笔迹比前面都稳：「星河在纸。」我把笔放下，听见窗外起了风，远处的城市灯火一片一片亮起来。',
          ],
        },
      ],
    },
  ],
};

// ------------------------------------------------------------------ Z-Library 状态

const ZLIB_ADDRESSES = ['https://z-lib.gs', 'https://z-library.sk', 'https://1lib.sk', 'https://z-lib.io'];
const zlib = {
  configured: true,
  email: 'reader@example.com',
  address: ZLIB_ADDRESSES[0],
  address_source: 'mirror',
  addrIndex: 0,
  used: 2,
  limit: 10,
  reset_text: '11 小时后重置',
  checked_at: NOW(),
};

function zlibQuota() {
  return {
    used: zlib.used,
    limit: zlib.limit,
    remaining: Math.max(0, zlib.limit - zlib.used),
    reset_text: zlib.reset_text,
    checked_at: zlib.checked_at,
  };
}

function zlibStatusPayload() {
  return {
    configured: zlib.configured,
    email: zlib.email,
    address: zlib.configured ? zlib.address : (settings.zlib_base || zlib.address),
    address_source: zlib.address_source,
    quota: zlib.configured ? zlibQuota() : null,
  };
}

// ------------------------------------------------------------------ 大模型服务商

let llmSeq = 2;
function maskKey(key) {
  const raw = String(key || '');
  if (!raw) return '';
  if (raw.length <= 8) return `${'•'.repeat(Math.max(2, raw.length - 2))}${raw.slice(-2)}`;
  return `${raw.slice(0, 3)}${'•'.repeat(8)}${raw.slice(-4)}`;
}

let llmProviders = [
  { id: 'llm-1', name: 'DeepSeek（示例）', kind: 'openai', base_url: 'https://api.deepseek.com/v1', model: 'deepseek-chat', enabled: true, has_key: true, key_mask: 'sk-••••••••7f3a', api_key: 'example-demo-key-7f3a' },
  { id: 'llm-2', name: '本地 Ollama（示例）', kind: 'openai', base_url: 'http://127.0.0.1:11434/v1', model: 'qwen2.5:7b', enabled: false, has_key: false, key_mask: '', api_key: '' },
];

function publicProvider(p) {
  return {
    id: p.id,
    name: p.name,
    kind: p.kind,
    base_url: p.base_url,
    model: p.model,
    enabled: !!p.enabled,
    has_key: !!p.has_key,
    key_mask: p.key_mask || '',
  };
}

function syncLlmSettings() {
  const enabled = llmProviders.filter((p) => p.enabled);
  settings.llm_enabled = enabled.length > 0;
  if (enabled.length === 0) {
    settings.llm_provider_id = '';
  } else if (!enabled.some((p) => matchId(p.id, settings.llm_provider_id))) {
    settings.llm_provider_id = enabled[0].id;
  }
}

// ------------------------------------------------------------------ 邮箱账号

let mailSeq = 1;
let mailAccounts = [
  {
    id: 1,
    name: 'QQ 邮箱（示例）',
    email: 'reader@example.com',
    smtp_host: 'smtp.qq.com',
    smtp_port: 465,
    imap_host: 'imap.qq.com',
    imap_port: 993,
    has_password: true,
    use_ssl: true,
    password: 'example-demo',
  },
];

function publicMailAccount(a) {
  return {
    id: a.id,
    name: a.name,
    email: a.email,
    smtp_host: a.smtp_host,
    smtp_port: a.smtp_port,
    imap_host: a.imap_host,
    imap_port: a.imap_port,
    has_password: !!a.has_password,
    use_ssl: !!a.use_ssl,
  };
}

// ------------------------------------------------------------------ 本地备份 / WebDAV

function backupFileName(date = new Date(), manual = false) {
  const base = `dailybooks-${dateStrCompact(date)}`;
  if (!manual) return `${base}.zip`;
  return `${base}-${pad2(date.getHours())}${pad2(date.getMinutes())}${pad2(date.getSeconds())}.zip`;
}

let localBackupSeq = 0;
const localBackups = [
  { path: `${DATA_HOME}/backups/dailybooks-${dateStrCompact(new Date(Date.now() - 10 * 86400_000))}.zip`, size: 184320, created_at: NOW() - 10 * 86400, kind: 'auto' },
  { path: `${DATA_HOME}/backups/dailybooks-${dateStrCompact(new Date(Date.now() - 2 * 86400_000))}.zip`, size: 192512, created_at: NOW() - 2 * 86400, kind: 'auto' },
  { path: `${DATA_HOME}/backups/dailybooks-${dateStrCompact(new Date(Date.now() - 86400_000))}.zip`, size: 196608, created_at: NOW() - 86400, kind: 'auto' },
  { path: `${DATA_HOME}/backups/dailybooks-${dateStrCompact()}-0830.zip`, size: 201728, created_at: NOW() - 3600, kind: 'manual' },
];

function createLocalBackup(manual) {
  localBackupSeq += 1;
  const now = NOW();
  const d = new Date();
  let name = backupFileName(d, manual);
  // 避免同一秒多次手动备份重名
  while (localBackups.some((f) => f.path.endsWith(`/${name}`))) {
    name = name.replace(/\.zip$/, `-${localBackupSeq}.zip`);
  }
  const file = {
    path: `${DATA_HOME}/backups/${name}`,
    size: 204800 + localBackupSeq * 4096,
    created_at: now,
    kind: manual ? 'manual' : 'auto',
  };
  localBackups.unshift(file);
  localBackups.sort((a, b) => b.created_at - a.created_at);
  return file;
}

function backupRestoreSummary() {
  return {
    bookshelf: bookshelf.length,
    progress: Object.keys(progressMap).length,
    feedback: feedback.length,
    sources: sources.length,
    settings: true,
    db_copy: `${DATA_HOME}/restored-daily-books.db`,
  };
}

const webdav = {
  url: 'https://dav.example.com/remote.php/dav/files/reader',
  username: 'reader',
  password: 'example-demo',
  has_password: true,
  dir: '/daily-books/',
  auto_sync: false,
  sync_mode: 'upload',
};

function webdavPublicConfig() {
  return {
    url: webdav.url,
    username: webdav.username,
    has_password: !!webdav.has_password,
    dir: webdav.dir,
    auto_sync: !!webdav.auto_sync,
    sync_mode: webdav.sync_mode,
  };
}

function joinRemotePath(dir, name) {
  let d = String(dir || '/daily-books/').trim() || '/daily-books/';
  if (!d.startsWith('/')) d = `/${d}`;
  if (!d.endsWith('/')) d = `${d}/`;
  return `${d}${name}`;
}

function webdavHref(path) {
  return `${String(webdav.url || '').replace(/\/+$/, '')}${path}`;
}

let webdavFiles = [
  { name: `dailybooks-${dateStrCompact()}.zip`, path: joinRemotePath('/daily-books/', `dailybooks-${dateStrCompact()}.zip`), size: 201728, modified: NOW() - 3600 },
  { name: `dailybooks-${dateStrCompact(new Date(Date.now() - 86400_000))}.zip`, path: joinRemotePath('/daily-books/', `dailybooks-${dateStrCompact(new Date(Date.now() - 86400_000))}.zip`), size: 196608, modified: NOW() - 86400 },
];

function publicWebdavFile(f) {
  return { name: f.name, href: webdavHref(f.path), size: f.size, modified: f.modified };
}

// ------------------------------------------------------------------ 书架 / 阅读进度

let shelfSeq = 2;
let bookshelf = [
  {
    id: 1,
    book_key: 'local:shanhai-xiaoji',
    title: '山海小记',
    author: '林墨',
    cover: '',
    category: '经典文学',
    family: 'literature',
    format: 'txt',
    file_path: MOCK_FILENAME,
    source_id: null,
    source_url: null,
    group_name: '在读',
    status: 'reading',
    starred: 1,
    rating: 5,
    tags: '["治愈","日常"]',
    total_chapters: 2,
    current_chapter: 0,
    progress: 0.12,
    added_at: NOW() - 5 * 86400,
    updated_at: NOW() - 3600,
    finished_at: null,
  },
  {
    id: 2,
    book_key: 'source:src-demo-1:https://demo-moxiang.example.org/book/1001',
    title: '星海拾遗',
    author: '顾遥',
    cover: '',
    category: '科幻',
    family: 'scifi',
    format: 'source',
    file_path: '',
    source_id: 'src-demo-1',
    source_url: 'https://demo-moxiang.example.org/book/1001',
    group_name: '想读',
    status: 'want',
    starred: 0,
    rating: 0,
    tags: '["科幻","冒险"]',
    total_chapters: 2,
    current_chapter: 0,
    progress: 0,
    added_at: NOW() - 2 * 86400,
    updated_at: NOW() - 2 * 86400,
    finished_at: null,
  },
];

const progressMap = {
  1: {
    book_id: 1,
    chapter_index: 0,
    chapter_title: '第一章 山雨',
    page_index: 0,
    total_pages: 0,
    percent: 0.12,
    locator: 'offset:142',
    updated_at: NOW() - 3600,
  },
};

let readingStats = { total_seconds: 9240, today_seconds: 1260 };
let sessionSeq = 0;
const sessions = new Map();

function defaultProgress(bookId) {
  return {
    book_id: Number(bookId) || bookId,
    chapter_index: 0,
    chapter_title: '',
    page_index: 0,
    total_pages: 0,
    percent: 0,
    locator: '',
    updated_at: 0,
  };
}

function normalizeTagsInput(tags) {
  if (Array.isArray(tags)) return JSON.stringify(tags.map((t) => String(t).trim()).filter(Boolean));
  if (typeof tags === 'string' && tags.trim()) {
    const raw = tags.trim();
    try {
      const parsed = JSON.parse(raw);
      if (Array.isArray(parsed)) return JSON.stringify(parsed.map((t) => String(t).trim()).filter(Boolean));
      if (typeof parsed === 'string') return JSON.stringify([parsed.trim()]);
    } catch {
      // 非 JSON，按逗号/顿号拆分
    }
    return JSON.stringify(raw.split(/[,，、]/).map((t) => t.trim()).filter(Boolean));
  }
  return '[]';
}

function extOfPath(path) {
  const m = String(path || '').match(/\.([A-Za-z0-9]+)$/);
  return m ? m[1].toLowerCase() : '';
}
function baseName(path) {
  const s = String(path || '').replace(/\\/g, '/');
  const name = s.split('/').pop() || '';
  return name.replace(/\.[A-Za-z0-9]+$/, '') || name;
}

function shelfFind(id) {
  return bookshelf.find((b) => matchId(b.id, id));
}

function shelfUpsert(params) {
  const title = String(params.title ?? '').trim();
  if (!title) return { error: '书名不能为空' };
  let existing = params.key
    ? bookshelf.find((b) => b.book_key === String(params.key) && b.title === title) || bookshelf.find((b) => b.book_key === String(params.key))
    : null;
  if (!existing && !params.source_id) {
    // 同一本书从今日书单 / 书库 / 导入等不同入口加入时不重复入架
    existing = bookshelf.find((b) => !b.source_id && normKey(b.title) === normKey(title)) || null;
  }
  const now = NOW();
  if (existing) {
    const patchable = ['author', 'cover', 'category', 'family', 'format', 'file_path', 'source_id', 'source_url', 'group_name', 'status', 'starred', 'rating', 'tags', 'total_chapters'];
    for (const k of patchable) {
      if (params[k] !== undefined && params[k] !== null && params[k] !== '') {
        if (k === 'tags') existing[k] = normalizeTagsInput(params[k]);
        else if (k === 'starred' || k === 'rating' || k === 'total_chapters') existing[k] = Number(params[k]) || 0;
        else existing[k] = params[k];
      }
    }
    existing.updated_at = now;
    return { item: existing, existed: true };
  }
  const id = ++shelfSeq;
  const format = params.format || (params.source_id ? 'source' : extOfPath(params.file_path) || '');
  const status = ['want', 'reading', 'finished', 'dropped'].includes(params.status) ? params.status : 'want';
  const key = params.key
    ? String(params.key)
    : params.source_id
      ? `source:${params.source_id}:${params.source_url || title}`
      : `title:${normKey(title)}`;
  const item = {
    id,
    book_key: key,
    title,
    author: params.author || '',
    cover: params.cover || '',
    category: params.category || '',
    family: params.family || familyOf(params.category),
    format,
    file_path: params.file_path || '',
    source_id: params.source_id || null,
    source_url: params.source_url || null,
    group_name: params.group_name || settings.bookshelf_default_group || '默认',
    status,
    starred: params.starred ? 1 : 0,
    rating: Number(params.rating) || 0,
    tags: normalizeTagsInput(params.tags),
    total_chapters: Number(params.total_chapters) || 0,
    current_chapter: 0,
    progress: 0,
    added_at: now,
    updated_at: now,
    finished_at: status === 'finished' ? now : null,
  };
  bookshelf.push(item);
  return { item, existed: false };
}

// ------------------------------------------------------------------ TTS 状态

const ttsState = {
  state: 'idle',
  book_id: null,
  chapter_index: 0,
  chapter_title: '',
  index: 0,
  total: 0,
  voice: '',
  rate: 180,
  auto_next: true,
  items: [],
  source: null,
  timer: 0,
};

function ttsPublic() {
  return {
    state: ttsState.state,
    book_id: ttsState.book_id,
    chapter_index: ttsState.chapter_index,
    chapter_title: ttsState.chapter_title,
    index: ttsState.index,
    total: ttsState.total,
    voice: ttsState.voice || settings.tts_voice || '',
    rate: ttsState.rate,
    auto_next: ttsState.auto_next,
  };
}

function ttsClearTimer() {
  if (ttsState.timer) {
    clearTimeout(ttsState.timer);
    ttsState.timer = 0;
  }
}

const TTS_VOICES = [
  { id: 'zh-CN-Tingting', name: '婷婷（中文 · 女声）', lang: 'zh-CN' },
  { id: 'zh-CN-Yunxi', name: '云希（中文 · 男声）', lang: 'zh-CN' },
  { id: 'zh-CN-Xiaoxiao', name: '晓晓（中文 · 女声）', lang: 'zh-CN' },
  { id: 'en-US-Samantha', name: 'Samantha（英文 · 女声）', lang: 'en-US' },
];

// ------------------------------------------------------------------ 阅读器示例文件内容

const TALE_CHAPTERS = [
  {
    title: '第一章 山雨',
    paragraphs: [
      '山里的雨来得没有预兆。清晨还是薄薄的日头，翻过两道梁，云就从坳口压下来，把整片竹林罩成一只灰绿的碗。',
      '阿禾把竹篓往肩上紧了紧，踩着湿滑的石阶往下走。她要去山脚的邮所取一封信——那是她等了整整一个春天的回音。',
      '雨点落在斗笠上，啪啪地响。路边的野蕨被水珠压弯，又倔强地弹起来。她忽然想起祖父说过的话：山雨里走路，别看脚下，看前面三步。',
      '转过最后一道弯，邮所的青瓦屋顶露在雨幕里。檐下挂着一串铜铃，风一过，叮叮地响，像是替谁先答了一声「到」。',
    ],
  },
  {
    title: '第二章 灯下',
    paragraphs: [
      '夜里雨小了，只剩屋檐一滴一滴地漏水。阿禾在窗下的旧木桌前坐下，把信纸凑近煤油灯。',
      '字迹是她熟悉的，笔画瘦硬，末尾总爱把「安」字的最后一勾拖得很长。信里没有大事，只说城里的梧桐发了新叶，巷口换了新的豆腐摊。',
      '她读了两遍，把信折好，压在桌角的青瓷镇纸下面。窗外竹林黑沉沉的，偶尔有一两声鸟叫，短促得像梦话。',
      '灯芯爆了一下，火光晃了晃。阿禾剪去焦黑的灯芯，重新坐下，铺开一张信纸——这一次，轮到她写了。',
    ],
  },
];

function taleText() {
  return TALE_CHAPTERS.map((c) => `${c.title}\n\n${c.paragraphs.join('\n\n')}`).join('\n\n\n');
}

function xmlEscape(str) {
  return String(str)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

let epubBase64Promise = null;

async function buildMockEpubBase64() {
  if (epubBase64Promise) return epubBase64Promise;
  epubBase64Promise = (async () => {
    const JSZipCtor = typeof window !== 'undefined' ? window.JSZip : null;
    if (!JSZipCtor) throw new Error('缺少 JSZip，无法生成示例 EPUB');
    const zip = new JSZipCtor();
    const container = `<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>`;
    const opf = `<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" unique-identifier="bookid" version="2.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>山海小记</dc:title>
    <dc:creator>林墨</dc:creator>
    <dc:language>zh-CN</dc:language>
    <dc:identifier id="bookid">urn:uuid:dailybooks-mock-0001</dc:identifier>
  </metadata>
  <manifest>
    <item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
    <item id="css" href="style.css" media-type="text/css"/>
    <item id="ch1" href="chapter1.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch2" href="chapter2.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine toc="ncx">
    <itemref idref="ch1"/>
    <itemref idref="ch2"/>
  </spine>
</package>`;
    const navPoints = TALE_CHAPTERS.map((c, i) => `    <navPoint id="np-${i + 1}" playOrder="${i + 1}">
      <navLabel><text>${xmlEscape(c.title)}</text></navLabel>
      <content src="chapter${i + 1}.xhtml"/>
    </navPoint>`).join('\n');
    const ncx = `<?xml version="1.0" encoding="UTF-8"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">
  <head>
    <meta name="dtb:uid" content="urn:uuid:dailybooks-mock-0001"/>
    <meta name="dtb:depth" content="1"/>
    <meta name="dtb:totalPageCount" content="0"/>
    <meta name="dtb:maxPageNumber" content="0"/>
  </head>
  <docTitle><text>山海小记</text></docTitle>
  <navMap>
${navPoints}
  </navMap>
</ncx>`;
    const css = `body { font-family: "Songti SC", "Noto Serif SC", serif; line-height: 1.9; padding: 1.4em; color: #2e231c; background: #faf6ef; }
h2 { font-size: 1.3em; margin: 0 0 1.2em; color: #b4552d; font-weight: 600; }
p { margin: 0 0 1em; text-indent: 2em; }`;
    zip.file('mimetype', 'application/epub+zip', { compression: 'STORE' });
    zip.file('META-INF/container.xml', container);
    zip.file('OEBPS/content.opf', opf);
    zip.file('OEBPS/toc.ncx', ncx);
    zip.file('OEBPS/style.css', css);
    TALE_CHAPTERS.forEach((c, i) => {
      const body = c.paragraphs.map((p) => `<p>${xmlEscape(p)}</p>`).join('\n    ');
      const xhtml = `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops" xml:lang="zh-CN" lang="zh-CN">
<head>
  <meta charset="utf-8"/>
  <title>${xmlEscape(c.title)}</title>
  <link rel="stylesheet" type="text/css" href="style.css"/>
</head>
<body>
  <h2>${xmlEscape(c.title)}</h2>
  <section>
    ${body}
  </section>
</body>
</html>`;
      zip.file(`OEBPS/chapter${i + 1}.xhtml`, xhtml);
    });
    return await zip.generateAsync({ type: 'base64', mimeType: 'application/epub+zip' });
  })();
  try {
    return await epubBase64Promise;
  } catch (err) {
    epubBase64Promise = null;
    throw err;
  }
}

function buildMockPdfBase64() {
  const content = [
    'BT',
    '/F1 22 Tf',
    '72 760 Td',
    '(Daily Books Mock PDF) Tj',
    '/F1 12 Tf',
    '0 -34 Td',
    '(This PDF is generated in browser mock mode for reader testing.) Tj',
    '0 -24 Td',
    '(Page 1 - Shan Hai Xiao Ji) Tj',
    '0 -24 Td',
    '(Chapter 1: Rain in the Mountain) Tj',
    '0 -24 Td',
    '(Sample text for testing PDF.js page rendering, zoom and progress saving.) Tj',
    'ET',
  ].join('\n');
  const objects = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    '<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
    '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>',
    '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>',
    `<< /Length ${content.length} >>\nstream\n${content}\nendstream`,
  ];
  let pdf = '%PDF-1.4\n';
  const offsets = [0];
  objects.forEach((body, i) => {
    offsets.push(pdf.length);
    pdf += `${i + 1} 0 obj\n${body}\nendobj\n`;
  });
  const xrefPos = pdf.length;
  pdf += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`;
  for (let i = 1; i <= objects.length; i += 1) {
    pdf += `${String(offsets[i]).padStart(10, '0')} 00000 n \n`;
  }
  pdf += `trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xrefPos}\n%%EOF\n`;
  if (typeof btoa === 'function') return btoa(pdf);
  return Buffer.from(pdf, 'binary').toString('base64');
}

// ------------------------------------------------------------------ 书源辅助

function sourceRow(s) {
  return { id: s.id, name: s.name, group_name: s.group_name, enabled: !!s.enabled, updated_at: s.updated_at };
}

function sourceDetail(s) {
  const rule = clone(s.rule);
  rule.id = s.id;
  rule.name = s.name;
  rule.group = s.group_name;
  rule.enabled = !!s.enabled;
  return {
    ...rule,
    group_name: s.group_name,
    rule_json: JSON.stringify(rule, null, 2),
    raw: JSON.stringify(rule),
    updated_at: s.updated_at,
  };
}

function parseRuleInput(params) {
  let raw = params && params.rule_json !== undefined ? params.rule_json : params && params.source;
  if (raw && typeof raw === 'object' && !Array.isArray(raw) && raw.source && raw.rule_json !== undefined && Object.keys(raw).length <= 3) {
    raw = raw.rule_json;
  }
  if (typeof raw === 'string') {
    const text = raw.trim();
    if (!text) return { error: '书源 JSON 不能为空' };
    try {
      raw = JSON.parse(text);
    } catch (err) {
      return { error: `JSON 解析失败：${err.message}` };
    }
  }
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) {
    return { error: '书源规则必须是一个 JSON 对象' };
  }
  return { rule: raw };
}

function validateSourceRule(rule) {
  const errors = [];
  if (!rule || typeof rule !== 'object' || Array.isArray(rule)) {
    return ['书源规则必须是 JSON 对象'];
  }
  if (!String(rule.name ?? '').trim()) errors.push('缺少书源名称 name');
  const base = String(rule.base_url ?? '').trim();
  if (!base) errors.push('缺少站点地址 base_url');
  else if (!/^https?:\/\//i.test(base)) errors.push('base_url 需以 http:// 或 https:// 开头');
  if (!rule.search || typeof rule.search !== 'object') {
    errors.push('缺少搜索规则 search');
  } else {
    if (!String(rule.search.url ?? '').trim()) errors.push('search.url 不能为空');
    if (!String(rule.search.list ?? '').trim()) errors.push('search.list 不能为空');
  }
  if (!rule.toc || typeof rule.toc !== 'object') {
    errors.push('缺少目录规则 toc');
  } else if (!String(rule.toc.list ?? '').trim()) {
    errors.push('toc.list 不能为空');
  }
  if (!rule.content || typeof rule.content !== 'object') {
    errors.push('缺少正文规则 content');
  } else if (!String(rule.content.content ?? '').trim()) {
    errors.push('content.content 不能为空');
  }
  return errors;
}

function sourceBaseOf(sourceId, rule) {
  return String(rule?.base_url || SOURCE_BASE[sourceId] || '').replace(/\/+$/, '');
}

function chapterUrlFor(sourceId, book, index) {
  const base = sourceBaseOf(sourceId, sources.find((s) => matchId(s.id, sourceId))?.rule);
  const seg = String(book.book_url || '').split('/').pop() || 'book';
  return `${base}/chapter/${seg}-${index + 1}.html`;
}

function parseChapterIndex(chapterUrl) {
  const m = String(chapterUrl || '').match(/-(\d+)\.html?(?:[?#].*)?$/i);
  if (!m) return null;
  return Math.max(0, Number(m[1]) - 1);
}

function sourceBookKey(sourceId, bookUrl) {
  return `${sourceId}|${bookUrl}`;
}

function makeDynamicBook(sourceId, bookUrl, meta = {}) {
  const base = sourceBaseOf(sourceId, sources.find((s) => matchId(s.id, sourceId))?.rule);
  let keyword = meta.keyword || '';
  if (!keyword) {
    const m = String(bookUrl || '').match(/search\/(.+?)(?:-\d+)?$/);
    if (m) {
      try { keyword = decodeURIComponent(m[1]); } catch { keyword = m[1]; }
    }
  }
  const title = meta.title || keyword || '在线小说';
  const book = {
    book_url: bookUrl,
    title,
    author: meta.author || '示例作者',
    cover: '',
    intro: meta.intro || `这是书源「${keyword || title}」的模拟搜索结果：一个关于寻找与归途的短篇故事。`,
    kind: meta.kind || '综合',
    last_chapter: '第 2 章 余波',
    source_id: sourceId,
    base_url: base,
    chapters: [
      {
        title: '第 1 章 缘起',
        paragraphs: [
          `故事开始于一个微凉的傍晚。${title}的第一页并没有写下大事，只写了一个人收拾行李，准备去往地图上没有标注的地方。`,
          '车站的广播响了两遍，风把候车厅的窗帘吹得鼓起来。他低头看了看手里那张写满批注的纸，决定把最后一站留给一个没有名字的站台。',
          '列车驶出城市时，天色正好暗到能看见第一颗星。车厢里很安静，只有铁轨接缝处的声响，一下，又一下。',
        ],
      },
      {
        title: '第 2 章 余波',
        paragraphs: [
          '很多年以后，有人重新提起那趟列车。说话的人坐在窗边，杯里的茶已经凉了，窗外正下着和那天一样的细雨。',
          '「后来呢？」听的人问。他想了想，说后来并没有什么惊天动地的结局，只是每个人都找到了自己愿意停下来的地方。',
          `这大概就是「${title}」想讲的事：出发并不需要理由，而归途往往比想象中更长。`,
          '雨停了。远处传来一声很轻的钟响，像是替故事合上了最后一页。',
        ],
      },
    ],
  };
  dynamicSourceBooks.set(sourceBookKey(sourceId, bookUrl), book);
  return book;
}

function getSourceBook(sourceId, bookUrl) {
  const list = SOURCE_BOOKS[sourceId] || [];
  const found = list.find((b) => b.book_url === bookUrl);
  if (found) return found;
  const key = sourceBookKey(sourceId, bookUrl);
  if (dynamicSourceBooks.has(key)) return dynamicSourceBooks.get(key);
  if (!bookUrl) return list[0] || null;
  return makeDynamicBook(sourceId, bookUrl, {});
}

// ------------------------------------------------------------------ 通用辅助（handler 共用）

function getProgress(bookId) {
  const key = Object.keys(progressMap).find((k) => matchId(k, bookId));
  if (key) return progressMap[key];
  return defaultProgress(bookId);
}

function applyShelfPatch(item, patch) {
  if (!patch || typeof patch !== 'object') return item;
  const simpleFields = ['title', 'author', 'cover', 'category', 'family', 'format', 'file_path', 'source_id', 'source_url', 'group_name'];
  for (const k of simpleFields) {
    if (patch[k] !== undefined) item[k] = patch[k];
  }
  if (Array.isArray(patch.tags) || typeof patch.tags === 'string') item.tags = normalizeTagsInput(patch.tags);
  if (patch.starred !== undefined) item.starred = patch.starred ? 1 : 0;
  if (patch.rating !== undefined && Number.isFinite(Number(patch.rating))) item.rating = Number(patch.rating);
  if (patch.total_chapters !== undefined && Number.isFinite(Number(patch.total_chapters))) item.total_chapters = Number(patch.total_chapters);
  if (patch.current_chapter !== undefined && Number.isFinite(Number(patch.current_chapter))) item.current_chapter = Number(patch.current_chapter);
  if (patch.progress !== undefined && Number.isFinite(Number(patch.progress))) item.progress = Number(patch.progress);
  if (patch.status !== undefined && ['want', 'reading', 'finished', 'dropped'].includes(patch.status)) {
    item.status = patch.status;
    if (patch.status === 'finished') {
      if (patch.finished_at !== undefined) item.finished_at = Number(patch.finished_at) || NOW();
      else if (!item.finished_at) item.finished_at = NOW();
    } else {
      item.finished_at = patch.finished_at !== undefined ? patch.finished_at : null;
    }
  }
  item.updated_at = NOW();
  return item;
}

function resolveSourceContent(sourceId, bookUrl, chapterIndex, chapterUrl, titleHint) {
  const src = sources.find((s) => matchId(s.id, sourceId));
  if (!src) return fail('书源不存在');
  if (!src.enabled) return fail('书源已停用，请先启用');
  let book = null;
  if (bookUrl) book = getSourceBook(sourceId, bookUrl);
  else if (chapterUrl) {
    const list = SOURCE_BOOKS[sourceId] || [];
    book = list.find((b) => chapterUrlFor(sourceId, b, 0).replace(/-\d+\.html$/, '') === String(chapterUrl).replace(/-\d+\.html$/, '')) || list[0] || null;
  } else {
    book = (SOURCE_BOOKS[sourceId] || [])[0] || null;
  }
  if (!book) return fail('未找到这本书');
  let idx = chapterIndex;
  if (idx === undefined || idx === null || !Number.isFinite(Number(idx))) {
    const parsed = chapterUrl ? parseChapterIndex(chapterUrl) : null;
    if (parsed !== null) idx = parsed;
    else if (titleHint) {
      const byTitle = book.chapters.findIndex((c) => c.title === titleHint);
      idx = byTitle >= 0 ? byTitle : 0;
    } else idx = 0;
  }
  idx = Number(idx);
  if (!Number.isInteger(idx) || idx < 0 || idx >= book.chapters.length) {
    return fail(`章节不存在（共 ${book.chapters.length} 章）`);
  }
  const chapter = book.chapters[idx];
  const key = `${sourceId}|${book.book_url}|${idx}`;
  const cachedBefore = chapterCache.has(key);
  if (!cachedBefore && settings.source_auto_cache !== false) chapterCache.set(key, { title: chapter.title, content: chapter.paragraphs.join('\n\n') });
  const contentObj = chapterCache.get(key) || { title: chapter.title, content: chapter.paragraphs.join('\n\n') };
  return {
    ok: true,
    title: contentObj.title,
    content: contentObj.content,
    next_url: idx + 1 < book.chapters.length ? chapterUrlFor(sourceId, book, idx + 1) : null,
    chapter_index: idx,
    cached: cachedBefore,
    source_id: sourceId,
    book_url: book.book_url,
  };
}

// TTS 模拟推进
function ttsApplyCurrentItem() {
  const item = ttsState.items[ttsState.index] || {};
  if (item.chapter_index !== undefined) ttsState.chapter_index = Number(item.chapter_index) || 0;
  if (item.title) ttsState.chapter_title = item.title;
}

function ttsSchedule() {
  ttsClearTimer();
  if (ttsState.state !== 'speaking') return;
  ttsState.timer = setTimeout(ttsAdvance, 6000);
  if (ttsState.timer && typeof ttsState.timer.unref === 'function') ttsState.timer.unref();
}

function ttsAdvance() {
  ttsState.timer = 0;
  if (ttsState.state !== 'speaking') return;
  if (ttsState.index + 1 < ttsState.items.length) {
    ttsState.index += 1;
    ttsApplyCurrentItem();
    ttsSchedule();
    return;
  }
  // 队列播完：有在线书源且开启自动下一章时续读下一章
  const src = ttsState.source;
  if (ttsState.auto_next && src && src.source_id && src.book_url) {
    const nextIndex = (Number(ttsState.chapter_index) || 0) + 1;
    const totalCh = Number(src.total_chapters) || 0;
    if (nextIndex < totalCh) {
      const res = resolveSourceContent(src.source_id, src.book_url, nextIndex);
      if (res && res.ok) {
        ttsState.items = [{ chapter_index: res.chapter_index, title: res.title, text: res.content }];
        ttsState.index = 0;
        ttsApplyCurrentItem();
        ttsSchedule();
        return;
      }
    }
  }
  ttsState.state = 'idle';
}

// 下载历史
let downloadSeq = 1;
let downloadHistory = [
  { id: 1, title: '三体', file: '/Users/reader/Downloads/三体.epub', ext: 'epub', rating: 8.8, size: '2.1 MB', downloaded_at: NOW() - 2 * 86400, ok: true },
];

function hashNumber(str) {
  let h = 0;
  for (let i = 0; i < String(str).length; i += 1) h = (h * 31 + String(str).charCodeAt(i)) >>> 0;
  return h;
}

function buildExportBundle() {
  const now = NOW();
  return {
    format: 'daily-books-bundle-v1',
    version: '3.0.0',
    exported_at: now,
    settings: clone(settings),
    catalog: catalog.map((b) => ({ ...clone(b), zlib_url: zlibSearchUrl(b.title) })),
    bookshelf: clone(bookshelf),
    sources: sources.map((s) => ({ id: s.id, name: s.name, group_name: s.group_name, enabled: s.enabled, rule_json: JSON.stringify(s.rule) })),
    feedback: clone(feedback),
    tag_taste: tasteRows(),
    booklists: [{ day: todayStr(), count: ensureToday().books.length, books: clone(ensureToday().books) }],
    snapshot: {
      captured_at: new Date().toISOString(),
      library: catalog.map((b) => ({ ...clone(b), zlib_url: zlibSearchUrl(b.title) })),
      downloads: clone(downloadHistory),
    },
  };
}

// ------------------------------------------------------------------ 封面（设计封面 / file: 读取）

const COVER_PALETTES = [
  ['#2b3a55', '#17202f'],
  ['#1f3f5c', '#0e2033'],
  ['#5a3a22', '#33200f'],
  ['#31421f', '#1b2712'],
  ['#5c2438', '#33121d'],
  ['#2f4a2c', '#182b17'],
  ['#6a4318', '#3d2410'],
  ['#1c3d4d', '#0c1f27'],
  ['#4a3556', '#2a1b33'],
];

function hashStr(str) {
  let h = 2166136261 >>> 0;
  const s = String(str || '');
  for (let i = 0; i < s.length; i += 1) {
    h = (h ^ s.charCodeAt(i)) >>> 0;
    h = Math.imul(h, 16777619) >>> 0;
  }
  return h >>> 0;
}

function coverThemeOf(category) {
  const key = String(category || '').trim();
  const map = {
    经典文学: 0, literature: 0,
    科幻: 1, scifi: 1,
    历史社科: 2, history: 2,
    悬疑盗墓推理: 3, suspense: 3,
    心理学自助: 4, psychology: 4,
    商业财会: 5, business: 5,
    学习考证: 6, learning: 6,
    男频网文: 7, webnovel: 7,
  };
  const idx = map[key] ?? 8;
  const [a, b] = COVER_PALETTES[Math.max(0, Math.min(COVER_PALETTES.length - 1, idx))];
  return { a, b, soft: '#f2ede4' };
}

function wrapCoverTitle(title, maxChars = 9, maxLines = 3) {
  const chars = Array.from(String(title || '未命名').trim().replace(/\s+/g, ' ') || '未命名');
  const lines = [];
  let rest = chars;
  while (rest.length > 0 && lines.length < maxLines) {
    lines.push(rest.slice(0, maxChars).join(''));
    rest = rest.slice(maxChars);
  }
  if (rest.length > 0) lines[lines.length - 1] = `${lines[lines.length - 1].slice(0, maxChars - 1)}…`;
  return lines.length ? lines : ['未命名'];
}

/** 设计封面 SVG（600×900）：按 category 配色 + 标题哈希选纹样，同一本书结果一致。 */
function designCoverSvg(book = {}) {
  const title = String(book.title || '未命名').trim() || '未命名';
  const author = String(book.author || '').trim();
  const category = String(book.category || '').trim();
  const t = coverThemeOf(book.category || book.family);
  const h = hashStr(`${title}|${author}`);
  const pattern = h % 4;

  const lines = wrapCoverTitle(title);
  const y0 = 490;
  const lh = 52;
  const titleSvg = lines
    .map((line, i) => `<text x="300" y="${y0 + i * lh}" text-anchor="middle" fill="#f7f4ee" font-size="43" font-family="Songti SC, Noto Serif SC, serif" font-weight="700" letter-spacing="1.5">${xmlEscape(line)}</text>`)
    .join('');

  let deco = '';
  if (pattern === 0) {
    deco = `<g fill="none" stroke="${t.soft}" stroke-width="1.6" opacity="0.4"><circle cx="300" cy="290" r="120"/><circle cx="300" cy="290" r="86"/><circle cx="300" cy="290" r="52"/></g>`;
  } else if (pattern === 1) {
    deco = `<g fill="none" stroke="${t.soft}" stroke-width="1.4" opacity="0.34">${Array.from({ length: 6 }, (_, i) => `<line x1="76" y1="${162 + i * 28}" x2="524" y2="${162 + i * 28}"/>`).join('')}</g>`;
  } else if (pattern === 2) {
    deco = `<g fill="none" stroke="${t.soft}" stroke-width="1.6" opacity="0.4">${Array.from({ length: 3 }, (_, i) => `<path d="M76 ${186 + i * 38} q 69 -24 139 0 t 139 0 t 70 0"/>`).join('')}</g>`;
  } else {
    deco = `<g fill="${t.soft}" opacity="0.26">${Array.from({ length: 8 }, (_, i) => `<rect x="${76 + i * 56}" y="162" width="13" height="136" rx="6"/>`).join('')}</g>`;
  }

  const ay = y0 + lines.length * lh + 6;
  return `<svg xmlns="http://www.w3.org/2000/svg" width="600" height="900" viewBox="0 0 600 900">
<defs><linearGradient id="g" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="${t.a}"/><stop offset="1" stop-color="${t.b}"/></linearGradient></defs>
<rect width="600" height="900" fill="url(#g)"/>
<rect width="24" height="900" fill="rgba(0,0,0,0.24)"/>
<rect x="24" width="8" height="900" fill="rgba(255,255,255,0.18)"/>
<rect x="40" y="42" width="520" height="816" fill="none" stroke="${t.soft}" stroke-width="1.6" opacity="0.4" rx="3"/>
${deco}
<line x1="170" y1="${y0 - 58}" x2="430" y2="${y0 - 58}" stroke="${t.soft}" stroke-width="1.6" opacity="0.65"/>
${titleSvg}
${author ? `<text x="300" y="${ay}" text-anchor="middle" fill="${t.soft}" font-size="23" font-family="PingFang SC, sans-serif" opacity="0.8">${xmlEscape(author)}</text>` : ''}
${category ? `<text x="300" y="842" text-anchor="middle" fill="${t.soft}" font-size="21" font-family="PingFang SC, sans-serif" letter-spacing="5" opacity="0.62">${xmlEscape(category)}</text>` : ''}
</svg>`;
}

function svgDataUri(svg) {
  return `data:image/svg+xml;base64,${btoa(unescape(encodeURIComponent(svg)))}`;
}

// file:<key> 的本地封面缓存（演示模式；真实后端落在 <data_home>/covers/）
const coverStore = new Map();

function fileCoverBase64(key) {
  return coverStore.get(String(key || '')) || '';
}

/** 书架两条示例的 data URI 设计封面（封面字段可能是 https: / data: / file:，此处把 file: 补齐成真实数据） */
function seedShelfCovers() {
  if (coverStore.size) return;
  for (const item of bookshelf) {
    if (!String(item.cover || '').trim()) continue;
    const key = String(item.cover || '').trim();
    if (key.startsWith('file:')) coverStore.set(key.slice(5), fileCoverBase64(key.slice(5)));
  }
  // 演示：给两条示例书各一个真实存在的 key（前端用 covers.get 读 base64）
  const seeds = [
    { id: 1, cover: 'file:cover-shanhai-xiaoji' },
    { id: 2, cover: 'file:cover-xinghai-shiyi' },
  ];
  for (const s of seeds) {
    const item = bookshelf.find((b) => b.id === s.id);
    if (!item) continue;
    item.cover = s.cover;
    const svg = designCoverSvg({ title: item.title, author: item.author, category: item.category });
    coverStore.set(s.cover.slice(5), btoa(unescape(encodeURIComponent(svg))));
  }
}
seedShelfCovers();

/** 封面补齐：返回非空 cover（真实 URL / data URI / file:<key>）。 */
function ensureShelfCover(item) {
  const raw = String(item.cover || '').trim();
  if (raw) return raw;
  const svg = designCoverSvg({ title: item.title, author: item.author, category: item.category });
  const key = `cover:${hashStr(`${item.title}|${item.author}`)}`;
  coverStore.set(key, btoa(unescape(encodeURIComponent(svg))));
  return `file:${key}`;
}

// ------------------------------------------------------------------ 推荐流（feed）

const ASPECTS = ['2/3', '3/4', '4/5'];
const FEED_PAGE_SIZE = 12;

const feedState = {
  sessionId: '',
  cursor: 0,
  phase: 'today',
  usedKeys: new Set(),
  exhausted: false,
};

function aspectOf(key, title) {
  return ASPECTS[hashStr(`${key}|${title}`) % ASPECTS.length];
}

function feedCardFromPool(raw) {
  const book = buildBook(clone(raw));
  return {
    core_key: raw.key || normKey(raw.title),
    title: raw.title,
    author: raw.author || '',
    category: raw.category || '',
    family: raw.family || '',
    rating: Number(raw.composite) || Number(raw.rating) || 0,
    rating_scale: raw.rating_scale || 10,
    votes: raw.votes || 0,
    cover: '',
    card_aspect: aspectOf(raw.key || normKey(raw.title), raw.title),
    why: raw.why || raw.note || '',
    tags: (Array.isArray(raw.tags) ? raw.tags : []).map((t) => (typeof t === 'string' ? t : t?.tag || '')).filter(Boolean).slice(0, 4),
    source_label: raw.source_label || raw.source || '',
    meta: raw.meta || '',
  };
}

function feedCardFromCatalog(row) {
  const poolBook = BOOK_BY_TITLE.get(row.title);
  return {
    core_key: row.book_id || normKey(row.title),
    title: row.title,
    author: row.author || '',
    category: row.category || '未分类',
    family: familyOf(row.category),
    rating: Number(row.rating) || (poolBook ? Number(poolBook.composite) || 0 : 0),
    rating_scale: 10,
    votes: 0,
    cover: '',
    card_aspect: aspectOf(row.book_id || normKey(row.title), row.title),
    why: poolBook?.why || `书库目录中的《${row.title}》，分类「${row.category || '未分类'}」。`,
    tags: (Array.isArray(row.tags) ? row.tags : []).slice(0, 4),
    source_label: '书库目录',
    meta: row.publisher ? `${row.publisher}${row.year ? ` · ${row.year}` : ''}` : '',
  };
}

function feedCandidates() {
  const pool = BOOK_POOL.filter((b) => !dislikedKeySet().has(normKey(b.title))).map(feedCardFromPool);
  const catalogCards = catalog.filter((b) => !BOOK_BY_TITLE.has(b.title)).map(feedCardFromCatalog);
  const all = [...pool, ...catalogCards];
  // 换一批时轮换顺序（种子来自 feedState._seed），同屏不重复由 usedKeys 保证
  const seed = Number(feedState._seed) || 0;
  if (!seed) return all;
  return all
    .map((card, i) => ({ card, score: (hashStr(`${card.core_key}|${seed}`) % 100000) / 100000 + i * 0.0001 }))
    .sort((a, b) => a.score - b.score)
    .map((x) => x.card);
}

function feedSessionStart(count) {
  feedState.sessionId = `feed-${NOW()}-${hashStr(String(Math.random()))}`;
  feedState.cursor = 0;
  feedState.phase = 'today';
  feedState.usedKeys = new Set();
  feedState.exhausted = false;
  feedState._count = count > 0 ? Math.min(50, Math.max(1, Math.round(count))) : FEED_PAGE_SIZE;
  return feedState;
}

/** 换一批：换个种子重排候选池（不改动业务数据）。 */
function feedReshuffle() {
  feedState._seed = (Number(feedState._seed) || 0) + 1;
  return feedState._seed;
}

function feedNext(count) {
  const state = feedState;
  const want = count > 0 ? Math.min(50, Math.max(1, Math.round(count))) : state._count || FEED_PAGE_SIZE;
  const pool = feedCandidates();
  const items = [];
  let exhausted = false;
  for (let i = 0; i < want; i += 1) {
    if (state.cursor >= pool.length) {
      exhausted = true;
      break;
    }
    const card = pool[state.cursor];
    state.cursor += 1;
    if (state.usedKeys.has(card.core_key)) {
      exhausted = state.cursor >= pool.length;
      continue;
    }
    state.usedKeys.add(card.core_key);
    items.push(clone(card));
    if (items.length >= want) break;
  }
  state.exhausted = state.cursor >= pool.length;
  return {
    session_id: state.sessionId,
    items,
    has_more: !state.exhausted && items.length > 0,
    exhausted,
    phase: state.phase,
    warnings: [],
  };
}

// ------------------------------------------------------------------ 方法处理器

const handlers = {
  // ---------- 基础 / 设置 ----------
  'app.info': async () => ({
    name: '每日书单 Daily Books',
    version: '3.0.0',
    data_home: DATA_HOME,
    db_path: `${DATA_HOME}/daily-books.db`,
    platform: 'macOS（浏览器演示）',
  }),

  'settings.get': async () => ({ settings: clone(settings) }),

  'settings.update': async (params) => {
    const updated = mergeSettings(params);
    return { settings: clone(updated) };
  },

  'taste.list': async () => ({ items: tasteRows() }),

  'taste.reset': async () => {
    feedback = [];
    return { ok: true };
  },

  // ---------- 口味反馈 ----------
  'feedback.list': async () => ({
    items: clone(feedback.slice().sort((a, b) => b.created_at - a.created_at)),
  }),

  'feedback.set': async (params) => {
    const title = String(params.title ?? '').trim();
    const verdict = String(params.verdict ?? '').trim();
    if (!title) return fail('缺少书名 title');
    if (!['like', 'dislike'].includes(verdict)) return fail('verdict 只能是 like 或 dislike');
    const titleKey = String(params.title_key || normKey(title));
    const poolBook = BOOK_BY_TITLE.get(title);
    const catalogBook = catalog.find((b) => b.title === title);
    const family = String(params.family || poolBook?.family || (catalogBook ? familyOf(catalogBook.category) : '') || '');
    const existing = feedback.find((f) => f.title_key === titleKey);
    if (existing) {
      existing.verdict = verdict;
      if (family) existing.family = family;
      existing.title = title;
      existing.created_at = NOW();
    } else {
      feedback.push({ title_key: titleKey, title, verdict, family, created_at: NOW() });
    }
    return { title_key: titleKey, verdict };
  },

  'feedback.remove': async (params) => {
    const key = String(params.title_key ?? '');
    if (!key) return fail('缺少 title_key');
    feedback = feedback.filter((f) => f.title_key !== key);
    return { ok: true };
  },

  'feedback.bias': async () => familyBias(),

  // ---------- 推荐流（瀑布流） ----------
  'feed.start': async (params) => {
    await sleep(90);
    const count = intParam(params.count, settings.book_count, 1, 50);
    feedSessionStart(count);
    const res = feedNext(count);
    return { session_id: res.session_id, items: res.items, has_more: res.has_more, phase: res.phase };
  },

  'feed.next': async (params) => {
    await sleep(140);
    const count = intParam(params.count, settings.book_count, 1, 50);
    if (feedState.exhausted) {
      return { session_id: feedState.sessionId, items: [], has_more: false, exhausted: true, phase: feedState.phase };
    }
    const res = feedNext(count);
    return { session_id: res.session_id, items: res.items, has_more: res.has_more, phase: res.phase };
  },

  'feed.reset': async () => {
    feedReshuffle();
    feedSessionStart(feedState._count || settings.book_count);
    return { ok: true, session_id: feedState.sessionId };
  },

  // ---------- 封面 ----------
  'covers.get': async (params) => {
    const raw = String(params.path ?? params.key ?? '').trim();
    const key = raw.replace(/^file:/i, '');
    const base64 = fileCoverBase64(key);
    if (!base64) return fail('封面不存在');
    return { mime: 'image/svg+xml', base64 };
  },

  'covers.set': async (params) => {
    const b64 = String(params.base64 ?? '').trim();
    if (!b64) return fail('缺少 base64 数据');
    const mime = String(params.mime || 'image/svg+xml');
    const key = `cover:${hashStr(`${params.book_id}|${Date.now()}`)}`;
    coverStore.set(key, b64);
    return { cover: `file:${key}` };
  },

  'covers.design': async (params) => {
    const svg = designCoverSvg({
      title: params.title,
      author: params.author,
      category: params.category || params.family,
    });
    return { svg, data_uri: svgDataUri(svg) };
  },

  // ---------- 口味画像 ----------
  'taste.profile': async () => {
    const rows = tasteRows();
    const dims = new Map();
    for (const r of rows) {
      const [dim, tag] = String(r.tag_key || '').split(':', 2);
      if (!dim || !tag) continue;
      if (!dims.has(dim)) dims.set(dim, []);
      dims.get(dim).push({ tag, mean: r.bias, bias: r.bias, observed: Math.max(1, Math.round(r.alpha * 3)), weight: Math.round(r.alpha * 100) / 100 });
    }
    const dimensions = [...dims.entries()].map(([dimension, tags]) => ({ dimension, tags }));
    const liked = feedback.filter((f) => f.verdict === 'like').length;
    const disliked = feedback.filter((f) => f.verdict === 'dislike').length;
    return {
      dimensions,
      summary: {
        feedback_total: feedback.length,
        liked,
        disliked,
        families: Object.keys(familyBias().family_bias).length,
        updated_at: NOW(),
      },
    };
  },

  // ---------- 推荐书单 ----------
  'books.today': async (params) => {
    await sleep(80);
    const st = ensureToday();
    const settingCount = intParam(settings.book_count, st.targetCount, 1, 50);
    let desired = settingCount;
    if (params.count !== undefined && params.count !== null && params.count !== '') {
      desired = intParam(params.count, desired, 1, 50);
    }
    const disliked = dislikedKeySet();
    let books = st.books.filter((b) => !disliked.has(normKey(b.title)));
    const keys = new Set(books.map((b) => normKey(b.title)));
    if (books.length > desired) books = books.slice(0, desired);
    if (books.length < desired) {
      const extra = [
        ...poolBatch(BOOK_POOL.length, batchSeed + 13),
        ...BOOK_POOL.filter((b) => !disliked.has(normKey(b.title))).map((b) => buildBook(b, llmWhys)),
      ];
      for (const cand of extra) {
        if (books.length >= desired) break;
        const k = normKey(cand.title);
        if (keys.has(k)) continue;
        keys.add(k);
        books.push(cand);
      }
    }
    st.books = books;
    st.targetCount = desired;
    return { day: st.day, count: books.length, books: clone(books) };
  },

  'books.refresh': async (params) => {
    await sleep(180);
    const st = ensureToday();
    const desired = params.count !== undefined && params.count !== null && params.count !== ''
      ? intParam(params.count, st.targetCount, 1, 50)
      : st.targetCount || intParam(settings.book_count, 5, 1, 50);
    const currentTitles = st.books.map((b) => b.title).sort().join('|');
    let seed = batchSeed + 1;
    let cand = poolBatch(desired, seed);
    let tries = 0;
    while (cand.length && cand.map((b) => b.title).sort().join('|') === currentTitles && tries < 8) {
      seed += 3;
      tries += 1;
      cand = poolBatch(desired, seed);
    }
    batchSeed = seed;
    st.books = cand;
    st.targetCount = desired;
    return { day: todayStr(), count: st.books.length, books: clone(st.books) };
  },

  'books.reshuffle': async (params) => {
    await sleep(180);
    const st = ensureToday();
    const desired = params.count !== undefined && params.count !== null && params.count !== ''
      ? intParam(params.count, st.targetCount, 1, 50)
      : st.targetCount || intParam(settings.book_count, 5, 1, 50);
    const currentTitles = st.books.map((b) => b.title).sort().join('|');
    let seed = batchSeed + 2;
    let cand = poolBatch(desired, seed);
    let tries = 0;
    while (cand.length && cand.map((b) => b.title).sort().join('|') === currentTitles && tries < 8) {
      seed += 3;
      tries += 1;
      cand = poolBatch(desired, seed);
    }
    batchSeed = seed;
    st.books = cand;
    st.targetCount = desired;
    return { day: todayStr(), count: st.books.length, books: clone(st.books) };
  },

  'books.refill': async (params) => {
    await sleep(140);
    const st = ensureToday();
    const disliked = dislikedKeySet();
    const before = st.books;
    const kept = before.filter((b) => !disliked.has(normKey(b.title)));
    let added = 0;
    if (!params.only_remove) {
      const target = st.targetCount || before.length || intParam(settings.book_count, 5, 1, 50);
      const keys = new Set(kept.map((b) => normKey(b.title)));
      const candidates = [
        ...poolBatch(BOOK_POOL.length, batchSeed + 17),
        ...BOOK_POOL.filter((b) => !disliked.has(normKey(b.title))).map((b) => buildBook(b, llmWhys)),
      ];
      for (const cand of candidates) {
        if (kept.length >= target) break;
        const k = normKey(cand.title);
        if (keys.has(k)) continue;
        keys.add(k);
        kept.push(cand);
        added += 1;
      }
    }
    st.books = kept;
    return { day: st.day, count: kept.length, books: clone(kept), refilled: added };
  },

  'books.history': async (params) => {
    const limit = intParam(params.limit, 10, 1, 100);
    const items = [];
    const now = new Date();
    for (let offset = 0; offset < 4; offset += 1) {
      const d = new Date(now.getTime() - offset * 86400_000);
      const day = todayStr(d);
      if (offset === 0) {
        const st = ensureToday();
        items.push({ day, count: st.books.length, books: clone(st.books) });
      } else {
        const books = poolBatch(5, offset * 5);
        items.push({ day, count: books.length, books });
      }
    }
    return { items: items.slice(0, limit) };
  },

  'books.fill_llm_why': async () => {
    const provider = llmProviders.find((p) => p.enabled);
    if (!provider) return { updated: 0 };
    const st = ensureToday();
    let updated = 0;
    for (const book of st.books) {
      const raw = BOOK_BY_TITLE.get(book.title);
      const tag = raw?.tags?.[0]?.tag || book.category || '文学';
      const why = `${raw?.why || book.why || '这本书与你的口味契合。'}（${provider.name} 补充：偏好「${tag}」与你的阅读记录高度一致。）`;
      if (raw) llmWhys.set(raw.key, why);
      book.why = why;
      book.why_source = 'llm';
      updated += 1;
    }
    return { updated };
  },

  // ---------- 书库目录 ----------
  'catalog.tags': async () => {
    const counts = new Map();
    for (const b of catalog) counts.set(b.category, (counts.get(b.category) || 0) + 1);
    const rest = [...counts.entries()]
      .filter(([tag]) => tag !== '成人向加料')
      .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0], 'zh'))
      .map(([tag, count]) => ({ tag, count }));
    const hiddenCount = counts.get('成人向加料') || 0;
    return { tags: [{ tag: '全部', count: catalog.length - hiddenCount }, ...rest] };
  },

  'catalog.formats': async () => {
    const counts = new Map();
    for (const b of catalog) counts.set(b.extension, (counts.get(b.extension) || 0) + 1);
    const rest = [...counts.entries()]
      .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
      .map(([ext, count]) => ({ ext, count }));
    return { formats: [{ ext: '', count: catalog.length }, ...rest] };
  },

  'catalog.search': async (params) => {
    const tag = String(params.tag ?? '').trim();
    const q = String(params.q ?? '').trim().toLowerCase();
    const format = String(params.format ?? '').trim().toLowerCase().replace(/^\./, '');
    const pageSize = intParam(params.page_size, intParam(settings.catalog_page_size, 24, 6, 120), 1, 200);
    const pageReq = intParam(params.page, 1, 1, 10000);
    let list = catalog.filter((b) => {
      if (tag && tag !== '全部' && tag !== 'all' && b.category !== tag && !(Array.isArray(b.tags) && b.tags.includes(tag))) return false;
      if (format && b.extension !== format) return false;
      if (q) {
        const hay = `${b.title} ${b.author} ${b.publisher} ${b.category}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
    const total = list.length;
    const pages = Math.max(1, Math.ceil(total / pageSize));
    const page = Math.min(pageReq, pages);
    const start = (page - 1) * pageSize;
    const books = list.slice(start, start + pageSize).map(decorateCatalogBook);
    return { total, page, page_size: pageSize, pages, books };
  },

  'catalog.stats': async () => {
    const by_category = {};
    for (const b of catalog) by_category[b.category] = (by_category[b.category] || 0) + 1;
    return { total: catalog.length, by_category, last_import_at: lastImportAt };
  },

  'catalog.import': async (params) => {
    let rawLib;
    if (Array.isArray(params.library)) rawLib = params.library;
    else if (params.snapshot && Array.isArray(params.snapshot.library)) rawLib = params.snapshot.library;
    else if (Array.isArray(params.snapshot)) rawLib = params.snapshot;
    if (!Array.isArray(rawLib)) return fail('缺少 library 数组（请提供书库快照 JSON）');
    const existingKeys = new Set(catalog.map((b) => `${normKey(b.title)}|${String(b.author || '').trim().toLowerCase()}`));
    let imported = 0;
    let skipped = 0;
    for (const rawItem of rawLib) {
      const item = normalizeImportBook(rawItem);
      if (!item) {
        skipped += 1;
        continue;
      }
      const key = `${normKey(item.title)}|${item.author.toLowerCase()}`;
      if (existingKeys.has(key)) {
        skipped += 1;
        continue;
      }
      existingKeys.add(key);
      catalogSeq += 1;
      catalog.push({
        id: catalogSeq,
        title: item.title,
        author: item.author,
        category: item.category,
        year: item.year,
        publisher: item.publisher,
        language: item.language,
        extension: item.extension,
        rating: item.rating,
        filesize: item.filesize,
        book_id: item.book_id || `imp-${catalogSeq}`,
        origin: 'library',
        tags: item.tags,
      });
      imported += 1;
    }
    if (imported > 0) lastImportAt = fmtDateTime(NOW());
    return { imported, skipped };
  },

  'catalog.refresh_douban': async () => {
    await sleep(320);
    lastImportAt = fmtDateTime(NOW());
    return { count: 12 };
  },

  // ---------- Z-Library ----------
  'zlib.status': async () => zlibStatusPayload(),

  'zlib.login': async (params) => {
    const email = String(params.email ?? '').trim();
    const password = String(params.password ?? '');
    if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email)) return fail('请输入正确的邮箱地址');
    if (!password) return fail('请输入密码');
    await sleep(300);
    zlib.configured = true;
    zlib.email = email;
    if (!zlib.address) zlib.address = ZLIB_ADDRESSES[zlib.addrIndex] || ZLIB_ADDRESSES[0];
    zlib.checked_at = NOW();
    return { email: zlib.email, address: zlib.address, quota: zlibQuota() };
  },

  'zlib.logout': async () => {
    zlib.configured = false;
    zlib.email = '';
    return { ok: true };
  },

  'zlib.quota': async () => {
    zlib.checked_at = NOW();
    return zlibQuota();
  },

  'zlib.address.refresh': async (params) => {
    const method = String(params.method || 'auto');
    await sleep(320);
    zlib.addrIndex = (zlib.addrIndex + 1) % ZLIB_ADDRESSES.length;
    zlib.address = ZLIB_ADDRESSES[zlib.addrIndex];
    if (method === 'eapi') zlib.address_source = 'eapi';
    else if (method === 'mail') zlib.address_source = 'mail';
    else zlib.address_source = 'mirror';
    settings.zlib_base = zlib.address;
    zlib.checked_at = NOW();
    return { address: zlib.address, source: zlib.address_source, candidates: ZLIB_ADDRESSES.slice() };
  },

  'zlib.search': async (params) => {
    const keyword = String(params.keyword ?? '').trim();
    if (!keyword) return fail('请输入搜索关键词');
    await sleep(260);
    const lower = keyword.toLowerCase();
    const matches = catalog.filter((b) => `${b.title} ${b.author} ${b.category}`.toLowerCase().includes(lower));
    let cards = matches.slice(0, 6).map((b) => ({
      id: b.book_id,
      title: b.title,
      author: b.author,
      year: b.year,
      language: b.language,
      extension: b.extension,
      filesize: b.filesize,
      rating: b.rating,
      url: `${zlib.address}/book/${b.book_id}`,
    }));
    if (!cards.length) {
      cards = [
        { id: 'mock-9001', title: keyword, author: '示例作者', year: '2024', language: '中文', extension: 'epub', filesize: '1.5 MB', rating: 8.2, url: `${zlib.address}/book/mock-9001` },
        { id: 'mock-9002', title: `${keyword}（精校版）`, author: '示例作者', year: '2023', language: '中文', extension: 'azw3', filesize: '1.8 MB', rating: 8.0, url: `${zlib.address}/book/mock-9002` },
      ];
    }
    return { cards, keyword };
  },

  // ---------- 下载 ----------
  'download.run': async (params) => {
    const rawTitles = Array.isArray(params.titles) ? params.titles : [];
    const titles = rawTitles.map((t) => String(t ?? '').trim()).filter(Boolean);
    if (!titles.length) return fail('请提供要下载的书名列表');
    if (titles.length > 10) return fail('一次最多下载 10 本');
    if (!zlib.configured) return fail('请先在设置中登录 Z-Library 账号');
    await sleep(360);
    const priority = (settings.format_priority || []).filter((f) => !(settings.format_disabled || []).includes(f));
    const ext = priority[0] || 'epub';
    const dir = String(settings.download_dir || '').trim().replace(/\/+$/, '') || '/Users/reader/Downloads';
    const sizeByExt = { epub: '1.4 MB', pdf: '12.4 MB', azw3: '1.6 MB', mobi: '1.1 MB', txt: '0.6 MB', fb2: '1.2 MB', docx: '0.9 MB', rtf: '0.8 MB' };
    const results = [];
    let okCount = 0;
    for (const title of titles) {
      if (/不存在|失败/.test(title)) {
        results.push({ ok: false, title, file: '', ext: '', rating: 0, size: '', error: '未找到可用下载源（示例）', seconds: 0.9 });
        continue;
      }
      const match = catalog.find((b) => b.title === title) || BOOK_POOL.find((b) => b.title === title);
      const rating = match ? Number(match.rating) || 8.0 : 8 + (hashNumber(title) % 10) / 10;
      const safe = title.replace(/[\\/:*?"<>|]/g, '_');
      const file = `${dir}/${safe}.${ext}`;
      const size = sizeByExt[ext] || '1.2 MB';
      const seconds = Math.round((1.2 + (hashNumber(title) % 10) / 5) * 10) / 10;
      results.push({ ok: true, title, file, ext, rating: Math.round(rating * 10) / 10, size, error: '', seconds });
      okCount += 1;
      downloadSeq += 1;
      downloadHistory.unshift({ id: downloadSeq, title, file, ext, rating: Math.round(rating * 10) / 10, size, downloaded_at: NOW(), ok: true });
    }
    zlib.used = Math.min(zlib.limit, zlib.used + okCount);
    zlib.checked_at = NOW();
    return { results, ok_count: okCount };
  },

  'download.history': async (params) => {
    const limit = intParam(params.limit, 20, 1, 100);
    return { items: clone(downloadHistory.slice(0, limit)) };
  },
};

Object.assign(handlers, {
  // ---------- 大模型 ----------
  'llm.providers': async () => ({ providers: llmProviders.map(publicProvider) }),

  'llm.provider.save': async (params) => {
    const name = String(params.name ?? '').trim();
    const kind = String(params.kind || 'openai').trim() || 'openai';
    const baseUrl = String(params.base_url ?? '').trim().replace(/\/+$/, '');
    const model = String(params.model ?? '').trim();
    if (!name) return fail('请填写服务商名称');
    if (!['openai', 'anthropic'].includes(kind)) return fail('kind 仅支持 openai 或 anthropic');
    if (!baseUrl) return fail('请填写接口地址 base_url');
    if (!/^https?:\/\//i.test(baseUrl)) return fail('接口地址需以 http:// 或 https:// 开头');
    if (!model) return fail('请填写模型名称 model');
    const keyInput = typeof params.api_key === 'string' ? params.api_key.trim() : '';
    const existing = params.id !== undefined && params.id !== null && params.id !== ''
      ? llmProviders.find((p) => matchId(p.id, params.id))
      : null;
    if (params.id !== undefined && params.id !== null && params.id !== '' && !existing) {
      return fail('服务商不存在');
    }
    if (existing) {
      existing.name = name;
      existing.kind = kind;
      existing.base_url = baseUrl;
      existing.model = model;
      if (params.enabled !== undefined) existing.enabled = !!params.enabled;
      if (keyInput) {
        existing.api_key = keyInput;
        existing.has_key = true;
        existing.key_mask = maskKey(keyInput);
      }
      syncLlmSettings();
      return { id: existing.id };
    }
    llmSeq += 1;
    const id = `llm-${llmSeq}`;
    llmProviders.push({
      id,
      name,
      kind,
      base_url: baseUrl,
      model,
      enabled: params.enabled === undefined ? true : !!params.enabled,
      has_key: !!keyInput,
      key_mask: keyInput ? maskKey(keyInput) : '',
      api_key: keyInput,
    });
    syncLlmSettings();
    return { id };
  },

  'llm.provider.delete': async (params) => {
    const idx = llmProviders.findIndex((p) => matchId(p.id, params.id));
    if (idx < 0) return fail('服务商不存在');
    llmProviders.splice(idx, 1);
    syncLlmSettings();
    return { ok: true };
  },

  'llm.provider.toggle': async (params) => {
    const provider = llmProviders.find((p) => matchId(p.id, params.id));
    if (!provider) return fail('服务商不存在');
    provider.enabled = !!params.enabled;
    if (provider.enabled) settings.llm_provider_id = provider.id;
    syncLlmSettings();
    return { id: provider.id, enabled: provider.enabled };
  },

  'llm.provider.test': async (params) => {
    const provider = llmProviders.find((p) => matchId(p.id, params.id));
    if (!provider) return fail('服务商不存在');
    if (!provider.has_key && !/localhost|127\.0\.0\.1/i.test(provider.base_url)) {
      return fail('该服务商还没有保存 API Key，请先编辑填写');
    }
    await sleep(420);
    return {
      model: provider.model,
      reply: `你好，我是「${provider.name}」的测试回复，接口连接正常。`,
      elapsed: 0.68,
    };
  },

  // ---------- 邮箱 / Magic Email ----------
  'mail.accounts': async () => ({ accounts: mailAccounts.map(publicMailAccount) }),

  'mail.account.save': async (params) => {
    const name = String(params.name ?? '').trim();
    const email = String(params.email ?? '').trim();
    const smtpHost = String(params.smtp_host ?? '').trim();
    const imapHost = String(params.imap_host ?? '').trim();
    const smtpPort = intParam(params.smtp_port, NaN, 1, 65535);
    const imapPort = intParam(params.imap_port, NaN, 1, 65535);
    if (!name) return fail('请填写账号名称');
    if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email)) return fail('请输入正确的邮箱地址');
    if (!smtpHost) return fail('请填写 SMTP 服务器地址');
    if (!Number.isFinite(smtpPort)) return fail('SMTP 端口应为 1–65535 的数字');
    if (!imapHost) return fail('请填写 IMAP 服务器地址');
    if (!Number.isFinite(imapPort)) return fail('IMAP 端口应为 1–65535 的数字');
    const password = typeof params.password === 'string' ? params.password : '';
    const existing = params.id !== undefined && params.id !== null && params.id !== ''
      ? mailAccounts.find((a) => matchId(a.id, params.id))
      : null;
    if (params.id !== undefined && params.id !== null && params.id !== '' && !existing) {
      return fail('邮箱账号不存在');
    }
    const useSsl = params.use_ssl === undefined ? (existing ? existing.use_ssl : true) : !!params.use_ssl;
    if (existing) {
      existing.name = name;
      existing.email = email;
      existing.smtp_host = smtpHost;
      existing.smtp_port = smtpPort;
      existing.imap_host = imapHost;
      existing.imap_port = imapPort;
      existing.use_ssl = useSsl;
      if (password) {
        existing.password = password;
        existing.has_password = true;
      }
      return { id: existing.id };
    }
    mailSeq += 1;
    const id = mailSeq;
    mailAccounts.push({
      id,
      name,
      email,
      smtp_host: smtpHost,
      smtp_port: smtpPort,
      imap_host: imapHost,
      imap_port: imapPort,
      has_password: !!password,
      use_ssl: useSsl,
      password,
    });
    return { id };
  },

  'mail.account.delete': async (params) => {
    const idx = mailAccounts.findIndex((a) => matchId(a.id, params.id));
    if (idx < 0) return fail('邮箱账号不存在');
    mailAccounts.splice(idx, 1);
    return { ok: true };
  },

  'mail.test': async (params) => {
    const account = mailAccounts.find((a) => matchId(a.id, params.id));
    if (!account) return fail('邮箱账号不存在', { smtp: false, imap: false, error: '邮箱账号不存在' });
    if (!account.has_password) return fail('请先填写邮箱授权码或密码', { smtp: false, imap: false, error: '请先填写邮箱授权码或密码' });
    await sleep(360);
    if (/invalid|失败/i.test(account.email)) {
      return { ok: false, smtp: false, imap: true, error: 'SMTP 认证失败（示例账号）' };
    }
    return { ok: true, smtp: true, imap: true, error: '' };
  },

  'mail.magic': async (params) => {
    const account = mailAccounts.find((a) => matchId(a.id, params.id));
    if (!account) return fail('邮箱账号不存在');
    if (!account.has_password) return fail('请先填写邮箱授权码或密码');
    await sleep(800);
    zlib.addrIndex = (zlib.addrIndex + 1) % ZLIB_ADDRESSES.length;
    zlib.address = ZLIB_ADDRESSES[zlib.addrIndex];
    zlib.address_source = 'mail';
    zlib.checked_at = NOW();
    settings.zlib_base = zlib.address;
    return {
      address: zlib.address,
      elapsed: 2.4,
      message: `已收到 Z-Library 回信，入口地址更新为 ${zlib.address}`,
    };
  },

  // ---------- 书源 ----------
  'sources.list': async () => ({
    items: sources.map(sourceRow).sort((a, b) => b.updated_at - a.updated_at),
  }),

  'sources.get': async (params) => {
    const src = sources.find((s) => matchId(s.id, params.id));
    if (!src) return fail('书源不存在');
    return { source: sourceDetail(src) };
  },

  'sources.validate': async (params) => {
    const parsed = parseRuleInput(params);
    if (parsed.error) return fail(parsed.error, { errors: [parsed.error] });
    const errors = validateSourceRule(parsed.rule);
    if (errors.length) return fail(`书源校验未通过：${errors.join('；')}`, { errors });
    return {
      ok: true,
      errors: [],
      source: { ...parsed.rule, name: String(parsed.rule.name).trim(), group: parsed.rule.group || parsed.rule.group_name || '默认' },
    };
  },

  'sources.save': async (params) => {
    const parsed = parseRuleInput(params);
    if (parsed.error) return fail(parsed.error, { errors: [parsed.error] });
    const rule = parsed.rule;
    const errors = validateSourceRule(rule);
    if (errors.length) return fail(`书源校验失败：${errors.join('；')}`, { errors });
    const existing = rule.id ? sources.find((s) => matchId(s.id, rule.id)) : null;
    const id = rule.id ? String(rule.id) : `src-${Date.now().toString(36)}-${sourceSeq++}`;
    const group = String(rule.group || rule.group_name || existing?.group_name || '默认');
    const enabled = rule.enabled !== undefined ? !!rule.enabled : existing ? existing.enabled : true;
    const name = String(rule.name).trim();
    const cleanRule = { ...clone(rule), id, name, group, enabled, base_url: String(rule.base_url).trim().replace(/\/+$/, '') };
    if (existing) {
      existing.name = name;
      existing.group_name = group;
      existing.enabled = enabled;
      existing.rule = cleanRule;
      existing.updated_at = NOW();
    } else {
      sources.push({ id, name, group_name: group, enabled, updated_at: NOW(), rule: cleanRule });
    }
    return { id };
  },

  'sources.delete': async (params) => {
    const idx = sources.findIndex((s) => matchId(s.id, params.id));
    if (idx < 0) return fail('书源不存在');
    sources.splice(idx, 1);
    return { ok: true };
  },

  'sources.toggle': async (params) => {
    const src = sources.find((s) => matchId(s.id, params.id));
    if (!src) return fail('书源不存在');
    src.enabled = !!params.enabled;
    src.updated_at = NOW();
    return { id: src.id, enabled: src.enabled };
  },

  'sources.import': async (params) => {
    let list = null;
    if (Array.isArray(params.sources)) {
      list = params.sources;
    } else if (params.rule_json !== undefined) {
      let parsed;
      if (typeof params.rule_json === 'string') {
        try {
          parsed = JSON.parse(params.rule_json);
        } catch (err) {
          return fail(`JSON 解析失败：${err.message}`);
        }
      } else {
        parsed = params.rule_json;
      }
      if (parsed && !Array.isArray(parsed) && Array.isArray(parsed.sources)) parsed = parsed.sources;
      list = Array.isArray(parsed) ? parsed : [parsed];
    }
    if (!Array.isArray(list)) return fail('请提供 rule_json 或 sources 数组');
    let imported = 0;
    let skipped = 0;
    const errors = [];
    for (const raw of list) {
      const rule = raw && typeof raw === 'object' ? raw : null;
      const errs = rule ? validateSourceRule(rule) : ['书源规则必须是 JSON 对象'];
      if (errs.length) {
        errors.push(`${rule?.name || '未命名书源'}：${errs.join('；')}`);
        continue;
      }
      if (rule.id && sources.some((s) => matchId(s.id, rule.id))) {
        skipped += 1;
        continue;
      }
      const id = rule.id ? String(rule.id) : `src-${Date.now().toString(36)}-${sourceSeq++}`;
      const name = String(rule.name).trim();
      const group = String(rule.group || rule.group_name || '默认');
      const cleanRule = { ...clone(rule), id, name, group, enabled: rule.enabled !== undefined ? !!rule.enabled : true, base_url: String(rule.base_url).trim().replace(/\/+$/, '') };
      sources.push({ id, name, group_name: group, enabled: cleanRule.enabled, updated_at: NOW(), rule: cleanRule });
      imported += 1;
    }
    return { imported, skipped, errors };
  },

  'sources.search': async (params) => {
    const src = sources.find((s) => matchId(s.id, params.source_id));
    if (!src) return fail('书源不存在');
    if (!src.enabled) return fail('书源已停用，请先启用后再搜索');
    const keyword = String(params.keyword ?? '').trim();
    if (!keyword) return fail('请输入搜索关键词');
    const page = intParam(params.page, 1, 1, 999);
    await sleep(240);
    if (page > 1) return { items: [] };
    const lower = keyword.toLowerCase();
    const base = sourceBaseOf(src.id, src.rule);
    const matched = (SOURCE_BOOKS[src.id] || []).filter((b) => `${b.title} ${b.author} ${b.kind}`.toLowerCase().includes(lower));
    if (matched.length) {
      return {
        items: matched.map((b) => ({
          title: b.title,
          author: b.author,
          cover: b.cover || '',
          intro: b.intro,
          kind: b.kind,
          last_chapter: b.last_chapter,
          book_url: b.book_url,
          source_id: src.id,
        })),
      };
    }
    const variants = [
      { title: keyword, kind: '综合' },
      { title: `${keyword}·续章`, kind: '综合' },
      { title: `${keyword}·前传`, kind: '综合' },
    ];
    const items = variants.map((v, i) => {
      const bookUrl = `${base}/book/search-${encodeURIComponent(keyword)}-${i + 1}`;
      const book = makeDynamicBook(src.id, bookUrl, { keyword, title: v.title, kind: v.kind });
      return {
        title: book.title,
        author: book.author,
        cover: '',
        intro: book.intro,
        kind: book.kind,
        last_chapter: book.last_chapter,
        book_url: book.book_url,
        source_id: src.id,
      };
    });
    return { items };
  },

  'sources.book_info': async (params) => {
    const src = sources.find((s) => matchId(s.id, params.source_id));
    if (!src) return fail('书源不存在');
    const bookUrl = String(params.book_url ?? '').trim();
    if (!bookUrl) return fail('缺少书籍地址 book_url');
    const book = getSourceBook(src.id, bookUrl);
    if (!book) return fail('未找到这本书');
    return {
      book: {
        title: book.title,
        author: book.author,
        cover: book.cover || '',
        intro: book.intro,
        kind: book.kind,
        last_chapter: book.last_chapter,
        book_url: book.book_url,
        source_id: src.id,
      },
    };
  },

  'sources.toc': async (params) => {
    const src = sources.find((s) => matchId(s.id, params.source_id));
    if (!src) return fail('书源不存在');
    const bookUrl = String(params.book_url ?? '').trim();
    if (!bookUrl) return fail('缺少书籍地址 book_url');
    const book = getSourceBook(src.id, bookUrl);
    if (!book) return fail('未找到这本书');
    const chapters = book.chapters.map((c, i) => ({
      index: i,
      title: c.title,
      url: chapterUrlFor(src.id, book, i),
      is_volume: false,
    }));
    return { chapters };
  },

  'sources.content': async (params) => {
    const src = sources.find((s) => matchId(s.id, params.source_id));
    if (!src) return fail('书源不存在');
    const res = resolveSourceContent(
      src.id,
      params.book_url ? String(params.book_url) : '',
      params.chapter_index,
      params.chapter_url ? String(params.chapter_url) : '',
      params.title ? String(params.title) : '',
    );
    return res;
  },

  'sources.clear_cache': async (params) => {
    const sourceId = params.source_id !== undefined && params.source_id !== null && params.source_id !== '' ? String(params.source_id) : '';
    const bookUrl = params.book_url ? String(params.book_url) : '';
    let removed = 0;
    for (const key of Array.from(chapterCache.keys())) {
      const [sid, burl] = key.split('|');
      if (sourceId && sid !== sourceId) continue;
      if (bookUrl && burl !== bookUrl) continue;
      chapterCache.delete(key);
      removed += 1;
    }
    return { removed };
  },

  // ---------- 阅读器文件 ----------
  'reader.read_file': async (params) => {
    const path = String(params.path ?? '').trim();
    if (!path) return fail('缺少文件路径 path');
    const ext = extOfPath(path);
    const fallbackTitle = baseName(path) || '未命名';
    const useTale = path === MOCK_FILENAME || path === MOCK_EPUB_PATH || fallbackTitle.includes('山海');
    if (ext === 'txt') {
      const text = useTale
        ? taleText()
        : `${fallbackTitle}\n\n第一章 初见\n\n这是演示模式为「${fallbackTitle}」生成的示例 TXT 文本。文件路径：${path}\n\n你可以在这里测试分页、字号、行距、主题与进度保存。\n\n第二章 再会\n\n真正的阅读内容来自你的本地文件；浏览器演示模式只提供这段占位文字。`;
      return { format: 'txt', title: useTale ? '山海小记' : fallbackTitle, text };
    }
    if (ext === 'epub') {
      try {
        const base64 = await buildMockEpubBase64();
        return { format: 'epub', title: useTale ? '山海小记' : fallbackTitle, base64 };
      } catch (err) {
        return fail(`生成示例 EPUB 失败：${err?.message || err}`);
      }
    }
    if (ext === 'pdf') {
      try {
        return { format: 'pdf', title: fallbackTitle, base64: buildMockPdfBase64() };
      } catch (err) {
        return fail(`生成示例 PDF 失败：${err?.message || err}`);
      }
    }
    return fail(`不支持的文件格式：${ext || '未知'}（仅支持 epub / pdf / txt）`);
  },
});

Object.assign(handlers, {
  // ---------- TTS ----------
  'tts.voices': async () => ({ voices: TTS_VOICES.slice() }),

  'tts.play': async (params) => {
    const rawItems = Array.isArray(params.items) ? params.items : [];
    const items = rawItems
      .filter((it) => it && String(it.text ?? '').trim())
      .map((it) => ({
        chapter_index: Number.isFinite(Number(it.chapter_index)) ? Number(it.chapter_index) : 0,
        title: String(it.title ?? ''),
        text: String(it.text),
      }));
    if (!items.length) return fail('没有可朗读的内容');
    ttsClearTimer();
    const src = params.source && params.source.source_id && params.source.book_url
      ? {
          source_id: String(params.source.source_id),
          book_url: String(params.source.book_url),
          total_chapters: Number(params.source.total_chapters) || 0,
        }
      : null;
    ttsState.items = items;
    ttsState.source = src;
    ttsState.index = 0;
    ttsState.total = items.length;
    ttsState.book_id = src ? src.book_url : (items[0].book_id ? String(items[0].book_id) : null);
    ttsState.chapter_index = items[0].chapter_index;
    ttsState.chapter_title = items[0].title;
    ttsState.voice = params.voice !== undefined ? String(params.voice) : String(settings.tts_voice || '');
    ttsState.rate = numParam(params.rate, Number(settings.tts_rate) || 180, 80, 400);
    ttsState.auto_next = params.auto_next !== undefined ? !!params.auto_next : true;
    ttsState.state = 'speaking';
    ttsSchedule();
    return { state: ttsPublic() };
  },

  'tts.pause': async () => {
    if (ttsState.state === 'speaking') {
      ttsState.state = 'paused';
      ttsClearTimer();
    }
    return { state: ttsPublic() };
  },

  'tts.resume': async () => {
    if (ttsState.state === 'paused') {
      ttsState.state = 'speaking';
      ttsSchedule();
    }
    return { state: ttsPublic() };
  },

  'tts.stop': async () => {
    ttsClearTimer();
    ttsState.state = 'idle';
    ttsState.items = [];
    ttsState.source = null;
    ttsState.index = 0;
    ttsState.total = 0;
    ttsState.book_id = null;
    ttsState.chapter_index = 0;
    ttsState.chapter_title = '';
    return { state: ttsPublic() };
  },

  'tts.status': async () => ({ state: ttsPublic() }),

  'tts.settings': async (params) => {
    const patch = {};
    if (params.enabled !== undefined) patch.tts_enabled = !!params.enabled;
    if (params.voice !== undefined) patch.tts_voice = String(params.voice);
    if (params.rate !== undefined) patch.tts_rate = Number(params.rate);
    if (params.auto_next !== undefined) patch.tts_auto_next = !!params.auto_next;
    mergeSettings(patch);
    if (params.voice !== undefined) ttsState.voice = String(params.voice);
    if (params.rate !== undefined) ttsState.rate = Number(settings.tts_rate);
    return { settings: clone(settings) };
  },

  // ---------- 本地备份 ----------
  'backup.local.create': async (params) => {
    await sleep(160);
    const manual = params.manual === true || params.manual === 1 || params.manual === 'true';
    const file = createLocalBackup(manual);
    return { file: { ...file } };
  },

  'backup.local.list': async () => ({
    files: clone(localBackups.slice().sort((a, b) => b.created_at - a.created_at)),
  }),

  'backup.local.restore': async (params) => {
    const path = String(params.path ?? '').trim();
    if (!path) return fail('请提供备份文件路径 path');
    const file = localBackups.find((f) => f.path === path);
    if (!file) return fail(`备份文件不存在：${path}`);
    await sleep(280);
    return { restored: backupRestoreSummary() };
  },

  'backup.local.prune': async (params) => {
    const keepDays = intParam(params.keep_days, intParam(settings.backup_keep_days, 7, 1, 90), 1, 90);
    const cutoff = NOW() - keepDays * 86400;
    let removed = 0;
    for (let i = localBackups.length - 1; i >= 0; i -= 1) {
      if (localBackups[i].kind === 'auto' && localBackups[i].created_at < cutoff) {
        localBackups.splice(i, 1);
        removed += 1;
      }
    }
    return { removed, keep_days: keepDays };
  },

  // ---------- WebDAV ----------
  'backup.webdav.get': async () => ({ config: webdavPublicConfig() }),

  'backup.webdav.set': async (params) => {
    if (params.url !== undefined) webdav.url = String(params.url ?? '').trim().replace(/\/+$/, '');
    if (params.username !== undefined) webdav.username = String(params.username ?? '').trim();
    if (params.dir !== undefined) {
      let dir = String(params.dir ?? '').trim() || '/daily-books/';
      if (!dir.startsWith('/')) dir = `/${dir}`;
      if (!dir.endsWith('/')) dir = `${dir}/`;
      webdav.dir = dir;
    }
    if (typeof params.password === 'string' && params.password !== '') {
      webdav.password = params.password;
      webdav.has_password = true;
    }
    if (params.auto_sync !== undefined) webdav.auto_sync = !!params.auto_sync;
    if (params.sync_mode !== undefined) {
      if (!['upload', 'sync'].includes(params.sync_mode)) return fail('sync_mode 仅支持 upload 或 sync');
      webdav.sync_mode = params.sync_mode;
    }
    settings.webdav_url = webdav.url;
    settings.webdav_username = webdav.username;
    settings.webdav_dir = webdav.dir;
    settings.webdav_auto_sync = webdav.auto_sync;
    settings.webdav_sync_mode = webdav.sync_mode;
    return { config: webdavPublicConfig() };
  },

  'backup.webdav.test': async () => {
    if (!webdav.url) return fail('请先填写 WebDAV 地址');
    if (!/^https?:\/\//i.test(webdav.url)) return fail('WebDAV 地址需以 http:// 或 https:// 开头');
    if (!webdav.username) return fail('请填写 WebDAV 用户名');
    if (!webdav.has_password) return fail('请填写 WebDAV 密码');
    await sleep(380);
    return { message: `连接成功：${webdav.url} 可访问（PROPFIND 207）` };
  },

  'backup.webdav.upload': async (params) => {
    if (!webdav.url) return fail('请先配置 WebDAV 地址');
    if (!webdav.has_password) return fail('请先填写 WebDAV 密码');
    await sleep(360);
    const file = createLocalBackup(params.manual === false ? false : true);
    const name = file.path.split('/').pop();
    const remotePath = joinRemotePath(webdav.dir, name);
    webdavFiles = webdavFiles.filter((f) => f.name !== name);
    webdavFiles.unshift({ name, path: remotePath, size: file.size, modified: file.created_at });
    return { remote_path: remotePath, file: { ...file } };
  },

  'backup.webdav.download': async (params) => {
    if (!webdav.url) return fail('请先配置 WebDAV 地址');
    await sleep(360);
    let target = null;
    const remoteName = params.remote_name !== undefined && params.remote_name !== null ? String(params.remote_name).trim() : '';
    if (remoteName) {
      target = webdavFiles.find((f) => f.name === remoteName) || null;
      if (!target) return fail(`远端备份不存在：${remoteName}`);
    } else {
      if (!webdavFiles.length) return fail('远端没有可下载的备份');
      target = webdavFiles.slice().sort((a, b) => b.modified - a.modified)[0];
    }
    return { file: publicWebdavFile(target), restored: backupRestoreSummary() };
  },

  'backup.webdav.list': async () => {
    if (!webdav.url) return fail('请先配置 WebDAV 地址');
    await sleep(140);
    return {
      files: webdavFiles.slice().sort((a, b) => b.modified - a.modified).map(publicWebdavFile),
    };
  },

  // ---------- 书架 / 阅读进度 ----------
  'bookshelf.list': async (params) => {
    let items = bookshelf.slice();
    const group = params.group;
    if (group && group !== '全部' && group !== 'all') items = items.filter((b) => b.group_name === group);
    const status = params.status;
    if (status && status !== '全部' && status !== 'all') items = items.filter((b) => b.status === status);
    const starred = params.starred;
    if (starred !== undefined && starred !== null && starred !== '' && starred !== false && starred !== 'false' && starred !== 0 && starred !== '0') {
      items = items.filter((b) => !!b.starred);
    }
    const q = String(params.q ?? '').trim().toLowerCase();
    if (q) items = items.filter((b) => `${b.title} ${b.author}`.toLowerCase().includes(q));
    const sort = String(params.sort || 'updated_at');
    const defaultOrder = sort === 'title' ? 'asc' : 'desc';
    const order = params.order === 'asc' || params.order === 'desc' ? params.order : defaultOrder;
    const dir = order === 'asc' ? 1 : -1;
    const valueOf = (b) => {
      switch (sort) {
        case 'title': return b.title;
        case 'rating': return Number(b.rating) || 0;
        case 'progress': return Number(b.progress) || 0;
        case 'added_at': return Number(b.added_at) || 0;
        case 'last_read': return Number(getProgress(b.id).updated_at) || Number(b.updated_at) || 0;
        case 'updated_at':
        default: return Number(b.updated_at) || 0;
      }
    };
    items.sort((a, b) => {
      if (sort === 'title') return dir * String(a.title).localeCompare(String(b.title), 'zh') || a.id - b.id;
      return dir * (valueOf(a) - valueOf(b)) || b.id - a.id;
    });
    return { items: clone(items), total: items.length };
  },

  'bookshelf.groups': async () => {
    const counts = new Map();
    for (const b of bookshelf) counts.set(b.group_name || '默认', (counts.get(b.group_name || '默认') || 0) + 1);
    const order = ['默认', '想读', '在读', '读完'];
    const names = [...counts.keys()].sort((a, b) => {
      const ia = order.indexOf(a);
      const ib = order.indexOf(b);
      if (ia >= 0 && ib >= 0) return ia - ib;
      if (ia >= 0) return -1;
      if (ib >= 0) return 1;
      return a.localeCompare(b, 'zh');
    });
    return { items: names.map((name) => ({ name, count: counts.get(name) })) };
  },

  'bookshelf.stats': async () => {
    const count = (st) => bookshelf.filter((b) => b.status === st).length;
    return {
      total: bookshelf.length,
      want: count('want'),
      reading: count('reading'),
      finished: count('finished'),
      dropped: count('dropped'),
      total_seconds: readingStats.total_seconds,
      today_seconds: readingStats.today_seconds,
    };
  },

  'bookshelf.add': async (params) => {
    const res = shelfUpsert(params);
    if (res.error) return fail(res.error);
    return { item: clone(res.item), existed: !!res.existed };
  },

  'bookshelf.get': async (params) => {
    const item = shelfFind(params.id);
    if (!item) return fail('书架条目不存在');
    return { item: clone(item), progress: clone(getProgress(item.id)) };
  },

  'bookshelf.update': async (params) => {
    const item = shelfFind(params.id);
    if (!item) return fail('书架条目不存在');
    applyShelfPatch(item, params);
    return { item: clone(item) };
  },

  'bookshelf.remove': async (params) => {
    const idx = bookshelf.findIndex((b) => matchId(b.id, params.id));
    if (idx < 0) return fail('书架条目不存在');
    const [removed] = bookshelf.splice(idx, 1);
    const pkey = Object.keys(progressMap).find((k) => matchId(k, removed.id));
    if (pkey) delete progressMap[pkey];
    return { ok: true };
  },

  'bookshelf.batch': async (params) => {
    const ids = Array.isArray(params.ids) ? params.ids : [];
    const action = String(params.action || '');
    if (!['update', 'delete'].includes(action)) return fail('action 仅支持 update 或 delete');
    let affected = 0;
    if (action === 'update') {
      const patch = params.patch && typeof params.patch === 'object' ? params.patch : {};
      for (const id of ids) {
        const item = shelfFind(id);
        if (!item) continue;
        applyShelfPatch(item, patch);
        affected += 1;
      }
    } else {
      for (const id of ids) {
        const idx = bookshelf.findIndex((b) => matchId(b.id, id));
        if (idx < 0) continue;
        const [removed] = bookshelf.splice(idx, 1);
        const pkey = Object.keys(progressMap).find((k) => matchId(k, removed.id));
        if (pkey) delete progressMap[pkey];
        affected += 1;
      }
    }
    return { affected };
  },

  'bookshelf.progress': async (params) => {
    const item = shelfFind(params.book_id);
    if (!item) return fail('书架条目不存在');
    const cur = { ...getProgress(item.id) };
    cur.book_id = item.id;
    if (params.chapter_index !== undefined && params.chapter_index !== null && Number.isFinite(Number(params.chapter_index))) {
      cur.chapter_index = Math.max(0, Number(params.chapter_index));
    }
    if (params.chapter_title !== undefined && params.chapter_title !== null) cur.chapter_title = String(params.chapter_title);
    if (params.page_index !== undefined && params.page_index !== null && Number.isFinite(Number(params.page_index))) {
      cur.page_index = Math.max(0, Number(params.page_index));
    }
    if (params.total_pages !== undefined && params.total_pages !== null && Number.isFinite(Number(params.total_pages))) {
      cur.total_pages = Math.max(0, Number(params.total_pages));
    }
    if (params.percent !== undefined && params.percent !== null && Number.isFinite(Number(params.percent))) {
      cur.percent = Math.max(0, Math.min(1, Number(params.percent)));
    } else if (cur.total_pages > 0) {
      cur.percent = Math.max(0, Math.min(1, cur.page_index / cur.total_pages));
    }
    if (params.locator !== undefined && params.locator !== null) cur.locator = String(params.locator);
    cur.updated_at = NOW();
    progressMap[item.id] = cur;
    item.current_chapter = cur.chapter_index;
    item.progress = cur.percent;
    item.updated_at = NOW();
    if (cur.percent >= 0.999 || (cur.total_pages > 0 && cur.page_index >= cur.total_pages - 1 && cur.percent >= 0.99)) {
      item.status = 'finished';
      if (!item.finished_at) item.finished_at = NOW();
    } else if (item.status === 'want' && (cur.percent > 0 || cur.chapter_index > 0 || cur.page_index > 0)) {
      item.status = 'reading';
    }
    return { progress: clone(cur) };
  },

  'bookshelf.progress.get': async (params) => {
    const item = shelfFind(params.book_id);
    const bookId = item ? item.id : params.book_id;
    return { progress: clone(getProgress(bookId)) };
  },

  'bookshelf.session.start': async (params) => {
    const item = shelfFind(params.book_id);
    if (!item) return fail('书架条目不存在');
    sessionSeq += 1;
    const sessionId = `sess-${sessionSeq}`;
    sessions.set(sessionId, {
      book_id: item.id,
      chapter_index: params.chapter_index !== undefined ? Number(params.chapter_index) || 0 : item.current_chapter || 0,
      started_at: Date.now(),
    });
    return { session_id: sessionId };
  },

  'bookshelf.session.end': async (params) => {
    const sessionId = String(params.session_id ?? '');
    const s = sessions.get(sessionId);
    if (!s) return { seconds: 0 };
    sessions.delete(sessionId);
    let seconds = params.seconds !== undefined && Number.isFinite(Number(params.seconds))
      ? Number(params.seconds)
      : (Date.now() - s.started_at) / 1000;
    seconds = Math.max(0, Math.round(seconds));
    if (seconds > 0) {
      readingStats.total_seconds += seconds;
      readingStats.today_seconds += seconds;
    }
    if (params.chapter_index !== undefined && Number.isFinite(Number(params.chapter_index))) {
      const item = shelfFind(s.book_id);
      if (item) {
        item.current_chapter = Math.max(0, Number(params.chapter_index));
        item.updated_at = NOW();
      }
    }
    return { seconds };
  },

  'bookshelf.import_local': async (params) => {
    const path = String(params.path ?? '').trim();
    if (!path) return fail('请提供本地文件路径 path');
    const ext = extOfPath(path);
    if (!['epub', 'pdf', 'txt'].includes(ext)) return fail(`仅支持 epub / pdf / txt 文件，收到：${ext || '未知格式'}`);
    const existing = bookshelf.find((b) => b.file_path === path);
    if (existing) return { item: clone(existing), existed: true };
    const res = shelfUpsert({
      key: `local:${path}`,
      title: params.title || baseName(path) || '未命名',
      author: params.author || '未知作者',
      format: ext,
      file_path: path,
      category: '本地导入',
      family: 'other',
      status: 'want',
      group_name: settings.bookshelf_default_group || '默认',
    });
    if (res.error) return fail(res.error);
    return { item: clone(res.item), existed: false };
  },

  // ---------- 导入导出 ----------
  'export.bundle': async () => {
    const bundle = buildExportBundle();
    return { bundle, filename: `daily-books-bundle-${dateStrCompact()}.json` };
  },

  'import.bundle': async (params) => {
    let bundle = params.bundle;
    if (typeof bundle === 'string') {
      try {
        bundle = JSON.parse(bundle);
      } catch (err) {
        return fail(`数据包 JSON 解析失败：${err.message}`);
      }
    }
    if (!bundle || typeof bundle !== 'object' || Array.isArray(bundle)) return fail('数据包格式不正确');
    const hasAny = ['catalog', 'bookshelf', 'sources', 'feedback', 'settings'].some((k) => bundle[k] !== undefined);
    if (!hasAny) return fail('数据包格式不正确（缺少 catalog / bookshelf / sources / settings 等字段）');
    const counts = { catalog: 0, bookshelf: 0, sources: 0, feedback: 0, settings: false, tag_taste: 0 };
    if (bundle.settings && typeof bundle.settings === 'object') {
      mergeSettings(bundle.settings);
      counts.settings = true;
    }
    const catInput = Array.isArray(bundle.catalog) ? bundle.catalog : (Array.isArray(bundle.catalog?.books) ? bundle.catalog.books : []);
    if (catInput.length) {
      const existingKeys = new Set(catalog.map((b) => `${normKey(b.title)}|${String(b.author || '').trim().toLowerCase()}`));
      for (const raw of catInput) {
        const item = normalizeImportBook(raw);
        if (!item) continue;
        const key = `${normKey(item.title)}|${item.author.toLowerCase()}`;
        if (existingKeys.has(key)) continue;
        existingKeys.add(key);
        catalogSeq += 1;
        catalog.push({
          id: catalogSeq,
          title: item.title,
          author: item.author,
          category: item.category,
          year: item.year,
          publisher: item.publisher,
          language: item.language,
          extension: item.extension,
          rating: item.rating,
          filesize: item.filesize,
          book_id: item.book_id || `imp-${catalogSeq}`,
          origin: 'library',
          tags: item.tags,
        });
        counts.catalog += 1;
      }
    }
    if (Array.isArray(bundle.bookshelf)) {
      for (const raw of bundle.bookshelf) {
        if (!raw || typeof raw !== 'object') continue;
        const title = String(raw.title ?? '').trim();
        if (!title) continue;
        const key = String(raw.book_key || raw.key || `title:${normKey(title)}`);
        if (bookshelf.some((b) => b.book_key === key)) continue;
        const res = shelfUpsert({ ...raw, title, key, tags: raw.tags });
        if (res.item) counts.bookshelf += 1;
      }
    }
    if (Array.isArray(bundle.sources)) {
      for (const raw of bundle.sources) {
        if (!raw || typeof raw !== 'object') continue;
        let rule = null;
        try {
          if (typeof raw.rule_json === 'string') rule = JSON.parse(raw.rule_json);
          else if (raw.rule && typeof raw.rule === 'object') rule = raw.rule;
          else rule = raw;
        } catch {
          rule = null;
        }
        if (!rule || validateSourceRule(rule).length) continue;
        const id = rule.id && !sources.some((s) => matchId(s.id, rule.id)) ? String(rule.id) : `src-${Date.now().toString(36)}-${sourceSeq++}`;
        const name = String(rule.name).trim();
        const group = String(rule.group || rule.group_name || raw.group_name || '默认');
        const enabled = raw.enabled !== undefined ? !!raw.enabled : rule.enabled !== undefined ? !!rule.enabled : true;
        const cleanRule = { ...clone(rule), id, name, group, enabled, base_url: String(rule.base_url).trim().replace(/\/+$/, '') };
        sources.push({ id, name, group_name: group, enabled, updated_at: NOW(), rule: cleanRule });
        counts.sources += 1;
      }
    }
    if (Array.isArray(bundle.feedback)) {
      for (const raw of bundle.feedback) {
        if (!raw || typeof raw !== 'object') continue;
        const title = String(raw.title ?? '').trim();
        if (!title) continue;
        const verdict = raw.verdict === 'dislike' ? 'dislike' : 'like';
        const titleKey = String(raw.title_key || normKey(title));
        const existing = feedback.find((f) => f.title_key === titleKey);
        if (existing) {
          existing.verdict = verdict;
          existing.title = title;
          if (raw.family) existing.family = raw.family;
          existing.created_at = Number(raw.created_at) || NOW();
        } else {
          feedback.push({ title_key: titleKey, title, verdict, family: raw.family || '', created_at: Number(raw.created_at) || NOW() });
        }
        counts.feedback += 1;
      }
    }
    if (Array.isArray(bundle.tag_taste)) counts.tag_taste = bundle.tag_taste.length;
    return { counts };
  },
});

// 把快照/导入条目（library、downloads、catalog 等）归一成 CatalogBook。
function normalizeImportBook(item) {
  if (!item || typeof item !== 'object') return null;
  const title = String(item.title ?? item.name ?? '').trim();
  if (!title) return null;
  const authorRaw = item.author ?? item.authors ?? '';
  const author = Array.isArray(authorRaw) ? authorRaw.filter(Boolean).join(' / ') : String(authorRaw || '').trim();
  const tags = Array.isArray(item.tags) ? item.tags.map((t) => String(t)) : [];
  const category = String(item.category || item.kind || tags[0] || '未分类').trim() || '未分类';
  let ext = String(item.extension ?? item.ext ?? item.format ?? '').trim().toLowerCase().replace(/^\./, '');
  if (!ext) ext = extOfPath(item.file_path || item.path || item.file || '') || 'epub';
  const ratingNum = Number(item.rating ?? item.score ?? 0);
  return {
    title,
    author,
    category,
    year: String(item.year ?? item.pubdate ?? item.pub_year ?? '').trim(),
    publisher: String(item.publisher ?? item.press ?? '').trim(),
    language: String(item.language ?? item.lang ?? '中文').trim() || '中文',
    extension: ext,
    rating: Number.isFinite(ratingNum) ? ratingNum : 0,
    filesize: String(item.filesize ?? item.file_size ?? item.size ?? '').trim(),
    book_id: String(item.book_id ?? item.id ?? '').trim(),
    origin: 'library',
    tags: tags.length ? tags : [category],
  };
}

// ------------------------------------------------------------------ 统一入口

export async function call(method, params = {}) {
  const fn = handlers[method];
  if (typeof fn !== 'function') return { ok: false, error: `未知方法: ${method}` };
  try {
    const res = await fn(params && typeof params === 'object' ? params : {});
    if (res && typeof res === 'object') {
      if (typeof res.ok === 'boolean') return res;
      return { ok: true, ...res };
    }
    return { ok: true, ...(res === undefined ? {} : { data: res }) };
  } catch (err) {
    console.error('[mock] handler error:', method, err);
    return { ok: false, error: `演示数据出错：${err?.message || err}` };
  }
}

export default { call };
