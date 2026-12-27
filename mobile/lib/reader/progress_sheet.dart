/// 阅读进度底部弹层：页码 / 百分比 / 时间 / 电量。
///
/// 电量来自原生 `MethodChannel("dailybooks/battery")`（阅读页每 60 秒刷新一次）；
/// 取不到时 [ReaderProgressInfo.battery] 为 `null`，电量分支整个不显示
/// （不显示假数字）。
library;

import 'package:flutter/material.dart';

import 'reader_theme.dart';

/// 进度信息（调用方算好，本组件只负责展示）。
class ReaderProgressInfo {
  const ReaderProgressInfo({
    required this.currentPage,
    required this.totalPages,
    required this.percent,
    required this.chapterLabel,
    required this.time,
    required this.battery,
  });

  /// 当前页（1 起）。
  final int currentPage;

  /// 总页数（0 = 未知，此时只显示百分比）。
  final int totalPages;

  /// 0.0–1.0。
  final double percent;

  /// 当前章节名（或「全书」）。
  final String chapterLabel;

  /// 当前时间（如 `20:41`）。
  final String time;

  /// 电量 0.0–1.0；`null` 表示取不到，不显示。
  final double? battery;
}

/// 打开进度弹层；[onSeek] 接收 0.0–1.0 的整体进度，返回 false 表示不允许跳转。
Future<void> showProgressSheet(
  BuildContext context, {
  required ReaderProgressInfo info,
  required ReaderPalette palette,
  required void Function(double) onSeek,
}) {
  return showModalBottomSheet<void>(
    context: context,
    backgroundColor: palette.panel,
    shape: const RoundedRectangleBorder(
      borderRadius: BorderRadius.vertical(top: Radius.circular(16)),
    ),
    builder: (BuildContext ctx) => _ProgressSheet(info: info, palette: palette, onSeek: onSeek),
  );
}

class _ProgressSheet extends StatefulWidget {
  const _ProgressSheet({required this.info, required this.palette, required this.onSeek});

  final ReaderProgressInfo info;
  final ReaderPalette palette;
  final void Function(double) onSeek;

  @override
  State<_ProgressSheet> createState() => _ProgressSheetState();
}

class _ProgressSheetState extends State<_ProgressSheet> {
  ReaderPalette get _palette => widget.palette;
  Color get _ink => _palette.foreground;
  Color get _muted => _palette.muted;
  Color get _line => _palette.border;
  Color get _surface => _palette.background;

  int get _page => widget.info.currentPage;
  int get _total => widget.info.totalPages;
  double get _percent => widget.info.percent;

  @override
  Widget build(BuildContext context) {
    final double bottom = MediaQuery.of(context).padding.bottom;
    return Padding(
      padding: EdgeInsets.fromLTRB(20, 10, 20, 18 + bottom),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: <Widget>[
          Center(
            child: Container(
              width: 38,
              height: 4,
              decoration: BoxDecoration(
                color: _line,
                borderRadius: BorderRadius.circular(2),
              ),
            ),
          ),
          const SizedBox(height: 16),
          Text(
            widget.info.chapterLabel,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            textAlign: TextAlign.center,
            style: TextStyle(fontSize: 15, fontWeight: FontWeight.w700, color: _ink),
          ),
          const SizedBox(height: 10),
          _statusRow(),
          const SizedBox(height: 18),
          Slider(
            value: _percent.clamp(0.0, 1.0),
            min: 0,
            max: 1,
            divisions: 100,
            onChanged: (double v) {
              widget.onSeek(v);
            },
          ),
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 4),
            child: Row(
              children: <Widget>[
                Text('0%', style: TextStyle(fontSize: 11, color: _muted)),
                const Spacer(),
                Text(
                  _pageLabel(),
                  textAlign: TextAlign.center,
                  style: TextStyle(fontSize: 13, color: _ink, fontWeight: FontWeight.w600),
                ),
                const Spacer(),
                Text('${(_percent * 100).round()}%',
                    style: TextStyle(fontSize: 11, color: _muted)),
              ],
            ),
          ),
          const SizedBox(height: 6),
          Row(
            mainAxisAlignment: MainAxisAlignment.center,
            children: <Widget>[
              _stat('时间', widget.info.time),
              if (widget.info.battery != null)
                _stat(
                  '电量',
                  '${(widget.info.battery! * 100).round()}%',
                ),
              TextButton(
                onPressed: () => Navigator.of(context).pop(),
                child: Text('关闭', style: TextStyle(color: _muted, fontSize: 13)),
              ),
            ],
          ),
        ],
      ),
    );
  }

  Widget _statusRow() {
    final List<Widget> chips = <Widget>[
      _chip(_pageLabel()),
      _chip('${(_percent * 100).round()}%'),
      _chip(widget.info.time),
      if (widget.info.battery != null)
        _chip('${(widget.info.battery! * 100).round()}%'),
    ];
    return Wrap(
      alignment: WrapAlignment.center,
      spacing: 8,
      runSpacing: 8,
      children: chips,
    );
  }

  Widget _chip(String text) {
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
      decoration: BoxDecoration(
        color: _surface,
        borderRadius: BorderRadius.circular(8),
        border: Border.all(color: _line),
      ),
      child: Text(text, style: TextStyle(fontSize: 12, color: _ink)),
    );
  }

  Widget _stat(String label, String value) {
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 12),
      child: Column(
        children: <Widget>[
          Text(value, style: TextStyle(fontSize: 13, color: _ink, fontWeight: FontWeight.w600)),
          const SizedBox(height: 2),
          Text(label, style: TextStyle(fontSize: 10.5, color: _muted)),
        ],
      ),
    );
  }

  String _pageLabel() => _total > 0 ? '第 $_page / $_total 页' : '第 $_page 页';
}