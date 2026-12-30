package com.neo.dailybooks

import android.content.Context
import android.content.Intent
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import androidx.core.graphics.toColorInt
import io.legado.app.constant.AppConst
import io.legado.app.constant.BookType
import io.legado.app.data.appDb
import io.legado.app.data.entities.Book
import io.legado.app.data.entities.ReplaceRule
import io.legado.app.help.book.ContentProcessor
import io.legado.app.help.config.AppConfig
import io.legado.app.help.config.ReadBookConfig
import io.legado.app.model.ReadBook
import io.legado.app.ui.book.read.ReadBookActivity
import io.legado.app.utils.FileUtils
import io.legado.app.utils.externalFiles
import java.io.File
import kotlin.math.floor

/**
 * 开源阅读（Legado）桥接层：Dart 通过 [LEGADO_CHANNEL] 把本地书交给它的原生阅读器。
 *
 * 三个方法：
 * - `openBook`  写一行 Book 进开源阅读的 Room 库，然后按它自己的 `startActivityForBook()`
 *   同款 intent 拉起 `ReadBookActivity`。
 * - `getProgress` 读回 `durChapterIndex` / `durChapterPos` / `durChapterTitle` /
 *   `durChapterTime` / `totalChapterNum`（百分比由 Dart 侧按同口径算）。
 * - `setProgress` 把进度写回那行 Book。
 *
 * 注意：开源阅读的 `readProgress()` 是 `internal` 扩展函数，跨模块不可见，
 * 所以百分比口径在这里用 [readProgressPct] 复刻（`BookExtensions.kt:480`）：
 * `total <= 1 → 1.0`；`index == 0 && pos == 0 → 未读(null)`；否则 `index / (total - 1)`。
 */
object LegadoBridge {

    const val LEGADO_CHANNEL = "dailybooks/legado"

    class Handler(private val context: Context) : MethodChannel.MethodCallHandler {
        override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
            when (call.method) {
                "openBook" -> result.success(openBook(call, context))
                "getProgress" -> result.success(getProgress(call))
                "setProgress" -> result.success(setProgress(call))
                "getReadTime" -> result.success(getReadTime(call))
                "getFont" -> result.success(getFont())
                "getReplaceMode" -> result.success(getReplaceMode())
                "setReplaceMode" -> result.success(setReplaceMode(call))
                "getReaderStyle" -> result.success(getReaderStyle())
                else -> result.notImplemented()
            }
        }
    }

    /** 把本地书登记进开源阅读的书架行，返回写入/沿用的 `bookUrl`（失败返回 null）。 */
    fun openBook(call: MethodCall, context: Context): String? {
        return try {
            val path = call.argument<String>("path") ?: return "缺少参数 path"
            val file = File(path)
            if (!file.exists()) return "文件不存在: $path"
            val title = call.argument<String>("title")?.ifBlank { null }
                ?: file.nameWithoutExtension
            val author = call.argument<String>("author")?.ifBlank { "" } ?: ""
            val fileName = call.argument<String>("fileName")?.ifBlank { null } ?: file.name
            val progressPercent = (call.argument<Double>("progressPercent") ?: 0.0).toFloat()

            val bookUrl = ensureBook(file, fileName, title, author, progressPercent)
            // v3.12 AC1：把 App「文字替换」里适用于这本书的规则同步进开源阅读规则表。
            // 先删掉上次 App 同步的（group=每日书单），再插入本次；空规则只删不插。
            val replaceRules = call.argument<List<Map<String, Any?>>>("replaceRules")
            syncReplaceRules(replaceRules)
            val book = appDb.bookDao.getBook(bookUrl) ?: return "书未找到: $bookUrl"
            // v3.14：有 App 规则就把这本书的替换开关打开（EPUB 本地书默认关闭，
            // 见 Book.kt getUseReplaceRule）；App 没有适用规则时不再强制关掉 ——
            // 那样会把用户自己在开源阅读里给这本书排好的规则一起关掉。
            // App 同步的规则已经删空，开关留着不会有副作用。
            if (!replaceRules.isNullOrEmpty() && !book.getUseReplaceRule()) {
                book.setUseReplaceRule(true)
                appDb.bookDao.update(book)
            }
            // 让开源阅读重新按最新规则处理正文：同一进程里再次打开同一本书时，阅读器会复用
            // 内存里已渲染好的章节（ReadBook.curTextChapter），不清掉的话改完规则回来还是旧文字。
            ContentProcessor.get(book.name, book.origin).upReplaceRules()
            ReadBook.clearTextChapter()
            // v3.13：字号 / 行距 / 翻页 / 主题色 / 听书语速 / 自定义字体同步进开源阅读。
            applyReaderExtras(call, context)
            // 权威启动写法：utils/ContextExtensions.kt:64 startActivityForBook()
            // 只多一个 extra "bookUrl"，`ReadBookViewModel.initData()` 按它查库。
            val intent = Intent(context, ReadBookActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                .putExtra("bookUrl", bookUrl)
            context.startActivity(intent)
            // Dart 侧约定：null = 成功，字符串 = 失败原因。
            // （之前这里返回的是 bookUrl，Dart 当成失败 → 又弹提示又回退自带阅读器，实测踩到。）
            null
        } catch (e: Exception) {
            e.message ?: e.javaClass.simpleName
        }
    }

    /** 读回阅读进度；行不存在返回 null。 */
    fun getProgress(call: MethodCall): Map<String, Any?>? {
        val bookUrl = call.argument<String>("bookUrl") ?: return null
        val book = appDb.bookDao.getBook(bookUrl) ?: return null
        return mapOf(
            "durChapterIndex" to book.durChapterIndex,
            "durChapterPos" to book.durChapterPos,
            "durChapterTitle" to book.durChapterTitle,
            "durChapterTime" to book.durChapterTime,
            "totalChapterNum" to book.totalChapterNum,
        )
    }

    /** 把进度写回那行 Book（Dart 侧把我们的进度带过去时用）。 */
    fun setProgress(call: MethodCall): Boolean {
        val bookUrl = call.argument<String>("bookUrl") ?: return false
        val book = appDb.bookDao.getBook(bookUrl) ?: return false
        val index = call.argument<Int>("durChapterIndex")
        val pos = call.argument<Int>("durChapterPos")
        if (index == null && pos == null) return false
        val updated = book.copy(
            durChapterIndex = index ?: book.durChapterIndex,
            durChapterPos = pos ?: book.durChapterPos,
            durChapterTime = System.currentTimeMillis(),
        )
        appDb.bookDao.update(updated)
        return true
    }

    /**
     * v3.13：把 App 的阅读设置（字号 / 行距 / 翻页 / 主题色 / 听书语速 / 自定义字体）写进开源阅读的全局配置。
     *
     * - `fontPath` 只在 App 确实选了自定义字体（`custom:` 前缀）时才传；没传就什么都不动，
     *   不覆盖用户在开源阅读里自己选的字体。
     * - 其它项都是 App 主动传的才写；`ReadBookConfig` 是全局设置，每次 openBook 都会对齐一遍。
     */
    private fun applyReaderExtras(call: MethodCall, context: Context) {
        var touched = false
        // v3.13：App 用系统字体族（衬线/无衬线）时，映射到开源阅读的 systemTypefaces（1=衬线，0=无衬线），
        // 并清掉之前可能留下的自定义字体路径，否则不会回落到系统字体。
        call.argument<String>("fontFamily")?.let { family ->
            AppConfig.systemTypefaces = if (family == "serif") 1 else 0
            ReadBookConfig.textFont = ""
            touched = true
        }
        val fontPath = call.argument<String>("fontPath")?.takeIf { it.isNotBlank() }
        if (fontPath != null) {
            val src = File(fontPath)
            if (src.exists()) {
                val dir = File(FileUtils.getPath(context.externalFiles, "font"))
                if (!dir.exists()) dir.mkdirs()
                val dest = File(dir, src.name)
                if (!dest.exists() || dest.length() != src.length()) {
                    src.copyTo(dest, overwrite = true)
                }
                ReadBookConfig.textFont = dest.absolutePath
                touched = true
            }
        }
        call.argument<Double>("textSize")?.let {
            ReadBookConfig.textSize = kotlin.math.round(it).toInt().coerceIn(10, 48)
            touched = true
        }
        call.argument<Double>("lineHeight")?.let {
            // App 存的是行高倍数（约 1.0–2.5）；开源阅读是「行间距附加值」，按字号折算近似值。
            val size = ReadBookConfig.textSize.coerceAtLeast(12)
            ReadBookConfig.lineSpacingExtra =
                kotlin.math.round((it - 1.0) * size).toInt().coerceIn(0, 96)
            touched = true
        }
        call.argument<String>("pageTurn")?.let { id ->
            val anim = when (id) {
                "cover" -> 0
                "swipe" -> 1
                "simulation" -> 2
                "scroll" -> 3
                "none" -> 4
                "fade" -> 5
                else -> -1
            }
            if (anim >= 0) {
                ReadBookConfig.pageAnim = anim
                touched = true
            }
        }
        val cfg = ReadBookConfig.durConfig
        call.argument<String>("textColor")?.takeIf { it.startsWith("#") }?.let { hex ->
            runCatching { cfg.setCurTextColor(hex.toColorInt()) }.onSuccess { touched = true }
        }
        call.argument<String>("backgroundColor")?.takeIf { it.startsWith("#") }?.let { hex ->
            cfg.bgType = 0
            cfg.bgStr = hex
            // v3.14：只改白天背景；以前顺带把夜间背景也改成同一个颜色，
            // 用户在开源阅读里单独设的夜间背景会被冲掉。
            touched = true
        }
        if (touched) ReadBookConfig.save()
        call.argument<Double>("ttsRate")?.let {
            // App：0.5–2.0 倍速；开源阅读：speechRate = (ttsSpeechRate + 5) / 10。
            AppConfig.ttsSpeechRate = (kotlin.math.round(it * 10.0).toInt() - 5).coerceAtLeast(0)
        }
        call.argument<String>("ttsEngine")?.takeIf { it.isNotBlank() }?.let {
            AppConfig.ttsEngine = it
        }
    }

    /**
     * v3.13：读开源阅读里这本书的累计阅读时长（毫秒）。
     *
     * 存的表是开源阅读自己的 `readRecord`（主键：设备 + 书名 + 作者）。
     * 返回 `{readTimeMs, lastRead, bookName, author}`；查不到返回 null。
     */
    fun getReadTime(call: MethodCall): Map<String, Any?>? {
        val bookUrl = call.argument<String>("bookUrl") ?: return null
        val book = appDb.bookDao.getBook(bookUrl) ?: return null
        val record = appDb.readRecordDao.getRecord(AppConst.androidId, book.name, book.author)
            ?: return null
        return mapOf(
            "readTimeMs" to record.readTime,
            "lastRead" to record.lastRead,
            "bookName" to book.name,
            "author" to book.author,
        )
    }

    /** v3.13：读开源阅读当前选的字体（全局 `ReadBookConfig.textFont` 的绝对路径，空串 = 系统默认）。 */
    fun getFont(): Map<String, Any?> {
        val path = ReadBookConfig.textFont
        return mapOf(
            "path" to path,
            "exists" to (path.isNotBlank() && File(path).exists()),
        )
    }

    /** v3.14：读开源阅读当前的阅读样式（字号 / 行距 / 翻页 / 颜色 / 字体 / 听书语速）。
     *  App 打开书时先记一份，回到 App 时再读一次对比，用户在开源阅读里改过的项同步回 App。 */
    fun getReaderStyle(): Map<String, Any?> {
        val cfg = ReadBookConfig.durConfig
        val color = cfg.curTextColor()
        return mapOf(
            "textSize" to ReadBookConfig.textSize,
            "lineSpacingExtra" to ReadBookConfig.lineSpacingExtra,
            "pageAnim" to ReadBookConfig.pageAnim,
            "textFont" to ReadBookConfig.textFont,
            "systemTypefaces" to AppConfig.systemTypefaces,
            "textColor" to String.format("#%06X", color and 0xFFFFFF),
            "bgType" to cfg.bgType,
            "bgStr" to cfg.bgStr,
            "bgTypeNight" to cfg.bgTypeNight,
            "bgStrNight" to cfg.bgStrNight,
            "ttsSpeechRate" to AppConfig.ttsSpeechRate,
            "nightTheme" to AppConfig.isNightTheme,
        )
    }

    /** v3.13：开源阅读有没有开「手动净化规则」（开了会盖掉 App 的替换设置）。 */
    fun getReplaceMode(): Boolean = AppConfig.manualReplaceRule

    /**
     * v3.14：关闭开源阅读的「手动净化规则」（只改这一个开关）。
     * App 打开书前发现它开着会问用户，用户点「关闭并继续」时调用。
     */
    fun setReplaceMode(call: MethodCall): Boolean {
        val want = call.argument<Boolean>("enabled") ?: false
        if (AppConfig.manualReplaceRule != want) AppConfig.manualReplaceRule = want
        return AppConfig.manualReplaceRule == want
    }

    /**
     * 把 App「文字替换」规则同步进开源阅读规则表（v3.12 AC1）。
     *
     * - 只删上次 App 自己同步的（`group == "每日书单"`），用户手动加的规则不受影响；
     * - 作用范围 / 排除范围在 Dart 侧已按书过滤好，写进开源阅读时置空
     *   （开源阅读的 scope 匹配的是书名 / 来源名，对不上 App 的文件路径写法）；
     * - 规则为空：只删不插，不碰书的净化开关（[openBook] 调用方决定）。
     */
    private fun syncReplaceRules(rules: List<Map<String, Any?>>?) {
        val dao = appDb.replaceRuleDao
        // v3.14：开源阅读的 group 是「逗号分隔的一组分组名」，用户可能把 App 规则又加进了别的分组。
        // 以前只删 `group == "每日书单"`，加了别组的就删不掉 → 重复叠加。
        val mine = dao.all.filter { r ->
            (r.group ?: "").split(',', '，').any { it.trim() == "每日书单" }
        }
        if (mine.isNotEmpty()) dao.delete(*mine.toTypedArray())
        if (rules.isNullOrEmpty()) return
        rules.forEachIndexed { i, r ->
            val name = (r["name"] as? String)?.takeIf { it.isNotBlank() }
                ?: (r["pattern"] as? String ?: "")
            dao.insert(
                ReplaceRule(
                    id = 0,
                    name = "每日书单 · $name",
                    group = "每日书单",
                    pattern = r["pattern"] as? String ?: "",
                    replacement = r["replacement"] as? String ?: "",
                    scope = null,
                    excludeScope = null,
                    scopeTitle = r["scopeTitle"] == true,
                    scopeContent = r["scopeContent"] == true,
                    scopeSource = false,
                    isEnabled = r["enabled"] != false,
                    isRegex = r["isRegex"] == true,
                    order = i,
                )
            )
        }
    }

    private fun ensureBook(
        file: File,
        fileName: String,
        title: String,
        author: String,
        progressPercent: Float,
    ): String {
        val dao = appDb.bookDao
        val existing = dao.getBook(file.absolutePath)
        if (existing != null) {
            // 已登记过：只补进度（首次打开），避免把已有目录解析结果覆盖掉。
            // v3.14：只有开源阅读里还没读过的书才拿 App 的进度来补。
            // 以前每次打开都按 App 的进度改 durChapterIndex，用户在开源阅读里读到后面
            // 再切回来会被拉回旧位置（且目录标题对不上）。
            val untouched = existing.durChapterIndex == 0 &&
                existing.durChapterPos == 0 &&
                existing.durChapterTime == 0L
            if (untouched && progressPercent > 0f && existing.totalChapterNum > 1) {
                val index = (progressPercent * (existing.totalChapterNum - 1)).roundToInt()
                dao.update(existing.copy(durChapterIndex = index, durChapterPos = 0))
            }
            return existing.bookUrl
        }
        val book = Book(
            // 主键：绝对路径（不带 file://）。`Book.getLocalUri()` 对非 URI 走 Uri.fromFile。
            bookUrl = file.absolutePath,
            tocUrl = "",
            origin = BookType.localTag,            // "loc_book"
            originName = fileName,                  // ★ 后缀决定解析器（txt/epub/mobi/azw3/pdf）
            name = title,
            author = author,
            type = BookType.text or BookType.local,
            latestChapterTime = file.lastModified(), // ★ 必须 ≥ mtime，否则每次打开都重解析目录
            order = dao.minOrder - 1,
        )
        // 不能拿 preview=null 去撞 (name, author) 唯一索引（LocalBook.kt:301 会抛异常），
        // 所以先按主键判空，这里必然不存在。
        // v3.14：书架上已有同名同作者的另一本书时，insertIgnore 会悄悄跳过不插入，
        // 之后查不到这行只会报「书未找到」，让人摸不着头脑。这里直接说清楚原因。
        val rowId = dao.insertIgnore(book)
        if (rowId <= 0) {
            throw IllegalStateException("开源阅读书架里已有同名同作者的书（$title - $author），请先改书名或作者再试")
        }
        return book.bookUrl
    }
}

private fun Float.roundToInt(): Int = when {
    this >= 0f -> floor(this + 0.5f).toInt()
    else -> kotlin.math.ceil(this - 0.5f).toInt()
}

/**
 * 开源阅读口径的阅读进度百分比（0~1）。
 * 与 `help/book/BookExtensions.kt:480` 的 `readProgress()` 一致：
 * 未读（index==0 && pos==0）返回 null；`total <= 1` 返回 1.0；否则 `index / (total - 1)`。
 */
fun readProgressPct(
    durChapterIndex: Int,
    durChapterPos: Int,
    totalChapterNum: Int,
): Float? {
    if (durChapterIndex == 0 && durChapterPos == 0) return null
    if (totalChapterNum <= 1) return 1f
    return (durChapterIndex.toFloat() / (totalChapterNum - 1)).coerceIn(0f, 1f)
}