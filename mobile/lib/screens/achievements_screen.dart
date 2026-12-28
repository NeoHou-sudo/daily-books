import 'package:flutter/material.dart';

import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';

/// 阅读生涯：累计阅读时长、字数、读完本数、节约金额、连续天数与成就徽章。
///
/// 数据全部来自 Rust 引擎的 `stats.lifetime`；引擎不可用或返回失败时
/// 显示中文原因与「重试」按钮，不抛异常。
class AchievementsScreen extends StatefulWidget {
  const AchievementsScreen({super.key, this.bridge});

  final NativeBridge? bridge;

  @override
  State<AchievementsScreen> createState() => _AchievementsScreenState();
}

class _AchievementsScreenState extends State<AchievementsScreen> {
  bool _loading = true;
  String _error = '';
  Map<String, dynamic> _stats = const <String, dynamic>{};
  List<Map<String, dynamic>> _badges = const <Map<String, dynamic>>[];

  bool _filling = false;
  String _fillMsg = '';

  NativeBridge? get _bridge {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null || !bridge.available) return null;
    return bridge;
  }

  @override
  void initState() {
    super.initState();
    if (_bridge == null) {
      setState(() {
        _loading = false;
        _error = '本机引擎未加载（libdailybooks.so），阅读生涯暂时无法显示。';
      });
      return;
    }
    _loadStats();
  }

  Future<void> _loadStats() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    if (_loading) setState(() => _loading = true);
    final Map<String, dynamic> res = await bridge.call('stats.lifetime');
    if (!mounted) return;
    if (res['ok'] == true) {
      final List<Map<String, dynamic>> badges = <Map<String, dynamic>>[
        for (final dynamic raw in _asList(res['achievements']))
          if (raw is Map) Map<String, dynamic>.from(raw),
      ];
      setState(() {
        _stats = res;
        _badges = badges;
        _error = '';
        _loading = false;
      });
    } else {
      setState(() {
        _error = '${res['error'] ?? '读取阅读数据失败'}';
        _loading = false;
      });
    }
  }

  /// 补全书价：给书架里还没有价格的书按书名去当当查一次。
  Future<void> _fillPrices() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null || _filling) return;
    setState(() {
      _filling = true;
      _fillMsg = '';
    });
    final Map<String, dynamic> res =
        await bridge.call('bookshelf.fill_price', <String, dynamic>{'limit': 10});
    if (!mounted) return;
    final String message;
    if (res['ok'] == true) {
      message = '补了 ${_intOf(res['updated'])} 本，失败 ${_intOf(res['failed'])} 本';
      await _loadStats();
    } else {
      message = '补价失败：${res['error'] ?? '未知错误'}';
    }
    if (!mounted) return;
    setState(() {
      _filling = false;
      _fillMsg = message;
    });
  }

  int _intOf(Object? raw) => raw is num ? raw.toInt() : 0;
  double _doubleOf(Object? raw) => raw is num ? raw.toDouble() : 0;
  String _textOf(Object? raw, {String empty = ''}) {
    final String text = raw == null ? '' : '$raw'.trim();
    return text.isEmpty ? empty : text;
  }

  /// 累计时长：X 小时 Y 分。
  String _formatSeconds(int seconds) {
    final int hours = seconds ~/ 3600;
    final int minutes = (seconds ~/ 60) % 60;
    return '$hours 小时 $minutes 分';
  }

  /// 累计字数：万 / 亿 友好格式。
  String _formatWords(int words) {
    if (words >= 100000000) {
      return '${_trimNumber((words / 100000000).toStringAsFixed(2))} 亿字';
    }
    if (words >= 10000) {
      return '${_trimNumber((words / 10000).toStringAsFixed(2))} 万字';
    }
    return '$words 字';
  }

  /// 去掉末尾多余的 0：`123.4600` → `123.46`，`120.0000` → `120`。
  String _trimNumber(String raw) {
    if (!raw.contains('.')) return raw;
    String text = raw.replaceAll(RegExp(r'0+$'), '');
    return text.endsWith('.') ? text.substring(0, text.length - 1) : text;
  }

  /// 解锁时间（Unix 秒）转成本地日期，取不到时留空。
  String _formatUnlockedAt(double unlockedAt) {
    if (unlockedAt <= 0) return '';
    final DateTime time = DateTime.fromMillisecondsSinceEpoch(
      (unlockedAt * 1000).round(),
      isUtc: false,
    );
    return '${time.year}-${time.month.toString().padLeft(2, '0')}-${time.day.toString().padLeft(2, '0')}';
  }

  List<dynamic> _asList(Object? raw) => raw is List ? raw : <dynamic>[];

  // ------------------------------------------------------------ 界面

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('阅读生涯')),
      body: _loading
          ? const Center(child: CircularProgressIndicator(color: kPrimary))
          : _error.isNotEmpty
              ? _buildError()
              : ListView(
                  physics: const AlwaysScrollableScrollPhysics(),
                  padding: const EdgeInsets.fromLTRB(12, 8, 12, 28),
                  children: <Widget>[
                    _buildOverview(),
                    const SizedBox(height: 12),
                    _buildStreak(),
                    const SizedBox(height: 12),
                    _buildBadgeWall(),
                    const SizedBox(height: 14),
                    _buildFillButton(),
                  ],
                ),
    );
  }

  Widget _buildError() {
    return Center(
      child: Padding(
        padding: const EdgeInsets.all(24),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            Icon(Icons.emoji_events_outlined, size: 40, color: kMuted),
            const SizedBox(height: 12),
            Text('阅读生涯暂时不可用',
                style: TextStyle(fontSize: 16, fontWeight: FontWeight.w600, color: kInk)),
            const SizedBox(height: 6),
            Text(_error,
                textAlign: TextAlign.center,
                style: TextStyle(fontSize: 12, color: kMuted, height: 1.5)),
            // 引擎未加载时没有可重试的对象，不显示按钮。
            if (_bridge != null) ...<Widget>[
              const SizedBox(height: 14),
              OutlinedButton.icon(
                onPressed: _loadStats,
                icon: const Icon(Icons.refresh, size: 18),
                label: const Text('重试'),
              ),
            ],
          ],
        ),
      ),
    );
  }

  Widget _buildOverview() {
    return Container(
      padding: const EdgeInsets.fromLTRB(16, 18, 16, 16),
      decoration: BoxDecoration(
        color: kCard,
        borderRadius: BorderRadius.circular(16),
        border: Border.all(color: kLine),
      ),
      child: Column(
        children: <Widget>[
          _bigNumber('累计阅读时长', _formatSeconds(_intOf(_stats['total_seconds']))),
          const SizedBox(height: 14),
          _bigNumber('累计已读字数', _formatWords(_intOf(_stats['words_read']))),
          Divider(height: 18, color: kLine),
          Row(
            children: <Widget>[
              Expanded(
                child: _smallNumber(
                    '读完本数', '${_intOf(_stats['books_finished'])} 本'),
              ),
              Expanded(
                child: _smallNumber(
                    '已节约金额', '¥${_doubleOf(_stats['money_saved']).toStringAsFixed(1)}'),
              ),
            ],
          ),
        ],
      ),
    );
  }

  Widget _bigNumber(String label, String value) {
    return Column(
      children: <Widget>[
        Text(value,
            textAlign: TextAlign.center,
            style: TextStyle(fontSize: 30, fontWeight: FontWeight.w700, color: kPrimary)),
        const SizedBox(height: 4),
        Text(label, style: TextStyle(fontSize: 12, color: kMuted)),
      ],
    );
  }

  Widget _smallNumber(String label, String value) {
    return Column(
      children: <Widget>[
        Text(value,
            textAlign: TextAlign.center,
            style: TextStyle(fontSize: 20, fontWeight: FontWeight.w700, color: kInk)),
        const SizedBox(height: 2),
        Text(label, style: TextStyle(fontSize: 11, color: kMuted)),
      ],
    );
  }

  Widget _buildStreak() {
    final int streak = _intOf(_stats['streak_days']);
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 14),
      decoration: BoxDecoration(
        color: kCard,
        borderRadius: BorderRadius.circular(16),
        border: Border.all(color: kLine),
      ),
      child: Row(
        children: <Widget>[
          const Icon(Icons.local_fire_department, size: 26, color: kPrimary),
          const SizedBox(width: 12),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: <Widget>[
                Text('连续阅读 $streak 天',
                    style:
                        TextStyle(fontSize: 18, fontWeight: FontWeight.w700, color: kInk)),
                const SizedBox(height: 2),
                Text(
                  streak > 0 ? '保持每天翻开一本书，别让火焰灭掉。' : '今天读一会儿，就能点起第一天的火焰。',
                  style: TextStyle(fontSize: 12, color: kMuted, height: 1.5),
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildBadgeWall() {
    final int reading = _intOf(_stats['books_reading']);
    return Container(
      padding: const EdgeInsets.fromLTRB(12, 8, 12, 12),
      decoration: BoxDecoration(
        color: kCard,
        borderRadius: BorderRadius.circular(16),
        border: Border.all(color: kLine),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          Padding(
            padding: const EdgeInsets.fromLTRB(4, 4, 4, 6),
            child: Text('成就徽章（${_badgeCountUnlocked()}/${_badges.length}）· 在读 $reading 本',
                style: TextStyle(fontSize: 12, color: kMuted, letterSpacing: 1)),
          ),
          if (_badges.isEmpty)
            Padding(
              padding: const EdgeInsets.symmetric(vertical: 24),
              child: Text('暂无徽章数据',
                  textAlign: TextAlign.center,
                  style: TextStyle(fontSize: 13, color: kMuted)),
            )
          else
            _buildGrid(),
          const SizedBox(height: 10),
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 4),
            child: Text(
              '字数自 v3.2 起统计，PDF 不计入；已节约金额按豆瓣定价，取不到用当当价，都取不到按 30 元计。',
              style: TextStyle(fontSize: 11, color: kMuted, height: 1.6),
            ),
          ),
        ],
      ),
    );
  }

  int _badgeCountUnlocked() {
    int count = 0;
    for (final Map<String, dynamic> badge in _badges) {
      if (_doubleOf(badge['unlocked_at']) > 0) count++;
    }
    return count;
  }

  Widget _buildGrid() {
    final List<Widget> tiles = <Widget>[];
    for (int i = 0; i < _badges.length; i += 3) {
      final List<Widget> cells = <Widget>[];
      for (int j = i; j < i + 3 && j < _badges.length; j++) {
        cells.add(_buildBadge(_badges[j]));
      }
      while (cells.length < 3) {
        cells.add(const SizedBox.shrink());
      }
      tiles.add(Padding(
        padding: const EdgeInsets.only(bottom: 10),
        child: Row(crossAxisAlignment: CrossAxisAlignment.start, children: cells),
      ));
    }
    return Column(children: tiles);
  }

  Widget _buildBadge(Map<String, dynamic> badge) {
    final String title = _textOf(badge['title'], empty: '未命名徽章');
    final String desc = _textOf(badge['desc']);
    final bool unlocked = _doubleOf(badge['unlocked_at']) > 0;
    final double progress = _doubleOf(badge['progress']);
    final double current = _doubleOf(badge['current']);
    final double target = _doubleOf(badge['target']);
    final Color fill = unlocked ? kPrimary : kMuted;
    return Expanded(
      child: Container(
        margin: const EdgeInsets.symmetric(horizontal: 5),
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 12),
        decoration: BoxDecoration(
          color: unlocked ? kPaper : kCard,
          borderRadius: BorderRadius.circular(14),
          border: Border.all(color: unlocked ? kPrimary : kLine),
        ),
        child: Column(
          children: <Widget>[
            Icon(unlocked ? Icons.emoji_events : Icons.lock_outline,
                size: 34, color: unlocked ? kPrimary : kMuted),
            const SizedBox(height: 6),
            Text(title,
                textAlign: TextAlign.center,
                style: TextStyle(
                    fontSize: 12,
                    fontWeight: FontWeight.w600,
                    color: unlocked ? kInk : kMuted,
                    overflow: TextOverflow.ellipsis)),
            const SizedBox(height: 3),
            if (unlocked)
              Text('解锁于 ${_formatUnlockedAt(_doubleOf(badge['unlocked_at']))}',
                  textAlign: TextAlign.center,
                  style: TextStyle(fontSize: 10, color: kMuted))
            else
              Text(desc.isEmpty ? '尚未解锁' : desc,
                  textAlign: TextAlign.center,
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(fontSize: 10, color: kMuted, height: 1.4)),
            const SizedBox(height: 8),
            if (unlocked)
              ClipRRect(
                borderRadius: BorderRadius.circular(3),
                child: LinearProgressIndicator(
                  value: 1.0,
                  minHeight: 5,
                  backgroundColor: kLine,
                  color: kPrimary,
                ),
              )
            else
              ClipRRect(
                borderRadius: BorderRadius.circular(3),
                child: LinearProgressIndicator(
                  value: progress >= 1 ? 1.0 : progress,
                  minHeight: 5,
                  backgroundColor: kLine,
                  color: fill,
                ),
              ),
            const SizedBox(height: 4),
            Text(
              unlocked
                  ? '已达成'
                  : '${current.toStringAsFixed(0)} / ${target.toStringAsFixed(0)}',
              textAlign: TextAlign.center,
              style: TextStyle(fontSize: 10, color: unlocked ? kPrimary : kMuted),
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildFillButton() {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: <Widget>[
        FilledButton.icon(
          onPressed: _filling ? null : _fillPrices,
          icon: _filling
              ? const SizedBox(
                  width: 16,
                  height: 16,
                  child: CircularProgressIndicator(
                      strokeWidth: 2, color: Colors.white))
              : const Icon(Icons.sell_outlined, size: 18),
          label: Text(_filling ? '补价中…' : '补全书价'),
        ),
        if (_fillMsg.isNotEmpty) ...<Widget>[
          const SizedBox(height: 8),
          Text(_fillMsg,
              textAlign: TextAlign.center,
              style: TextStyle(fontSize: 12, color: kMuted)),
        ],
      ],
    );
  }
}
