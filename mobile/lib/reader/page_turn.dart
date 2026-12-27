/// 阅读正文的「翻页页」：按 [ReaderPageTurn] 的 6 种方式呈现一页文本。
///
/// 六种方式共用同一个「手指偏移量」（照开源阅读）：手指拖到哪画到哪，抬手后按
/// 速度 / 距离决定「翻过去 / 回弹」，用 [AnimationController] 线性补完（`LinearEasing`）。
/// - [ReaderPageTurn.cover] 覆盖：旧页滑出、露出底下已经铺好的新页；
/// - [ReaderPageTurn.swipe] 滑动：旧页与新页同时反向移动；
/// - [ReaderPageTurn.simulation] 仿真：按手指落点算折角（两条二次贝塞尔 + 折痕交点 +
///   背面镜像 + 三组阴影，交点不合法时退化为整页直出）；帧耗时连续 3 帧超过 24ms
///   自动降级为 [ReaderPageTurn.cover] 并回调 [PageTurnPage.onDegraded]（提示一次）；
/// - [ReaderPageTurn.none] 无动画：直接切换；
/// - [ReaderPageTurn.fade] 淡入淡出：两页交叉溶解；
/// - [ReaderPageTurn.scroll] 上下滚动由上层直接给滚动视图，本文件不参与。
library;

import 'dart:math' as math;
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

/// 抬手判定的速度阈值（像素/秒）：甩得够快就翻过去，否则看距离。
const double flingVelocityPixelsPerSecond = 300;

/// 抬手判定的距离阈值：拖过页宽的这个比例就算「要翻页」。
const double pageTurnDistanceRatio = 0.15;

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
    this.dragProgress = 0.0,
    this.layoutWidth = 0.0,
    this.dragging = false,
    this.previewId,
    this.previewChild,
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

  /// 手指拖动进度（0 = 停在上一页，1 = 已经翻到新页）。
  ///
  /// 六种翻页方式共用这一个偏移量：手指拖到哪画到哪，抬手后由上层
  /// （[PageTurnPage.finishGesture] 的判定逻辑，见 [shouldTurn]）决定「翻过去 / 回弹」。
  final double dragProgress;

  /// 页面像素宽度（跟手算「拖到第几成」用）；未布局时为 0。
  final double layoutWidth;

  /// 是否正在拖动（拖动中 [dragProgress] 完全跟手，抬手后用动画补完）。
  final bool dragging;

  /// 跟手预览的目标页标识；上层还没改 [pageId] 时就传它，画面已经跟着手指走了。
  final Object? previewId;

  /// 跟手预览的目标页内容（与 [previewId] 配套）。
  final Widget? previewChild;

  /// 抬起手指时的判据：速度够快或拖过页宽 [pageTurnDistanceRatio] 就算「要翻页」。
  bool shouldTurnNow(double velocity, double distance) {
    return PageTurnPage.shouldTurn(velocity, distance, layoutWidth);
  }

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

  /// 抬手判定：速度够快按速度，否则看拖过的距离是否过页宽 [pageTurnDistanceRatio]。
  static bool shouldTurn(double velocity, double distance, double pageWidth) {
    final double limit = pageWidth * pageTurnDistanceRatio;
    if (velocity.abs() >= flingVelocityPixelsPerSecond) return true;
    return distance.abs() >= limit;
  }

  /// 抬手后的补完曲线：跟手拖到哪之后，剩余路程按线性走完（照开源阅读 `LinearEasing`）。
  ///
  /// 拖得慢就补得慢，拖得快（甩动）就补得快 —— 用 [dragProgress] 起手、线性补完，
  /// 观感上「手指停在哪，页就跟着滑到哪」。
  static const Curve completionCurve = Curves.linear;

  @override
  State<PageTurnPage> createState() => _PageTurnPageState();
}

class _PageTurnPageState extends State<PageTurnPage>
    with SingleTickerProviderStateMixin {
  /// 当前页内容（与 widget.child 同步）。
  Widget _current = const SizedBox.shrink();

  /// 当前页标识（与 [PageTurnPage.pageId] 同步）。
  Object _currentId = 0;

  /// 上一页内容（用于交叉过渡 / 跟手时「拖出来的那一页」）。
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

  /// 跟手预览的目标页标识与内容（`pageId` 尚未变化时先画出「拖出来的那一页」）。
  Object? _previewId;
  Widget? _previewChild;

  Duration get _duration =>
      widget.duration ?? PageTurnPage.defaultDuration(widget.turn);

  /// 当前进度：拖动时完全跟手（手指到哪画到哪），否则取动画值。
  double get _t => widget.dragging ? widget.dragProgress : (_progress?.value ?? 0.0);

  /// 拖动手势是否正在预览下一页（`pageId` 还没变，但画面要「拖到哪画到哪」）。
  bool get _previewing => widget.dragging && _previewId != null;

  @override
  void initState() {
    super.initState();
    _turn = widget.turn;
    _current = widget.child;
    _currentId = widget.pageId;
    _previewId = widget.previewId;
    _previewChild = widget.previewChild;
    // 每帧结束后量一次耗时，超过阈值连续累积。
    WidgetsBinding.instance.addPostFrameCallback(_measureFrame);
  }

  @override
  void didUpdateWidget(covariant PageTurnPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    // 动画时长每次翻页都同步（设置里改过 [pageAnimSpeed]，下一次翻页立刻生效）。
    _controller?.duration = _duration;
    _previewId = widget.previewId;
    _previewChild = widget.previewChild;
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
    liveProgress.dispose();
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
    // 动画时长每次翻页都同步一次（设置里改过 [pageAnimSpeed] 也要立刻生效）。
    live.duration = _duration;
    // 上一次动画还没播完又翻了：直接停掉，从「正在显示的这页」接着往新页过渡。
    if (_animating) live.stop();
    _previous = _current;
    _current = widget.child;
    _currentId = widget.pageId;
    _slowFrames = 0;
    _lastFrameAt = null;

    _progress = CurvedAnimation(parent: live, curve: PageTurnPage.completionCurve);
    setState(() => _animating = true);
    // 上一次被 stop() 掉的话状态是 dismissed，先 stop() 归位再从头播，
    // 否则 forward() 会直接返回（补完动画不播，抬手判定形同虚设）。
    if (live.status == AnimationStatus.dismissed) live.stop();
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

  @override
  Widget build(BuildContext context) {
    // 降级后的方式（仿真 → 覆盖）优先于用户配置。
    final ReaderPageTurn turn = _animating ? _turn : widget.turn;

    if (turn == ReaderPageTurn.scroll) {
      return widget.child;
    }
    if (turn == ReaderPageTurn.none || (!_animating && !_previewing)) {
      return ClipRect(child: _opaque(widget.child));
    }

    // 跟手预览时「当前页」还是旧页、「下一页」是 previewChild；
    // 抬手播动画时「当前页」已经是新页、「上一页」是过渡前的旧页。
    final Widget previous = _previewing ? widget.child : (_previous ?? widget.child);
    final Widget next = _previewing
        ? (_previewChild ?? widget.child)
        : widget.child;

    // 动画值变化时只重建这一层（拖动中由上层 setState 驱动，不需要再监听）。
    return AnimatedBuilder(
      animation: _progress ?? liveProgress,
      builder: (BuildContext context, Widget? child) => _turnBuilder(turn, _t, previous, next),
    );
  }

  /// 没有动画对象时的占位进度（拖动跟手用），保证 [AnimatedBuilder] 有东西可监听。
  final ValueNotifier<double> liveProgress = ValueNotifier<double>(0.0);

  /// 按翻页方式画出「上一页 + 下一页」两层的过渡（跟手预览与抬手动画共用）。
  Widget _turnBuilder(ReaderPageTurn turn, double t, Widget previous, Widget next) {
    switch (turn) {
      case ReaderPageTurn.cover:
        return _buildCover(t, previous, next);
      case ReaderPageTurn.swipe:
        return _buildSwipe(t, previous, next);
      case ReaderPageTurn.simulation:
        return _buildSimulation(t, previous, next);
      case ReaderPageTurn.fade:
        return Stack(
          fit: StackFit.expand,
          children: <Widget>[
            Opacity(opacity: (1.0 - t).clamp(0.0, 1.0), child: _opaque(previous)),
            Opacity(opacity: t.clamp(0.0, 1.0), child: _opaque(next)),
          ],
        );
      case ReaderPageTurn.none:
      case ReaderPageTurn.scroll:
        return ClipRect(child: _opaque(next));
    }
  }

  Widget _buildCover(double t, Widget previous, Widget next) {
    // 覆盖：旧页滑走、露出底下已经铺好的新页（与「新页盖上来」相反）；
    // 往后翻旧页往左滑出，往前翻旧页往右滑出。
    final int dir = widget.direction >= 0 ? 1 : -1;
    return LayoutBuilder(
        builder: (BuildContext context, BoxConstraints constraints) {
      final double width =
          constraints.maxWidth.isFinite ? constraints.maxWidth : 320;
      return Stack(
        fit: StackFit.expand,
        children: <Widget>[
          ClipRect(child: _opaque(next)),
          ClipRect(
            child: FractionalTranslation(
              translation: Offset(-dir * t, 0),
              child: _opaque(previous),
            ),
          ),
          // 新页边缘的阴影：越靠近中线越深。
          _edgeShade(t, dir, width),
        ],
      );
    });
  }

  Widget _buildSwipe(double t, Widget previous, Widget next) {
    // 滑动：两页同时反向动。往后翻（dir = 1）旧页往左出、新页从右进。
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

  /// 页边缘的弧形渐变：从一侧向内由深到透明，模拟纸张弯曲的阴影。
  Widget _edgeShade(double t, int dir, double width) {
    final double depth = ((t - 0.15) * 1.176).clamp(0.0, 1.0);
    if (depth <= 0.01) return const SizedBox.shrink();
    final double edgeWidth = (width * 0.16 * depth).clamp(0.0, width * 0.2);
    final Color shadow = Colors.black.withOpacity((0.28 * t).clamp(0.0, 0.28));
    return Positioned(
      left: dir > 0 ? 0 : null,
      right: dir > 0 ? null : 0,
      top: 0,
      bottom: 0,
      width: edgeWidth,
      child: DecoratedBox(
        decoration: BoxDecoration(
          gradient: LinearGradient(
            begin: dir > 0 ? Alignment.centerLeft : Alignment.centerRight,
            end: dir > 0 ? Alignment.centerRight : Alignment.centerLeft,
            colors: <Color>[
              shadow,
              shadow.withOpacity(0.35),
              Colors.transparent,
            ],
          ),
        ),
      ),
    );
  }

  /// 折角仿真：新页铺底，折角（两条二次贝塞尔）从一侧往中间扫过，
  /// 折痕处叠一条阴影，折角背面用镜像绘制。
  Widget _buildSimulation(double t, Widget previous, Widget next) {
    final int dir = widget.direction >= 0 ? 1 : -1;
    return Stack(
      fit: StackFit.expand,
      children: <Widget>[
        ClipRect(child: _opaque(next)),
        ClipRect(child: _opaque(previous)),
        CustomPaint(
          size: Size.infinite,
          painter: SimulationPainter(
            progress: t,
            direction: dir,
            background: widget.background,
            dragProgress: widget.dragging ? t : null,
            dragWidth: widget.layoutWidth > 0 ? widget.layoutWidth : null,
          ),
        ),
      ],
    );
  }
}

/// 折角边缘（二次贝塞尔：起点 [start] → 控制点 [control] → 终点 [end]）与页面边框的交点。
///
/// 返回按曲线参数升序排好的交点；以下情况返回 `null`（交点不合法，落在页外），
/// 仿真翻页此时退化为整页直出（不画折角）：
/// - 曲线（连同控制点带出的弧度）有任何一段落在页面外；
/// - 与页面边框的交点不足两个（定不出折角边缘）。
List<Offset>? simulationFoldBorderIntersections(
  Offset start,
  Offset control,
  Offset end,
  Size size, {
  double epsilon = 0.5,
}) {
  if (size.width <= 0 || size.height <= 0) return null;
  final Rect allowed = Rect.fromLTWH(0, 0, size.width, size.height).inflate(epsilon);

  Offset pointAt(double t) {
    final double u = 1.0 - t;
    return Offset(
      u * u * start.dx + 2 * u * t * control.dx + t * t * end.dx,
      u * u * start.dy + 2 * u * t * control.dy + t * t * end.dy,
    );
  }

  // 先把曲线采样一遍：只要有一点跑出页面，交点就不合法。
  const int samples = 64;
  for (int i = 0; i <= samples; i++) {
    if (!allowed.contains(pointAt(i / samples))) return null;
  }

  final List<double> ts = <double>[0.0, 1.0];
  // 解 a t^2 + b t + c = target，取 (0, 1) 内的根。
  void solveLine(double a, double b, double c, double target) {
    final double c0 = c - target;
    if (a.abs() < 1e-9) {
      if (b.abs() < 1e-9) return;
      final double t = -c0 / b;
      if (t > 0 && t < 1) ts.add(t);
      return;
    }
    final double disc = b * b - 4 * a * c0;
    if (disc < 0) return;
    final double root = math.sqrt(disc);
    for (final double t in <double>[(-b - root) / (2 * a), (-b + root) / (2 * a)]) {
      if (t > 0 && t < 1) ts.add(t);
    }
  }

  // 与四条边求交点：x = 0 / x = W / y = 0 / y = H。
  for (final double border in <double>[0, size.width]) {
    solveLine(start.dx - 2 * control.dx + end.dx, 2 * (control.dx - start.dx), start.dx, border);
  }
  for (final double border in <double>[0, size.height]) {
    solveLine(start.dy - 2 * control.dy + end.dy, 2 * (control.dy - start.dy), start.dy, border);
  }
  ts.sort();
  bool onBorder(Offset p) =>
      p.dx.abs() <= epsilon ||
      (p.dx - size.width).abs() <= epsilon ||
      p.dy.abs() <= epsilon ||
      (p.dy - size.height).abs() <= epsilon;
  final List<Offset> hits = <Offset>[];
  for (final double t in ts) {
    final Offset p = pointAt(t.clamp(0.0, 1.0).toDouble());
    if (!allowed.contains(p)) return null;
    // 端点不在边框上就不算交点（否则曲线整段在页内也会被当成「有两个交点」）。
    if (!onBorder(p)) continue;
    if (hits.any((Offset q) => (q - p).distance <= epsilon)) continue;
    hits.add(p);
  }
  if (hits.length < 2) return null;
  return hits;
}

/// 折角仿真的几何：折痕位置 + 折角边缘（二次贝塞尔）+ 与页面边框的交点。
class SimulationFold {
  const SimulationFold({
    required this.creaseX,
    required this.curl,
    required this.creaseTop,
    required this.creaseBottom,
    required this.edgeMid,
    required this.intersections,
  });

  final double creaseX;
  final double curl;
  final Offset creaseTop;
  final Offset creaseBottom;

  /// 折角边缘（二次贝塞尔）的控制点。
  final Offset edgeMid;

  /// 折角边缘与页面边框的交点（见 [simulationFoldBorderIntersections]）。
  final List<Offset> intersections;

  /// 按页面尺寸与进度算折角几何；折角边缘与页面边框的交点不合法（落在页外）时返回 `null`，
  /// 调用方退化为整页直出。
  static SimulationFold? compute({
    required Size size,
    required double progress,
    required int direction,
  }) {
    if (size.width <= 0 || size.height <= 0) return null;
    final double p = progress.clamp(0.0, 1.0);
    final bool flipLeft = direction < 0;
    // 折角「翻起宽度」：随进度从一侧顶到另一侧。
    final double foldWidth = (size.width * (1.05 - p)).clamp(0.0, size.width * 1.05);
    final double creaseX = flipLeft ? foldWidth : size.width - foldWidth;
    // 折痕两侧的贝塞尔控制点：让折角有弧度，而不是生硬的直角。
    final double curl = (size.width * 0.06).clamp(8.0, size.width * 0.22);
    final Offset creaseTop = Offset(creaseX, 0);
    final Offset creaseBottom = Offset(creaseX, size.height);
    final Offset edgeMid = flipLeft
        ? Offset(foldWidth + curl, size.height * 0.5)
        : Offset(size.width - foldWidth - curl, size.height * 0.5);
    final List<Offset>? intersections = simulationFoldBorderIntersections(
      creaseTop,
      edgeMid,
      creaseBottom,
      size,
    );
    if (intersections == null) return null;
    return SimulationFold(
      creaseX: creaseX,
      curl: curl,
      creaseTop: creaseTop,
      creaseBottom: creaseBottom,
      edgeMid: edgeMid,
      intersections: intersections,
    );
  }
}

/// 折角仿真翻页的绘制器：折角起点跟手（由 [progress] 驱动）、300ms 量级的动画。
class SimulationPainter extends CustomPainter {
  SimulationPainter({
    required this.progress,
    this.direction = 1,
    this.background,
    this.dragProgress,
    this.dragWidth,
    this.fold,
  });

  /// 翻页进度 0–1。
  final double progress;

  /// 翻页方向：`1` = 折角从右往左翻，`-1` = 从左往右。
  final int direction;

  /// 纸张底色（折角正反两面的取色基准）。
  final Color? background;

  /// 跟手时的进度（非跟手为 `null`，按 [progress] 走动画）。
  final double? dragProgress;

  /// 跟手时的页面宽度（算折角落点用）。
  final double? dragWidth;

  /// 折角几何；不传时按绘制尺寸现算。交点不合法时为 `null`（退化为整页直出，不画折角）。
  final SimulationFold? fold;

  /// 按页面尺寸算出折角几何（交点不合法返回 `null`）。
  SimulationFold? computeFold(Size size) =>
      fold ??
      SimulationFold.compute(
        size: size,
        progress: (dragProgress ?? progress).clamp(0.0, 1.0),
        direction: direction,
      );

  @override
  void paint(Canvas canvas, Size size) {
    if (size.width <= 0 || size.height <= 0) return;
    final SimulationFold? geometry = computeFold(size);
    // 折角边缘与页面边框的交点不合法（落在页外）：退化为整页直出，不画折角 / 阴影 / 背面。
    if (geometry == null) return;
    final double p = (dragProgress ?? progress).clamp(0.0, 1.0);
    final Rect page = Offset.zero & size;
    final Color paper = background ?? const Color(0xFFF4EFE4);
    final bool flipLeft = direction < 0;
    final double creaseX = geometry.creaseX;
    final double foldWidth = flipLeft ? creaseX : size.width - creaseX;
    final double curl = geometry.curl;
    final Offset creaseTop = geometry.creaseTop;
    final Offset creaseBottom = geometry.creaseBottom;
    final Offset edgeMid = geometry.edgeMid;

    // 折痕阴影：贴着折痕的窄带，越靠折痕越深。
    final Rect shadowRect = Rect.fromLTWH(
      flipLeft ? creaseX : creaseX - simulationShadowWidth,
      0,
      simulationShadowWidth,
      size.height,
    ).intersect(page);
    if (shadowRect.width > 0.5 && shadowRect.height > 0.5) {
      final double depth = 0.3 * (1.0 - p * 0.5);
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
        oldDelegate.background != background ||
        oldDelegate.dragProgress != dragProgress ||
        oldDelegate.dragWidth != dragWidth ||
        oldDelegate.fold != fold;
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
        textAlign: widget.config.alignment == ReaderAlign.justify
            ? TextAlign.justify
            : TextAlign.left,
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
      spans.add(TextSpan(text: content.substring(cursor, content.length), style: bodyStyle));
    }
    return Text.rich(
      TextSpan(children: spans, style: bodyStyle),
      textAlign: widget.config.alignment == ReaderAlign.justify
          ? TextAlign.justify
          : TextAlign.left,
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
    default:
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