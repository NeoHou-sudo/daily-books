package com.neo.dailybooks

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/**
 * 开源阅读桥接层的纯逻辑单测：进度换算口径（不碰 Android 运行时 / Room）。
 *
 * Book 行写入那一半（`openBook` 后 `appDb.bookDao.getBook(path)` 非空、
 * `originName` 后缀一致、`latestChapterTime ≥ mtime`）依赖 Room 数据库与
 * `io.legado.app.data.appDb` 的 lazy 初始化，只能在 Android 上跑；
 * 这里把**能在 JVM 上判定的口径**单独固化下来。
 *
 * 口径与开源阅读 `help/book/BookExtensions.kt:480` 的 `readProgress()` 一致：
 * `total <= 1 → 1.0`；`index == 0 && pos == 0 → 未读(null)`；否则 `index / (total - 1)`。
 */
class LegadoBridgeTest {

    @Test
    fun `index 4 of 11 chapters is 40 percent`() {
        // 任务清单写的「index=4 / total=11 → 0.5」与它自己引用的公式不符：
        // readProgress() 是 index / (chapterCount - 1)，即 4/10 = 0.4。
        // 这里按上游真源口径固化，并把 index=5 → 0.5 一并覆盖。
        assertEquals(0.4f, readProgressPct(4, 0, 11), 1e-6f)
    }

    @Test
    fun `index 5 of 11 chapters is 50 percent`() {
        assertEquals(0.5f, readProgressPct(5, 0, 11), 1e-6f)
    }

    @Test
    fun `index 0 with pos 0 is unread`() {
        assertNull(readProgressPct(0, 0, 11))
    }

    @Test
    fun `single chapter counts as finished`() {
        assertEquals(1.0f, readProgressPct(3, 100, 1), 1e-6f)
    }

    @Test
    fun `zero chapters counts as finished`() {
        assertEquals(1.0f, readProgressPct(0, 1, 0), 1e-6f)
    }

    @Test
    fun `progress is clamped into zero one`() {
        assertEquals(1.0f, readProgressPct(99, 0, 11), 1e-6f)
        // pos>0 但 index=0：还在第一章，口径上算已读，百分比落到 0。
        assertEquals(0.0f, readProgressPct(0, 42, 11), 1e-6f)
    }
}