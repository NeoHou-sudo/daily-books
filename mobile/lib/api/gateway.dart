import 'models.dart';

/// 书单客户端接口：远端 HTTP（ApiClient）与本地离线引擎（LocalClient）共用。
///
/// 页面只依赖这个接口，不再关心数据来自服务器还是手机本地。
abstract class BooksGateway {
  String get baseUrl;
  bool get isLocal => false;

  Future<AuthStatus> authStatus();
  Future<void> login(String password);
  Future<void> setup(String password);
  Future<void> logout();

  Future<List<Book>> todayBooks({int? count});
  Future<List<Book>> reshuffleBooks({int? count});
  Future<Quota> quota();
  Future<DownloadStart> startDownload(List<String> titles);
  Future<DownloadJob> downloadJob(String jobId);

  Future<List<TagCount>> catalogTags();
  Future<CatalogPage> catalog({
    String tag = '',
    String query = '',
    int page = 1,
    int pageSize = 24,
    String format = '',
  });

  Future<Map<String, dynamic>> settings();
  Future<void> updateSettings(Map<String, dynamic> values);

  /// 喜欢 / 不感兴趣（会更新本地口味模型，踩后自动补位）。
  Future<Map<String, dynamic>> feedback(String title, String verdict);
}
