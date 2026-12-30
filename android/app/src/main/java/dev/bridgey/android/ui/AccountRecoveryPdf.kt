package dev.bridgey.android.ui

import android.graphics.Color
import android.graphics.Paint
import android.graphics.Typeface
import android.graphics.pdf.PdfDocument
import java.io.OutputStream

/** One A4 page with the recovery key, for the drawer it is kept in. Written straight to the place the person picked. */
internal fun writeRecoveryPdf(out: OutputStream, title: String, key: String) {
    val document = PdfDocument()
    try {
        val page = document.startPage(PdfDocument.PageInfo.Builder(595, 842, 1).create())
        val text = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.BLACK; textSize = 18f; typeface = Typeface.DEFAULT_BOLD }
        page.canvas.drawText(title, 60f, 100f, text)
        text.typeface = Typeface.MONOSPACE
        text.textSize = 24f
        recoveryGroups(key).chunked(4).forEachIndexed { line, groups -> page.canvas.drawText(groups.joinToString("  "), 60f, 160f + line * 40f, text) }
        document.finishPage(page)
        document.writeTo(out)
    } finally {
        document.close()
    }
}

/** The key's seven groups of four. */
internal fun recoveryGroups(key: String): List<String> = key.split('-').filter(String::isNotEmpty)
