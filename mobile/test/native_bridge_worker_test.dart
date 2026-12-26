import 'package:flutter_test/flutter_test.dart';
import 'package:daily_books/rust/native_bridge.dart';

void main() {
  test('后台工作线程能启动并完成一次请求往返（修复前会因重复监听而启动失败）', () async {
    // 没有 libdailybooks.so 时 worker 回 {ok:false}，但「能收发消息」本身就说明
    // 消息通道没有被重复监听 —— 这是 v3.1.1 闪退的根因（worker 起不来 → 退回同步调用）。
    final bool ok = await NativeBridge.debugWorkerRoundTrip();
    expect(ok, isTrue);
  });
}
