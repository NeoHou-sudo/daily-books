import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:path_provider/path_provider.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// `reader.pdf_ocr` 开关（默认开）。关掉时「OCR 重排」按钮隐藏。
Future<bool> ocrEnabled() async {
  try {
    final prefs = await SharedPreferences.getInstance();
    return prefs.getBool('reader.pdf_ocr') ?? true;
  } catch (_) {
    return true;
  }
}

/// OCR 桥接通道：`dailybooks/ocr`（Android 独有，桌面端 `available` 为 false）。
///
/// 与 `legado_channel.dart` 的 `LegadoBridge` 同款写法：默认注册真实通道，
/// 测试时注入假通道。
class OcrBridge {
  const OcrBridge([MethodChannel? channel, bool? available])
      : _channel = channel ?? const MethodChannel('dailybooks/ocr'),
        _available = available;

  final MethodChannel _channel;

  /// 覆盖值；null 时按「非 Web 且是 Android」判断（通道注册不了就返回 false）。
  final bool? _available;

  /// 通道可用：非 Web 且是 Android（OCR 只有 Android 有 ML Kit）。
  bool get available => _available ?? (!kIsWeb && Platform.isAndroid);

  /// 取 PDF 页数；打不开返回 null（不是有效 PDF）。
  Future<int?> pageCount(String pdfPath) async {
    final dynamic res =
        await _channel.invokeMethod<int>('pageCount', <String, Object>{
      'pdfPath': pdfPath,
    });
    return res;
  }

  /// 识别某一页文字；失败抛 [PlatformException]（中文错误信息），
  /// 成功返回该页文字（可能为空串——这一页没有识别到文字）。
  Future<String> ocrPage({
    required String pdfPath,
    required int pageIndex,
    int dpi = 200,
  }) async {
    final dynamic res =
        await _channel.invokeMethod<String>('ocrPage', <String, Object>{
      'pdfPath': pdfPath,
      'pageIndex': pageIndex,
      'dpi': dpi,
    });
    return res == null ? '' : res.toString();
  }
}

/// OCR 重排失败（中文原因，可直接展示）。
class OcrException implements Exception {
  OcrException(this.message);
  final String message;

  @override
  String toString() => message;
}

/// 用户取消识别（已识别的页保留在缓存里，下次接着来）。
class OcrCancelled implements Exception {
  @override
  String toString() => '已取消识别';
}

/// 扫描版 PDF 的「重排」服务：OCR → TXT → 交给开源阅读读。
///
/// - 缓存目录：`<app文档目录>/ocr/<hash>/`，`<hash>` 由 pdf 路径 + 大小 + 修改时间算，
///   pdf 换了就换目录重新识别。
/// - 逐页识别：某页已有缓存 `pages/<n>.txt` 就跳过（**永不重识别**）；
///   每识别完一页立刻写缓存；取消后已识别的页保留。
/// - 全部页识别完后拼成 `book.txt`（非空页之间空一行），返回其绝对路径。
/// - 全部页都识别为空 → 抛 [OcrException]（不生成重排书）；
///   单页为空 → 该页在 book.txt 里跳过，不报错。
class OcrService {
  OcrService({
    OcrBridge? bridge,
    Directory? cacheRoot,
    this.dpi = 200,
  })  : _bridge = bridge ?? OcrBridge(),
        _cacheRootOverride = cacheRoot;

  final OcrBridge _bridge;
  final Directory? _cacheRootOverride;
  final int dpi;

  /// 逐页识别并拼装 TXT。
  ///
  /// [onProgress] 每识别完一页回调（第 done / total 页）。
  /// [isCancelled] 每页开始前询问；返回 true 抛 [OcrCancelled]。
  Future<String> reflow({
    required String pdfPath,
    required void Function(int done, int total) onProgress,
    required bool Function() isCancelled,
  }) async {
    final File pdf = File(pdfPath);
    if (!pdf.existsSync()) {
      throw OcrException('PDF 文件不存在：$pdfPath');
    }
    final Directory root = _cacheRootOverride ??
        await getApplicationDocumentsDirectory();
    final Directory cache = Directory(
      '${root.path}${Platform.pathSeparator}ocr'
      '${Platform.pathSeparator}${_hashOf(pdfPath, pdf)}',
    );
    await cache.create(recursive: true);
    final Directory pages = Directory(
      '${cache.path}${Platform.pathSeparator}pages',
    );
    await pages.create(recursive: true);

    final int? total = await _bridge.pageCount(pdfPath);
    if (total == null) throw OcrException('打不开这份 PDF（不是有效的 PDF 文件？）');
    if (total <= 0) throw OcrException('这份 PDF 没有页');

    final List<String> texts = <String>[];
    bool anyText = false;
    for (int i = 0; i < total; i++) {
      if (isCancelled()) throw OcrCancelled();
      final File pageFile = File('${pages.path}${Platform.pathSeparator}$i.txt');
      String text;
      if (pageFile.existsSync()) {
        // 已识别过（包括识别为空）：永不重识别。
        text = await pageFile.readAsString();
      } else {
        text = await _bridge.ocrPage(pdfPath: pdfPath, pageIndex: i, dpi: dpi);
        // 立刻写缓存；即使为空也写，下次跳过（单页为空不算错）。
        await pageFile.writeAsString(text);
      }
      texts.add(text);
      if (text.trim().isNotEmpty) anyText = true;
      onProgress(i + 1, total);
    }

    if (!anyText) {
      throw OcrException('这份 PDF 没有识别到文字，不生成重排书');
    }

    // 拼装：非空页之间空一行（两个换行），空页跳过。
    final StringBuffer buf = StringBuffer();
    for (final String text in texts) {
      final String trimmed = text.trim();
      if (trimmed.isEmpty) continue;
      if (buf.isNotEmpty) buf.write('\n\n');
      buf.write(trimmed);
    }
    final File bookTxt = File('${cache.path}${Platform.pathSeparator}book.txt');
    await bookTxt.writeAsString(buf.toString());
    return bookTxt.path;
  }

  /// 稳定哈希：pdf 路径 + 大小 + 修改时间（换文件就换目录，避免用旧缓存）。
  /// FNV-1a 32 位，字符串固定时跨运行稳定。
  static String _hashOf(String pdfPath, File pdf) {
    final String seed =
        '$pdfPath|${pdf.lengthSync()}|${pdf.lastModifiedSync().millisecondsSinceEpoch}';
    int h = 0x811c9dc5;
    for (final int code in seed.codeUnits) {
      h ^= code;
      h = (h * 0x01000193) & 0xFFFFFFFF;
    }
    return h.toRadixString(16).padLeft(8, '0');
  }
}
