import 'package:daily_books/tts/tts_service.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('定时关闭计时', () {
    test('未开启时没有剩余时间、文字为空', () {
      final SleepTimer timer = SleepTimer();
      expect(timer.remaining, isNull);
      expect(timer.text, '');
      expect(timer.isRunning, isFalse);
    });

    test('开始计时后剩余时间与状态正确', () {
      final SleepTimer timer = SleepTimer();
      timer.start(const Duration(minutes: 30));
      expect(timer.isRunning, isTrue);
      expect(timer.remaining, isNotNull);
      // 真时钟下两次取时会有毫秒差，所以按「接近 30 分钟」断言。
      expect(timer.remaining!.inMinutes, inInclusiveRange(29, 30));
      expect(timer.text, '30 分钟后自动停止');
    });

    test('到点会触发停止动作', () async {
      var fired = false;
      final SleepTimer timer = SleepTimer(onFire: () => fired = true);
      timer.start(const Duration(milliseconds: 20));
      await Future<void>.delayed(const Duration(milliseconds: 80));
      expect(fired, isTrue, reason: '到点应自动调用停止');
      expect(timer.isRunning, isFalse);
      expect(timer.remaining, isNull);
    });

    test('cancel 后不再触发，也不再有剩余时间', () async {
      var fired = false;
      final SleepTimer timer = SleepTimer(onFire: () => fired = true);
      timer.start(const Duration(milliseconds: 30));
      timer.cancel();
      expect(timer.isRunning, isFalse);
      expect(timer.remaining, isNull);
      expect(timer.text, isEmpty);
      await Future<void>.delayed(const Duration(milliseconds: 60));
      expect(fired, isFalse, reason: '取消后不应再触发');
    });

    test('零时长等于取消定时', () {
      var fired = false;
      final SleepTimer timer = SleepTimer(onFire: () => fired = true);
      timer.start(Duration.zero);
      expect(timer.isRunning, isFalse);
      timer.start(const Duration(seconds: -5));
      expect(timer.isRunning, isFalse);
      expect(fired, isFalse);
    });

    test('重新开计时会覆盖上一次（不会触发两次）', () async {
      var count = 0;
      final SleepTimer timer = SleepTimer(onFire: () => count++);
      timer.start(const Duration(milliseconds: 20));
      timer.start(const Duration(milliseconds: 60));
      await Future<void>.delayed(const Duration(milliseconds: 100));
      expect(count, 1, reason: '只应按最后一次设定触发一次');
    });

    test('注入的假时钟决定剩余时间（确定性断言）', () {
      final DateTime now = DateTime(2026, 12, 26, 20, 0, 0);
      var current = now;
      final SleepTimer timer = SleepTimer(clock: () => current);
      timer.start(const Duration(minutes: 28));
      expect(timer.text, '28 分钟后自动停止');
      current = now.add(const Duration(minutes: 5));
      expect(timer.text, '23 分钟后自动停止');
    });

    test('剩余不足一分钟时给出「即将停止」提示', () {
      final DateTime now = DateTime(2026, 12, 26, 20, 0, 0);
      var current = now;
      final SleepTimer timer = SleepTimer(clock: () => current);
      timer.start(const Duration(seconds: 30));
      current = now.add(const Duration(seconds: 25));
      expect(timer.text, '即将自动停止朗读');
    });
  });
}