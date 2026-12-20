package io.github.behzade.farcaster.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import io.github.behzade.farcaster.mobile.core.*

internal const val WORKING_STATUS = "Working"

internal sealed interface DrawerRow {
    val order: DrawerSession

    data class Session(val chat: Chat) : DrawerRow { override val order get() = chat.drawer }
    data class Draft(val tab: ProjectTab) : DrawerRow { override val order = tab.drawer.copy(draft = true) }
}

internal class DrawerItem(
    val key: String, val machine: Int, val row: DrawerRow, val heading: String? = null,
    inWorkingSection: Boolean = false,
) {
    val chat = (row as? DrawerRow.Session)?.chat?.takeIf { heading == null }
    val status = when {
        heading != null -> null
        chat == null || chat.drawer.draft -> "Draft"
        else -> chat.status ?: WORKING_STATUS.takeIf { chat.running }
    }
    val badge = status?.takeUnless { inWorkingSection && it == WORKING_STATUS }

    // Project drafts have a separate discard button even when a session also says "Draft".
    val contentType = when {
        heading != null -> "heading"
        row is DrawerRow.Draft -> "project-draft"
        else -> badge ?: "idle"
    }
}

internal class DrawerLists(
    val pinned: List<DrawerItem> = emptyList(),
    val active: List<DrawerItem> = emptyList(),
    val working: List<DrawerItem> = emptyList(),
    val archived: List<DrawerItem> = emptyList(),
) {
    val movable = (pinned.asSequence() + active.asSequence())
        .filter { it.chat?.drawer?.position != null }.associateBy { it.key }
    val empty get() = pinned.isEmpty() && active.isEmpty() && working.isEmpty() && archived.isEmpty()
}

internal fun drawerItems(
    machines: List<String>,
    results: List<SessionCatalogs.Results?>,
    tabs: List<ProjectTab>,
    query: String,
    grouped: Boolean,
): DrawerLists {
    val drafts = tabs.filter {
        it.project.name.contains(query, ignoreCase = true) || "New session".contains(query, ignoreCase = true)
    }.groupBy(ProjectTab::machine)
    val rows = machines.mapIndexed { index, machine ->
        results[index]?.chats.orEmpty().map(DrawerRow::Session) + drafts[machine].orEmpty().map(DrawerRow::Draft)
    }
    if (rows.all { it.isEmpty() }) return DrawerLists()
    val order = drawerOrder(rows.map { chats -> DrawerCatalog(chats.map(DrawerRow::order)) }, grouped)
    fun item(entry: DrawerEntry, inWorkingSection: Boolean = false): DrawerItem = when (entry) {
        is DrawerEntry.Project -> {
            val machine = entry.machine.toInt()
            val row = rows[machine][entry.index.toInt()]
            val heading = row.order.project.ifBlank { "Other sessions" }
            DrawerItem("project:${row.order.projectUid ?: "$machine:$heading"}", machine, row, heading)
        }
        is DrawerEntry.Folder -> {
            val machine = entry.machine.toInt()
            val row = rows[machine][entry.index.toInt()]
            DrawerItem("folder:$machine:${row.order.folderPosition}", machine, row, row.order.folder.orEmpty())
        }
        is DrawerEntry.Session -> {
            val machine = entry.machine.toInt()
            val row = rows[machine][entry.index.toInt()]
            val key = when (row) {
                is DrawerRow.Session -> "${machines[machine]}:${row.chat.id}"
                is DrawerRow.Draft -> "draft:${row.tab.id.joinToString(",")}"
            }
            DrawerItem(key, machine, row, inWorkingSection = inWorkingSection)
        }
    }
    return DrawerLists(
        pinned = order.pinned.map(::item),
        active = order.active.map(::item),
        working = order.working.map { item(it, inWorkingSection = true) },
        archived = order.archived.map(::item),
    )
}

internal class DrawerReorder(val list: LazyListState, val movable: Map<String, DrawerItem>) {
    var source by mutableStateOf<String?>(null)
    var target by mutableStateOf<Pair<String, Boolean>?>(null)

    fun clear() {
        source = null
        target = null
    }

    fun aim(item: DrawerItem, y: Float) {
        val hit = list.layoutInfo.visibleItemsInfo.firstOrNull { y >= it.offset && y < it.offset + it.size }
        val row = hit?.let { movable[it.key] }
        target = if (hit != null && row != null && row.machine == item.machine && row.key != item.key) {
            row.key to (y >= hit.offset + hit.size / 2f)
        } else null
    }
}

@Composable
internal fun Modifier.reorderChat(
    reorder: DrawerReorder, item: DrawerItem, menu: () -> Unit, move: (Chat, Boolean) -> Unit,
): Modifier {
    val accent = colors.accent
    val currentMove by rememberUpdatedState(move)
    val currentMenu by rememberUpdatedState(menu)
    return this
        .semantics { onLongClick("Session actions") { currentMenu(); true } }
        .then(if (reorder.source == item.key) Modifier.background(colors.highlight) else Modifier)
        .drawBehind {
            val (key, after) = reorder.target ?: return@drawBehind
            if (key == item.key) {
                val y = if (after) size.height else 0f
                drawLine(accent, Offset(0f, y), Offset(size.width, y), 3.dp.toPx())
            }
        }
        .pointerInput(reorder, item.key) {
            var start = 0f
            var y = 0f
            var moved = false
            try {
                detectDragGesturesAfterLongPress(
                    onDragStart = { point ->
                        val row = reorder.list.layoutInfo.visibleItemsInfo.firstOrNull { it.key == item.key }
                        start = (row?.offset ?: 0) + point.y
                        y = start
                        moved = false
                        reorder.source = item.key
                    },
                    onDrag = { change, delta ->
                        change.consume()
                        y += delta.y
                        moved = moved || kotlin.math.abs(y - start) > viewConfiguration.touchSlop
                        if (moved) reorder.aim(item, y)
                    },
                    onDragCancel = reorder::clear,
                    onDragEnd = {
                        val target = reorder.target
                        reorder.clear()
                        if (!moved) currentMenu()
                        else if (target != null) reorder.movable[target.first]?.chat?.let { currentMove(it, target.second) }
                    },
                )
            } finally {
                if (reorder.source == item.key) reorder.clear()
            }
        }
}
