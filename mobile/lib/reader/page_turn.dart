/// 阅读正文的「翻页页」：按 [ReaderPageTurn] 的 5 种方式呈现一页文本。
///
/// - [ReaderPageTurn.cover] 覆盖：新页从右滑入压住旧页，带弧形渐变阴影，翻页时露出
///   下一页的一小段边缘（开源阅读的「仿真」观感）；
/// - [ReaderPageTurn.swipe] 滑动：新页滑入，旧页同时滑出（无阴影）；
/// - [ReaderPageTurn.none] 无动画：直接切换；
/// - [ReaderPageTurn.fade] 淡入淡出：两页交叉溶解；
/// - [ReaderPageTurn.scroll] 上下滚动由上层直接给滚动视图，本文件不参与。
library;

import 'package:flutter/material.dart';
import 'package:flutter/painting.dart' show TextScaler;

import 'reader_theme.dart';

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

  @override
  State<PageTurnPage> createState() => _PageTurnPageState();
}

class _PageTurnPageState extends State<PageTurnPage>
    with SingleTickerProviderStateMixin {
  /// 与多看阅读接近的时长：太快看不出动效，太慢像卡住。
  static const Duration _duration = Duration(milliseconds: 320);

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

  @override
  void initState() {
    super.initState();
    _current = widget.child;
    _currentId = widget.pageId;
  }

  @override
  void didUpdateWidget(covariant PageTurnPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    // 页码没变就只同步内容，不播动画（字号 / 进度保存等重建时不会乱跳）。
    if (widget.pageId == _currentId) {
      _current = widget.child;
      return;
    }
    _runTurn();
  }

  @override
  void dispose() {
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
    final ReaderPageTurn turn = widget.turn;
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
}

/// 阅读正文文本控件：按配置排版（首行缩进 / 段距 / 对齐 / 字体）。
class ReaderText extends StatelessWidget {
  const ReaderText({
    super.key,
    required this.text,
    required this.style,
    required this.config,
    required this.paraSpacing,
  });

  final String text;
  final TextStyle style;
  final ReaderConfig config;
  final double paraSpacing;

  @override
  Widget build(BuildContext context) {
    final TextStyle bodyStyle = style.copyWith(
      fontFamily: readerFontById(config.fontId).family.isEmpty
          ? null
          : readerFontById(config.fontId).family,
    );
    final List<String> paragraphs = _splitParagraphs(text);
    final List<Widget> children = <Widget>[];
    for (int i = 0; i < paragraphs.length; i++) {
      final String paragraph = paragraphs[i];
      if (paragraph.isEmpty) continue;
      final String content = config.firstLineIndent > 0
          ? ' ' * config.firstLineIndent + paragraph
          : paragraph;
      final Widget page = Text(
        content,
        style: bodyStyle,
        textAlign: config.alignment == ReaderAlign.justify ? TextAlign.justify : TextAlign.left,
        softWrap: true,
        textScaler: TextScaler.noScaling,
      );
      children.add(i == 0 ? page : Padding(padding: EdgeInsets.only(top: paraSpacing), child: page));
    }
    if (children.isEmpty) return const SizedBox.shrink();
    return Column(crossAxisAlignment: CrossAxisAlignment.start, children: children);
  }

  List<String> _splitParagraphs(String text) {
    final List<String> result = <String>[];
    for (final String raw in text.split('\n')) {
      final String line = raw.replaceAll('\r', '').trim();
      result.add(line);
    }
    return result;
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