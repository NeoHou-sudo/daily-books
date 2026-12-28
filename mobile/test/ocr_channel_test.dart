import 'dart:io';

import 'package:daily_books/reader/ocr_channel.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

const _fakeChannel = MethodChannel('dailybooks/ocr');

/// 一份可变的假 OCR 通道：记录 ocrPage 的调用次数，按页返回预设文字。
class _FakeOcr {
  _FakeOcr(this.pageCount, this.pageTexts);

  final int pageCount;
  final List<String> pageTexts;
  int ocrCalls = 0;

  void bind() {
    _fakeChannel.setMockMethodCallHandler((MethodCall call) async {
      if (call.method == 'pageCount') return pageCount;
      if (call.method == 'ocrPage') {
        ocrCalls++;
        final int index = (call.arguments['pageIndex'] as num).toInt();
        if (index < 0 || index >= pageTexts.length) return '';
        return pageTexts[index];
      }
      return null;
    });
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('开关（reader.pdf_ocr，默认开）', () {
    test('默认开', () async {
      SharedPreferences.setMockInitialValues(<String, Object>{});
      expect(await ocrEnabled(), isTrue);
    });

    test('关掉时返回 false', () async {
      SharedPreferences.setMockInitialValues(<String, Object>{'reader.pdf_ocr': false});
      expect(await ocrEnabled(), isFalse);
    });
  });

  group('通道可用性', () {
    test('桌面端 available 为 false', () {
      expect(const OcrBridge(_fakeChannel, false).available, isFalse);
    });

    test('注入 true 时为 true', () {
      expect(const OcrBridge(_fakeChannel, true).available, isTrue);
    });
  });

  group('重排服务', () {
    late Directory tmp;

    setUp(() async {
      tmp = await Directory.systemTemp.createTemp('ocr_test_');
    });

    tearDown(() async {
      try {
        await tmp.delete(recursive: true);
      } catch (_) {}
    });

    File writePdf(String name, String body) {
      final File f = File('${tmp.path}${Platform.pathSeparator}$name');
      f.writeAsStringSync(body);
      return f;
    }

    test('拼装格式：非空页之间空一行，空页跳过', () async {
      final File pdf = writePdf('a.pdf', 'pdf-bytes');
      final _FakeOcr fake = _FakeOcr(3, <String>['第一页', '第二页', '第三页']);
      fake.bind();
      final OcrService service = OcrService(
        bridge: OcrBridge(_fakeChannel),
        cacheRoot: tmp,
      );
      final String txtPath = await service.reflow(
        pdfPath: pdf.path,
        onProgress: (int _, int __) {},
        isCancelled: () => false,
      );
      final String content = await File(txtPath).readAsString();
      expect(content, '第一页\n\n第二页\n\n第三页');
    });

    test('空页跳过：中间一页为空不报错，也不留空行', () async {
      final File pdf = writePdf('b.pdf', 'pdf-bytes');
      final _FakeOcr fake = _FakeOcr(3, <String>['第一页', '', '第三页']);
      fake.bind();
      final OcrService service = OcrService(
        bridge: OcrBridge(_fakeChannel),
        cacheRoot: tmp,
      );
      final String txtPath = await service.reflow(
        pdfPath: pdf.path,
        onProgress: (int _, int __) {},
        isCancelled: () => false,
      );
      final String content = await File(txtPath).readAsString();
      expect(content, '第一页\n\n第三页');
    });

    test('缓存命中不重识别：第二次跑不再调 ocrPage', () async {
      final File pdf = writePdf('c.pdf', 'pdf-bytes');
      final _FakeOcr fake = _FakeOcr(3, <String>['甲', '乙', '丙']);
      fake.bind();
      final OcrService service = OcrService(
        bridge: OcrBridge(_fakeChannel),
        cacheRoot: tmp,
      );
      await service.reflow(
        pdfPath: pdf.path,
        onProgress: (int _, int __) {},
        isCancelled: () => false,
      );
      expect(fake.ocrCalls, 3);
      fake.ocrCalls = 0;
      await service.reflow(
        pdfPath: pdf.path,
        onProgress: (int _, int __) {},
        isCancelled: () => false,
      );
      expect(fake.ocrCalls, 0);
    });

    test('全空报错：全部页识别为空 → OcrException，不生成 book.txt', () async {
      final File pdf = writePdf('d.pdf', 'pdf-bytes');
      final _FakeOcr fake = _FakeOcr(3, <String>['', '', '']);
      fake.bind();
      final OcrService service = OcrService(
        bridge: OcrBridge(_fakeChannel),
        cacheRoot: tmp,
      );
      await expectLater(
        service.reflow(
          pdfPath: pdf.path,
          onProgress: (int _, int __) {},
          isCancelled: () => false,
        ),
        throwsA(isA<OcrException>().having(
          (OcrException e) => e.message,
          'message',
          contains('没有识别到文字'),
        )),
      );
    });

    test('取消：已识别的页保留在缓存，下次接着来（断点续跑）', () async {
      final File pdf = writePdf('e.pdf', 'pdf-bytes');
      final _FakeOcr fake = _FakeOcr(4, <String>['一', '二', '三', '四']);
      fake.bind();
      final OcrService service = OcrService(
        bridge: OcrBridge(_fakeChannel),
        cacheRoot: tmp,
      );
      bool cancelled = false;
      await expectLater(
        service.reflow(
          pdfPath: pdf.path,
          onProgress: (int _, int __) {},
          isCancelled: () {
            // 识别到第 2 页后取消。
            if (fake.ocrCalls >= 2) cancelled = true;
            return cancelled;
          },
        ),
        throwsA(isA<OcrCancelled>()),
      );
      // 已识别 2 页，ocrPage 只被调了 2 次。
      expect(fake.ocrCalls, 2);
      fake.ocrCalls = 0;
      // 取消后再跑：前 2 页命中缓存，只补识别后 2 页。
      final String txtPath = await service.reflow(
        pdfPath: pdf.path,
        onProgress: (int _, int __) {},
        isCancelled: () => false,
      );
      expect(fake.ocrCalls, 2);
      final String content = await File(txtPath).readAsString();
      expect(content, '一\n\n二\n\n三\n\n四');
    });
  });
}
