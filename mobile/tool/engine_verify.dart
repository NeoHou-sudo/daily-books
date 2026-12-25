/// 纯 Dart 本地引擎自检：用真实导出的 bundle 跑一遍完整流程。
/// 运行：dart run tool/engine_verify.dart [bundle.json]
import 'dart:convert';
import 'dart:io';

import 'package:daily_books/core/engine.dart';
import 'package:daily_books/core/store.dart';

void main(List<String> args) {
  final String path = args.isNotEmpty ? args.first : '/tmp/bundle.json';
  final Map<String, dynamic> bundle = jsonDecode(File(path).readAsStringSync()) as Map<String, dynamic>;
  final LocalEngine engine = LocalEngine(MemoryStateStore());

  Stopwatch sw = Stopwatch()..start();
  final Map<String, dynamic> summary = engine.importBundle(bundle);
  print('导入: ${sw.elapsedMilliseconds} ms  $summary');

  for (int i = 0; i < 3; i++) {
    sw = Stopwatch()..start();
    final Map<String, dynamic> data = engine.generate(20);
    final List<dynamic> books = data['books'] as List<dynamic>;
    print('generate(20) #${i + 1}: ${sw.elapsedMilliseconds} ms  count=${books.length}');
    if (i == 0) {
      final Map<String, int> fam = <String, int>{};
      for (final dynamic b in books) {
        fam[b['family'] as String] = (fam[b['family'] as String] ?? 0) + 1;
      }
      print('  families: $fam');
      for (final dynamic b in books.take(6)) {
        print('  ${(b['title'] as String).padRight(20)} ★${b['rating']} 综合=${b['composite']} ${(b['tags'] as List).map((dynamic t) => t['tag']).join(' · ')}');
      }
    }
  }

  sw = Stopwatch()..start();
  final Map<String, dynamic> today = engine.todayBooklist(20);
  print('todayBooklist: ${sw.elapsedMilliseconds} ms count=${today['count']}');

  final List<dynamic> before = today['books'] as List<dynamic>;
  final String victim = before.first['title'] as String;
  sw = Stopwatch()..start();
  final Map<String, dynamic> fb = engine.setFeedback(victim, 'dislike');
  final Map<String, dynamic> after = fb['booklist'] as Map<String, dynamic>;
  print('dislike: ${sw.elapsedMilliseconds} ms  tags_updated=${fb['tags_updated']} auto_refill=${fb['auto_refill']} count=${after['count']} victim_still=${(after['books'] as List).any((dynamic b) => b['title'] == victim)}');

  sw = Stopwatch()..start();
  final Map<String, dynamic> re = engine.reshuffle(20);
  print('reshuffle: ${sw.elapsedMilliseconds} ms count=${re['count']}');
  final Set<String> old = before.map((dynamic b) => b['title'] as String).toSet();
  final int changed = (re['books'] as List).where((dynamic b) => !old.contains(b['title'])).length;
  print('  换新: $changed 本');

  sw = Stopwatch()..start();
  final List<dynamic> tags = engine.catalogTags();
  final List<dynamic> formats = engine.catalogFormats();
  final Map<String, dynamic> page = engine.catalog(pageSize: 24);
  print('catalog: ${sw.elapsedMilliseconds} ms tags=${tags.length} formats=${formats.length} total=${page['total']}');
  print('  tags: ${tags.map((dynamic t) => '${t['tag']} ${t['count']}').join(' / ')}');
  print('  formats: ${formats.map((dynamic f) => '${f['ext'] == '' ? '全部' : f['ext']} ${f['count']}').join(' / ')}');
  final Map<String, dynamic> filtered = engine.catalog(format: 'epub', pageSize: 5);
  print('  format=epub: total=${filtered['total']} 第一本=${(filtered['books'] as List).first['title']}');
  final Map<String, dynamic> searched = engine.catalog(q: '诡秘');
  print('  q=诡秘: total=${searched['total']}');
  final Map<String, dynamic> updated = engine.settings..['book_count'] = 12;
  engine.updateSettings(<String, dynamic>{'book_count': 12, 'explore_ratio': 0.3});
  print('  settings: book_count=${updated['book_count']} -> ${engine.settings['book_count']} explore=${engine.settings['explore_ratio']}');
  print('  tag_bias: ${engine.biasInfo['tag_bias']}');
}
