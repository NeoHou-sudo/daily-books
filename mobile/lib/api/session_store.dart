import 'package:shared_preferences/shared_preferences.dart';

/// 本地保存后端地址与会话 Cookie。
///
/// Cookie 由服务端以 HttpOnly Set-Cookie 下发，但 Android 的 http 包不会自动
/// 保存 Cookie，所以这里手动持久化，下次启动时带上。
class SessionStore {
  static const String _baseUrlKey = 'backend_base_url';
  static const String _cookieKey = 'backend_session_cookie';

  Future<String?> loadBaseUrl() async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    return prefs.getString(_baseUrlKey);
  }

  Future<void> saveBaseUrl(String value) async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    await prefs.setString(_baseUrlKey, value);
  }

  Future<String?> loadCookie() async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    return prefs.getString(_cookieKey);
  }

  Future<void> saveCookie(String? value) async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    if (value == null || value.isEmpty) {
      await prefs.remove(_cookieKey);
    } else {
      await prefs.setString(_cookieKey, value);
    }
  }

  Future<void> clearCookie() => saveCookie(null);
}
