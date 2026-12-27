/// 阅读正文的「翻页页」：按 [ReaderPageTurn] 的 6 种方式呈现一页文本。
///
/// - [ReaderPageTurn.cover] 覆盖：新页从右滑入压住旧页，带弧形渐变阴影，翻页时露出
///   下一页的一小段边缘（开源阅读的「仿真」观感）；
/// - [ReaderPageTurn.swipe] 滑动：新页滑入，旧页同时滑出（无阴影）；
/// - [ReaderPageTurn.simulation] 仿真：纸页折角，两条二次贝塞尔描出折角正面与折痕阴影，
///   另加一层背面镜像；帧耗时连续 3 帧超过 24ms 自动降级为 [ReaderPageTurn.cover]
///   并回调 [PageTurnPage.onDegraded]（提示一次）；
/// - [ReaderPageTurn.none] 无动画：直接切换；
/// - [ReaderPageTurn.fade] 淡入淡出：两页交叉溶解；
/// - [ReaderPageTurn.scroll] 上下滚动由上层直接给滚动视图，本文件不参与。
library;

import 'dart:ui' as ui show Gradient;

import 'package:flutter/material.dart';
import 'package:flutter/painting.dart' show TextScaler;

import 'reader_theme.dart';

/// 折角仿真翻页里「阴影宽度」的基准（像素，与开源阅读观感接近）。
const double simulationShadowWidth = 25;

/// 降级阈值：一帧画多少毫秒就算「卡」，连续 [degradeFrameThresholdFrames] 帧触发降级。
const double degradeFrameMilliseconds = 24;

/// 连续多少帧超时才降级（避免偶发抖动误判）。
const int degradeFrameThresholdFrames = 3;

class PageTurnConfig {
  const PageTurnConfig({required this.pageTurn, required this.perspective});

  final ReaderPageTurn pageTurn;

  /// 覆盖翻页时「下一页露出的边缘」比例（0 = 不露，越大越像翻起的书页）。
  final double perspective;
}

class PageTurnPage extends StatefulWidget {
  const PageTurnPage({
    super.key,
    required this.child,
    required this.turn,
    required this.pageId,
    this.perspective = 0.0,
    this.direction = 1,
    this.background,
    this.onPageTurned,
    this.duration,
    this.onDegraded,
  });

  /// 当前页内容（通常是一个 `Text`）。
  final Widget child;

  /// 页标识：只有它变化才触发翻页动画（`child` 每次重建都是新实例，
  /// 不能拿 `identical` 判断）。
  final Object pageId;

  final ReaderPageTurn turn;

  /// 覆盖翻页时「下一页露出的边缘」比例（0 = 不露，越大越像翻起的书页）。
  final double perspective;

  /// 翻页方向：`1` = 往后翻（新页从右进），`-1` = 往前翻（新页从左进）。
  final int direction;

  /// 页面底色。每页自带不透明底色，翻页时新旧两页不会透出彼此的字（重影）。
  final Color? background;

  /// 翻页动画结束后回调（自动阅读等用它判断能否继续翻页）。
  final VoidCallback? onPageTurned;

  /// 动画时长。不传时用「与翻页方式匹配的默认时长」
  /// （见 [PageTurnPage.defaultDuration]）。
  final Duration? duration;

  /// 仿真翻页在低端机上连续掉帧后自动降级为覆盖翻页时回调一次。
  final VoidCallback? onDegraded;

  /// 不指定时长时的默认值：跟 `ReaderConfig.pageAnimSpeed` 的取值范围对应。
  static Duration defaultDuration(ReaderPageTurn turn) {
    switch (turn) {
      case ReaderPageTurn.simulation:
        // 折角仿真稍长一点，纸张才有「翻起来」的观感。
        return const Duration(milliseconds: 340);
      default:
        return const Duration(milliseconds: 320);
    }
  }

  @override
  State<PageTurnPage> createState() => _PageTurnPageState();
}

class _PageTurnPageState extends State<PageTurnPage>
    with SingleTickerProviderStateMixin {
  /// 当前页内容（与 widget.child 同步）。
  Widget _current = const SizedBox.shrink();

  /// 当前页标识（与 [PageTurnPage.pageId] 同步）。
  Object _currentId = 0;

  /// 上一页内容（用于交叉过渡）。
  Widget? _previous;

  /// 过渡进度：0 = 上一页；1 = 当前页。
  Animation<double>? _progress;

  AnimationController? _controller;
  bool _animating = false;

  /// 实际使用的翻页方式：仿真翻页在低端机上会自动降级为覆盖翻页。
  ReaderPageTurn _turn = ReaderPageTurn.cover;

  /// 帧耗时连续超时的计数（降级判定用）。
  int _slowFrames = 0;

  /// 上一次绘制的时刻（算单帧耗时用）。
  DateTime? _lastFrameAt;

  /// 状态是否已销毁（帧回调是全局的，不能再 remove，靠这个标志拦住）。
  bool _disposedState = false;

  /// 降级提示是否已经发过（只提示一次）。
  bool _degradedNotified = false;

  Duration get _duration =>
      widget.duration ?? PageTurnPage.defaultDuration(widget.turn);

  @override
  void initState() {
    super.initState();
    _turn = widget.turn;
    _current = widget.child;
    _currentId = widget.pageId;
    // 每帧结束后量一次耗时，超过阈值连续累积。
    WidgetsBinding.instance.addPostFrameCallback(_measureFrame);
  }

  @override
  void didUpdateWidget(covariant PageTurnPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    // 页码没变就只同步内容，不播动画（字号 / 进度保存等重建时不会乱跳）。
    if (widget.pageId == _currentId) {
      _current = widget.child;
      _turn = widget.turn;
      return;
    }
    _turn = widget.turn;
    _runTurn();
  }

  /// 一帧画完后的耗时检测：仿真翻页连续 3 帧 > 24ms 就降级。
  void _measureFrame(Duration elapsed) {
    if (_disposedState) return;
    // 每帧都要续订：只注册一次的话只会量到建页那一帧，掉帧降级永远不会触发。
    WidgetsBinding.instance.addPostFrameCallback(_measureFrame);
    final DateTime? last = _lastFrameAt;
    final DateTime now = DateTime.now();
    _lastFrameAt = now;
    if (last == null) return;
    final double milliseconds = now.difference(last).inMicroseconds / 1000.0;
    if (_turn != ReaderPageTurn.simulation || !_animating) {
      _slowFrames = 0;
      return;
    }
    if (milliseconds > degradeFrameMilliseconds) {
      _slowFrames++;
      if (_slowFrames >= degradeFrameThresholdFrames && !_degradedNotified) {
        _degradedNotified = true;
        _slowFrames = 0;
        _turn = ReaderPageTurn.cover;
        if (mounted) {
          widget.onDegraded?.call();
          // 当前这次过渡用「覆盖」方式重播，视觉上不打断阅读。
          _runTurn();
        }
      }
    } else {
      _slowFrames = 0;
    }
  }

  @override
  void dispose() {
    _disposedState = true;
    _controller?.dispose();
    super.dispose();
  }

  void _runTurn() {
    if (widget.pageId == _currentId) return;
    final AnimationController live = _controller ??= AnimationController(
      vsync: this,
      duration: _duration,
      // 系统「移除动画」时也照常播，否则看起来就是没动画。
      animationBehavior: AnimationBehavior.preserve,
    );
    // 上一次动画还没播完又翻了：直接停掉，从「正在显示的这页」接着往新页过渡。
    if (_animating) live.stop();
    _previous = _current;
    _current = widget.child;
    _currentId = widget.pageId;
    _slowFrames = 0;
    _lastFrameAt = null;

    _progress = CurvedAnimation(parent: live, curve: Curves.easeOutCubic);
    setState(() => _animating = true);
    live.value = 0;
    live.forward().then(
      (_) {
        if (!mounted) return;
        _previous = null;
        setState(() => _animating = false);
        widget.onPageTurned?.call();
      },
      onError: (Object _) {
        // 被下一次翻页打断：新的过渡已经在播，这里什么也不做。
      },
    );
  }

  /// 给一页加不透明底色（不传底色时保持原样，方便单测）。
  Widget _opaque(Widget child) {
    final Color? background = widget.background;
    if (background == null) return child;
    return ColoredBox(color: background, child: child);
  }

  /// 页边缘的弧形渐变：从一侧向内由深到透明，模拟纸张弯曲的阴影。
  Widget _edgeShade(double progress, bool fromRight) {
    final Color shadow =
        Colors.black.withOpacity((0.28 * progress).clamp(0.0, 0.28));
    return DecoratedBox(
      decoration: BoxDecoration(
        gradient: LinearGradient(
          begin: fromRight ? Alignment.centerRight : Alignment.centerLeft,
          end: fromRight ? Alignment.centerLeft : Alignment.centerRight,
          stops: const <double>[0.0, 0.45, 1.0],
          colors: <Color>[shadow, shadow.withOpacity(0.35), Colors.transparent],
        ),
      ),
      child: Container(),
    );
  }

  /// 覆盖式翻页里「下一页先露出的边缘」。
  Widget _peelEdge(double width, Widget next) {
    final double peek = (widget.perspective * width).clamp(0.0, width * 0.28);
    if (peek <= 0.5) return const SizedBox.shrink();
    return Positioned(
      right: widget.direction >= 0 ? 0 : null,
      left: widget.direction >= 0 ? null : 0,
      top: 0,
      bottom: 0,
      width: peek,
      child: ClipRect(
        child: FractionalTranslation(
          translation: Offset(widget.direction >= 0 ? -1 : 1, 0),
          child: _opaque(next),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    // 降级后的方式（仿真 → 覆盖）优先于用户配置。
    final ReaderPageTurn turn = _animating ? _turn : widget.turn;
    final Animation<double>? progress = _animating ? _progress : null;

    if (turn == ReaderPageTurn.scroll) {
      return widget.child;
    }
    if (turn == ReaderPageTurn.none || !_animating || progress == null) {
      return ClipRect(child: _opaque(widget.child));
    }

    return AnimatedBuilder(
      animation: progress,
      builder: (BuildContext context, Widget? child) {
        final double t = progress.value;
        final Widget previous = _previous ?? widget.child;
        switch (turn) {
          case ReaderPageTurn.cover:
            return _buildCover(t, previous, widget.child);
          case ReaderPageTurn.swipe:
            return _buildSwipe(t, previous, widget.child);
          case ReaderPageTurn.simulation:
            return _buildSimulation(t, previous, widget.child);
          case ReaderPageTurn.fade:
            return Stack(
              fit: StackFit.expand,
              children: <Widget>[
                Opacity(
                    opacity: (1.0 - t).clamp(0.0, 1.0),
                    child: _opaque(previous)),
                Opacity(opacity: t.clamp(0.0, 1.0), child: _opaque(widget.child)),
              ],
            );
          case ReaderPageTurn.none:
          case ReaderPageTurn.scroll:
            return ClipRect(child: _opaque(widget.child));
        }
      },
    );
  }

  Widget _buildCover(double t, Widget previous, Widget next) {
    // 旧页整体不动，新页滑入并覆盖；同时叠加一条边缘阴影，营造「盖住」的层次。
    final int dir = widget.direction >= 0 ? 1 : -1;
    // 往后翻：新页从右边进；往前翻：新页从左边进。
    final double offset = dir * (1.0 - t);
    return LayoutBuilder(
        builder: (BuildContext context, BoxConstraints constraints) {
      final double width =
          constraints.maxWidth.isFinite ? constraints.maxWidth : 320;
      return Stack(
        fit: StackFit.expand,
        children: <Widget>[
          ClipRect(child: _opaque(previous)),
          if (_previous != null) _peelEdge(width, next),
          ClipRect(
            child: FractionalTranslation(
              translation: Offset(offset, 0),
              child: _opaque(next),
            ),
          ),
          // 新页边缘的阴影：越靠近中线越深。
          AnimatedBuilder(
            animation: _progress!,
            builder: (BuildContext context, Widget? child) {
              final double now = _progress!.value;
              final double depth = ((now - 0.15) * 1.176).clamp(0.0, 1.0);
              if (depth <= 0.01) return const SizedBox.shrink();
              final double edgeWidth =
                  (width * 0.16 * depth).clamp(0.0, width * 0.2);
              return Positioned(
                left: dir > 0 ? 0 : null,
                right: dir > 0 ? null : 0,
                top: 0,
                bottom: 0,
                width: edgeWidth,
                child: DecoratedBox(
                  decoration: BoxDecoration(
                    gradient: LinearGradient(
                      begin: dir > 0
                          ? Alignment.centerLeft
                          : Alignment.centerRight,
                      end: dir > 0
                          ? Alignment.centerRight
                          : Alignment.centerLeft,
                      colors: <Color>[
                        Colors.black.withOpacity(0.22 * depth),
                        Colors.black.withOpacity(0.06 * depth),
                        Colors.transparent,
                      ],
                    ),
                  ),
                ),
              );
            },
          ),
        ],
      );
    });
  }

  Widget _buildSwipe(double t, Widget previous, Widget next) {
    final int dir = widget.direction >= 0 ? 1 : -1;
    return Stack(
      fit: StackFit.expand,
      children: <Widget>[
        ClipRect(
          child: FractionalTranslation(
            translation: Offset(-dir * t, 0),
            child: _opaque(previous),
          ),
        ),
        ClipRect(
          child: FractionalTranslation(
            translation: Offset(dir * (1.0 - t), 0),
            child: _opaque(next),
          ),
        ),
      ],
    );
  }

  /// 折角仿真：旧页铺底，折角（两条二次贝塞尔）从一侧往中间扫过，
  /// 折痕处叠一条阴影，折角背面用镜像绘制。
  Widget _buildSimulation(double t, Widget previous, Widget next) {
    final int dir = widget.direction >= 0 ? 1 : -1;
    return Stack(
      fit: StackFit.expand,
      children: <Widget>[
        ClipRect(child: _opaque(previous)),
        ClipRect(child: _opaque(next)),
        CustomPaint(
          size: Size.infinite,
          painter: SimulationPainter(
            progress: t,
            direction: dir,
            background: widget.background,
          ),
        ),
      ],
    );
  }
}

/// 折角仿真翻页的绘制器：折角起点跟手（由 [progress] 驱动）、300ms 量级的动画。
class SimulationPainter extends CustomPainter {
  SimulationPainter({required this.progress, this.direction = 1, this.background});

  /// 翻页进度 0–1。
  final double progress;

  /// 翻页方向：`1` = 折角从右往左翻，`-1` = 从左往右。
  final int direction;

  /// 纸张底色（折角正反两面的取色基准）。
  final Color? background;

  @override
  void paint(Canvas canvas, Size size) {
    if (size.width <= 0 || size.height <= 0) return;
    final double progress = this.progress.clamp(0.0, 1.0);
    final Rect page = Offset.zero & size;
    final Color paper = background ?? const Color(0xFFF4EFE4);
    final bool flipLeft = direction < 0;

    // 折角「翻起宽度」：随进度从一侧顶到另一侧。
    final double foldWidth =
        (size.width * (1.05 - progress)).clamp(0.0, size.width * 1.05);
    final double creaseX =
        flipLeft ? foldWidth : size.width - foldWidth;

    // 折痕两侧的贝塞尔控制点：让折角有弧度，而不是生硬的直角。
    final double curl = (size.width * 0.06).clamp(8.0, size.width * 0.22);
    final Offset creaseTop = Offset(creaseX, 0);
    final Offset creaseBottom = Offset(creaseX, size.height);
    final Offset edgeMid = flipLeft
        ? Offset(foldWidth + curl, size.height * 0.5)
        : Offset(size.width - foldWidth - curl, size.height * 0.5);

    // 折痕阴影：贴着折痕的窄带，越靠折痕越深。
    final Rect shadowRect = Rect.fromLTWH(
      flipLeft ? creaseX : creaseX - simulationShadowWidth,
      0,
      simulationShadowWidth,
      size.height,
    ).intersect(page);
    if (shadowRect.width > 0.5 && shadowRect.height > 0.5) {
      final double depth = 0.3 * (1.0 - progress * 0.5);
      final ui.Gradient shader = ui.Gradient.linear(
        flipLeft
            ? Offset(shadowRect.left, 0)
            : Offset(shadowRect.right, 0),
        flipLeft
            ? Offset(shadowRect.right, 0)
            : Offset(shadowRect.left, 0),
        <Color>[
          Colors.black.withOpacity(0.0),
          Colors.black.withOpacity(depth),
        ],
      );
      final Paint shadowPaint = Paint()..shader = shader;
      canvas.drawRect(shadowRect, shadowPaint);
    }

    // 折角正面：两条二次贝塞尔合起来的扇面。
    final Path front = Path()
      ..moveTo(creaseTop.dx, creaseTop.dy)
      ..quadraticBezierTo(edgeMid.dx, edgeMid.dy, creaseBottom.dx, creaseBottom.dy)
      ..lineTo(flipLeft ? foldWidth : 0, size.height)
      ..quadraticBezierTo(
          edgeMid.dx - (flipLeft ? -curl : curl),
          size.height * 0.92,
          flipLeft ? foldWidth : 0,
          size.height * 0.5)
      ..quadraticBezierTo(
          edgeMid.dx - (flipLeft ? -curl : curl),
          size.height * 0.08,
          flipLeft ? foldWidth : 0,
          0)
      ..close();

    final Paint frontPaint = Paint()
      ..color = paper.withOpacity(0.98)
      ..blendMode = BlendMode.srcOver;
    // 折角边缘的高光，制造纸边厚度。
    final Paint edgePaint = Paint()
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.4
      ..color = Colors.black.withOpacity(0.16);
    canvas.drawPath(front, frontPaint);
    canvas.drawPath(front, edgePaint);

    // 背面镜像：折角背面（下一张纸的背面）从折痕另一侧露出的一小块。
    final Path back = Path()
      ..moveTo(creaseTop.dx, creaseTop.dy)
      ..quadraticBezierTo(
          creaseX + (flipLeft ? -curl : curl) * 1.6,
          size.height * 0.1,
          creaseX + (flipLeft ? -curl : curl) * 1.2,
          size.height * 0.5)
      ..quadraticBezierTo(
          creaseX + (flipLeft ? -curl : curl) * 1.6,
          size.height * 0.9,
          creaseBottom.dx,
          creaseBottom.dy)
      ..close();
    final Paint backPaint = Paint()
      ..color = paper.withOpacity(0.72)
      ..blendMode = BlendMode.multiply;
    canvas.drawPath(back, backPaint);
  }

  @override
  bool shouldRepaint(SimulationPainter oldDelegate) {
    return oldDelegate.progress != progress ||
        oldDelegate.direction != direction ||
        oldDelegate.background != background;
  }
}

/// 听书高亮区间：正文里正在朗读的段落字符区间 `[start, end)`。
///
/// 只描述「哪一段在朗读」；渲染时再映射成 [ReaderText] 里的行区间（见 [highlightedLines]）。
class TtsHighlight {
  const TtsHighlight({required this.start, required this.end, this.accentColor});

  /// 段落在传入文本里的起始字符偏移（含）。
  final int start;

  /// 段落在传入文本里的结束字符偏移（不含）。
  final int end;

  /// 强调色（不传时按阅读配色取一个明显区分但不抢阅读的色）。
  final Color? accentColor;

  bool get isNotEmpty => end > start;
}

/// 把段落区间映射成「行区间」列表（纯函数，便于单测）。
///
/// [text] 必须与 [paragraphStart] / [paragraphEnd] 来自同一份文本，否则区间会错位。
/// 返回每个与段落相交的行的 `TextRange`（相对 [text] 的偏移）；跨行段落命中多行。
List<TextRange> highlightedLines(String text, int paragraphStart, int paragraphEnd) {
  final List<TextRange> out = <TextRange>[];
  if (text.isEmpty || paragraphEnd <= paragraphStart) return out;
  final int safeStart = paragraphStart.clamp(0, text.length);
  final int safeEnd = paragraphEnd.clamp(safeStart, text.length);
  int lineStart = 0;
  for (int i = 0; i <= text.length; i++) {
    final bool atEol = i == text.length || text.codeUnitAt(i) == 10;
    if (!atEol) continue;
    final int lineEnd = i;
    final int begin = lineStart < safeStart ? safeStart : lineStart;
    final int end = lineEnd < safeEnd ? lineEnd : safeEnd;
    if (begin < end) {
      out.add(TextRange(start: lineStart, end: lineEnd));
    }
    lineStart = i + 1;
  }
  return out;
}

/// 阅读正文文本控件：按配置排版（首行缩进 / 段距 / 对齐 / 字体）。
class ReaderText extends StatefulWidget {
  const ReaderText({
    super.key,
    required this.text,
    required this.style,
    required this.config,
    required this.paraSpacing,
    this.highlight,
    this.onTapParagraph,
    this.scrollController,
  });

  final String text;
  final TextStyle style;
  final ReaderConfig config;
  final double paraSpacing;

  /// 正在朗读的段落在**本控件传入文本**里的字符区间 `[start, end)`。
  ///
  /// 落在该区间内的行文字换强调色（照开源阅读：只换字色，不画底色）。
  final TtsHighlight? highlight;

  /// 点某一段时回调该段在本控件文本里的字符偏移（听书「点正文某段从该段读」用）。
  ///
  /// 不传时不监听点击（不影响选字 / 翻页手势）。
  final void Function(int offset)? onTapParagraph;

  /// 上下滚动阅读时传进来：朗读段落变了就自动滚到该段（照开源阅读「读到哪滚到哪」）。
  ///
  /// 分页模式不传（由阅读页自己翻页）。
  final ScrollController? scrollController;

  @override
  State<ReaderText> createState() => _ReaderTextState();
}

class _ReaderTextState extends State<ReaderText> {
  /// 每段的 key（自动滚动定位用）；段数变化时重建。
  List<GlobalKey> _paraKeys = const <GlobalKey>[];

  /// 每段在本控件文本里的起始偏移（每次 build 更新）。
  List<int> _offsets = const <int>[];

  /// 上一次已经滚过去的高亮区间，避免同一段反复触发滚动。
  int _lastFollowStart = -1;
  int _lastFollowEnd = -1;

  @override
  void didUpdateWidget(covariant ReaderText oldWidget) {
    super.didUpdateWidget(oldWidget);
    final TtsHighlight? hl = widget.highlight;
    if (widget.scrollController == null || hl == null || !hl.isNotEmpty) {
      _lastFollowStart = -1;
      _lastFollowEnd = -1;
      return;
    }
    if (hl.start == _lastFollowStart && hl.end == _lastFollowEnd) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      final TtsHighlight? cur = widget.highlight;
      if (cur == null || !cur.isNotEmpty) return;
      _lastFollowStart = cur.start;
      _lastFollowEnd = cur.end;
      _revealParagraph(cur.start);
    });
  }

  /// 把朗读段落滚进视野（滚动阅读用）。
  void _revealParagraph(int start) {
    int target = -1;
    for (int i = 0; i < _offsets.length; i++) {
      if (_offsets[i] <= start) {
        target = i;
      } else {
        break;
      }
    }
    if (target < 0 || target >= _paraKeys.length) return;
    final BuildContext? ctx = _paraKeys[target].currentContext;
    if (ctx == null) return;
    Scrollable.ensureVisible(
      ctx,
      alignment: 0.3,
      duration: const Duration(milliseconds: 220),
      curve: Curves.easeOut,
    );
  }

  @override
  Widget build(BuildContext context) {
    final TextStyle bodyStyle = widget.style.copyWith(
      fontFamily: readerFontById(widget.config.fontId).family.isEmpty
          ? null
          : readerFontById(widget.config.fontId).family,
      fontWeight: fontWeightFor(widget.config.fontWeight),
    );
    final TtsHighlight? hl = widget.highlight;
    final bool hasHighlight = hl != null && hl.isNotEmpty;
    // 强调色：默认取正文色的一个「提亮 / 加深」版本，保证深浅底都能看清。
    final Color accent = hl?.accentColor ??
        (widget.style.color == null
            ? const Color(0xFF1A5FB4)
            : _accentOf(widget.style.color!));
    final List<_ReaderLine> lines = _splitLines(widget.text);
    if (_paraKeys.length != lines.length) {
      _paraKeys = List<GlobalKey>.generate(lines.length, (_) => GlobalKey());
    }
    final List<Widget> children = <Widget>[];
    final List<int> offsets = <int>[];
    for (int i = 0; i < lines.length; i++) {
      final int lineStart = lines[i].start;
      final String paragraph = lines[i].text;
      offsets.add(lineStart);
      if (paragraph.isEmpty) continue;
      final int indent =
          widget.config.firstLineIndent > 0 ? widget.config.firstLineIndent : 0;
      final String content = ' ' * indent + paragraph;
      final Widget page = hasHighlight
          // 高亮区间是「整段文本」的偏移，这里换算到本段内部（再补上缩进前缀）。
          ? _highlightedSpan(
              content,
              bodyStyle,
              accent,
              TtsHighlight(
                // 偏移按**原文**行首算（与听书切段口径一致），不按 trim 后的段长累加。
                start: hl.start - lineStart + indent,
                end: hl.end - lineStart + indent,
                accentColor: hl.accentColor,
              ),
            )
          : Text(
              content,
              style: bodyStyle,
              textAlign: widget.config.alignment == ReaderAlign.justify
                  ? TextAlign.justify
                  : TextAlign.left,
              softWrap: true,
              textScaler: TextScaler.noScaling,
            );
      final Widget wrapped = widget.onTapParagraph == null
          ? page
          : GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTap: () => widget.onTapParagraph!(lineStart),
              child: page,
            );
      final Widget keyed = KeyedSubtree(key: _paraKeys[i], child: wrapped);
      children.add(i == 0
          ? keyed
          : Padding(
              padding: EdgeInsets.only(top: widget.paraSpacing), child: keyed));
    }
    _offsets = offsets;
    if (children.isEmpty) return const SizedBox.shrink();
    return Column(crossAxisAlignment: CrossAxisAlignment.start, children: children);
  }

  /// 把一段文本里落在高亮区间内的行换强调色（只换字色，不画底色）。
  Widget _highlightedSpan(
    String content,
    TextStyle bodyStyle,
    Color accent,
    TtsHighlight hl,
  ) {
    final List<TextRange> lines = highlightedLines(content, hl.start, hl.end);
    if (lines.isEmpty) {
      return Text(
        content,
        style: bodyStyle,
        textAlign: widget.config.alignment == ReaderAlign.justify ? TextAlign.justify : TextAlign.left,
        softWrap: true,
        textScaler: TextScaler.noScaling,
      );
    }
    final List<InlineSpan> spans = <InlineSpan>[];
    int cursor = 0;
    for (final TextRange range in lines) {
      if (range.start > cursor) {
        spans.add(TextSpan(
          text: content.substring(cursor, range.start),
          style: bodyStyle,
        ));
      }
      spans.add(TextSpan(
        text: content.substring(range.start, range.end),
        style: bodyStyle.copyWith(color: accent),
      ));
      cursor = range.end;
    }
    if (cursor < content.length) {
      spans.add(TextSpan(text: content.substring(cursor), style: bodyStyle));
    }
    return Text.rich(
      TextSpan(children: spans, style: bodyStyle),
      textAlign: widget.config.alignment == ReaderAlign.justify ? TextAlign.justify : TextAlign.left,
      softWrap: true,
      textScaler: TextScaler.noScaling,
    );
  }

  /// 按换行切行，并记下每行在原文里的起始偏移（空行也保留偏移，保证对齐听书切段）。
  List<_ReaderLine> _splitLines(String text) {
    final List<_ReaderLine> result = <_ReaderLine>[];
    int start = 0;
    for (int i = 0; i <= text.length; i++) {
      if (i != text.length && text.codeUnitAt(i) != 10) continue;
      final String raw = text.substring(start, i);
      result.add(_ReaderLine(start: start, text: raw.replaceAll('\r', '').trim()));
      start = i + 1;
    }
    return result;
  }
}

/// [ReaderText] 内部用的一行：原文起始偏移 + 去掉首尾空白后的文字。
class _ReaderLine {
  const _ReaderLine({required this.start, required this.text});

  final int start;
  final String text;
}

/// 由正文色推一个强调色：浅色底用更饱和的深蓝，深色底用更亮的青蓝。
Color _accentOf(Color body) {
  if (body.computeLuminance() < 0.5) {
    // 深底浅字：正文偏暗，强调色要更亮才看得清。
    return const Color(0xFF6FD6FF);
  }
  return const Color(0xFF1A5FB4);
}

/// 把「正常 / 粗体 / 细体」映射到 Flutter 的 [FontWeight]。
FontWeight fontWeightFor(ReaderFontWeight weight) {
  switch (weight) {
    case ReaderFontWeight.bold:
      return FontWeight.w700;
    case ReaderFontWeight.light:
      return FontWeight.w300;
    case ReaderFontWeight.normal:
      return FontWeight.w400;
  }
}

/// 把一段文本按段拆开（去掉空行）。
List<String> splitParagraphs(String text) {
  return text
      .split('\n')
      .map((String line) => line.replaceAll('\r', '').trim())
      .where((String line) => line.isNotEmpty)
      .toList(growable: false);
}