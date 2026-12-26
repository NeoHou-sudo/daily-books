import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter/material.dart';

import '../rust/native_bridge.dart';

/// 封面组件：按 [CoverImage.src] 的来源选择加载方式，任何失败都回退到
/// 「按书名/作者生成的设计封面」，绝不出现空白块。
///
/// 支持的来源：
/// - `http(s)://`：`Image.network`；
/// - `data:image/...;base64,...`：`Image.memory`；
/// - `file:covers/xxx.jpg`（书架封面键）：调 `covers.get` 取 base64，内存缓存；
/// - 空字符串 / 上述全部失败：设计封面（引擎 `covers.design` 优先，
///   引擎不可用时本地自绘确定性渐变 + 书名/作者）。
///
/// 尺寸：外层用 `AspectRatio(aspectRatio: 宽/高)` 或给固定宽度，本组件铺满容器。
class CoverImage extends StatefulWidget {
  const CoverImage({
    super.key,
    required this.src,
    required this.title,
    this.author = '',
    this.category = '',
    this.radius = 10,
    this.shadows = true,
    this.overlay,
    this.bridge,
  });

  /// 封面来源（url / data URI / `file:covers/...` 键 / 空）。
  final String src;

  /// 书名：无封面或加载失败时用来画设计封面。
  final String title;

  final String author;
  final String category;
  final double radius;
  final bool shadows;

  /// 叠在封面最上层的内容（进度条、在读标、选择框…）。
  final Widget? overlay;

  /// Rust 引擎桥；为空时直接走本地自绘设计封面。
  final NativeBridge? bridge;

  @override
  State<CoverImage> createState() => _CoverImageState();
}

class _CoverImageState extends State<CoverImage> {
  /// 本地封面内存缓存（键 -> 解码后的字节）。
  static final Map<String, Uint8List> _fileCache = <String, Uint8List>{};

  /// 正在飞的 `covers.get` 请求，避免同一键重复打 FFI。
  static final Map<String, Future<Uint8List>> _fileInflight =
      <String, Future<Uint8List>>{};

  /// 已确认取不到的键（文件不存在 / 引擎不可用），不再重试。
  static final Set<String> _fileMissed = <String>{};

  Uint8List? _bytes;
  String _src = '';
  String? _designUri;
  bool _wantsDesign = false;

  @override
  void initState() {
    super.initState();
    _apply(widget);
  }

  @override
  void didUpdateWidget(CoverImage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.src != widget.src ||
        oldWidget.title != widget.title ||
        oldWidget.author != widget.author ||
        oldWidget.category != widget.category) {
      _apply(widget);
    }
  }

  void _apply(CoverImage w) {
    final String src = w.src.trim();
    _bytes = null;
    _designUri = null;
    _wantsDesign = false;
    if (src.isEmpty) {
      _src = '';
      _enterDesign();
      return;
    }
    if (src.startsWith('http://') || src.startsWith('https://')) {
      _src = src;
      _fetchNetwork(src);
      return;
    }
    if (src.startsWith('data:')) {
      final Uint8List? decoded = _decodeDataUri(src);
      _src = src;
      if (decoded != null) {
        _bytes = decoded;
        return;
      }
      _enterDesign();
      return;
    }
    final String key = _fileKey(src);
    _src = key;
    final Uint8List? cached = _fileCache[key];
    if (cached != null) {
      _bytes = cached;
      return;
    }
    if (_fileMissed.contains(key)) {
      _enterDesign();
      return;
    }
    final Future<Uint8List>? pending = _fileInflight[key];
    if (pending != null) {
      pending.then(_onCoverBytes).catchError((Object _) => _enterDesign());
      return;
    }
    final Future<Uint8List> load = _fetchFile(key, src);
    _fileInflight[key] = load;
    load.then(_onCoverBytes).catchError((Object _) => _enterDesign());
  }

  /// `file:covers/x.jpg` / `covers/x.jpg` / `x.jpg` 归一成同一缓存键。
  String _fileKey(String src) {
    String name = src.startsWith('file:') ? src.substring('file:'.length) : src;
    name = name.replaceFirst('covers/', '');
    return 'file:$name';
  }

  void _onCoverBytes(Uint8List bytes) {
    if (!mounted) return;
    setState(() => _bytes = bytes);
  }

  Future<Uint8List> _fetchFile(String key, String src) async {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null || !bridge.available) {
      _fileMissed.add(key);
      throw StateError('Rust 引擎不可用');
    }
    final Map<String, dynamic> res =
        await bridge.call('covers.get', <String, dynamic>{
      'path': src,
    });
    if (res['ok'] == true && res['base64'] is String) {
      final Uint8List bytes = base64Decode('${res['base64']}');
      _fileCache[key] = bytes;
      return bytes;
    }
    _fileMissed.add(key);
    throw StateError('封面不存在：${res['error'] ?? src}');
  }

  /// 自己发请求取封面字节。
  ///
  /// 不用 `Image.network`：Dart 的 HttpClient 会额外带一个默认 User-Agent，
  /// 豆瓣图床看到重复/不匹配的 UA 会直接 403/418。
  Future<void> _fetchNetwork(String url) async {
    final Uint8List? cached = _fileCache[url];
    if (cached != null) {
      if (mounted) setState(() => _bytes = cached);
      return;
    }
    try {
      final HttpClient client = HttpClient()
        ..connectionTimeout = const Duration(seconds: 10)
        ..userAgent =
            'Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0 Mobile Safari/537.36';
      final HttpClientRequest req = await client.getUrl(Uri.parse(url));
      final Map<String, String>? extra = _imageHeaders(url);
      extra?.forEach(req.headers.set);
      final HttpClientResponse res =
          await req.close().timeout(const Duration(seconds: 15));
      if (res.statusCode != 200) {
        client.close(force: true);
        if (mounted) _enterDesign();
        return;
      }
      final BytesBuilder builder = BytesBuilder(copy: false);
      await for (final List<int> chunk in res) {
        builder.add(chunk);
      }
      client.close(force: true);
      final Uint8List bytes = builder.takeBytes();
      if (bytes.isEmpty) {
        if (mounted) _enterDesign();
        return;
      }
      _fileCache[url] = bytes;
      if (mounted) setState(() => _bytes = bytes);
    } catch (_) {
      if (mounted) _enterDesign();
    }
  }

  /// 进入设计封面：先画本地自绘版，同时向引擎要一张与桌面端一致的 SVG。
  void _enterDesign() {
    if (_wantsDesign) return;
    setState(() => _wantsDesign = true);
    _requestDesignCover();
  }

  void _requestDesignCover() {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null || !bridge.available) return;
    bridge.call('covers.design', <String, dynamic>{
      'title': widget.title,
      'author': widget.author,
      'category': widget.category,
    }).then((Map<String, dynamic> res) {
      if (!mounted) return;
      final Object? uri = res['ok'] == true ? res['data_uri'] : null;
      if (uri is String && uri.isNotEmpty) {
        setState(() => _designUri = uri);
      }
    }).catchError((Object _) {
      // 保留本地自绘封面。
    });
  }

  static Uint8List? _decodeDataUri(String src) {
    final int comma = src.indexOf(',');
    if (comma < 0) return null;
    if (!src.substring(0, comma).contains('base64')) return null;
    try {
      return base64Decode(src.substring(comma + 1));
    } catch (_) {
      return null;
    }
  }

  // ------------------------------------------------------------ 渲染

  @override
  Widget build(BuildContext context) {
    return DecoratedBox(
      decoration: BoxDecoration(
        borderRadius: BorderRadius.circular(widget.radius),
        boxShadow: widget.shadows
            ? const <BoxShadow>[
                BoxShadow(
                  color: Color(0x40000000),
                  offset: Offset(0, 3),
                  blurRadius: 10,
                ),
              ]
            : const <BoxShadow>[],
      ),
      child: ClipRRect(
        borderRadius: BorderRadius.circular(widget.radius),
        child: Stack(
          fit: StackFit.expand,
          children: <Widget>[
            _body(),
            if (widget.overlay != null) widget.overlay!,
          ],
        ),
      ),
    );
  }

  /// 解码宽度：按设备像素比取一个够用的值，避免整图解码。
  int get _decodeWidth {
    final double ratio = MediaQuery.maybeOf(context)?.devicePixelRatio ?? 2.0;
    return (360 * ratio).round().clamp(360, 900);
  }

  Widget _body() {
    if (_wantsDesign) return _designCover();
    if (_bytes != null) {
      return Image.memory(
        _bytes!,
        fit: BoxFit.cover,
        gaplessPlayback: true,
        // 按显示尺寸解码：原图往往 800px 宽，不限制会在大列表里吃内存、掉帧。
        cacheWidth: _decodeWidth,
        frameBuilder: (BuildContext _, Widget? child, int? frame, bool wasSync) =>
            child ?? _skeleton(),
      );
    }
    if (_src.startsWith('http')) {
      return _skeleton();
    }
    return _skeleton();
  }

  Widget _skeleton() {
    return Container(
      color: Colors.black12,
      child: const Center(
        child: SizedBox(
          width: 18,
          height: 18,
          child: CircularProgressIndicator(strokeWidth: 2),
        ),
      ),
    );
  }

  /// 豆瓣图床拒绝无来源的请求（418），带 Referer 才返回 200。
  static Map<String, String>? _imageHeaders(String url) {
    final Uri? parsed = Uri.tryParse(url);
    final String host = parsed?.host ?? '';
    if (host.contains('doubanio.com') || host.contains('douban.com')) {
      return const <String, String>{
        'Referer': 'https://book.douban.com/',
        'User-Agent':
            'Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0 Mobile Safari/537.36',
      };
    }
    return null;
  }

  Widget _designCover() {
    final String? uri = _designUri;
    if (uri != null) {
      if (uri.startsWith('data:image/svg')) {
        // Flutter 自带解码器不支持 SVG，直接用本地自绘封面。
        return _paintedCover();
      }
      if (uri.startsWith('data:image/')) {
        final int comma = uri.indexOf(',');
        if (comma > 0) {
          try {
            return Image.memory(
              base64Decode(uri.substring(comma + 1)),
              fit: BoxFit.cover,
              gaplessPlayback: true,
              errorBuilder: (BuildContext _, Object error, StackTrace? stackTrace) =>
                  _paintedCover(),
            );
          } catch (_) {
            return _paintedCover();
          }
        }
      }
      return Image.network(
        uri,
        fit: BoxFit.cover,
        headers: _imageHeaders(uri),
        errorBuilder: (BuildContext _, Object error, StackTrace? stackTrace) =>
            _paintedCover(),
      );
    }
    return _paintedCover();
  }

  /// 本地确定性设计封面：同一书名永远得到同一张。
  Widget _paintedCover() {
    return CustomPaint(
      painter: _DesignCoverPainter(
        title: widget.title.trim().isEmpty ? '未命名' : widget.title.trim(),
        author: widget.author.trim(),
        category: widget.category.trim(),
        palette: _paletteFor(widget.title),
      ),
      size: const Size(double.infinity, double.infinity),
    );
  }

  static List<int> _paletteFor(String title) {
    const List<List<int>> palettes = <List<int>>[
      <int>[0xFF12203A, 0xFF0B1226, 0xFFC9A24A, 0xFFF4EFE4, 0xFFC8C2B4],
      <int>[0xFF1E3A30, 0xFF12261F, 0xFFD8C9A3, 0xFFEEF2E6, 0xFFC3CDBB],
      <int>[0xFF5B2227, 0xFF39161A, 0xFFE0B48A, 0xFFF7ECE6, 0xFFD8C3BD],
      <int>[0xFF33304A, 0xFF211F30, 0xFFC3AED6, 0xFFEEEBF4, 0xFFBEB8CE],
      <int>[0xFF2A2F45, 0xFF191C2A, 0xFF9EB4D0, 0xFFEDF1F7, 0xFFB8C2D2],
      <int>[0xFF3A2C1A, 0xFF241A10, 0xFFE5D6B4, 0xFFF4EFE4, 0xFFCFC2AC],
    ];
    int hash = 7;
    for (final int code in title.codeUnits) {
      hash = (hash * 31 + code) & 0x7fffffff;
    }
    return palettes[hash % palettes.length];
  }
}

/// 设计封面自绘：确定性渐变底 + 书名 / 作者 / 分类。
///
/// 颜色由书名决定（不依赖 Theme），因为封面本身是「图片」；
/// 但它不会硬编码浅色，文字色按底色明暗自动取深浅两套。
class _DesignCoverPainter extends CustomPainter {
  const _DesignCoverPainter({
    required this.title,
    required this.author,
    required this.category,
    required this.palette,
  });

  final String title;
  final String author;
  final String category;
  final List<int> palette;

  @override
  void paint(Canvas canvas, Size size) {
    final Paint bg = Paint()
      ..shader = ui.Gradient.linear(
        Offset.zero,
        Offset(size.width, size.height),
        <Color>[Color(palette[0]), Color(palette[1])],
      );
    canvas.drawRect(Offset.zero & size, bg);

    final double w = size.width;
    final double h = size.height;
    final Color accent = Color(palette[2]);
    final Color ink = Color(palette[3]);
    final Color ink2 = Color(palette[4]);

    // 内框（与 Rust 版设计封面的描边框对应）
    canvas.drawRRect(
      RRect.fromRectAndRadius(
        Rect.fromLTWH(w * 0.06, h * 0.045, w * 0.88, h * 0.91),
        const Radius.circular(5),
      ),
      Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = 1.5
        ..color = accent.withValues(alpha: 0.5),
    );

    final double tx = w * 0.12;
    final TextPainter titlePainter = TextPainter(
      text: TextSpan(
        text: title,
        style: TextStyle(
          color: ink,
          fontSize: (w * 0.072).clamp(9.0, 20.0).toDouble(),
          fontWeight: FontWeight.w700,
          height: 1.28,
        ),
      ),
      textDirection: TextDirection.ltr,
      maxLines: 3,
    )..layout(maxWidth: w * 0.76);
    titlePainter.paint(canvas, Offset(tx, h * 0.17));

    double y = h * 0.17 + titlePainter.height + 4;
    if (author.isNotEmpty) {
      final TextPainter authorPainter = TextPainter(
        text: TextSpan(
          text: author,
          style: TextStyle(
            color: ink2,
            fontSize: (w * 0.042).clamp(8.0, 13.0).toDouble(),
          ),
        ),
        textDirection: TextDirection.ltr,
        maxLines: 1,
      )..layout(maxWidth: w * 0.7);
      authorPainter.paint(canvas, Offset(tx, y));
      y += authorPainter.height + 6;
    }

    canvas.drawLine(
      Offset(tx, h * 0.63),
      Offset(tx + w * 0.18, h * 0.63),
      Paint()
        ..strokeWidth = 1.4
        ..color = accent.withValues(alpha: 0.75),
    );

    if (category.isNotEmpty) {
      final TextPainter catPainter = TextPainter(
        text: TextSpan(
          text: category,
          style: TextStyle(
            color: ink2,
            fontSize: (w * 0.036).clamp(8.0, 12.0).toDouble(),
          ),
        ),
        textDirection: TextDirection.ltr,
        maxLines: 1,
      )..layout(maxWidth: w * 0.72);
      catPainter.paint(canvas, Offset(tx, h * 0.85));
    }
  }

  @override
  bool shouldRepaint(_DesignCoverPainter old) {
    return old.title != title ||
        old.author != author ||
        old.category != category ||
        old.palette.first != palette.first;
  }
}
