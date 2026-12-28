import 'package:flutter_test/flutter_test.dart';

import 'package:daily_books/screens/book_detail_screen.dart';

void main() {
  test('parseDoubanHtml extracts intro, info fields and rating', () {
    const String html = '''
      <span property="v:itemreviewed">三体</span>
      <strong class="ll rating_num" property="v:average"> 8.9 </strong>
      <div id="info">
        <span>作者</span>: <a href="/author/1">刘慈欣</a><br/>
        <span class="pl">出版社:</span> 重庆出版社<br/>
        <span class="pl">出版年:</span> 2008-1<br/>
        <span class="pl">页数:</span> 302<br/>
        <span class="pl">定价:</span> 23.00元<br/>
        <span class="pl">ISBN:</span> 9787536692930<br/>
      </div>
      <div>
      <div class="intro">
        <p>文化大革命如火如荼进行的同时，军方探寻外星文明的绝秘计划“红岸工程”取得了突破性进展。</p>
      </div>
    ''';
    final Map<String, dynamic> v = parseDoubanHtml(html);
    expect(v['rating'], 8.9);
    expect(v['publisher'], '重庆出版社');
    expect(v['pubdate'], '2008-1');
    expect(v['pages'], '302');
    expect(v['isbn'], '9787536692930');
    expect('${v['intro']}', contains('红岸工程'));
  });

  test('parseDangdangHtml takes first price and link', () {
    const String html = '''
      <p class="name"><a href="http://product.dangdang.com/123.html" title="三体" >三体</a></p>
      <span class="search_now_price">&yen;23.00</span>
      <p class="name"><a href="http://product.dangdang.com/456.html" title="三体2" >三体2</a></p>
      <span class="search_now_price">&yen;43.10</span>
    ''';
    final Map<String, dynamic> v = parseDangdangHtml(html);
    expect(v['price'], '¥23.00');
    expect(v['url'], 'http://product.dangdang.com/123.html');
    expect(v['title'], '三体');
  });

  test('parseDoubanHtml accepts 出版时间 as publication date', () {
    const String html = '''
      <div id="info">
        <span class="pl">出版社:</span> Richard Simms Publications<br/>
        <span class="pl">出版时间:</span> 25 Nov 2009<br/>
      </div>
      <div>
    ''';
    final Map<String, dynamic> v = parseDoubanHtml(html);
    expect(v['publisher'], 'Richard Simms Publications');
    expect(v['pubdate'], '25 Nov 2009');
  });

  test('parseDoubanHtml tolerates empty page without throwing', () {
    final Map<String, dynamic> v = parseDoubanHtml('<html><body>验证码</body></html>');
    expect(v['intro'], '');
    expect(v['publisher'], '');
    expect(v['rating'], isNull);
    expect(v['related'], isEmpty);
  });

  test('parseDoubanHtml picks up 喜欢读的人也喜欢 as related books', () {
    const String html = '''
      <div id="db-rec-section" class="block5 subject_show knnlike">
        <div class="content clearfix">
          <dl>
            <dt><a href="https://book.douban.com/subject/2035179/"><img class="m_sub_img" src="https://img3.doubanio.com/view/subject/s/public/s2347590.jpg"/></a></dt>
            <dd>
              <a href="https://book.douban.com/subject/2035179/">动物农场</a>
              <span class="subject-rate">9.3</span>
            </dd>
          </dl>
          <dl>
            <dt><a href="https://book.douban.com/subject/6082808/"><img class="m_sub_img" src="https://img3.doubanio.com/view/subject/s/public/s27237850.jpg"/></a></dt>
            <dd>
              <a href="https://book.douban.com/subject/6082808/">百年孤独</a>
            </dd>
          </dl>
        </div>
      </div>
    ''';
    final Map<String, dynamic> v = parseDoubanHtml(html);
    final List<dynamic> related = v['related'] as List<dynamic>;
    expect(related.length, 2);
    expect(related[0]['title'], '动物农场');
    expect(related[0]['url'], 'https://book.douban.com/subject/2035179/');
    expect(related[0]['cover'], 'https://img3.doubanio.com/view/subject/s/public/s2347590.jpg');
    expect(related[0]['douban_rating'], 9.3);
    expect(related[1]['title'], '百年孤独');
    expect(related[1]['douban_rating'], 0.0);
  });
}
