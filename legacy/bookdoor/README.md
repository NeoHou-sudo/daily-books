# Z-Library 固定入口

**用法：双击桌面上的「Z-Library 入口」**。它的地址永远是
`http://127.0.0.1:8765/`，每次打开都会先核对入口，再跳到当前可用的
Z-Library 网站。2026-12-20 验证时落到 `https://z-lib.by/`。

不再包含本地书库、检索页面。

## 它是怎么找路的

1. 每次打开固定地址，先用官方 Firefox 扩展同款的
   `/eapi/info/ok` 快查上次的入口，可用就直接跳过去。
2. 不可用就把候选表逐个试一遍（先 `/eapi/info/domains`，不行再试
   `/eapi/info/ok`），挑第一个能用的。`cache/state.json` 记着上一次
   可用的入口和官方返回的域名清单。
3. 候选来自四个官方出口：Z-Library 手机接口返回的地址清单、官方论坛
   入口帖、Z-Access 页的 Web Mirrors / “Open Official Website”、
   官方 Firefox 扩展源码里的静态列表（只取验证可用的）。
4. `sync_official.py` 每 6 小时用真实 Edge 的无头模式打开 Z-Access 页，
   读取 `Save access info (TXT)` 和页面上的 “Open Official Website”，
   把最新域名写进 `cache/discovered.json`，主服务自动并入候选。
5. 所有网页出口都没回应时，固定入口不会显示白屏/报错，而是出现一个
   官方办法的合集页：Web Mirrors、Magic Email（一键写邮件）、
   Firefox 扩展、Z-Access、全部候选地址。

2026-12-20 又对照了官方 Z-Access 页的三个标签：
Web Mirrors 列出稳定用户镜像 `libb.la`；“Open Official Website”指向
`z-library.biz`；这两处都已验证可用并加入候选。Browser Extension 只有
Firefox 版（会自动换域名），这里不需要装；Magic Email 是
`blackbox@z-library.so`，发任意邮件后 3–5 分钟会回一封带个人入口的信。

## 文件

- `server.py`：本机跳转服务（标准库，无第三方依赖；用 `/usr/bin/python3` 运行）
- `sync_official.py`：用真实 Edge 读 Z-Access 官方页（由
  `/Users/Apple/opt/anaconda3/bin/python3` 的 Playwright 运行）
- `config.json`：候选入口表、端口
- `com.neo.bookdoor.plist`：登录自启配置
- `Z-Library 入口.webloc`：桌面快捷方式
- `verification.png`：经固定地址实际打开 Z-Library 首页的截图
- `cache/state.json`：最近一次检查结果
- `cache/discovered.json`：从 Z-Access 页读到的官方名单

## 实际安装位置

- 运行用副本：`~/Library/Application Support/ZLibraryDoor/`
- 开机自启：`~/Library/LaunchAgents/com.neo.bookdoor.plist`
- 桌面快捷方式：`~/Desktop/Z-Library 入口.webloc`

## 管理中用到（一般用不到）

```bash
# 看服务状态
launchctl print "gui/$(id -u)/com.neo.bookdoor"

# 手动重启服务
launchctl kickstart -k "gui/$(id -u)/com.neo.bookdoor"

# 取消开机自启（先 unload，再删 plist）
launchctl bootout "gui/$(id -u)/com.neo.bookdoor"
rm "$HOME/Library/LaunchAgents/com.neo.bookdoor.plist"
```

运行副本和本目录是两份；要改代码时两边都换，然后重启服务。
