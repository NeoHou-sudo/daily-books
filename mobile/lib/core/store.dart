/// 本地状态持久化：一个 JSON 文件；原子写入（临时文件 + rename）。
library;

import 'dart:convert';
import 'dart:io';

abstract class StateStore {
  Map<String, dynamic>? load();
  void save(Map<String, dynamic> state);
}

class FileStateStore implements StateStore {
  FileStateStore(this.file);
  final File file;

  @override
  Map<String, dynamic>? load() {
    try {
      if (!file.existsSync()) return null;
      final String text = file.readAsStringSync();
      if (text.trim().isEmpty) return null;
      final Object? decoded = jsonDecode(text);
      return decoded is Map<String, dynamic> ? decoded : null;
    } catch (_) {
      return null;
    }
  }

  @override
  void save(Map<String, dynamic> state) {
    try {
      file.parent.createSync(recursive: true);
      final File tmp = File('${file.path}.tmp');
      tmp.writeAsStringSync(jsonEncode(state), flush: true);
      if (file.existsSync()) file.deleteSync();
      tmp.renameSync(file.path);
    } catch (_) {
      // 磁盘写失败不影响内存里的使用（下次启动可能丢最新改动，但不崩）。
    }
  }
}

class MemoryStateStore implements StateStore {
  Map<String, dynamic>? _state;
  @override
  Map<String, dynamic>? load() => _state == null ? null : jsonDecode(jsonEncode(_state!)) as Map<String, dynamic>;
  @override
  void save(Map<String, dynamic> state) {
    _state = jsonDecode(jsonEncode(state)) as Map<String, dynamic>;
  }
}
