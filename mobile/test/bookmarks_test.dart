import 'package:daily_books/reader/bookmarks.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

void main() {
  setUp(() {
    SharedPreferences.setMockInitialValues(<String, Object>{});
  });

  test('书签存取：保存后重新加载内容一致', () async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    final BookmarkStore store = BookmarkStore(prefs);

    final List<Bookmark> bookmarks = <Bookmark>[
      Bookmark(
        id: 'b1|3|42',
        title: '活着',
        pageIndex: 3,
        totalPages: 120,
        offset: 42,
        chapterIndex: 1,
        chapterTitle: '第二章',
        summary: '那是一个闷热的下午……',
        percent: 0.03,
        time: '12/26 09:31',
      ),
      Bookmark(
        id: 'b1|10|300',
        title: '活着',
        pageIndex: 10,
        totalPages: 120,
        offset: 300,
        chapterIndex: 4,
        chapterTitle: '第五章',
        summary: '',
        percent: 0.2,
        time: '12/26 10:00',
      ),
    ];

    await store.save('book1', bookmarks);
    final List<Bookmark> loaded = await store.load('book1');

    expect(loaded.length, 2);
    expect(loaded[0].id, 'b1|3|42');
    expect(loaded[0].pageIndex, 3);
    expect(loaded[0].totalPages, 120);
    expect(loaded[0].offset, 42);
    expect(loaded[0].chapterTitle, '第二章');
    expect(loaded[0].summary, '那是一个闷热的下午……');
    expect(loaded[0].time, '12/26 09:31');
    expect(loaded[1].pageIndex, 10);
  });

  test('不同书的书签互不影响', () async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    final BookmarkStore store = BookmarkStore(prefs);
    await store.save('book1', <Bookmark>[
      Bookmark(
        id: 'x',
        title: 'A',
        pageIndex: 1,
        totalPages: 0,
        offset: 0,
        chapterIndex: 0,
        chapterTitle: 'A',
        summary: '',
        percent: 0,
        time: '',
      ),
    ]);
    expect((await store.load('book2')).isEmpty, isTrue);
    expect((await store.load('book1')).length, 1);
  });

  test('重复 id 的书签不会重复添加', () async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    final BookmarkStore store = BookmarkStore(prefs);
    final List<Bookmark> list = <Bookmark>[];

    Bookmark make(int page) => Bookmark(
          id: 'k|$page|0',
          title: 'T',
          pageIndex: page,
          totalPages: 10,
          offset: 0,
          chapterIndex: 0,
          chapterTitle: 'C',
          summary: '',
          percent: 0,
          time: 'now',
        );

    expect(BookmarkStore.upsert(list, make(1)), isNotNull);
    expect(BookmarkStore.upsert(list, make(1)), isNull, reason: '同 id 应幂等');
    expect(BookmarkStore.upsert(list, make(2)), isNotNull);
    expect(list.length, 2);

    await store.save('k', list);
    expect((await store.load('k')).length, 2);
  });

  test('删除书签后保存并读取', () async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    final BookmarkStore store = BookmarkStore(prefs);
    await store.save('k', <Bookmark>[
      Bookmark(
          id: 'a',
          title: 'T',
          pageIndex: 1,
          totalPages: 0,
          offset: 1,
          chapterIndex: 0,
          chapterTitle: '',
          summary: '',
          percent: 0,
          time: ''),
      Bookmark(
          id: 'b',
          title: 'T',
          pageIndex: 2,
          totalPages: 0,
          offset: 2,
          chapterIndex: 0,
          chapterTitle: '',
          summary: '',
          percent: 0,
          time: ''),
    ]);
    final List<Bookmark> all = await store.load('k');
    final List<Bookmark> kept = all.where((Bookmark b) => b.id != 'a').toList();
    await store.save('k', kept);
    final List<Bookmark> reloaded = await store.load('k');
    expect(reloaded.length, 1);
    expect(reloaded.single.id, 'b');
  });

  test('空存储读取返回空列表', () async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    final BookmarkStore store = BookmarkStore(prefs);
    expect(await store.load('nope'), isEmpty);
  });

  test('bookKey 按 id / 路径 / 书源 区分', () {
    expect(BookmarkStore.bookKey('42', 'sid', '/p/a.txt'), 'id42');
    expect(BookmarkStore.bookKey('0', 'sid', '/p/a.txt'), 'p/p/a.txt');
    expect(BookmarkStore.bookKey('0', 'sid', ''), 'ssid');
  });
}