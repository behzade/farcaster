package io.github.behzade.farcaster.mobile

import android.text.TextDirectionHeuristics
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.behzade.farcaster.mobile.core.*
import kotlinx.coroutines.launch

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

    val tabsByMachine = projectTabs.filter {
        it.project.name.contains(query, ignoreCase = true) ||
            "New session".contains(query, ignoreCase = true)
    }.groupBy(ProjectTab::machine)
    val rows = machineIds.map { machine ->
        catalogs[machine].results(query)?.chats.orEmpty().map(DrawerRow::Session) +
            tabsByMachine[machine].orEmpty().map(DrawerRow::Draft)
    }
    val sections = remember(rows, grouped) {
        if (rows.any { it.isNotEmpty() }) drawerOrder(rows.map { chats ->
            DrawerCatalog(chats.map(DrawerRow::order))
        }, grouped) else emptyList()
    }

    ModalDrawerSheet(
        drawerState = drawer,
        modifier = Modifier.widthIn(max = 386.dp).fillMaxWidth(0.9f),
        drawerShape = RoundedCornerShape(0.dp),
        drawerContainerColor = colors.composer,
        drawerContentColor = colors.text,
    ) {
        Column(
            Modifier.fillMaxHeight().imePadding()
                .windowInsetsPadding(WindowInsets.displayCutout.only(WindowInsetsSides.Horizontal)),
        ) {
            Row(
                Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 10.dp),
                horizontalArrangement = Arrangement.spacedBy(4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                TextField(
                    state = search,
                    lineLimits = TextFieldLineLimits.SingleLine,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                    textStyle = MaterialTheme.typography.bodyMedium,
                    modifier = Modifier.weight(1f).height(44.dp),
                    shape = RoundedCornerShape(8.dp),
                    contentPadding = PaddingValues(horizontal = 10.dp),
                    placeholder = { Text("Search sessions", color = colors.subtle, style = MaterialTheme.typography.bodyMedium) },
                    leadingIcon = { Glyph(R.drawable.fc_magnifying_glass, size = 16.dp) },
                    trailingIcon = if (search.text.isEmpty()) null else ({
                        IconButton(onClick = { search.setTextAndPlaceCursorAtEnd("") }) {
                            Glyph(R.drawable.fc_x, "Clear search", 14.dp)
                        }
                    }),
                    colors = TextFieldDefaults.colors(
                        focusedContainerColor = colors.surface, unfocusedContainerColor = colors.surface,
                        focusedIndicatorColor = Color.Transparent, unfocusedIndicatorColor = Color.Transparent,
                        cursorColor = colors.accent,
                    ),
                )
                IconButton(onClick = create) { Glyph(R.drawable.fc_plus, "New chat", tint = colors.accent) }
                IconButton(onClick = close) { Glyph(R.drawable.fc_x, "Close sessions") }
            }
            HorizontalDivider()
            Problem(actionError, Modifier.padding(horizontal = 12.dp))
            LazyColumn(Modifier.weight(1f), contentPadding = PaddingValues(vertical = 4.dp)) {
                if (machines.isEmpty()) item {
                    TextButton(onClick = settings) { Text("Pair with another Farcaster device") }
                }
                for (entry in sections) {
                    when (entry) {
                        is DrawerEntry.Project -> {
                            val project = rows[entry.machine.toInt()][entry.index.toInt()]
                            val heading = project.order.project.ifBlank { "Other sessions" }
                            item(key = "project:${project.order.projectUid ?: "${entry.machine}:$heading"}") {
                                Row(
                                    Modifier.fillMaxWidth().padding(start = 12.dp, top = 13.dp, bottom = 5.dp),
                                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Glyph(R.drawable.fc_folder, size = 14.dp)
                                    Text(heading, color = colors.muted, style = MaterialTheme.typography.labelLarge,
                                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                                }
                            }
                        }
                        is DrawerEntry.Session -> {
                            val machine = machines[entry.machine.toInt()]
                            val machineLabel = machine.label.takeIf { machines.size > 1 }
                            when (val row = rows[entry.machine.toInt()][entry.index.toInt()]) {
                                is DrawerRow.Session -> item(key = "${machine.id}:${row.chat.id}") {
                                    val chat = row.chat
                                    SessionRow(
                                        chat, chat.title.ifBlank { "New chat" }, chat.project, machineLabel,
                                        activeDraft == null && selected?.machine?.id == machine.id && selected.session == chat.id,
                                        grouped, open = { choose(machine, chat) },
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
                                is DrawerRow.Draft -> item(key = "draft:${row.tab.id.joinToString(",")}") {
                                    SessionRow(
                                        null, "New session", row.tab.project.name, machineLabel,
                                        activeDraft?.id?.contentEquals(row.tab.id) == true,
                                        grouped, open = { chooseDraft(machine, row.tab) },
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
            HorizontalDivider()
            Row(
                Modifier.fillMaxWidth().padding(horizontal = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                IconButton(onClick = settings) { Glyph(R.drawable.fc_gear_six, "Settings") }
                val desktop = machines.firstOrNull { it.id == selected?.machine?.id } ?: machines.firstOrNull()
                val status = desktop?.let { catalogs[it.id] }
                TextButton(onClick = settings) {
                    Glyph(R.drawable.fc_globe, size = 14.dp, tint = if (status?.online == true) colors.success else colors.muted)
                    Spacer(Modifier.width(6.dp))
                    Text(desktop?.label ?: "Unpaired", color = colors.muted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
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

@Composable
private fun SessionRow(
    chat: Chat?, title: String, project: String, machine: String?, selected: Boolean, grouped: Boolean,
    open: () -> Unit, action: (() -> Unit)? = null,
) {
    var menu by remember { mutableStateOf(false) }
    val showMenu = chat?.draft == false && action != null
    Box(
        Modifier.fillMaxWidth().heightIn(min = 48.dp)
            .background(if (selected) colors.highlight else colors.panel)
            .semantics { this.selected = selected }
            .combinedClickable(
                role = Role.Button,
                onClick = open,
                onLongClickLabel = "Session actions",
                onLongClick = if (showMenu) ({ menu = true }) else if (chat == null) action else null,
            )
            .padding(horizontal = 12.dp, vertical = 6.dp),
        contentAlignment = Alignment.CenterStart,
    ) {
        Column(Modifier.fillMaxWidth()) {
            Row(
                Modifier.heightIn(min = 28.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                if (grouped) {
                    SessionTitle(title, Modifier.weight(1f))
                    if (machine != null) SessionContext(machine, Modifier.widthIn(max = 76.dp))
                } else {
                    val context = listOfNotNull(project.takeIf(String::isNotBlank), machine).joinToString(" · ")
                    SessionContext(context, Modifier.weight(1f))
                }
                if (chat != null) SessionMetadata(chat, if (showMenu) ({ menu = true }) else null)
                else {
                    SessionContext("Draft", Modifier)
                    if (action != null) IconButton(onClick = action, modifier = Modifier.size(28.dp)) {
                        Glyph(R.drawable.fc_x, "Discard draft", 14.dp)
                    }
                }
            }
            if (!grouped) SessionTitle(title, Modifier.fillMaxWidth())
        }
        if (showMenu) Box(Modifier.align(Alignment.TopEnd)) {
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                DropdownMenuItem(
                    text = { Text("Archive") },
                    leadingIcon = { Glyph(R.drawable.fc_archive) },
                    onClick = { menu = false; action() },
                )
            }
        }
    }
}

@Composable
private fun SessionTitle(title: String, modifier: Modifier) {
    val rtl = remember(title) { TextDirectionHeuristics.FIRSTSTRONG_LTR.isRtl(title, 0, title.length) }
    val style = MaterialTheme.typography.bodyMedium
    Text(
        title, modifier, color = colors.text, maxLines = 1, overflow = TextOverflow.Ellipsis,
        style = if (rtl) style.copy(
            fontFamily = vazirmatn, fontWeight = FontWeight.Medium,
            textAlign = TextAlign.Right, textDirection = TextDirection.Rtl,
        ) else style.copy(textDirection = TextDirection.Ltr),
    )
}

@Composable
private fun SessionContext(label: String, modifier: Modifier) {
    Text(label, modifier, color = colors.subtle, style = MaterialTheme.typography.bodySmall,
        maxLines = 1, overflow = TextOverflow.Ellipsis)
}

@Composable
private fun SessionMetadata(chat: Chat, actions: (() -> Unit)?) {
    val status = chat.status ?: if (chat.running) "Working" else null
    val statusIcon = when (status) {
        "Done" -> R.drawable.fc_check_circle to colors.success
        "Needs input" -> R.drawable.fc_warning_circle to colors.warning
        "Waiting" -> R.drawable.fc_hourglass to colors.indicator
        "Failed" -> R.drawable.fc_x_circle to colors.error
        "Working" -> R.drawable.fc_spinner_gap to colors.indicator
        "Compacting" -> R.drawable.fc_arrows_clockwise to colors.indicator
        "Retrying" -> R.drawable.fc_repeat to colors.indicator
        "Stopped" -> R.drawable.fc_stop to colors.indicator
        "Draft" -> if (chat.draft) null else R.drawable.fc_question to colors.subtle
        else -> null
    }
    val (providerIcon, provider) = when (chat.backend.lowercase()) {
        "antigravity-acp", "antigravity" -> R.drawable.fc_harness_antigravity to "Antigravity"
        "claude" -> R.drawable.fc_harness_claude to "Claude"
        "codex-cli", "codex" -> R.drawable.fc_harness_codex to "Codex"
        "cursor-cli", "cursor" -> R.drawable.fc_harness_cursor to "Cursor"
        "opencode" -> R.drawable.fc_harness_opencode to "OpenCode"
        "pi" -> R.drawable.fc_harness_pi to "Pi"
        else -> R.drawable.fc_code to chat.backend.ifBlank { "Unknown provider" }
    }
    val statusAction = if (actions == null) Modifier else Modifier
        .semantics { if (statusIcon == null) contentDescription = "Session actions" }
        .clickable(onClickLabel = "Session actions", role = Role.Button, onClick = actions)
    Box(Modifier.size(28.dp).then(statusAction), contentAlignment = Alignment.Center) {
        if (statusIcon != null) Glyph(statusIcon.first, status, 16.dp, statusIcon.second)
    }
    Box(Modifier.size(28.dp), contentAlignment = Alignment.Center) {
        Glyph(providerIcon, provider, 16.dp)
    }
}
