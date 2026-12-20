package io.github.behzade.farcaster.mobile

import android.text.TextDirectionHeuristics
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.material3.*
import androidx.compose.runtime.*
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
import androidx.compose.ui.unit.dp
import io.github.behzade.farcaster.mobile.core.*
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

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
    archived: (Machine, Chat) -> Unit,
) {
    val scope = rememberCoroutineScope()
    val search = rememberTextFieldState()
    val query = search.text.toString().trim()
    var pendingAction by remember { mutableStateOf<DrawerAction?>(null) }
    var working by remember { mutableStateOf(false) }
    var actionError by remember { mutableStateOf<String?>(null) }
    val catalogs = model.catalogs
    val machineIds = machines.map(Machine::id)
    val visible = drawer.isOpen || drawer.targetValue == DrawerValue.Open
    LaunchedEffect(machineIds, catalogs, query, refresh, visible) {
        if (visible) machineIds.forEach { catalogs.refresh(it, query) }
    }

    val now = remember(visible, refresh) { System.currentTimeMillis().toULong() }
    val catalogsForQuery = machineIds.map { catalogs[it].results(query) }
    var sections by remember(machineIds, grouped, query) { mutableStateOf(emptyList<DrawerItem>()) }
    LaunchedEffect(machineIds, catalogsForQuery, projectTabs, query, grouped) {
        sections = withContext(Dispatchers.Default) {
            drawerItems(machineIds, catalogsForQuery, projectTabs, query, grouped)
        }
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
            LazyColumn(Modifier.weight(1f), contentPadding = PaddingValues(8.dp)) {
                if (machines.isEmpty()) item {
                    EmptyChat("Pair with another Farcaster device", Modifier.fillParentMaxSize(),
                        action = "Open pairing", perform = settings)
                }
                items(sections, key = { it.key }, contentType = { it.heading != null }) { entry ->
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
                            SessionRow(
                                row, machineLabel, now, grouped,
                                selected = activeDraft == null && selected?.machine?.id == machine.id && selected.session == chat.id,
                                open = { choose(machine, chat) },
                                action = {
                                    pendingAction = DrawerAction("Archive session?", chat.title, "Archive") {
                                        model.call { archive(machine.id, chat.id) }
                                        catalogs.removeChat(machine.id, chat.id)
                                        archived(machine, chat)
                                    }
                                    actionError = null
                                },
                            )
                        }
                        is DrawerRow.Draft -> SessionRow(
                            row, machineLabel, now, grouped,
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
                if (sections.isEmpty() && machines.isNotEmpty()) {
                    val searched = machineIds.map { catalogs[it] }
                    val message = when {
                        query.isEmpty() -> "No sessions loaded"
                        searched.any { it.loading || it.query != query } -> "Searching sessions…"
                        searched.all { it.results(query) != null && it.online == true } -> "No matching sessions"
                        else -> "Search results unavailable"
                    }
                    item { Text(message, Modifier.padding(12.dp), color = colors.muted) }
                }
                val next = machineIds.filter {
                    catalogs[it].let { catalog -> catalog.results(query)?.next != null && catalog.online == true }
                }
                if (next.isNotEmpty()) item {
                    TextButton(onClick = {
                        next.forEach { catalogs.loadMore(it, query) }
                    }, enabled = next.any { !catalogs[it].loading }) { Text("More sessions") }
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
                TextButton(enabled = !working, onClick = {
                    working = true
                    scope.launch {
                        try {
                            handling({ actionError = it }, action.run)
                        } finally {
                            pendingAction = null
                            working = false
                        }
                    }
                }) { Text(action.label) }
            },
            dismissButton = { TextButton(enabled = !working, onClick = { pendingAction = null }) { Text("Cancel") } },
        )
    }
}

private data class DrawerAction(val title: String, val detail: String, val label: String, val run: suspend () -> Unit)

private sealed interface DrawerRow {
    val order: DrawerSession

    data class Session(val chat: Chat) : DrawerRow { override val order get() = chat.drawer }
    data class Draft(val tab: ProjectTab) : DrawerRow { override val order get() = tab.drawer }
}

private class DrawerItem(val key: String, val machine: Int, val row: DrawerRow, val heading: String? = null)

private fun drawerItems(
    machines: List<String>,
    results: List<SessionCatalogs.Results?>,
    tabs: List<ProjectTab>,
    query: String,
    grouped: Boolean,
): List<DrawerItem> {
    val drafts = tabs.filter {
        it.project.name.contains(query, ignoreCase = true) || "New session".contains(query, ignoreCase = true)
    }.groupBy(ProjectTab::machine)
    val rows = machines.mapIndexed { index, machine ->
        results[index]?.chats.orEmpty().map(DrawerRow::Session) + drafts[machine].orEmpty().map(DrawerRow::Draft)
    }
    if (rows.all { it.isEmpty() }) return emptyList()
    return drawerOrder(rows.map { chats -> DrawerCatalog(chats.map(DrawerRow::order)) }, grouped).map { entry ->
        when (entry) {
            is DrawerEntry.Project -> {
                val machine = entry.machine.toInt()
                val row = rows[machine][entry.index.toInt()]
                val heading = row.order.project.ifBlank { "Other sessions" }
                DrawerItem("project:${row.order.projectUid ?: "$machine:$heading"}", machine, row, heading)
            }
            is DrawerEntry.Session -> {
                val machine = entry.machine.toInt()
                val row = rows[machine][entry.index.toInt()]
                val key = when (row) {
                    is DrawerRow.Session -> "${machines[machine]}:${row.chat.id}"
                    is DrawerRow.Draft -> "draft:${row.tab.id.joinToString(",")}"
                }
                DrawerItem(key, machine, row)
            }
        }
    }
}

private fun DrawerSession.age(now: ULong): String? {
    val updated = updatedMs ?: return null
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
    row: DrawerRow, machine: String?, now: ULong, grouped: Boolean, selected: Boolean,
    open: () -> Unit, action: () -> Unit,
) {
    var menu by remember { mutableStateOf(false) }
    val chat = (row as? DrawerRow.Session)?.chat
    val title = chat?.title?.takeIf(String::isNotBlank) ?: "New session"
    val status = if (chat == null || chat.draft) "Draft" else chat.status ?: "Working".takeIf { chat.running }
    val project = when (row) {
        is DrawerRow.Session -> row.chat.project
        is DrawerRow.Draft -> row.tab.project.name
    }
    val context = listOfNotNull(project.takeIf { !grouped && it.isNotBlank() }, machine, row.order.age(now)).joinToString(" · ")
    val actions = when {
        chat == null -> action
        chat.draft -> null
        else -> ({ menu = true })
    }
    val actionLabel = if (chat == null) "Discard draft" else "Session actions"
    Column(
        Modifier.fillMaxWidth().clip(MaterialTheme.shapes.small)
            .then(if (selected) Modifier.background(colors.panelSelection) else Modifier)
            .semantics { this.selected = selected }
            .combinedClickable(role = Role.Button, onClick = open,
                onLongClickLabel = actionLabel.takeIf { actions != null }, onLongClick = actions)
            .padding(start = if (grouped) 28.dp else 8.dp, end = 8.dp, top = 6.dp, bottom = 6.dp),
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
                    if (status != null) SessionStatus(status)
                    else Glyph(R.drawable.fc_dots_three, actionLabel, size = 18.dp)
                    if (chat == null) Glyph(R.drawable.fc_x, actionLabel, size = 14.dp)
                }
                if (chat != null && menu) DropdownMenu(expanded = true, onDismissRequest = { menu = false }) {
                    SessionProvider(chat)
                    DropdownMenuItem(
                        text = { Text("Archive") },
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
        "Working" -> R.drawable.fc_spinner_gap to colors.indicator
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
