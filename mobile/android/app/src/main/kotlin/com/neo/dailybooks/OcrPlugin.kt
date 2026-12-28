package com.neo.dailybooks

import android.content.Context
import android.graphics.Bitmap
import android.graphics.pdf.PdfRenderer
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import com.google.mlkit.vision.common.InputImage
import com.google.mlkit.vision.text.TextRecognition
import com.google.mlkit.vision.text.chinese.ChineseTextRecognizerOptions
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import java.io.File

/**
 * 扫描版 PDF 的 OCR 桥接层：Dart 侧 `MethodChannel("dailybooks/ocr")` 调
 * `pageCount` 取页数、`ocrPage` 识别某一页的文字。
 *
 * 不走 Rust FFI —— ML Kit 是 Java API，且 Rust 那侧已有 27.3 MB 的地板，
 * 再引一个 ~11 MB 的 .so 不值；OCR 是 Android 独有需求，桌面端用不上。
 *
 * 两个方法：
 * - `pageCount(pdfPath)` → 该 PDF 的页数（打不开返回 null）。
 * - `ocrPage(pdfPath, pageIndex, dpi)` → 该页识别出的文字（String，可能为空串）。
 *   位图用完立刻 [Bitmap.recycle]，`PdfRenderer` / `Page` 都 `close()`，不能 OOM / ANR。
 */
object OcrPlugin {

    const val OCR_CHANNEL = "dailybooks/ocr"

    /** 默认识别 DPI；限制在 100–300（300 DPI 一页约 30+ MB，再高会 OOM）。 */
    private const val DEFAULT_DPI = 200
    private const val MIN_DPI = 100
    private const val MAX_DPI = 300

    private val mainHandler = Handler(Looper.getMainLooper())

    class Handler(private val context: Context) : MethodChannel.MethodCallHandler {
        override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
            when (call.method) {
                "pageCount" -> result.success(pageCount(call))
                "ocrPage" -> ocrPage(call, result)
                else -> result.notImplemented()
            }
        }
    }

    /** 取 PDF 页数；打不开返回 null（Dart 侧按「不是有效 PDF」提示）。 */
    fun pageCount(call: MethodCall): Int? {
        val pdfPath = call.argument<String>("pdfPath") ?: return null
        return try {
            openPfd(pdfPath).use { pfd ->
                PdfRenderer(pfd).use { renderer -> renderer.pageCount }
            }
        } catch (_: Exception) {
            null
        }
    }

    /**
     * 识别某一页的文字。渲染 + 识别都在后台线程做，识别结果回主线程。
     *
     * 成功：`result.success(text)`（可能为空串——该页没有识别到文字）。
     * 失败：`result.error("ocr", <中文原因>, null)`，不会让 App 崩。
     */
    private fun ocrPage(call: MethodCall, result: MethodChannel.Result) {
        val pdfPath = call.argument<String>("pdfPath")
            ?: return fail(result, "缺少 pdfPath")
        val pageIndex = call.argument<Int>("pageIndex")
            ?: return fail(result, "缺少 pageIndex")
        val dpi = (call.argument<Int>("dpi") ?: DEFAULT_DPI).coerceIn(MIN_DPI, MAX_DPI)

        // 渲染（PdfRenderer 是同步的）放到后台线程，避免卡主线程。
        Thread {
            val bitmap = try {
                renderPage(pdfPath, pageIndex, dpi)
            } catch (e: Exception) {
                return@Thread fail(result, "渲染这一页失败：${e.message ?: e.javaClass.simpleName}")
            }
            if (bitmap == null) {
                // 页索引越界或 PDF 打不开：按「这一页没有文字」处理，不报错。
                return@Thread success(result, "")
            }
            val recognizer = TextRecognition.getClient(
                ChineseTextRecognizerOptions.Builder().build(),
            )
            recognizer.process(InputImage.fromBitmap(bitmap, 0))
                .addOnSuccessListener { visionText ->
                    val text = visionText.text
                    bitmap.recycle()
                    recognizer.close()
                    success(result, text)
                }
                .addOnFailureListener { e ->
                    bitmap.recycle()
                    recognizer.close()
                    fail(result, "识别这一页失败：${e.message ?: e.javaClass.simpleName}")
                }
        }.start()
    }

    /** 渲染 PDF 的某一页为位图（按 DPI 缩放，默认 200）。打不开或页越界返回 null。 */
    private fun renderPage(pdfPath: String, pageIndex: Int, dpi: Int): Bitmap? {
        return openPfd(pdfPath).use { pfd ->
            PdfRenderer(pfd).use { renderer ->
                if (pageIndex < 0 || pageIndex >= renderer.pageCount) return@use null
                renderer.openPage(pageIndex).use { page ->
                    // PDF 尺寸单位是点（1/72 英寸），DPI 换算成像素。
                    val scale = dpi / 72f
                    val width = (page.width * scale).toInt().coerceAtLeast(1)
                    val height = (page.height * scale).toInt().coerceAtLeast(1)
                    val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
                    page.render(
                        bitmap,
                        null,
                        null,
                        PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY,
                    )
                    bitmap
                }
            }
        }
    }

    private fun openPfd(pdfPath: String): ParcelFileDescriptor =
        ParcelFileDescriptor.open(File(pdfPath), ParcelFileDescriptor.MODE_READ_ONLY)

    /** 结果回主线程（ML Kit 的成功/失败监听本身已在主线程，这里兜底保证）。 */
    private fun success(result: MethodChannel.Result, text: String) {
        mainHandler.post { result.success(text) }
    }

    private fun fail(result: MethodChannel.Result, message: String) {
        mainHandler.post { result.error("ocr", message, null) }
    }
}
