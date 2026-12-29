package io.github.behzade.farcaster.mobile

import android.text.TextDirectionHeuristics
import androidx.compose.animation.core.spring
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.layout.LazyLayoutCacheWindow
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import io.github.behzade.farcaster.mobile.core.*
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

internal val DrawerState.isOpenOrOpening get() = isOpen || targetValue == DrawerValue.Open

// open() overshoots and rescales the sheet. The drawer rounds its offset to whole pixels.
@Suppress("DEPRECATION")
internal suspend fun DrawerState.openWithoutOvershoot() {
    animateTo(DrawerValue.Open, spring(visibilityThreshold = 0.5f))
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun rememberDrawerListState() = rememberLazyListState(
    cacheWindow = remember { LazyLayoutCacheWindow(aheadFraction = 0.4f, behindFraction = 0.25f) },
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SessionDrawer(
    model: ChatModel,
    machines: List<Machine>,
    selected: Selection?,
    grouped: Boolean,
    refresh: Int,
    projectTabs: List<ProjectTab>,
    activeDraft: ProjectTab?,
    drawer: DrawerState,
    close: () -> Unit,
    settings: () -> Unit,
    create: () -> Unit,
    choose: (Machine, Chat) -> Unit,
    chooseDraft: (Machine, ProjectTab) -> Unit,
    discardDraft: suspend (ProjectTab) -> Unit,
    setArchived: suspend (Machine, Chat, Boolean) -> Unit,
) {
    val scope = rememberCoroutineScope()
    val search = rememberTextFieldState()
    val query = search.text.toString().trim()
    var pendingAction by remember { mutableStateOf<DrawerAction?>(null) }
    var working by remember { mutableStateOf(false) }
    var actionError by remember { mutableStateOf<String?>(null) }
    val catalogs = model.catalogs
    val machineIds = machines.map(Machine::id)
    val now = remember { mutableStateOf(System.currentTimeMillis().toULong()) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(drawer, machineIds, catalogs, query, refresh, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            snapshotFlow { drawer.isOpenOrOpening }.collectLatest { visible ->
                if (visible) while (true) {
                    machineIds.forEach { catalogs.refresh(it, query) }
                    // Fetch immediately, but update timestamps after the drawer opens.
                    if (!drawer.isOpen) snapshotFlow { drawer.isOpen }.first { it }
                    now.value = System.currentTimeMillis().toULong()
                    delay(5_000)
                }
            }
        }
    }

    fun perform(action: suspend () -> Unit) {
        if (working) return
        actionError = null
        working = true
        scope.launch {
            try {
                handling({ actionError = it }, work = action)
            } finally {
                pendingAction = null
                working = false
            }
        }
    }

    fun changeOrder(machine: Machine, operation: suspend MobileClient.() -> Unit) = perform {
        model.call(operation)
        catalogs.sidebarChanged(machine.id)
    }

    val list = rememberDrawerListState()
    val catalogsForQuery = machineIds.map { catalogs[it].results(query) }
    var sections by remember(machineIds, grouped, query) { mutableStateOf(DrawerLists()) }
    LaunchedEffect(machineIds, catalogsForQuery, projectTabs, query, grouped) {
        val updated = withContext(Dispatchers.Default) {
            drawerItems(machineIds, catalogsForQuery, projectTabs, query, grouped)
        }
        // Defer refreshes during a fling, but always show the first results.
        if (list.isScrollInProgress && !sections.empty) {
            snapshotFlow { list.isScrollInProgress }.first { !it }
        }
        sections = updated
    }

    ModalDrawerSheet(
        drawerState = drawer,
        modifier = Modifier.widthIn(max = 386.dp).fillMaxWidth(0.9f),
        drawerShape = RectangleShape,
        drawerContainerColor = colors.panel,
        drawerContentColor = colors.text,
    ) {
        Column(
            Modifier.fillMaxHeight().imePadding()
                .windowInsetsPadding(WindowInsets.displayCutout.only(WindowInsetsSides.Horizontal)),
        ) {
            Row(
                Modifier.fillMaxWidth().padding(end = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                IconButton(onClick = close) { Glyph(R.drawable.fc_sidebar_simple, "Close sessions", 20.dp) }
                Text("Sessions", Modifier.weight(1f), style = MaterialTheme.typography.titleMedium,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (machines.isNotEmpty()) TextButton(onClick = create) {
                    Glyph(R.drawable.fc_plus, size = 16.dp, tint = colors.accent)
                    Spacer(Modifier.width(4.dp))
                    Text("New session")
                }
            }
            if (machines.isNotEmpty()) Box(Modifier.padding(horizontal = screenInset).padding(top = 4.dp, bottom = 12.dp)) {
                SearchField(search, "Search sessions")
            }
            HorizontalDivider(Modifier.padding(horizontal = screenInset))
            Problem(actionError, Modifier.padding(horizontal = screenInset))
            val paired = machines.isNotEmpty()
            val showingWork = sections.working.isNotEmpty()
            var workingExpanded by rememberSaveable { mutableStateOf(true) }
            var archivedExpanded by rememberSaveable(query.isNotEmpty()) { mutableStateOf(query.isNotEmpty()) }
            val reorder = remember(list, sections) { DrawerReorder(list, sections.movable) }
            val totals = catalogsForQuery.mapNotNull { it?.counts }
            val updates = machines.mapNotNull { machine ->
                val reason = catalogs[machine.id].updateRequired ?: return@mapNotNull null
                machine.id to if (machines.size == 1) reason else "${machine.label} · $reason"
            }
            val archivedCount = maxOf(sections.archived.size, totals.sumOf { it.archived.toInt() })
            val workingCount = maxOf(sections.working.size, totals.sumOf { it.working.toInt() })
            fun more(section: (DrawerCounts) -> UInt) = machineIds.filter { id ->
                val catalog = catalogs[id]
                val result = catalog.results(query) ?: return@filter false
                val next = result.next ?: return@filter false
                val counts = result.counts ?: return@filter false
                catalog.online == true && section(counts) > next
            }
            fun LazyListScope.loadMore(ids: List<String>, label: String) {
                if (ids.isNotEmpty()) item(key = label) {
                    TextButton(onClick = { ids.forEach { catalogs.loadMore(it, query) } },
                        enabled = ids.any { !catalogs[it].loading }) { Text(label) }
                }
            }
            fun LazyListScope.chats(entries: List<DrawerItem>, draggable: Boolean = false) {
                items(entries, key = DrawerItem::key, contentType = DrawerItem::contentType) { entry ->
                    val machine = machines[entry.machine]
                    val machineLabel = machine.label.takeIf { machines.size > 1 }
                    if (entry.heading != null) {
                        Row(
                            Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 8.dp),
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Glyph(R.drawable.fc_folder, size = 14.dp)
                            Text(entry.heading, color = colors.muted, style = MaterialTheme.typography.labelLarge,
                                maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                    } else when (val row = entry.row) {
                        is DrawerRow.Session -> {
                            val chat = row.chat
                            val archived = chat.drawer.archived
                            val indented = draggable && chat.drawer.pin == null && (grouped || chat.drawer.folder != null)
                            SessionRow(
                                entry, machineLabel, now, grouped && indented, indented,
                                selected = activeDraft == null && selected?.machine?.id == machine.id && selected.session == chat.id,
                                open = { choose(machine, chat) },
                                pin = if (chat.drawer.position != null && !archived) ({
                                    changeOrder(machine) { setPinned(machine.id, chat.id, chat.drawer.pin == null) }
                                }) else null,
                                reorder = reorder.takeIf { draggable && entry.key in sections.movable },
                                move = { target, after ->
                                    changeOrder(machine) { moveSession(machine.id, chat.id, target.id, after, grouped) }
                                },
                                action = {
                                    if (archived) {
                                        perform { setArchived(machine, chat, false) }
                                    } else {
                                        pendingAction = DrawerAction("Archive session?", chat.title, "Archive") {
                                            setArchived(machine, chat, true)
                                        }
                                        actionError = null
                                    }
                                },
                            )
                        }
                        is DrawerRow.Draft -> SessionRow(
                            entry, machineLabel, now, grouped, grouped,
                            selected = activeDraft?.id?.contentEquals(row.tab.id) == true,
                            open = { chooseDraft(machine, row.tab) },
                            action = {
                                pendingAction = DrawerAction("Discard draft?", row.tab.project.name, "Discard") {
                                    discardDraft(row.tab)
                                }
                                actionError = null
                            },
                        )
                    }
                }
            }

            BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
                // Both lower panels keep their headings in reach on a long session list.
                val room = (maxHeight - if (showingWork) 88.dp else 44.dp).coerceAtLeast(0.dp)
                val lowerLimit = minOf(192.dp, room * if (showingWork && workingExpanded && archivedExpanded) 0.34f else 0.52f)
                Column(Modifier.fillMaxSize()) {
                    LazyColumn(Modifier.weight(1f), state = list, contentPadding = PaddingValues(8.dp)) {
                        if (!paired) item {
                            EmptyChat("Pair with another Farcaster device", Modifier.fillParentMaxSize(),
                                action = "Open pairing", perform = settings)
                        }
                        for ((id, reason) in updates) item("update-$id") {
                            Problem(reason, Modifier.padding(8.dp))
                        }
                        if (sections.pinned.isNotEmpty()) {
                            item("pinned") { SectionHeading("Pinned", R.drawable.fc_push_pin,
                                maxOf(sections.pinned.size, totals.sumOf { it.pinned.toInt() })) }
                            chats(sections.pinned, draggable = true)
                            item("after-pins") { HorizontalDivider(Modifier.padding(8.dp)) }
                        }
                        chats(sections.active, draggable = true)
                        if (sections.empty && paired && updates.isEmpty()) {
                            val searched = machineIds.map { catalogs[it] }
                            val message = when {
                                query.isEmpty() -> "No sessions loaded"
                                searched.any { it.loading || it.query != query } -> "Searching sessions…"
                                searched.all { it.results(query) != null && it.online == true } -> "No matching sessions"
                                else -> "Search results unavailable"
                            }
                            item { Text(message, Modifier.padding(12.dp), color = colors.muted) }
                        }
                        loadMore(more {
                            maxOf(it.active, it.pinned, if (grouped) it.working else 0u)
                        }, "More sessions")
                    }
                    if (showingWork) DrawerSection(
                        WORKING_STATUS, R.drawable.fc_spinner_gap, workingCount, lowerLimit,
                        workingExpanded, { workingExpanded = !workingExpanded },
                    ) {
                        chats(sections.working)
                        loadMore(more { it.working }, "More working sessions")
                    }
                    if (paired) DrawerSection(
                        "Archived", R.drawable.fc_archive, archivedCount, lowerLimit,
                        archivedExpanded, { archivedExpanded = !archivedExpanded },
                    ) {
                        if (sections.archived.isEmpty()) item {
                            Text(if (query.isBlank()) "No archived sessions" else "No archived matches",
                                Modifier.padding(8.dp), color = colors.muted, style = MaterialTheme.typography.bodyMedium)
                        }
                        chats(sections.archived)
                        loadMore(more { it.archived }, "More archived sessions")
                    }
                }
            }
            HorizontalDivider(Modifier.padding(horizontal = screenInset))
            val desktop = machines.firstOrNull { it.id == selected?.machine?.id } ?: machines.firstOrNull()
            val online = desktop?.let { catalogs[it.id].online }
            Row(
                Modifier.fillMaxWidth().heightIn(min = 52.dp)
                    .clickable(role = Role.Button, onClickLabel = "Settings", onClick = settings)
                    .padding(horizontal = screenInset),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Glyph(R.drawable.fc_globe, when (online) { true -> "Online"; false -> "Offline"; null -> null },
                    tint = if (online == true) colors.success else colors.muted)
                Text(desktop?.label ?: "Unpaired", Modifier.weight(1f), style = MaterialTheme.typography.labelLarge,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
                Glyph(R.drawable.fc_gear_six, "Settings")
            }
        }
    }

    pendingAction?.let { action ->
        AlertDialog(
            onDismissRequest = { if (!working) pendingAction = null },
            title = { Text(action.title) },
            text = { Text(action.detail) },
            confirmButton = {
                TextButton(enabled = !working, onClick = { perform(action.run) }) { Text(action.label) }
            },
            dismissButton = { TextButton(enabled = !working, onClick = { pendingAction = null }) { Text("Cancel") } },
        )
    }
}

private data class DrawerAction(val title: String, val detail: String, val label: String, val run: suspend () -> Unit)

@Composable
private fun DrawerSection(
    title: String, icon: Int, count: Int, limit: Dp, expanded: Boolean, toggle: () -> Unit,
    content: LazyListScope.() -> Unit,
) {
    HorizontalDivider(Modifier.padding(horizontal = screenInset))
    SectionHeading(title, icon, count, expanded, toggle)
    if (expanded) LazyColumn(
        Modifier.heightIn(max = limit), state = rememberDrawerListState(),
        contentPadding = PaddingValues(horizontal = 8.dp), content = content,
    )
}

@Composable
private fun SectionHeading(
    title: String, icon: Int, count: Int, expanded: Boolean? = null, toggle: () -> Unit = {},
) {
    val action = if (expanded == null) Modifier else Modifier
        .clickable(role = Role.Button, onClickLabel = if (expanded) "Collapse $title" else "Expand $title", onClick = toggle)
        .semantics { stateDescription = if (expanded) "Expanded" else "Collapsed" }
    Row(
        Modifier.fillMaxWidth().then(action).heightIn(min = if (expanded == null) 32.dp else 44.dp)
            .padding(horizontal = if (expanded == null) 8.dp else screenInset),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Glyph(icon, size = 16.dp)
        Text(title, style = MaterialTheme.typography.labelLarge, color = colors.muted)
        Text(count.toString(), style = MaterialTheme.typography.labelMedium, color = colors.subtle, modifier = Modifier.weight(1f))
        if (expanded != null) Glyph(if (expanded) R.drawable.fc_caret_down else R.drawable.fc_caret_right, size = 14.dp)
    }
}

private fun sessionAge(updated: ULong, now: ULong): String {
    val minutes = (now - updated.coerceAtMost(now)) / 60_000u
    return when {
        minutes == 0uL -> "now"
        minutes < 60uL -> "${minutes}m"
        minutes < 1440uL -> "${minutes / 60u}h"
        else -> "${minutes / 1440u}d"
    }
}

@Composable
private fun SessionRow(
    item: DrawerItem, machine: String?, now: State<ULong>, grouped: Boolean, indented: Boolean, selected: Boolean,
    open: () -> Unit, action: () -> Unit, pin: (() -> Unit)? = null,
    reorder: DrawerReorder? = null, move: (Chat, Boolean) -> Unit = { _, _ -> },
) {
    var menu by remember { mutableStateOf(false) }
    val row = item.row
    val chat = item.chat
    val title = chat?.title?.takeIf(String::isNotBlank) ?: "New session"
    val project = when (row) {
        is DrawerRow.Session -> row.chat.project
        is DrawerRow.Draft -> row.tab.project.name
    }
    val age = row.order.updatedMs?.let { updated ->
        remember(updated, now) { derivedStateOf { sessionAge(updated, now.value) } }.value
    }
    val context = listOfNotNull(project.takeIf { !grouped && it.isNotBlank() }, machine, age).joinToString(" · ")
    val actions = when {
        chat == null -> action
        chat.draft && pin == null && !chat.drawer.archived -> null
        else -> ({ menu = true })
    }
    val actionLabel = if (chat == null) "Discard draft" else "Session actions"
    val gestures = if (reorder != null && actions != null) {
        Modifier.clickable(role = Role.Button, onClick = open).reorderChat(reorder, item, actions, move)
    } else Modifier.combinedClickable(role = Role.Button, onClick = open,
        onLongClickLabel = actionLabel.takeIf { actions != null }, onLongClick = actions)
    Column(
        Modifier.fillMaxWidth().clip(MaterialTheme.shapes.small)
            .then(if (selected) Modifier.background(colors.panelSelection) else Modifier)
            .semantics {
                this.selected = selected
                if (item.badge == null && item.status != null) stateDescription = item.status
            }
            .then(gestures)
            .padding(start = if (indented) 28.dp else 8.dp, end = 8.dp, top = 6.dp, bottom = 6.dp),
    ) {
        val rtl = remember(title) { TextDirectionHeuristics.FIRSTSTRONG_LTR.isRtl(title, 0, title.length) }
        val style = MaterialTheme.typography.bodyMedium
        Text(
            title, Modifier.fillMaxWidth(), color = colors.text, maxLines = 1, overflow = TextOverflow.Ellipsis,
            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
            style = if (rtl) style.copy(
                fontFamily = vazirmatn, textAlign = TextAlign.Right, textDirection = TextDirection.Rtl,
            ) else style.copy(textDirection = TextDirection.Ltr),
        )
        Row(
            Modifier.fillMaxWidth().heightIn(min = 22.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(context, Modifier.weight(1f), color = colors.subtle, style = MaterialTheme.typography.bodySmall,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            Box {
                val trigger = if (actions == null) Modifier else
                    Modifier.clickable(role = Role.Button, onClickLabel = actionLabel, onClick = actions)
                Row(trigger, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    if (item.badge != null) SessionStatus(item.badge)
                    else if (actions != null) Glyph(R.drawable.fc_dots_three, actionLabel, size = 18.dp)
                    if (chat == null) Glyph(R.drawable.fc_x, actionLabel, size = 14.dp)
                }
                if (chat != null && menu) DropdownMenu(expanded = true, onDismissRequest = { menu = false }) {
                    SessionProvider(chat)
                    if (pin != null) DropdownMenuItem(
                        text = { Text(if (chat.drawer.pin == null) "Pin" else "Unpin") },
                        leadingIcon = { Glyph(R.drawable.fc_push_pin) },
                        onClick = { menu = false; pin() },
                    )
                    if (!chat.draft || chat.drawer.archived) DropdownMenuItem(
                        text = { Text(if (chat.drawer.archived) "Restore" else "Archive") },
                        leadingIcon = { Glyph(R.drawable.fc_archive) },
                        onClick = { menu = false; action() },
                    )
                }
            }
        }
    }
}

@Composable
internal fun RowScope.SessionStatus(status: String) {
    val (icon, tint) = when (status) {
        "Done" -> R.drawable.fc_check_circle to colors.success
        "Needs input" -> R.drawable.fc_warning_circle to colors.warning
        "Waiting" -> R.drawable.fc_hourglass to colors.indicator
        "Failed" -> R.drawable.fc_x_circle to colors.error
        WORKING_STATUS -> R.drawable.fc_spinner_gap to colors.indicator
        "Compacting" -> R.drawable.fc_arrows_clockwise to colors.indicator
        "Retrying" -> R.drawable.fc_repeat to colors.indicator
        "Stopped" -> R.drawable.fc_stop to colors.indicator
        "Draft" -> R.drawable.fc_pencil_simple to colors.subtle
        else -> null to colors.muted
    }
    if (icon != null) Glyph(icon, status.takeIf { it == "Done" }, 16.dp, tint)
    if (status != "Done") Text(status, color = tint, style = MaterialTheme.typography.bodySmall,
        maxLines = 1, overflow = TextOverflow.Ellipsis)
}

@Composable
private fun SessionProvider(chat: Chat) {
    val (providerIcon, provider) = when (chat.backend.lowercase()) {
        "antigravity-acp", "antigravity" -> R.drawable.fc_harness_antigravity to "Antigravity"
        "claude" -> R.drawable.fc_harness_claude to "Claude"
        "codex-cli", "codex" -> R.drawable.fc_harness_codex to "Codex"
        "cursor-cli", "cursor" -> R.drawable.fc_harness_cursor to "Cursor"
        "opencode" -> R.drawable.fc_harness_opencode to "OpenCode"
        "pi" -> R.drawable.fc_harness_pi to "Pi"
        else -> R.drawable.fc_code to chat.backend.ifBlank { "Unknown provider" }
    }
    Row(
        Modifier.padding(horizontal = screenInset, vertical = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Glyph(providerIcon, size = 16.dp)
        Text(provider, color = colors.muted, style = MaterialTheme.typography.bodyMedium)
    }
}
