// SPDX-License-Identifier: MIT
package io.github.groovist.app

import android.graphics.BitmapFactory
import android.util.LruCache
import androidx.activity.compose.BackHandler
import androidx.activity.compose.ReportDrawnWhen
import androidx.compose.foundation.Image
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.wrapContentSize
import androidx.compose.foundation.lazy.staggeredgrid.LazyVerticalStaggeredGrid
import androidx.compose.foundation.lazy.staggeredgrid.StaggeredGridCells
import androidx.compose.foundation.lazy.staggeredgrid.StaggeredGridItemSpan
import androidx.compose.foundation.lazy.staggeredgrid.rememberLazyStaggeredGridState
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.groovist.app.core.AlbumHeader
import io.github.groovist.app.core.AlbumSection
import io.github.groovist.app.core.AlbumSort
import io.github.groovist.app.core.AlbumTile
import io.github.groovist.app.core.App
import io.github.groovist.app.core.AppException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/** The grid's look (design notes "New tokens"); starting values for the design round. */
private object Grid {
    val left = 20.dp
    val right = 12.dp
    val gutter = 12.dp

    /** The right column starts this fraction of a tile lower. */
    const val OFFSET = 0.4f

    /** From a caption to the next tile. */
    val spacing = 24.dp
    val reflectionGap = 2.dp

    /** The reflection fades out within this fraction of the tile's height. */
    const val REFLECTION_DEPTH = 0.15f

    /** The bevel: light from the top left. */
    val litTop = Color.White.copy(alpha = 0.35f)
    val litLeft = Color.White.copy(alpha = 0.18f)
    val shadedBottom = Color.Black.copy(alpha = 0.55f)
    val shadedRight = Color.Black.copy(alpha = 0.35f)
    const val SHEEN = 0.10f
    const val SHEEN_END = 0.45f
    const val SHADE = 0.22f

    /** The placeholder's outline and title. */
    val outline = Color(0xFFBDBDBD)
    val placeholderPad = 10.dp
}

/** The remembered sort, as settings keys and values. */
private const val SORT_KEY = "album_sort"
private const val ORDER_KEY = "album_order"

/** `albums`: every album as a staggered grid, sorted from the list head (BRW-2 to BRW-4). */
@Composable
fun AlbumsPage(
    core: App,
    scanner: Scanner,
    queueing: Queueing,
    shown: Boolean,
    openAlbum: (Long) -> Unit,
) {
    // Selected albums, in selection order (their play order); none once the page isn't shown.
    var selected by remember { mutableStateOf(emptyList<Long>()) }
    LaunchedEffect(shown) { if (!shown) selected = emptyList() }
    BackHandler(enabled = shown && selected.isNotEmpty() && !LocalSheetOpen.current) { selected = emptyList() }
    var sort by remember { mutableStateOf<AlbumSort?>(null) }
    var ascending by remember { mutableStateOf(false) }
    // Read again after an import (BAK-6).
    LaunchedEffect(core, LocalImports.current) {
        withContext(Dispatchers.IO) {
            val saved = runCatching { core.setting(SORT_KEY) }.getOrNull()
            val s = AlbumSort.entries.firstOrNull { it.name == saved } ?: AlbumSort.YEAR
            val order = runCatching { core.setting(ORDER_KEY) }.getOrNull()
            ascending = order?.let { it == "asc" } ?: defaultAscending(s)
            sort = s
        }
    }
    val current = sort ?: return
    val scan by scanner.state.collectAsState()
    // Reloaded when a scan finishes, as well as when the sort changes.
    val done = scan as? ScanState.Done
    val sections by produceState<List<AlbumSection>?>(null, current, ascending, done) {
        value =
            withContext(Dispatchers.IO) {
                try {
                    core.albums(current, ascending)
                } catch (_: AppException) {
                    emptyList()
                }
            }
    }

    // The library is usable once the grid has its albums: Android reports the time from launch
    // ("Fully drawn" in logcat), which is how the cold start target is measured (PRF-2).
    ReportDrawnWhen { sections != null }

    val scope = rememberCoroutineScope()

    fun choose(
        s: AlbumSort,
        asc: Boolean,
    ) {
        sort = s
        ascending = asc
        // Off the main thread: a scan may hold the database for a while. Quick taps race,
        // so each write takes the lock and saves what's current then: the last one wins.
        scope.launch(Dispatchers.IO) {
            settingWrites.withLock {
                val now = sort ?: return@withLock
                runCatching {
                    core.setSetting(SORT_KEY, now.name)
                    core.setSetting(ORDER_KEY, if (ascending) "asc" else "desc")
                }
            }
        }
    }
    Box(Modifier.fillMaxSize()) {
        Column(Modifier.fillMaxSize()) {
            ListHead(
                current,
                ascending,
                next = {
                    val s = AlbumSort.entries[(current.ordinal + 1) % AlbumSort.entries.size]
                    choose(s, defaultAscending(s))
                },
                flip = { choose(current, !ascending) },
            )
            val list = sections ?: return@Column
            if (list.isEmpty()) {
                BasicText(
                    stringResource(R.string.albums_empty),
                    style = Type.body.copy(color = Palette.secondary),
                    modifier = Modifier.padding(horizontal = Space.margin, vertical = Space.rowGap),
                )
            } else {
                // A new sort starts at the top.
                key(current, ascending) {
                    AlbumGrid(list, selected, { selected = selected.toggled(it) }, openAlbum)
                }
            }
        }
        if (selected.isNotEmpty()) {
            AlbumSelectionBar(selected, queueing, Modifier.align(Alignment.BottomCenter)) { selected = emptyList() }
        }
    }
}

/** Serializes the sort settings' writes, so the last one saves the state shown. */
internal val settingWrites = Mutex()

/** Year starts newest first; A–Z and artist start A to Z. */
private fun defaultAscending(sort: AlbumSort) = sort != AlbumSort.YEAR

/**
 * The current sort, on the right: its name, which
 * steps year → A–Z → artist (each in its default direction), and its arrow, which flips ↓
 * and ↑.
 */
@Composable
private fun ListHead(
    sort: AlbumSort,
    ascending: Boolean,
    next: () -> Unit,
    flip: () -> Unit,
) {
    val label =
        stringResource(
            when (sort) {
                AlbumSort.YEAR -> R.string.sort_year
                AlbumSort.TITLE -> R.string.sort_title
                AlbumSort.ARTIST -> R.string.sort_artist
            },
        )
    val direction = stringResource(if (ascending) R.string.sort_ascending else R.string.sort_descending)
    val nextLabel = stringResource(R.string.sort_next)
    val flipLabel = stringResource(R.string.sort_flip)
    val sortedBy = stringResource(R.string.sort_by, label)
    Row(
        Modifier
            .fillMaxWidth()
            // At least a target tall, and taller at the largest font sizes rather than clipped.
            .heightIn(min = Space.touch)
            .padding(start = Grid.left - 4.dp, end = Grid.right),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Spacer(Modifier.weight(1f))
        BasicText(
            label,
            style = Type.item,
            modifier =
                Modifier
                    .semantics {
                        role = Role.Button
                        contentDescription = sortedBy
                    }.tiltPressable(onClickLabel = nextLabel, onClick = next)
                    // Inside the pressable node, so the whole 48 dp is the target (ACC-2).
                    .sizeIn(minWidth = Space.touch, minHeight = Space.touch)
                    .padding(horizontal = 4.dp, vertical = 11.dp),
        )
        Box(
            Modifier
                .size(Space.touch)
                .semantics {
                    role = Role.Button
                    contentDescription = direction
                }.tiltPressable(onClickLabel = flipLabel, onClick = flip),
            contentAlignment = Alignment.Center,
        ) { BasicText(if (ascending) "↑" else "↓", style = Type.item) }
    }
}

/**
 * Sections of two staggered columns, each under a header spanning both. A staggered grid puts
 * each item in the shorter column, so a spacer after a section's first album starts the right
 * column lower, the albums then alternate, and the next header lands below the taller column.
 */
@Composable
private fun AlbumGrid(
    sections: List<AlbumSection>,
    selected: List<Long>,
    toggle: (Long) -> Unit,
    openAlbum: (Long) -> Unit,
) {
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val tile = (maxWidth - Grid.left - Grid.right - Grid.gutter) / 2
        // The item spacing comes on top of the spacer.
        val stagger = (tile * Grid.OFFSET - Grid.spacing).coerceAtLeast(0.dp)
        val headers =
            HeaderWords(
                undated = stringResource(R.string.header_undated),
                symbol = stringResource(R.string.header_symbol),
                compilations = stringResource(R.string.header_compilations),
                unknownArtist = stringResource(R.string.header_unknown_artist),
            )
        val decade = stringResource(R.string.header_decade)
        // Each section's jump cell, and where its header sits in the grid.
        val keys = sections.map { headers.jumpKey(it.header) { y -> decade.format(y) } }
        val at =
            sections.runningFold(0) { i, s -> i + 1 + s.albums.size + if (s.albums.isEmpty()) 0 else 1 }
        val byYear = sections.any { it.header is AlbumHeader.Year || it.header == AlbumHeader.Undated }
        val cells =
            if (byYear) {
                decadeCells(
                    sections.mapNotNull { (it.header as? AlbumHeader.Year)?.year?.toInt() },
                    headers.undated.takeIf { sections.any { it.header == AlbumHeader.Undated } },
                ) { y -> decade.format(y) }
            } else {
                letterCells(headers.symbol, keys.filterNotNull())
            }
        val state = rememberLazyStaggeredGridState()
        val scope = rememberCoroutineScope()
        var jumping by remember { mutableStateOf(false) }
        if (jumping) {
            JumpList(cells, keys.filterNotNull().toSet(), if (byYear) 2 else 4, { jumping = false }) { cell ->
                jumping = false
                val i = keys.indexOf(cell)
                if (i >= 0) scope.launch { state.scrollToItem(at[i]) }
            }
        }
        LazyVerticalStaggeredGrid(
            columns = StaggeredGridCells.Fixed(2),
            modifier = Modifier.fillMaxSize(),
            state = state,
            // Room at the foot for the selection's actions over it.
            contentPadding =
                PaddingValues(
                    start = Grid.left,
                    end = Grid.right,
                    bottom = if (selected.isEmpty()) Grid.spacing else Space.actionRow + Grid.spacing,
                ),
            horizontalArrangement = Arrangement.spacedBy(Grid.gutter),
            verticalItemSpacing = Grid.spacing,
        ) {
            sections.forEachIndexed { i, section ->
                item(key = "h:$i", span = StaggeredGridItemSpan.FullLine, contentType = "header") {
                    SectionHeader(headers.text(section.header), keys[i] != null) { jumping = true }
                }
                section.albums.forEachIndexed { n, album ->
                    item(key = album.id, contentType = "album") {
                        val selecting = selected.isNotEmpty()
                        AlbumTileView(album, tile, album.id in selected, selecting, { toggle(album.id) }) {
                            if (selecting) toggle(album.id) else openAlbum(album.id)
                        }
                    }
                    if (n == 0) item(key = "s:$i", contentType = "stagger") { Spacer(Modifier.height(stagger)) }
                }
            }
        }
    }
}

private class HeaderWords(
    val undated: String,
    val symbol: String,
    val compilations: String,
    val unknownArtist: String,
) {
    fun text(header: AlbumHeader): String =
        when (header) {
            is AlbumHeader.Year -> header.year.toString()
            AlbumHeader.Undated -> undated
            is AlbumHeader.Letter -> header.letter
            AlbumHeader.Symbol -> symbol
            is AlbumHeader.Artist -> header.name
            AlbumHeader.Compilations -> compilations
            AlbumHeader.UnknownArtist -> unknownArtist
        }

    /**
     * The jump list cell a header goes to: its decade, letter, or its artist's letter. The
     * `Various Artists` and `unknown artist` groups have none.
     */
    fun jumpKey(
        header: AlbumHeader,
        decade: (Int) -> String,
    ): String? =
        when (header) {
            is AlbumHeader.Year -> decade(header.year.toInt() / 10 * 10)
            AlbumHeader.Undated -> undated
            is AlbumHeader.Letter -> header.letter
            AlbumHeader.Symbol -> symbol
            is AlbumHeader.Artist -> header.letter ?: symbol
            AlbumHeader.Compilations, AlbumHeader.UnknownArtist -> null
        }
}

/** A section header; one with a jump cell opens the jump list. */
@Composable
internal fun SectionHeader(
    text: String,
    jumps: Boolean,
    modifier: Modifier = Modifier,
    jump: () -> Unit,
) {
    val label = stringResource(R.string.jump_list)
    BasicText(
        text,
        style = Type.header,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier =
            modifier
                .padding(top = 8.dp)
                .semantics { heading() }
                .then(if (jumps) Modifier.tiltPressable(onClickLabel = label, onClick = jump) else Modifier),
    )
}

/** Square art (or the placeholder), then the two-line caption. */
@Composable
private fun AlbumTileView(
    album: AlbumTile,
    size: Dp,
    picked: Boolean,
    selecting: Boolean,
    toggle: () -> Unit,
    open: () -> Unit,
) {
    val caption = albumCaption(album)
    val title = albumTitle(album.title)
    val label = listOf(title, caption).joinToString(", ")
    val selectedText = stringResource(R.string.state_selected)
    val selectLabel = stringResource(R.string.action_select)
    Column(
        Modifier
            .width(size)
            .clearAndSetSemantics {
                contentDescription = label
                role = Role.Button
                if (picked) stateDescription = selectedText
                onClick {
                    open()
                    true
                }
                if (!selecting) {
                    onLongClick(selectLabel) {
                        toggle()
                        true
                    }
                }
            }.tiltPressable(onLongClick = toggle, onClick = open),
    ) {
        val bitmap = album.coverPath?.let { thumbnail(it) }
        Art(title, bitmap, size)
        BasicText(
            title,
            // Selected: the title in the accent (no check boxes).
            style = if (picked) Type.body.copy(color = accent) else Type.body,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(top = 4.dp),
        )
        BasicText(caption, style = Type.meta, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

/** The cover with its edge light, or the outlined title when there's none. */
@Composable
internal fun Art(
    title: String,
    bitmap: ImageBitmap?,
    size: Dp,
    bevel: Boolean = true,
) {
    if (bitmap == null) {
        Box(
            Modifier
                .size(size)
                .border(1.dp, Grid.outline)
                .padding(Grid.placeholderPad),
        ) {
            BasicText(
                title,
                style = Type.body.copy(color = Grid.outline, fontSize = 15.sp),
                overflow = TextOverflow.Ellipsis,
            )
        }
        return
    }
    Image(
        bitmap,
        contentDescription = null,
        contentScale = ContentScale.Crop,
        modifier = Modifier.size(size).then(if (bevel) Modifier.bevel() else Modifier),
    )
}

/**
 * The cover as a raised square under a light from the top left: lit top and left edges,
 * shaded bottom and right, and a faint sheen fading down the face.
 */
internal fun Modifier.bevel(): Modifier =
    drawWithContent {
        drawContent()
        drawRect(
            Brush.verticalGradient(
                0f to Color.White.copy(alpha = Grid.SHEEN),
                Grid.SHEEN_END to Color.Transparent,
                1f to Color.Black.copy(alpha = Grid.SHADE),
            ),
        )
        val thin = 1.dp.toPx()
        val thick = 1.5.dp.toPx()
        drawRect(Grid.litTop, size = size.copy(height = thin))
        drawRect(Grid.litLeft, size = size.copy(width = thin))
        drawRect(Grid.shadedBottom, topLeft = Offset(0f, size.height - thick), size = size.copy(height = thick))
        drawRect(Grid.shadedRight, topLeft = Offset(size.width - thick, 0f), size = size.copy(width = thick))
    }

/** The tile mirrored below it, faint and fading out. */
@Composable
internal fun Reflection(
    title: String,
    bitmap: ImageBitmap?,
    size: Dp,
    strength: Float,
) {
    val depth = size * Grid.REFLECTION_DEPTH
    Box(
        Modifier
            .padding(top = Grid.reflectionGap)
            .size(size, depth)
            .clipToBounds()
            .graphicsLayer {
                alpha = strength
                compositingStrategy = CompositingStrategy.Offscreen
            }.drawWithContent {
                drawContent()
                drawRect(
                    Brush.verticalGradient(listOf(Color.Black, Color.Transparent), startY = 0f, endY = this.size.height),
                    blendMode = BlendMode.DstIn,
                    topLeft = Offset.Zero,
                )
            },
    ) {
        // The whole tile flipped, so its bottom edge meets the gap; the box shows its top.
        // Without the bevel: its shaded bottom edge would open the reflection with a dark band.
        Box(
            Modifier
                .wrapContentSize(Alignment.TopStart, unbounded = true)
                .size(size)
                .graphicsLayer { scaleY = -1f },
        ) { Art(title, bitmap, size, bevel = false) }
    }
}

/** The largest art whose [Reflection] still fits under it in [height]. */
internal fun reflectedSide(height: Dp): Dp = (height - Grid.reflectionGap) / (1 + Grid.REFLECTION_DEPTH)

/** Decoded thumbnails, kept while there's room (an eighth of the heap). */
private val thumbnails =
    object : LruCache<String, ImageBitmap>((Runtime.getRuntime().maxMemory() / 8).toInt()) {
        override fun sizeOf(
            key: String,
            value: ImageBitmap,
        ): Int = value.width * value.height * 4
    }

/** A thumbnail file as an image, decoded off the main thread; null until then, or if it can't be. */
@Composable
internal fun thumbnail(path: String): ImageBitmap? {
    val cached = thumbnails.get(path)
    if (cached != null) return cached
    val loaded by produceState<ImageBitmap?>(null, path) {
        value =
            withContext(Dispatchers.IO) {
                BitmapFactory.decodeFile(path)?.asImageBitmap()?.also { thumbnails.put(path, it) }
            }
    }
    return loaded
}
