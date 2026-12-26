import 'package:daily_books/reader/reader_theme.dart';
import 'package:flutter_test/flutter_test.dart';

SourceSwitchCandidate _c(
  String sourceId,
  String title, {
  String sourceName = '',
  String author = '',
  String bookUrl = '',
  String lastChapter = '',
}) =>
    SourceSwitchCandidate(
      sourceId: sourceId,
      sourceName: sourceName.isEmpty ? sourceId : sourceName,
      title: title,
      author: author,
      bookUrl: bookUrl,
      lastChapter: lastChapter,
    );

void main() {
  group('换源候选合并', () {
    test('多个书源的候选按输入顺序合并', () {
      final List<SourceSwitchCandidate> merged = mergeSourceCandidates(<List<SourceSwitchCandidate>>[
        <SourceSwitchCandidate>[_c('src-a', '剑来', bookUrl: 'https://a/1')],
        <SourceSwitchCandidate>[_c('src-b', '剑来（全）', bookUrl: 'https://b/1')],
      ]);
      expect(merged.length, 2);
      expect(merged.first.sourceId, 'src-a');
      expect(merged.last.sourceId, 'src-b');
    });

    test('同一书源下同名只留第一条', () {
      final List<SourceSwitchCandidate> merged = mergeSourceCandidates(<List<SourceSwitchCandidate>>[
        <SourceSwitchCandidate>[
          _c('src-a', '剑来', bookUrl: 'https://a/1'),
          _c('src-a', '剑来', bookUrl: 'https://a/2'),
          _c('src-a', '雪中悍刀行', bookUrl: 'https://a/3'),
        ],
      ]);
      expect(merged.map((SourceSwitchCandidate c) => c.title).toList(),
          <String>['剑来', '雪中悍刀行']);
      expect(merged.singleWhere((SourceSwitchCandidate c) => c.title == '剑来').bookUrl,
          'https://a/1');
    });

    test('不同书源的同名书都保留（换源正是要比这个）', () {
      final List<SourceSwitchCandidate> merged = mergeSourceCandidates(<List<SourceSwitchCandidate>>[
        <SourceSwitchCandidate>[_c('src-a', '剑来')],
        <SourceSwitchCandidate>[_c('src-b', '剑来')],
      ]);
      expect(merged.length, 2);
    });

    test('丢弃书名为空的候选（换源后目录没法打开）', () {
      final List<SourceSwitchCandidate> merged = mergeSourceCandidates(<List<SourceSwitchCandidate>>[
        <SourceSwitchCandidate>[
          _c('src-a', '   '),
          _c('src-a', '三体', bookUrl: 'https://a/2'),
        ],
      ]);
      expect(merged.length, 1);
      expect(merged.single.title, '三体');
    });

    test('丢弃书源 id 为空的候选', () {
      final List<SourceSwitchCandidate> merged = mergeSourceCandidates(<List<SourceSwitchCandidate>>[
        <SourceSwitchCandidate>[
          _c('', '没有书源的书'),
          _c('src-a', '正常书', bookUrl: 'https://a/9'),
        ],
      ]);
      expect(merged.length, 1);
      expect(merged.single.sourceId, 'src-a');
    });

    test('合并时把书名与书源 id 两边空白都裁掉', () {
      final List<SourceSwitchCandidate> merged = mergeSourceCandidates(<List<SourceSwitchCandidate>>[
        <SourceSwitchCandidate>[_c('  src-a  ', '  凡人修仙传  ', bookUrl: ' https://a/1 ')],
      ]);
      expect(merged.single.sourceId, 'src-a');
      expect(merged.single.title, '凡人修仙传');
      expect(merged.single.bookUrl, 'https://a/1');
    });

    test('结果数量有上限', () {
      final List<SourceSwitchCandidate> many = <SourceSwitchCandidate>[
        for (int i = 0; i < 60; i++) _c('src-a', '第 ${i + 1} 本', bookUrl: 'https://a/$i'),
      ];
      final List<SourceSwitchCandidate> merged =
          mergeSourceCandidates(<List<SourceSwitchCandidate>>[many]);
      expect(merged.length, 50);
      expect(
        mergeSourceCandidates(<List<SourceSwitchCandidate>>[many], limit: 7).length,
        7,
      );
    });

    test('空输入与零上限返回空', () {
      expect(mergeSourceCandidates(const <List<SourceSwitchCandidate>>[]), isEmpty);
      expect(
        mergeSourceCandidates(<List<SourceSwitchCandidate>>[
          <SourceSwitchCandidate>[_c('src-a', '书')]
        ], limit: 0),
        isEmpty,
      );
    });

    test('去重键不区分书名两端空白：同名不同空格只留一条', () {
      final List<SourceSwitchCandidate> merged = mergeSourceCandidates(<List<SourceSwitchCandidate>>[
        <SourceSwitchCandidate>[
          _c('src-a', '剑来'),
          _c('src-a', '剑来 '),
        ],
      ]);
      expect(merged.length, 1);
    });

    test('候选保留来源名与最新章节等展示字段', () {
      final List<SourceSwitchCandidate> merged = mergeSourceCandidates(<List<SourceSwitchCandidate>>[
        <SourceSwitchCandidate>[
          _c(
            'src-a',
            '活着',
            sourceName: '某书源',
            author: '余华',
            bookUrl: 'https://a/hz',
            lastChapter: '第二十章',
          )
        ],
      ]);
      expect(merged.single.sourceName, '某书源');
      expect(merged.single.author, '余华');
      expect(merged.single.lastChapter, '第二十章');
      expect(merged.single.bookUrl, 'https://a/hz');
    });
  });
}