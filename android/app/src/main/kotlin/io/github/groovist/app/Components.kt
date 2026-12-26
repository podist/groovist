// SPDX-License-Identifier: MIT
package io.github.groovist.app

import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import io.github.groovist.app.core.AlbumTile
import kotlin.math.cos
import kotlin.math.sin

/**
 * An action, the one size everywhere: 32 sp light, white, at least 64 dp tall, tilting when
 * pressed.
 * [fill]: the row's whole width (a list of actions), or only the label's (beside a title).
 */
@Composable
fun Action(
    label: String,
    modifier: Modifier = Modifier,
    fill: Boolean = true,
    onClick: () -> Unit,
) {
    Box(
        modifier
            .then(if (fill) Modifier.fillMaxWidth() else Modifier.padding(start = Space.rowGap))
            .heightIn(min = Space.actionRow)
            .tiltPressable(onClick = onClick),
        contentAlignment = Alignment.CenterStart,
    ) { BasicText(label, style = Type.action) }
}

/**
 * A setting: its name, its value under it in grey, cut at [maxLines]. A tap changes it;
 * null, it isn't pressable.
 */
@Composable
fun SettingRow(
    name: String,
    value: String,
    maxLines: Int = Int.MAX_VALUE,
    // The setting's current state ("on", "auto", "0 dB"), after the name in the accent color: the
    // description under it says what the setting does, whatever its state.
    state: String? = null,
    // A tap opens another screen (a picker, a page, a dialog): a chevron at the right says so.
    opens: Boolean = false,
    onClick: (() -> Unit)? = null,
) {
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = Space.actionRow)
            .then(if (onClick != null) Modifier.tiltPressable(onClick = onClick) else Modifier)
            .padding(vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            val color = accent
            val title =
                if (state == null) {
                    AnnotatedString(name)
                } else {
                    buildAnnotatedString {
                        append(name)
                        append(": ")
                        withStyle(SpanStyle(color = color)) { append(state) }
                    }
                }
            BasicText(title, style = Type.listTitle)
            if (value.isNotEmpty()) {
                BasicText(value, style = Type.body.copy(color = Palette.secondary), maxLines = maxLines, overflow = TextOverflow.Ellipsis)
            }
        }
        if (opens) {
            Canvas(Modifier.padding(start = 16.dp, end = 4.dp).size(width = 9.dp, height = 16.dp)) {
                val path =
                    Path().apply {
                        moveTo(0f, 0f)
                        lineTo(size.width, size.height / 2)
                        lineTo(0f, size.height)
                    }
                drawPath(path, Palette.secondary, style = Stroke(2.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round))
            }
        }
    }
}

/**
 * A text field as a line: no box, a 2 dp line under the text, grey while idle and
 * the accent color while typing. One line, or up to [maxLines], scrolling past them.
 * [label] is what TalkBack calls it (ACC-1): the heading shown above it.
 */
@Composable
fun LineField(
    value: String,
    onValueChange: (String) -> Unit,
    label: String,
    modifier: Modifier = Modifier,
    maxLines: Int = 1,
    keyboardOptions: KeyboardOptions = KeyboardOptions.Default,
    keyboardActions: KeyboardActions = KeyboardActions.Default,
) {
    var focused by remember { mutableStateOf(false) }
    val line = if (focused) accent else Palette.secondary
    BasicTextField(
        value = value,
        onValueChange = onValueChange,
        singleLine = maxLines == 1,
        maxLines = maxLines,
        textStyle = Type.listTitle,
        cursorBrush = SolidColor(accent),
        keyboardOptions = keyboardOptions,
        keyboardActions = keyboardActions,
        modifier =
            modifier
                .fillMaxWidth()
                .onFocusChanged { focused = it.isFocused }
                .semantics { contentDescription = label }
                .drawBehind {
                    val w = LINE.toPx()
                    drawRect(line, topLeft = Offset(0f, size.height - w), size = Size(size.width, w))
                }.padding(vertical = 10.dp),
    )
}

private val LINE = 2.dp

/**
 * Windows Phone's list picker: a full-screen list of a setting's choices under its
 * name, the current one in the accent color. One tap picks and closes; back closes. A short
 * list sits at the foot of the screen, in the thumb's reach; a long one fills it and scrolls.
 */
@Composable
fun ListPicker(
    title: String,
    options: List<String>,
    selected: Int,
    pick: (Int) -> Unit,
    dismiss: () -> Unit,
) {
    BackHandler(onBack = dismiss)
    val color = accent
    // It rises in and fades up, like a screen going deeper.
    val still = animationsOff()
    val shown = remember { Animatable(if (still) 1f else 0f) }
    LaunchedEffect(Unit) { shown.animateTo(1f, tween(PICKER_MS)) }
    // The touch blocker stays put while the list rises, so nothing leaks through above it.
    Box(Modifier.fillMaxSize().pointerInput(Unit) { awaitPointerEventScope { while (true) awaitPointerEvent() } })
    // Opens with the current choice in view, a few rows down (row 0 is the title).
    val list = rememberLazyListState((selected + 1 - PICKER_ABOVE).coerceAtLeast(0))
    LazyColumn(
        state = list,
        verticalArrangement = Arrangement.Bottom,
        modifier =
            Modifier
                .fillMaxSize()
                .graphicsLayer {
                    alpha = shown.value
                    translationY = (1 - shown.value) * PICKER_RISE.toPx()
                }.background(Palette.background)
                // Takes every touch: nothing reaches the screen underneath.
                .pointerInput(Unit) { awaitPointerEventScope { while (true) awaitPointerEvent() } },
        contentPadding = PaddingValues(start = Space.margin, end = Space.margin, top = 20.dp, bottom = 20.dp),
    ) {
        // A grey header, smaller than the choices: it names them, it isn't one.
        item(key = "title") {
            BasicText(title, style = Type.item.copy(color = Palette.secondary), modifier = Modifier.padding(bottom = Space.rowGap))
        }
        itemsIndexed(options) { i, option ->
            Box(
                Modifier
                    .fillMaxWidth()
                    .heightIn(min = Space.actionRow)
                    .tiltPressable { pick(i) },
                contentAlignment = Alignment.CenterStart,
            ) { BasicText(option, style = Type.action.copy(color = if (i == selected) color else Palette.primary)) }
        }
    }
}

private const val PICKER_MS = 180
private const val PICKER_ABOVE = 4
private val PICKER_RISE = 48.dp

/** The cog's teeth, and how far round each one's top and base reach, in degrees. */
private const val COG_TEETH = 8
private const val TOOTH_TOP = 9.0
private const val TOOTH_BASE = 14.0

/**
 * An icon button: a thin line glyph at Metro's line-icon weight, 24 dp in a 48 dp target.
 * Drawn here rather than taken from an icon set: there are only two so far.
 */
@Composable
private fun LineIcon(
    label: String,
    modifier: Modifier,
    onClick: () -> Unit,
    glyph: DrawScope.(Stroke) -> Unit,
) {
    Box(
        modifier
            .size(Space.touch)
            .semantics {
                role = Role.Button
                contentDescription = label
            }.tiltPressable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Canvas(Modifier.size(24.dp)) {
            glyph(Stroke(width = 1.5.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round))
        }
    }
}

/** Settings: an outlined cog. */
@Composable
fun CogButton(
    label: String,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
) = LineIcon(label, modifier, onClick) { stroke ->
    val c = center
    val outer = size.minDimension / 2
    val inner = outer * 0.74f
    val point = { r: Float, deg: Double ->
        val a = Math.toRadians(deg - 90)
        Offset(c.x + r * cos(a).toFloat(), c.y + r * sin(a).toFloat())
    }
    val teeth =
        Path().apply {
            for (k in 0 until COG_TEETH) {
                val mid = k * 360.0 / COG_TEETH
                val base = point(inner, mid - TOOTH_BASE)
                if (k == 0) moveTo(base.x, base.y) else lineTo(base.x, base.y)
                point(outer, mid - TOOTH_TOP).let { lineTo(it.x, it.y) }
                point(outer, mid + TOOTH_TOP).let { lineTo(it.x, it.y) }
                point(inner, mid + TOOTH_BASE).let { lineTo(it.x, it.y) }
            }
            close()
        }
    drawPath(teeth, Palette.primary, style = stroke)
    drawCircle(Palette.primary, radius = outer * 0.3f, center = c, style = stroke)
}

/** Search: a magnifying glass, its handle to the bottom right. */
@Composable
fun SearchButton(
    label: String,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
) = LineIcon(label, modifier, onClick) { stroke ->
    val w = size.minDimension
    val lens = Offset(w * 0.42f, w * 0.42f)
    val r = w * 0.32f
    drawCircle(Palette.primary, radius = r, center = lens, style = stroke)
    // The handle starts on the lens rim, at 45°.
    val rim = lens + Offset(r * 0.7071f, r * 0.7071f)
    drawLine(Palette.primary, rim, Offset(w * 0.95f, w * 0.95f), stroke.width, StrokeCap.Round)
}

/** An album's title for people: the unknown album (files with no album or artist) has none. */
@Composable
internal fun albumTitle(title: String): String = title.ifEmpty { stringResource(R.string.album_unknown) }

/** "Artist · 2020" under an album; "unknown artist" when it has none (the unknown album). */
@Composable
internal fun albumCaption(album: AlbumTile): String {
    val artist = album.artist.ifEmpty { stringResource(R.string.header_unknown_artist) }
    return album.year?.let { stringResource(R.string.album_caption, artist, it.toInt()) } ?: artist
}

/** "on" or "off", a toggle setting's state. */
@Composable
internal fun onOff(on: Boolean): String = stringResource(if (on) R.string.setting_on else R.string.setting_off)
