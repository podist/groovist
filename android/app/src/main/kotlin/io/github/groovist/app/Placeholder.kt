// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.text.Layout
import android.text.StaticLayout
import android.text.TextPaint
import android.text.TextUtils
import androidx.core.graphics.createBitmap
import java.io.ByteArrayOutputStream

/** The placeholder image's side, px: as big as a car or lock screen draws a cover. */
private const val SIDE = 512

/** Grid.outline, as a packed colour. */
private const val OUTLINE = 0xFFBDBDBD.toInt()

/**
 * An album without a cover as the app's grid draws it (`Art`): its title in grey in a grey
 * outlined square on black, for screens that need an image (the car, the lock screen). In
 * proportion to the grid's 1 dp line, 10 dp padding and 15 sp text on a tile about 110 dp wide.
 */
fun placeholderPng(
    context: Context,
    title: String,
): ByteArray {
    val bitmap = createBitmap(SIDE, SIDE)
    val canvas = Canvas(bitmap)
    canvas.drawColor(android.graphics.Color.BLACK)
    val line = SIDE / 110f
    val outline =
        Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = OUTLINE
            style = Paint.Style.STROKE
            strokeWidth = line
        }
    canvas.drawRect(line / 2, line / 2, SIDE - line / 2, SIDE - line / 2, outline)
    val pad = SIDE * 10 / 110f
    val text =
        TextPaint(Paint.ANTI_ALIAS_FLAG).apply {
            color = OUTLINE
            textSize = SIDE * 15 / 110f
            typeface = context.resources.getFont(R.font.selawik_regular)
        }
    val width = (SIDE - 2 * pad).toInt()
    val lines = ((SIDE - 2 * pad) / text.fontSpacing).toInt().coerceAtLeast(1)
    val layout =
        StaticLayout.Builder
            .obtain(title, 0, title.length, text, width)
            .setAlignment(Layout.Alignment.ALIGN_NORMAL)
            .setEllipsize(TextUtils.TruncateAt.END)
            .setMaxLines(lines)
            .build()
    canvas.translate(pad, pad)
    layout.draw(canvas)
    return ByteArrayOutputStream().use { out ->
        bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)
        bitmap.recycle()
        out.toByteArray()
    }
}
