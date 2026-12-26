package io.github.behzade.farcaster.mobile

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.*
import io.github.behzade.farcaster.mobile.core.*
import io.github.behzade.farcaster.mobile.core.Row as TranscriptRow
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

// Newest first, as in the reversed LazyColumn. Only an expanded activity
// adds its detail rows to the list the UI indexes.
internal class HistoryEntry(
    row: TranscriptRow,
    body: List<MessageSection>? = null,
    val activity: List<TranscriptRow>? = null,
) {
    val kind = row.kind
    var row by mutableStateOf(row, referentialEqualityPolicy())
        private set
    var body by mutableStateOf(body, referentialEqualityPolicy())
        private set

    suspend fun stream(update: TranscriptRow, palette: Palette) {
        body = withContext(Dispatchers.Default) { update.renderMessage(palette) }
        row = update
    }

    val heading = activity?.let { activityHeading(it.asReversed().mapNotNull(TranscriptRow::activity)) }
    val detail = row.activity != null && activity == null
    val key = if (detail) "activity-detail:${row.index}" else row.index.toLong()
    val contentType = when {
        detail -> "activity-detail"
        activity != null -> "activity-heading"
        else -> row.kind
    }
}

private fun TranscriptRow.messageEntry(palette: Palette) = HistoryEntry(this, renderMessage(palette))

private fun List<TranscriptRow>.activityEntry() = HistoryEntry(last(), activity = this)

private fun group(rows: List<TranscriptRow>, palette: Palette) = buildList {
    var start = 0
    while (start < rows.size) {
        val row = rows[start]
        if (row.activity == null) {
            add(row.messageEntry(palette))
            start++
        } else {
            var end = start + 1
            while (end < rows.size && rows[end].activity != null) end++
            add(rows.subList(start, end).activityEntry())
            start = end
        }
    }
}

private fun join(newer: List<HistoryEntry>, older: List<HistoryEntry>): List<HistoryEntry> {
    val left = newer.lastOrNull()?.activity
    val right = older.firstOrNull()?.activity
    if (left == null || right == null) return newer + older
    return newer.dropLast(1) + (left + right).activityEntry() + older.drop(1)
}

private class Timeline(val entries: List<HistoryEntry> = emptyList()) {
    val first = entries.lastOrNull()?.row?.index ?: 0uL
    val submissions = entries.mapNotNullTo(hashSetOf()) { entry ->
        if (entry.kind == RowKind.USER) entry.row.submissionId else null
    }

    fun replace(page: HistoryPage, palette: Palette): Timeline {
        val start = page.total - page.rows.size.toULong()
        val updates = group(page.rows.reversed(), palette)
        // The desktop only omits a prefix when it verified the resident revision.
        if (start == page.first) return Timeline(updates)
        if (updates.isEmpty()) return this
        // An update can start inside a collapsed group.
        val older = entries.dropWhile { it.row.index >= start }
        val boundary = older.firstOrNull()?.activity
        val retained = if (boundary != null && boundary.first().index >= start) {
            listOf(boundary.dropWhile { it.index >= start }.activityEntry()) + older.drop(1)
        } else older
        return Timeline(join(updates, retained))
    }

    fun prepend(page: HistoryPage, palette: Palette) =
        Timeline(join(entries, group(page.rows.reversed(), palette)))
}

internal val HistoryPage.needsDesktopInput get() = status == "Needs input" && questions == null

internal class ResidentHistory {
    val list = LazyListState()
    var details by mutableStateOf<ChatDetails?>(null)
    var page by mutableStateOf<HistoryPage?>(null)
        private set
    var revision: ULong? = null
        private set
    var missing by mutableStateOf(false)
        private set
    var verified by mutableStateOf(false)
    val questionForms = QuestionForms()
    val expandedActivity = mutableStateMapOf<ULong, Boolean>()
    val expandedActivityItems = mutableStateMapOf<ULong, Boolean>()
    private var timeline by mutableStateOf(Timeline())
    private var palette: Palette? = null
    private val changes = Mutex()

    val livePage get() = page.takeIf { verified }
    val first get() = timeline.first
    val submissionIds get() = timeline.submissions
    val entries by derivedStateOf {
        val entries = timeline.entries
        if (expandedActivity.isEmpty()) entries else buildList {
            for (entry in entries) {
                if (entry.activity != null && expandedActivity[entry.row.index] == true) {
                    entry.activity.forEach { add(HistoryEntry(it)) }
                }
                add(entry)
            }
        }
    }

    suspend fun restyle(colors: Palette) = changes.withLock {
        if (palette === colors) return@withLock
        val current = timeline
        if (current.entries.isNotEmpty()) {
            timeline = withContext(Dispatchers.Default) {
                Timeline(current.entries.map {
                    if (it.activity != null) it else it.row.messageEntry(colors)
                })
            }
        }
        palette = colors
    }

    suspend fun replace(update: HistoryPage, colors: Palette, saved: Boolean = false) = changes.withLock {
        val current = timeline
        val latest = current.entries.firstOrNull()
        val row = update.rows.singleOrNull()
        // Let Compose invalidate just this bubble. An off-screen reply can
        // stream without recomposing the list or the composer.
        if (row?.kind == RowKind.ASSISTANT && latest?.kind == row.kind &&
            latest.row.index == row.index && (row.index > update.first || current.first == update.first)
        ) {
            latest.stream(row, colors)
        } else {
            val next = withContext(Dispatchers.Default) { current.replace(update, colors) }
            val follow = list.firstVisibleItemIndex == 0 && list.firstVisibleItemScrollOffset < 24
            if (update.total < (page?.total ?: 0uL)) clearExpansion()
            if (follow && update.total != page?.total) list.requestScrollToItem(0)
            timeline = next
        }
        palette = colors
        revision = update.revision
        // Only metadata is observed by the chat screen.
        page = update.copy(revision = null, rows = emptyList())
        if (!saved) questionForms.update(update.questions, update.needsDesktopInput)
        missing = false
        verified = !saved
    }

    suspend fun prepend(older: HistoryPage, before: ULong, colors: Palette) = changes.withLock {
        if (first != before) return@withLock
        val current = timeline
        val next = withContext(Dispatchers.Default) { current.prepend(older, colors) }
        val boundary = current.entries.lastOrNull()?.activity
        if (boundary != null && older.rows.last().activity != null) {
            // The merged heading stays at the same list position.
            val merged = next.entries[current.entries.lastIndex]
            val expanded = expandedActivity.remove(before) == true
            if (expanded) expandedActivity[merged.row.index] = true
            val anchor = list.firstVisibleItemIndex
            if (list.layoutInfo.visibleItemsInfo.any { it.index == anchor && it.key == before.toLong() }) {
                val shift = if (expanded) checkNotNull(merged.activity).size - boundary.size else 0
                list.requestScrollToItem(anchor + shift, list.firstVisibleItemScrollOffset)
            }
        }
        timeline = next
    }

    suspend fun unavailable() = changes.withLock {
        page = null
        revision = null
        timeline = Timeline()
        verified = false
        missing = true
        details = null
        clearExpansion()
    }

    private fun clearExpansion() {
        expandedActivity.clear()
        expandedActivityItems.clear()
        questionForms.clear()
    }
}
