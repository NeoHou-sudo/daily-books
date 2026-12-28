# 应用自己的 R8 规则（release 构建默认开混淆/裁剪，规则见 build.gradle 的 release.proguardFiles）。

# ML Kit（扫描版 PDF 的 OCR）的组件注册器 TextRegistrar / CommonComponentRegistrar /
# VisionCommonRegistrar 由 Firebase 组件框架用反射实例化：
#   Class.forName(name).getDeclaredConstructor().newInstance()
# 不写这条时 R8 会把没人直接调用的默认构造器删掉（见
# build/app/outputs/mapping/release/usage.txt 里的 "public void <init>()"），
# 实例化失败会被 ComponentRuntime 静默跳过 → MlKitContext 里没有 TextRecognizer 组件
# → TextRecognition.getClient() 返回 null → OCR 线程空指针崩溃（模拟器实测）。
-keep class * implements com.google.firebase.components.ComponentRegistrar {
    public <init>();
}
