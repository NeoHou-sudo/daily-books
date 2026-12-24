# 每日书单 · Android 客户端

这是 [Daily Books](../) 后端的 **Flutter 远程客户端**（Android 原生 App，Material 3，暖纸色主题）。

## 先搞清楚一件事：下载发生在后端机器上

这个 App **不是**一个能独立下载电子书的 App，它只是后端的一个远程界面：

```
┌──────────────┐    HTTP/JSON    ┌────────────────────────────┐   Playwright   ┌────────────┐
│ 手机 App     │ ──────────────► │ 你的电脑 / NAS 上的后端     │ ─────────────► │ Z-Library  │
│ (本工程)     │ ◄────────────── │ Python + FastAPI + 浏览器   │                └────────────┘
└──────────────┘   进度 / 结果   └────────────┬───────────────┘
                                              │ 文件写到这里
                                              ▼
                                 后端机器的下载目录（默认 ~/Downloads）
```

- App 只负责：配置后端地址、登录、浏览书单、勾选、看线上书库、看额度、看下载进度。
- **真正的登录与下载由后端那台机器上的 Python + Playwright 完成**，文件落在后端机器的下载目录里。
- 手机端不保存、也不接收电子书文件；它只显示"哪本书下载成功/失败、文件名是什么"。

因此使用前你需要先在电脑/NAS 上把后端跑起来（见根目录 README），并保证手机和那台机器在同一个局域网。

## 功能与对应接口

| 页面 | 功能 | 调用的接口 |
|---|---|---|
| 连接页 `lib/screens/connect_screen.dart` | 填后端地址、测试连通性、登录（首次自动初始化） | `GET /api/auth/status`、`POST /api/auth/login`、`POST /api/auth/setup` |
| 今日书单 `lib/screens/booklist_screen.dart` | 下拉刷新、多选/全选/反选、下载、轮询进度、每本状态徽标、额度条 | `GET /api/books/today`、`GET /api/zlib/quota`、`POST /api/download`、`GET /api/download/{job_id}` |
| 线上书库 `lib/screens/catalog_screen.dart` | 横向标签筛选、搜索、分页、书籍卡片、复制 Z-Library 链接 | `GET /api/catalog/tags`、`GET /api/catalog` |
| 设置 `lib/screens/settings_screen.dart` | 修改后端地址、查看剩余额度、每日推荐本数、退出登录 | `GET /api/zlib/quota`、`GET /api/settings`、`PUT /api/settings`、`POST /api/auth/logout` |

接口契约以 [`docs/API.md`](../docs/API.md) 为准。

## 目录结构

```
mobile/
├── pubspec.yaml                 # 仅依赖 http + shared_preferences
├── analysis_options.yaml
├── lib/
│   ├── main.dart                # 入口 + 启动路由（连接页 / 主框架）
│   ├── api/
│   │   ├── api_client.dart      # baseUrl、Cookie 会话、统一错误解析
│   │   ├── models.dart          # Book / CatalogBook / Quota / DownloadJob / DownloadResult
│   │   └── session_store.dart   # shared_preferences 持久化地址与 Cookie
│   ├── screens/
│   │   ├── connect_screen.dart
│   │   ├── home_shell.dart      # 底部三标签
│   │   ├── booklist_screen.dart
│   │   ├── catalog_screen.dart
│   │   └── settings_screen.dart
│   ├── widgets/
│   │   ├── book_card.dart       # 书籍卡片 + 状态徽标
│   │   ├── quota_bar.dart       # 额度条
│   │   ├── tag_chip.dart        # 标签 chip
│   │   └── info_pill.dart
│   └── theme/app_theme.dart     # 暖纸色主题
└── android/                     # 手写的最小 Android 工程（namespace com.neo.dailybooks）
```

## 修改后端地址

三种方式，任选其一：

1. **App 内**：首次启动的连接页填写；登录后到「设置 → 后端地址 → 修改」，保存后会退出登录并要求重新登录。
2. **默认占位地址**：`lib/screens/connect_screen.dart` 里的
   `static const String _defaultBaseUrl = 'http://192.168.1.10:8000';`
   改成你自己的地址（`192.168.1.10` 只是占位示例，不是真实地址）。
3. **构建时注入**（可选）：把上面的常量换成
   `String.fromEnvironment('BACKEND_URL', defaultValue: 'http://192.168.1.10:8000')`，
   然后用 `flutter build apk --release --dart-define=BACKEND_URL=http://你的IP:8000`。

> 后端默认监听 `8000` 端口。手机要填**局域网 IP**（如 `http://192.168.1.10:8000`），
> 不要填 `localhost`/`127.0.0.1`（那指向手机自己）。Windows 上记得放行防火墙入站端口。

## 本地构建 APK

前置：Flutter SDK（stable，建议 ≥ 3.22）、JDK 17、Android SDK（platform 34 + build-tools）。

```bash
cd mobile
flutter pub get
flutter build apk --release
# 产物：mobile/build/app/outputs/flutter-apk/app-release.apk
```

调试运行：

```bash
cd mobile
flutter devices
flutter run -d <设备ID>
```

> 本工程是手写的 Android 工程（没有用 `flutter create`）。`android/gradle/wrapper/gradle-wrapper.jar`
> 已经随仓库提交，所以直接 `flutter build apk` 即可，不需要额外执行 `gradle wrapper`。
> `android/local.properties`（含 SDK 路径）由 Flutter 工具在构建时自动生成，不要提交。

## 用 GitHub Actions 构建（不用本地装 Flutter）

工作流：[`.github/workflows/android.yml`](../.github/workflows/android.yml)

- 触发：push 到 `main`、发布 GitHub Release、或在 Actions 页面手动 `Run workflow`。
- 步骤：`actions/setup-java@v4`（temurin 17）→ `subosito/flutter-action@v2`（stable）→
  `flutter pub get` → `flutter build apk --release` → `actions/upload-artifact@v4`。
- 构建完成后在本次 run 的 **Artifacts** 里下载 `daily-books-apk`（即 `app-release.apk`），
  传到手机安装即可（需要允许"安装未知来源应用"）。

Release 触发方式：在 GitHub 上创建并发布一个 Release，工作流会自动跑一次并上传 APK。

## 网络与安全

- `AndroidManifest.xml` 已声明 `android.permission.INTERNET`，并开启 `android:usesCleartextTraffic="true"`，
  因为局域网后端通常是明文 `http`。如果你给后端配了 https，可以把它改成 `false`。
- 登录后服务端下发 HttpOnly 的 `db_session` Cookie；App 手动把它保存在本机
  `shared_preferences` 里，下次启动自动带上。退出登录会同时清掉服务端会话和本地 Cookie。
- 仓库里没有任何真实账号、密码或内网 IP；示例地址一律用 `192.168.1.10` 占位。

## 常见问题

| 现象 | 原因 / 处理 |
|---|---|
| 提示"无法连接后端" | 后端没启动、地址/端口写错、手机和电脑不在同一 Wi-Fi、电脑防火墙拦截。先浏览器打开 `http://<IP>:8000/healthz` 确认。 |
| 提示"登录已失效" | 会话 7 天过期或后端重启/换密钥，重新登录即可。 |
| 下载返回 409 | 后端提示"额度不足"或"已有下载任务在跑"。等任务结束后再试。 |
| 连接页提示"后端还没设置管理密码" | 输入至少 6 位密码，App 会自动调用 `POST /api/auth/setup` 完成初始化。 |
| 书库是空的 | 需要先在电脑上的后端后台导入 Z-Library 线上书库快照（`POST /api/catalog/import`）。 |
| 首次构建很慢 | Gradle 首次会下载 AGP、Kotlin、Flutter 引擎等依赖，属正常现象；CI 有缓存。 |
| 构建报 compileSdk / AGP 版本不匹配 | 本工程固定 `compileSdk 34`、AGP `8.7.0`、Gradle `8.9`。如果未来 Flutter stable 要求更高版本，按报错提示同步升级 `mobile/android/app/build.gradle` 与 `mobile/android/settings.gradle`。 |

## 已验证 / 未验证

本仓库的开发环境没有安装 Flutter SDK 和 Android SDK，因此**没有在这里真正编译出 APK**。
已完成的是：Dart 语法解析、YAML/XML 合法性、Dart 括号/引号配对、接口与文档一致性等静态检查。
第一次在装有 Flutter 的机器或 CI 上构建时，仍可能遇到 Flutter/Gradle 版本相关的环境问题。
