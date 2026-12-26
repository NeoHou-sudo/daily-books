/// TXT 分章：按「第…章 / 第…卷 / 第…节 / 序章 / 楔子」等标题行把全文切成章。
///
/// 规则与开源阅读的默认正则思路一致：标题必须单独成行（行首允许少量空白），
/// 标题后不接正文。切不出任何标题时返回**整本一章**，保证目录永远可用。
library;

/// 一章的标题与它在全文中的字符区间 `[start, end)`。
class TxtChapter {
  const TxtChapter({
    required this.index,
    required this.title,
    required this.start,
    required this.end,
    required this.volume,
  });

  /// 章节序号（从 0 开始）。
  final int index;

  /// 章节标题（整本一章时为书名）。
  final String title;

  /// 标题起始偏移（不含前导空白）。
  final int start;

  /// 正文起始偏移（标题行之后）。
  final int end;

  /// 是否「卷」级标题（用于目录分组，不影响跳转）。
  final bool volume;
}

/// 标题行匹配：`第X章/节/卷/回/部/篇/集/条`、`序章`、`楔子`、`终章`、`番外` 等。
///
/// 捕获组 1 = 级别词（`章` / `卷` / …，非「第X」标题时为空）；
/// 捕获组 2 = 标题行中「级别词之后」的剩余文字。
final RegExp _titlePattern = RegExp(
  r'^[ \t　]*(?:'
  r'(?:第[0-9一二三四五六七八九十百千万零两〇]+([章节回卷部篇集条]))'
  r'|(序[章幕]?|楔子|引子|开篇|终章|番外|后记|尾声|附录|结语))'
  r'[ \t：:·、,.—\-]*(.*)$',
  multiLine: true,
);

/// 更宽的兜底匹配（仅在严格规则一条都没匹配到时使用）：
/// `第X` 开头，其后要么紧跟级别词（`第一章`），要么是一小段（≤ 12 字）且不含
/// 标点符号的标题文字（`第七回 夜奔`）。
final RegExp _loosePattern = RegExp(
  r'^[ \t　]*第[0-9一二三四五六七八九十百千万零两〇]+(?:'
  r'[章节回卷部篇集条]'
  r'|[ \t：:·、]*[^\n\r，。！？；、：]{1,12})'
  r'[ \t　]*$',
  multiLine: true,
);

/// 按标题行把 [text] 切成章列表。
///
/// - [bookTitle] 非空且切不出标题时，整本作为一章并以此作标题；
/// - 返回的偏移区间覆盖全文（含标题行），不丢字符。
List<TxtChapter> splitTxtChapters(String text, {String bookTitle = ''}) {
  if (text.isEmpty) return const <TxtChapter>[];

  final List<RegExpMatch> matches = <RegExpMatch>[];
  final Iterable<RegExpMatch> strict = _titlePattern.allMatches(text);
  strict.forEach(matches.add);
  if (matches.isEmpty) {
    _loosePattern.allMatches(text).forEach(matches.add);
  }

  // 过滤「连续多行都是标题」的异常文本：相邻标题之间至少要隔 30 个字，
  // 否则视为同一处标题块（正则已限定标题独立成行，正常书不会触发）。
  final List<RegExpMatch> kept = <RegExpMatch>[];
  for (final RegExpMatch match in matches) {
    if (kept.isNotEmpty) {
      final int gap = match.start - kept.last.start;
      if (gap < 30) continue;
    }
    kept.add(match);
  }

  if (kept.isEmpty) {
    return <TxtChapter>[
      TxtChapter(
        index: 0,
        title: bookTitle.trim().isEmpty ? '正文' : bookTitle.trim(),
        start: 0,
        end: 0,
        volume: false,
      ),
    ];
  }

  final List<TxtChapter> chapters = <TxtChapter>[];
  for (int i = 0; i < kept.length; i++) {
    final RegExpMatch match = kept[i];
    final int titleEnd = match.end;
    int contentStart = titleEnd;
    // 跳过标题行之后的空行与换行，让正文不从空行开始。
    while (contentStart < text.length) {
      final String ch = text[contentStart];
      if (ch == '\n' || ch == '\r' || ch == ' ' || ch == '\t' || ch == '　') {
        contentStart++;
      } else {
        break;
      }
    }
    final String level = _safeGroup(match, 1) ?? _safeGroup(match, 2) ?? '章';
    // 标题取整行匹配（含「第X章」前缀），更贴近目录展示习惯。
    final String title = match.group(0)!.trim();
    chapters.add(TxtChapter(
      index: i,
      title: title,
      start: match.start,
      end: contentStart,
      volume: level == '卷',
    ));
  }
  return chapters;
}

/// 安全取捕获组：该组未参与本次匹配时返回 `null`（而不是抛 RangeError）。
String? _safeGroup(RegExpMatch match, int index) {
  try {
    return match.group(index);
  } catch (_) {
    return null;
  }
}

/// 找到包含字符 [offset] 的章（越界自动收敛到首 / 末章）。
int chapterIndexOf(List<TxtChapter> chapters, int offset) {
  if (chapters.isEmpty) return 0;
  int low = 0;
  int high = chapters.length - 1;
  while (low < high) {
    final int mid = (low + high + 1) >> 1;
    if (chapters[mid].start <= offset) {
      low = mid;
    } else {
      high = mid - 1;
    }
  }
  return low;
}