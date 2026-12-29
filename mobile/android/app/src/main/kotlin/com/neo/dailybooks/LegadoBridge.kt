package com.neo.dailybooks

import android.content.Context
import android.content.Intent
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import io.legado.app.constant.BookType
import io.legado.app.data.appDb
import io.legado.app.data.entities.Book
import io.legado.app.data.entities.ReplaceRule
import io.legado.app.help.book.ContentProcessor
import io.legado.app.model.ReadBook
import io.legado.app.ui.book.read.ReadBookActivity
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
            // 开关跟着规则走：有规则就打开（EPUB 本地书默认关闭，见 Book.kt getUseReplaceRule），
            // 没规则（总开关关 / 没有适用规则）就关掉，否则改完设置回到书里还是替换后的文字。
            val wantReplace = !replaceRules.isNullOrEmpty()
            if (book.getUseReplaceRule() != wantReplace) {
                book.setUseReplaceRule(wantReplace)
                appDb.bookDao.update(book)
            }
            // 让开源阅读重新按最新规则处理正文：同一进程里再次打开同一本书时，阅读器会复用
            // 内存里已渲染好的章节（ReadBook.curTextChapter），不清掉的话改完规则回来还是旧文字。
            ContentProcessor.get(book.name, book.origin).upReplaceRules()
            ReadBook.clearTextChapter()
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
     * 把 App「文字替换」规则同步进开源阅读规则表（v3.12 AC1）。
     *
     * - 只删上次 App 自己同步的（`group == "每日书单"`），用户手动加的规则不受影响；
     * - 作用范围 / 排除范围在 Dart 侧已按书过滤好，写进开源阅读时置空
     *   （开源阅读的 scope 匹配的是书名 / 来源名，对不上 App 的文件路径写法）；
     * - 规则为空：只删不插，不碰书的净化开关（[openBook] 调用方决定）。
     */
    private fun syncReplaceRules(rules: List<Map<String, Any?>>?) {
        val dao = appDb.replaceRuleDao
        val mine = dao.all.filter { it.group == "每日书单" }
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
            if (progressPercent > 0f && existing.totalChapterNum > 1) {
                val index = (progressPercent * (existing.totalChapterNum - 1)).roundToInt()
                dao.update(existing.copy(durChapterIndex = index))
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
        dao.insertIgnore(book)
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