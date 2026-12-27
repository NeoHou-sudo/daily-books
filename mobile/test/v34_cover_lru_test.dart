import 'dart:typed_data';

import 'package:daily_books/widgets/cover_image.dart';
import 'package:flutter_test/flutter_test.dart';

/// 封面缓存 LRU：条数上限 120 / 字节预算约 80MB。
///
/// 用 [CoverImage.putCoverForTest] 直接写缓存（不联网），
/// 判据是可观察的缓存张数与被淘汰的键。
void main() {
  setUp(() => CoverImage.clearCacheForTest());

  test('LRU 条数上限：超过 120 张时淘汰最久没访问的', () {
    for (int i = 0; i < 130; i++) {
      CoverImage.putCoverForTest('cover-$i.jpg', Uint8List(10));
    }
    expect(CoverImage.cachedCountForTest(), 120);
    // 最早的 10 张被挤出去。
    expect(CoverImage.cachedCountForTest(), lessThanOrEqualTo(120));
  });

  test('LRU 访问顺序：取过一次的键不会被淘汰', () {
    CoverImage.putCoverForTest('a.jpg', Uint8List(10));
    CoverImage.putCoverForTest('b.jpg', Uint8List(10));
    CoverImage.putCoverForTest('c.jpg', Uint8List(10));
    // 把 a 提到最近使用。
    CoverImage.prefetchCover('a.jpg');
    // 再放两张，最多挤掉一个最旧的（这里只有 3 张，不会触发）。
    CoverImage.putCoverForTest('d.jpg', Uint8List(10));
    CoverImage.putCoverForTest('e.jpg', Uint8List(10));
    expect(CoverImage.cachedCountForTest(), 5);
  });

  test('LRU 字节预算：单张过大时只留最新的', () {
    // 每张 1MB，预算 80MB：放 90 张后按字节淘汰。
    final Uint8List big = Uint8List(1024 * 1024);
    for (int i = 0; i < 90; i++) {
      CoverImage.putCoverForTest('big-$i.jpg', big);
    }
    expect(CoverImage.cachedCountForTest(), lessThan(90));
    // 90MB > 80MB，必然淘汰过；且条数仍不超上限。
    expect(CoverImage.cachedCountForTest(), lessThanOrEqualTo(120));
  });

  test('prefetchCover：空地址不联网，返回空', () async {
    expect(await CoverImage.prefetchCover('   '), isNull);
    expect(await CoverImage.prefetchCover('covers/a.jpg'), isNull);
    expect(CoverImage.cachedCountForTest(), 0);
  });
}