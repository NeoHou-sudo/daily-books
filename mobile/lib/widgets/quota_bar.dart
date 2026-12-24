import 'package:flutter/material.dart';

import '../theme/app_theme.dart';

/// 额度条：显示已用 / 总量 / 剩余，以及重置说明。
class QuotaBar extends StatelessWidget {
  const QuotaBar({
    super.key,
    required this.used,
    required this.limit,
    required this.remaining,
    this.resetText = '',
    this.margin = EdgeInsets.zero,
  });

  final int used;
  final int limit;
  final int remaining;
  final String resetText;
  final EdgeInsets margin;

  @override
  Widget build(BuildContext context) {
    final double ratio = limit <= 0
        ? 0.0
        : (used / limit).clamp(0.0, 1.0).toDouble();
    final Color color = remaining <= 0 ? kDanger : kPrimary;

    return Container(
      margin: margin,
      padding: const EdgeInsets.fromLTRB(14, 10, 14, 12),
      decoration: BoxDecoration(
        color: kCard,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: kLine),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          Row(
            children: <Widget>[
              const Icon(Icons.cloud_download_outlined, size: 16, color: kMuted),
              const SizedBox(width: 6),
              const Text(
                'Z-Library 下载额度',
                style: TextStyle(fontSize: 13, color: kMuted),
              ),
              const Spacer(),
              Text(
                limit <= 0 ? '剩余 --' : '剩余 $remaining / $limit',
                style: TextStyle(
                  fontSize: 13,
                  color: color,
                  fontWeight: FontWeight.w600,
                ),
              ),
            ],
          ),
          const SizedBox(height: 8),
          ClipRRect(
            borderRadius: BorderRadius.circular(4),
            child: LinearProgressIndicator(
              minHeight: 6,
              value: ratio,
              backgroundColor: kLine,
              valueColor: AlwaysStoppedAnimation<Color>(color),
            ),
          ),
          if (resetText.isNotEmpty) ...<Widget>[
            const SizedBox(height: 6),
            Text(
              resetText,
              style: const TextStyle(fontSize: 11, color: kMuted),
            ),
          ],
        ],
      ),
    );
  }
}
