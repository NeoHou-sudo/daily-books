import 'package:flutter/material.dart';

import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';

/// 大模型服务商：列表、新增 / 编辑、启用停用、删除、测试连接。
///
/// 只展示 Key 掩码（key_mask），从不显示明文；编辑时 API Key 留空表示不修改。
class LlmScreen extends StatefulWidget {
  const LlmScreen({super.key, this.bridge});

  final NativeBridge? bridge;

  @override
  State<LlmScreen> createState() => _LlmScreenState();
}

class _LlmScreenState extends State<LlmScreen> {
  bool _loading = true;
  String _loadError = '';
  bool _saving = false;
  bool _busy = false;

  List<Map<String, dynamic>> _providers = const <Map<String, dynamic>>[];
  String _testingId = '';
  final Map<int, String> _testResults = <int, String>{};
  final Map<int, bool> _testOk = <int, bool>{};

  NativeBridge? get _bridge {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null || !bridge.available) return null;
    return bridge;
  }

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    final NativeBridge? bridge = _bridge;
    setState(() {
      _loading = true;
      _loadError = '';
    });
    if (bridge == null) {
      setState(() => _loading = false);
      return;
    }
    final Map<String, dynamic> res = await bridge.call('llm.providers');
    if (!mounted) return;
    setState(() {
      _loading = false;
      if (res['ok'] != true) {
        _loadError = '${res['error'] ?? '读取服务商列表失败'}';
        return;
      }
      final Object? raw = res['providers'];
      _providers = raw is List
          ? raw
              .whereType<Map>()
              .map((Map e) => Map<String, dynamic>.from(e))
              .toList()
          : <Map<String, dynamic>>[];
    });
  }

  int _idOf(Map<String, dynamic> provider) {
    final Object? raw = provider['id'];
    if (raw is int) return raw;
    if (raw is num) return raw.toInt();
    return int.tryParse('${raw ?? ''}') ?? 0;
  }

  String _text(Object? raw) => '${raw ?? ''}';

  String _kindLabel(Map<String, dynamic> provider) =>
      _text(provider['kind']) == 'anthropic' ? 'Anthropic' : 'OpenAI 兼容';

  void _notify(String message) => _showSnack(message);

  void _showSnack(String message) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(message)));
  }

  // ------------------------------------------------------------ 新增 / 编辑

  Future<void> _openEditor({Map<String, dynamic>? provider}) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null || _saving) return;
    final Map<String, dynamic>? editing = provider;
    final bool isEdit = editing != null;
    final Map<String, dynamic> source = editing ?? const <String, dynamic>{};
    final int id = isEdit ? _idOf(source) : 0;
    final String name = isEdit ? _text(source['name']) : '';
    final String kind =
        isEdit && _text(source['kind']).isNotEmpty ? _text(source['kind']) : 'openai';
    final String baseUrl = isEdit ? _text(source['base_url']) : '';
    final String model = isEdit ? _text(source['model']) : '';
    final bool enabled = isEdit
        ? source['enabled'] == true
        : _providers
              .where((Map<String, dynamic> item) => item['enabled'] == true)
              .isEmpty;
    final bool hasKey = isEdit ? source['has_key'] == true : false;
    final String keyMask = isEdit ? _text(source['key_mask']) : '';

    final Map<String, Object?>? result = await _showProviderDialog(
      isEdit: isEdit,
      id: id,
      name: name,
      kind: kind,
      baseUrl: baseUrl,
      model: model,
      enabled: enabled,
      hasKey: hasKey,
      keyMask: keyMask,
    );
    if (result == null || !mounted) return;
    setState(() => _saving = true);
    final Map<String, dynamic> params = <String, dynamic>{
      'name': '${result['name']}',
      'kind': '${result['kind']}',
      'base_url': '${result['base_url']}',
      'model': '${result['model']}',
      'api_key': '${result['api_key']}',
      'enabled': result['enabled'] == true,
    };
    if (isEdit) params['id'] = id;
    final Map<String, dynamic> res =
        await bridge.call('llm.provider.save', params);
    if (!mounted) return;
    setState(() => _saving = false);
    if (res['ok'] != true) {
      _notify('${res['error'] ?? '保存失败'}');
      return;
    }
    _showSnack('服务商已保存');
    await _load();
  }

  Future<Map<String, Object?>?> _showProviderDialog({
    required bool isEdit,
    required int id,
    required String name,
    required String kind,
    required String baseUrl,
    required String model,
    required bool enabled,
    required bool hasKey,
    required String keyMask,
  }) {
    final TextEditingController nameController =
        TextEditingController(text: name);
    final TextEditingController urlController = TextEditingController(text: baseUrl);
    final TextEditingController modelController = TextEditingController(text: model);
    final TextEditingController keyController = TextEditingController();
    String kindValue = kind;
    bool enabledValue = enabled;
    String errorText = '';

    return showDialog<Map<String, Object?>>(
      context: context,
      builder: (BuildContext dialogContext) {
        return StatefulBuilder(
          builder: (BuildContext dialogContext, StateSetter setDialog) =>
              AlertDialog(
            title: Text(isEdit ? '编辑服务商：$name' : '新增服务商'),
            content: SingleChildScrollView(
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.start,
                children: <Widget>[
                  TextField(
                    controller: nameController,
                    style: const TextStyle(fontSize: 13),
                    decoration: const InputDecoration(
                      labelText: '名称',
                      hintText: '例如：DeepSeek / 本地 Ollama',
                      isDense: true,
                    ),
                  ),
                  const SizedBox(height: 8),
                  DropdownButtonFormField<String>(
                    initialValue: kindValue,
                    decoration: const InputDecoration(
                      labelText: '接口类型',
                      isDense: true,
                      border: OutlineInputBorder(),
                    ),
                    items: const <DropdownMenuItem<String>>[
                      DropdownMenuItem<String>(
                        value: 'openai',
                        child: Text('OpenAI 兼容（/chat/completions）'),
                      ),
                      DropdownMenuItem<String>(
                        value: 'anthropic',
                        child: Text('Anthropic（/v1/messages）'),
                      ),
                    ],
                    onChanged: (String? value) {
                      if (value != null) setDialog(() => kindValue = value);
                    },
                  ),
                  const SizedBox(height: 8),
                  TextField(
                    controller: urlController,
                    style: const TextStyle(fontSize: 13),
                    decoration: const InputDecoration(
                      labelText: '接口地址 base_url',
                      hintText: 'https://api.deepseek.com/v1',
                      isDense: true,
                    ),
                  ),
                  const SizedBox(height: 8),
                  TextField(
                    controller: modelController,
                    style: const TextStyle(fontSize: 13),
                    decoration: const InputDecoration(
                      labelText: '模型名 model',
                      hintText: 'deepseek-chat',
                      isDense: true,
                    ),
                  ),
                  const SizedBox(height: 8),
                  TextField(
                    controller: keyController,
                    obscureText: true,
                    style: const TextStyle(fontSize: 13),
                    decoration: InputDecoration(
                      labelText: 'API Key',
                      hintText: isEdit && hasKey
                          ? '已保存（$keyMask），留空保留原 Key'
                          : 'sk-…（本地服务可留空）',
                      isDense: true,
                    ),
                  ),
                  const SizedBox(height: 6),
                  Text(
                    isEdit
                        ? '留空表示保留原来的 Key；填写新值会覆盖。'
                        : 'Key 加密保存在本机，不会明文显示。',
                    style: TextStyle(fontSize: 11, color: kMuted, height: 1.4),
                  ),
                  SwitchListTile(
                    contentPadding: EdgeInsets.zero,
                    dense: true,
                    title: const Text('保存后立即启用'),
                    value: enabledValue,
                    onChanged: (bool value) => setDialog(() => enabledValue = value),
                  ),
                  if (errorText.isNotEmpty)
                    Text(errorText,
                        style:
                            const TextStyle(fontSize: 12, color: kDanger, height: 1.4)),
                ],
              ),
            ),
            actions: <Widget>[
              TextButton(
                onPressed: () => Navigator.of(dialogContext).pop(),
                child: const Text('取消'),
              ),
              FilledButton(
                style: FilledButton.styleFrom(backgroundColor: kPrimary),
                onPressed: () {
                  final String n = nameController.text.trim();
                  final String u = urlController.text.trim();
                  final String m = modelController.text.trim();
                  String message = '';
                  if (n.isEmpty) {
                    message = '请填写服务商名称';
                  } else if (u.isEmpty) {
                    message = '请填写接口地址 base_url';
                  } else if (!(u.startsWith('http://') || u.startsWith('https://'))) {
                    message = '接口地址需以 http:// 或 https:// 开头';
                  } else if (m.isEmpty) {
                    message = '请填写模型名称 model';
                  }
                  if (message.isNotEmpty) {
                    setDialog(() => errorText = message);
                    return;
                  }
                  Navigator.of(dialogContext).pop(<String, Object?>{
                    'name': n,
                    'kind': kindValue,
                    'base_url': u,
                    'model': m,
                    'api_key': keyController.text,
                    'enabled': enabledValue,
                  });
                },
                child: const Text('保存服务商'),
              ),
            ],
          ),
        );
      },
    ).whenComplete(() {
      nameController.dispose();
      urlController.dispose();
      modelController.dispose();
      keyController.dispose();
    });
  }

  // ------------------------------------------------------------ 删除

  Future<void> _delete(Map<String, dynamic> provider) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null || _busy) return;
    final int id = _idOf(provider);
    final String name = _text(provider['name']);
    final bool? confirmed = await showDialog<bool>(
      context: context,
      builder: (BuildContext dialogContext) => AlertDialog(
        title: const Text('删除大模型服务商'),
        content: Text(
            '确定删除服务商「${name.isEmpty ? id : name}」吗？删除后其 API Key 也会一并移除。'),
        actions: <Widget>[
          TextButton(
            onPressed: () => Navigator.of(dialogContext).pop(false),
            child: const Text('取消'),
          ),
          TextButton(
            onPressed: () => Navigator.of(dialogContext).pop(true),
            child: const Text('删除'),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;
    setState(() {
      _busy = true;
    });
    final Map<String, dynamic> res =
        await bridge.call('llm.provider.delete', <String, dynamic>{'id': id});
    if (!mounted) return;
    setState(() {
      _busy = false;
    });
    if (res['ok'] != true) {
      _notify('${res['error'] ?? '删除失败'}');
      return;
    }
    _testResults.remove(id);
    _testOk.remove(id);
    _showSnack('服务商已删除');
    await _load();
  }

  // ------------------------------------------------------------ 启用 / 测试

  Future<void> _toggle(Map<String, dynamic> provider) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null || _busy) return;
    final int id = _idOf(provider);
    final bool next = provider['enabled'] != true;
    setState(() {
      _busy = true;
    });
    final Map<String, dynamic> res = await bridge
        .call('llm.provider.toggle', <String, dynamic>{'id': id, 'enabled': next});
    if (!mounted) return;
    setState(() {
      _busy = false;
    });
    if (res['ok'] != true) {
      _notify('${res['error'] ?? '切换状态失败'}');
      return;
    }
    _showSnack(next ? '服务商已启用' : '服务商已停用');
    await _load();
  }

  Future<void> _test(Map<String, dynamic> provider) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null || _testingId.isNotEmpty || _busy) return;
    final int id = _idOf(provider);
    setState(() {
      _testingId = '$id';
      _testResults.remove(id);
      _testOk.remove(id);
    });
    final Map<String, dynamic> res =
        await bridge.call('llm.provider.test', <String, dynamic>{'id': id});
    if (!mounted) return;
    setState(() {
      _testingId = '';
      if (res['ok'] == true) {
        final double? elapsed = res['elapsed'] is num ? (res['elapsed'] as num).toDouble() : null;
        final String reply = _text(res['reply']);
        final String model = _text(res['model']);
        _testOk[id] = true;
        _testResults[id] = '测试通过 · 模型 ${model.isEmpty ? '—' : model}'
            '${elapsed == null ? '' : ' · 耗时 ${elapsed.toStringAsFixed(2)}s'}'
            '${reply.isEmpty ? '' : ' · 回复：$reply'}';
      } else {
        _testOk[id] = false;
        _testResults[id] = '测试失败：${res['error'] ?? '未知错误'}';
      }
    });
  }

  // ------------------------------------------------------------ 视图

  @override
  Widget build(BuildContext context) {
    final NativeBridge? bridge = _bridge;
    final int enabledCount =
        _providers.where((Map<String, dynamic> p) => p['enabled'] == true).length;
    return Scaffold(
      appBar: AppBar(
        title: const Text('大模型'),
        actions: <Widget>[
          IconButton(
            onPressed: _loading || _busy || _saving ? null : _load,
            tooltip: '刷新',
            icon: const Icon(Icons.refresh),
          ),
          IconButton(
            onPressed: bridge == null || _busy || _saving ? null : () => _openEditor(),
            tooltip: '新增服务商',
            icon: const Icon(Icons.add),
          ),
        ],
      ),
      body: ListView(
        padding: const EdgeInsets.fromLTRB(12, 8, 12, 28),
        children: <Widget>[
          Container(
            padding: const EdgeInsets.all(12),
            decoration: BoxDecoration(
              color: kPaper,
              borderRadius: BorderRadius.circular(12),
              border: Border.all(color: kLine),
            ),
            child: Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: <Widget>[
                Icon(Icons.auto_awesome, size: 18, color: kPrimary),
                const SizedBox(width: 8),
                Expanded(
                  child: Text(
                    '配置后，推荐页的推荐理由会由大模型生成；未配置时使用模板文案。'
                    '共 ${_providers.length} 个服务商，已启用 $enabledCount 个。',
                    style: TextStyle(fontSize: 12, color: kInk, height: 1.6),
                  ),
                ),
              ],
            ),
          ),
          if (bridge == null) _engineNote(),
          if (_loading)
            const Padding(
              padding: EdgeInsets.symmetric(vertical: 20),
              child: Center(child: CircularProgressIndicator(color: kPrimary)),
            ),
          if (_loadError.isNotEmpty) ...<Widget>[
            _errorBox(_loadError),
            const SizedBox(height: 12),
          ],
          if (!_loading && _providers.isEmpty && _loadError.isEmpty)
            _emptyCard(),
          ..._providers.map(_providerCard),
          const SizedBox(height: 4),
          Text(
            'API Key 加密保存在本机，列表里只显示掩码；也可以配置本地服务（如 Ollama），无需 Key。',
            style: TextStyle(fontSize: 11, color: kMuted, height: 1.5),
          ),
        ],
      ),
    );
  }

  Widget _engineNote() {
    return Padding(
      padding: const EdgeInsets.only(bottom: 12),
      child: Container(
        padding: const EdgeInsets.all(12),
        decoration: BoxDecoration(
          color: kPaper,
          borderRadius: BorderRadius.circular(10),
          border: Border.all(color: kLine),
        ),
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            Icon(Icons.memory, size: 18, color: kMuted),
            const SizedBox(width: 8),
            Expanded(
              child: Text(
                '需要本机引擎：当前未加载 libdailybooks.so，大模型配置暂不可用。',
                style: TextStyle(fontSize: 12, color: kMuted, height: 1.5),
              ),
            ),
          ],
        ),
      ),
    );
  }

  Widget _emptyCard() {
    return Container(
      padding: const EdgeInsets.all(20),
      decoration: BoxDecoration(
        color: kCard,
        borderRadius: BorderRadius.circular(16),
        border: Border.all(color: kLine),
      ),
      child: Column(
        children: <Widget>[
          Icon(Icons.cloud_off_outlined, size: 34, color: kMuted),
          const SizedBox(height: 8),
          Text('还没有配置大模型服务商',
              style: TextStyle(fontSize: 14, color: kInk)),
          const SizedBox(height: 4),
          Text(
            '添加 OpenAI 兼容或 Anthropic 服务商后，可用它补充推荐理由。',
            style: TextStyle(fontSize: 12, color: kMuted, height: 1.5),
            textAlign: TextAlign.center,
          ),
          const SizedBox(height: 12),
          FilledButton.icon(
            onPressed: _busy || _saving ? null : () => _openEditor(),
            style: FilledButton.styleFrom(backgroundColor: kPrimary),
            icon: const Icon(Icons.add, size: 17),
            label: const Text('新增服务商'),
          ),
        ],
      ),
    );
  }

  Widget _providerCard(Map<String, dynamic> provider) {
    final int id = _idOf(provider);
    final String name = _text(provider['name']);
    final String model = _text(provider['model']);
    final String baseUrl = _text(provider['base_url']);
    final String keyMask = _text(provider['key_mask']);
    final bool enabled = provider['enabled'] == true;
    final bool hasKey = provider['has_key'] == true;
    final bool testing = _testingId == '$id';
    final String? testText = _testResults[id];

    return Container(
      margin: const EdgeInsets.only(bottom: 12),
      padding: const EdgeInsets.fromLTRB(14, 10, 14, 10),
      decoration: BoxDecoration(
        color: kCard,
        borderRadius: BorderRadius.circular(16),
        border: Border.all(color: kLine),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          Row(
            children: <Widget>[
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: <Widget>[
                    Text(
                      name.isEmpty ? '未命名服务商' : name,
                      style: TextStyle(
                          fontSize: 14, color: kInk, fontWeight: FontWeight.w600),
                    ),
                    const SizedBox(height: 3),
                    Wrap(
                      spacing: 6,
                      runSpacing: 4,
                      children: <Widget>[
                        _badge(_kindLabel(provider), kMuted),
                        _pill(enabled ? '已启用' : '已停用', enabled),
                        _badge(hasKey ? 'Key $keyMask' : '未设置 Key',
                            hasKey ? kSuccess : kMuted),
                      ],
                    ),
                    const SizedBox(height: 4),
                    Text(
                      '模型 $model · $baseUrl',
                      style: TextStyle(fontSize: 11, color: kMuted, height: 1.4),
                    ),
                  ],
                ),
              ),
              Switch(
                value: enabled,
                onChanged: _busy ? null : (bool _) => _toggle(provider),
                activeColor: kPrimary,
              ),
            ],
          ),
          if (testing)
            const Padding(
              padding: EdgeInsets.only(top: 8),
              child: LinearProgressIndicator(color: kPrimary),
            ),
          if (testText != null) ...<Widget>[
            const SizedBox(height: 8),
            Text(
              testText,
              style: TextStyle(
                fontSize: 12,
                color: _testOk[id] == true ? kSuccess : kDanger,
                height: 1.4,
              ),
            ),
          ],
          const SizedBox(height: 6),
          Row(
            children: <Widget>[
              OutlinedButton.icon(
                onPressed: (_testingId.isNotEmpty || _busy || _saving)
                    ? null
                    : () => _test(provider),
                icon: const Icon(Icons.wifi_tethering, size: 16),
                label: const Text('测试连接'),
              ),
              const SizedBox(width: 6),
              OutlinedButton.icon(
                onPressed: _busy || _saving ? null : () => _openEditor(provider: provider),
                icon: const Icon(Icons.edit_outlined, size: 16),
                label: const Text('编辑'),
              ),
              const SizedBox(width: 6),
              TextButton.icon(
                onPressed: _busy || _saving ? null : () => _delete(provider),
                style: TextButton.styleFrom(foregroundColor: kDanger),
                icon: const Icon(Icons.delete_outline, size: 16),
                label: const Text('删除'),
              ),
            ],
          ),
        ],
      ),
    );
  }

  Widget _badge(String text, Color color) {
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
      decoration: BoxDecoration(
        color: kPaper,
        borderRadius: BorderRadius.circular(999),
        border: Border.all(color: kLine),
      ),
      child: Text(text, style: TextStyle(fontSize: 11, color: color)),
    );
  }

  Widget _pill(String text, bool on) {
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
      decoration: BoxDecoration(
        color: on ? const Color(0xFFE4EFE2) : kPaper,
        borderRadius: BorderRadius.circular(999),
        border: Border.all(color: on ? kSuccess : kLine),
      ),
      child: Text(text,
          style: TextStyle(fontSize: 11, color: on ? kSuccess : kMuted)),
    );
  }

  Widget _errorBox(String message) {
    return Container(
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: const Color(0xFFF7E3DF),
        borderRadius: BorderRadius.circular(12),
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          const Icon(Icons.error_outline, size: 18, color: kDanger),
          const SizedBox(width: 8),
          Expanded(
            child: Text(message,
                style: const TextStyle(fontSize: 12, color: kDanger, height: 1.5)),
          ),
        ],
      ),
    );
  }
}