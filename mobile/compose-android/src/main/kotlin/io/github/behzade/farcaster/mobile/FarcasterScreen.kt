package io.github.behzade.farcaster.mobile

import androidx.activity.SystemBarStyle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.interaction.collectIsHoveredAsState
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import io.github.behzade.farcaster.mobile.core.*
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.onSubscription
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

internal data class Selection(val machine: Machine, val session: Long?, val summary: Chat? = null)
internal enum class Sheet { Connection, Appearance, NewChat }

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun Farcaster(model: ChatModel) {
    val activity = LocalActivity.current as? FarcasterActivity
    val scope = rememberCoroutineScope()
    val drawer = rememberDrawerState(DrawerValue.Closed)
    val focus = LocalFocusManager.current
    LaunchedEffect(drawer, focus) {
        // Skip the initial state so restoring the screen preserves focus.
        snapshotFlow { drawer.targetValue }.drop(1).collect { focus.clearFocus() }
    }

    val lifecycle = LocalLifecycleOwner.current.lifecycle
    var machines by remember { mutableStateOf(emptyList<Machine>()) }
    var selected by remember { mutableStateOf<Selection?>(null) }
    var projectTabs by remember { mutableStateOf(emptyList<ProjectTab>()) }
    var activeDraft by remember { mutableStateOf<ProjectTab?>(null) }
    var discardingDraft by remember { mutableStateOf<ByteArray?>(null) }
    var draftBusy by remember { mutableStateOf(false) }
    var projectReload by remember { mutableIntStateOf(0) }
    val selectionWrites = remember { Mutex() }
    val navigationIntent = remember { mutableIntStateOf(0) }
    val draftState = rememberSaveableStateHolder()
    var settings by remember { mutableStateOf<Appearance?>(null) }
    var problem by remember { mutableStateOf<String?>(null) }
    var refresh by remember { mutableIntStateOf(0) }
    var sheet by rememberSaveable { mutableStateOf<Sheet?>(null) }
    var checkout by rememberSaveable { mutableStateOf(false) }
    val projects = rememberProjectChoices(model, machines, sheet == Sheet.NewChat || activeDraft != null, projectReload)
    val current = selected
    val id = current?.session
    val machineId = current?.machine?.id
    val chatKey = if (machineId != null && id != null) ChatKey(machineId, id) else null
    val transcript = remember(model, chatKey) { chatKey?.let(model::transcript) }
    val listed = chatKey?.let { model.catalogs[it.machine].find(it.id) }
    val chat = transcript?.details?.chat ?: current?.summary ?: listed
    val activeTabId = activeDraft?.id?.toList()
    var setupRevision by remember { mutableIntStateOf(0) }
    var failedSetup by remember(activeTabId, chatKey) { mutableStateOf<ProjectRecovery?>(null) }
    var editingSetup by remember(activeTabId, chatKey) { mutableStateOf(false) }
    var connectionProblem by remember(chatKey) { mutableStateOf<String?>(null) }
    var connecting by remember(chatKey) { mutableStateOf(false) }
    var reconnecting by remember(machineId) { mutableStateOf(false) }
    var count by remember(chatKey) { mutableStateOf<UInt?>(null) }

    LaunchedEffect(model, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            while (true) {
                model.retryDrafts()
                delay(10_000)
            }
        }
    }

    for ((device, route) in model.routes) {
        if (route is ConnectionRoute.Relay) key(device) {
            LaunchedEffect(model, lifecycle) {
                lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
                    model.retryDirect(device)
                }
            }
        }
    }

    suspend fun reloadMachines() {
        machines = model.local { machines() }
    }

    fun emptySelection() = machines.firstOrNull()?.let { Selection(it, null) }

    fun refreshDevice(machine: Machine) {
        model.wakeOutbox()
        model.catalogs.refreshCurrent(machine.id)
        if (selected?.machine?.id == machine.id) refresh++
    }

    fun reconnectCurrent() {
        if (current == null || reconnecting) return
        reconnecting = true
        scope.launch {
            try {
                handling({ connectionProblem = it }) {
                    val device = model.call { reconnect(current.machine.id, null) }
                    connectionProblem = null
                    refreshDevice(device)
                }
            } finally { reconnecting = false }
        }
    }

    fun select(machine: Machine, session: Long?, summary: Chat? = null): Job {
        navigationIntent.intValue++
        activeDraft = null
        if (summary != null) {
            val resident = model.transcript(ChatKey(machine.id, summary.id))
            if (resident.details?.chat?.drawer?.archived != summary.drawer.archived) {
                resident.details = null
                if (selected?.machine?.id == machine.id && selected?.session == summary.id) refresh++
            }
        }
        selected = Selection(machine, session, summary)
        problem = null
        return scope.launch { handling({ problem = it }) {
            selectionWrites.withLock { model.local { selectChat(machine.id, session) } }
        } }
    }

    suspend fun setArchived(machine: Machine, session: Chat, archived: Boolean) {
        model.call {
            if (archived) archive(machine.id, session.id) else restoreSession(machine.id, session.id)
        }
        val key = ChatKey(machine.id, session.id)
        model.catalogs.archiveChanged(machine.id, session.id, archived)
        model.transcript(key).details = null
        if (selected?.machine?.id == machine.id && selected?.session == session.id) {
            if (archived) select(machine, null)
            else selected = Selection(machine, session.id, session.withArchived(false))
        }
        refresh++
    }

    suspend fun openDraft(choice: ProjectChoice, tabId: ByteArray? = null) {
        val intent = ++navigationIntent.intValue
        selectionWrites.withLock {
            val updated = model.local { openProjectTab(choice.machine.id, choice.project, tabId) }
            projectTabs = updated.projectTabs
            if (intent == navigationIntent.intValue) {
                if (tabId == null || activeDraft?.id?.contentEquals(tabId) != true || activeDraft?.machine != choice.machine.id) {
                    activeDraft = updated.projectTabs.last()
                }
                selected = Selection(choice.machine, updated.session)
                checkout = false
            }
        }
    }

    LaunchedEffect(model) {
        // Register before reading the saved selection, so a promotion during the read
        // is applied after the snapshot instead of being lost during startup.
        model.projectOutboxUpdates.onSubscription {
            handling({ problem = it }) {
                reloadMachines()
                val saved = model.local { appearance() }
                settings = saved
                projectTabs = saved.projectTabs
                // A notification can arrive while these reads are in flight.
                if (activity?.alertChat != null) return@handling
                val active = machines.firstOrNull { it.id == saved.machine }
                val projectId = saved.activeProjectTab
                if (active != null && projectId != null) {
                    activeDraft = projectTabs.firstOrNull {
                        it.machine == active.id && it.id.contentEquals(projectId)
                    }
                }
                selected = active?.let { Selection(it, saved.session) } ?: emptySelection()
            }
        }.collect { update ->
            val current = selected
            val matches = current?.machine?.id == update.machine &&
                activeDraft?.id?.contentEquals(update.tabId) == true
            if (update.queuedSession != null) {
                if (matches) selected = Selection(current.machine, update.queuedSession)
                return@collect
            }
            val result = update.start
            if (result == null) {
                if (matches) setupRevision++
                return@collect
            }
            val tab = projectTabs.firstOrNull { it.id.contentEquals(update.tabId) }
            if (result.tabRetired && tab != null) {
                projectTabs = projectTabs.filterNot { it.id.contentEquals(update.tabId) }
                draftState.removeState("${tab.machine}/${tab.id.joinToString(",")}")
            }
            if (matches) {
                current.session?.let { previous ->
                    model.carryEditor(ChatKey(update.machine, previous), ChatKey(update.machine, result.chat.id))
                }
                if (selected !== current || activeDraft?.id?.contentEquals(update.tabId) != true) return@collect
                activeDraft = null
                selected = Selection(current.machine, result.chat.id, result.chat)
                result.issue?.let { model.editor(ChatKey(update.machine, result.chat.id)).savingError = it }
            }
            refresh++
        }
    }

    LaunchedEffect(model, activeTabId, chatKey, setupRevision) {
        val draft = activeDraft ?: return@LaunchedEffect
        val key = chatKey ?: return@LaunchedEffect
        handling({ problem = it }) {
            failedSetup = model.local {
                pendingProjectLaunch(draft.machine, draft.launchBuffer, draft.draftBuffer, false)
            }?.takeIf { it.canReconfigure }
            model.reloadPending(key)
        }
    }

    LaunchedEffect(model) {
        model.promotedChats.collect { (previous, next) ->
            val current = selected
            model.carryEditor(previous, ChatKey(previous.machine, next.id))
            if (current?.machine?.id == previous.machine && current.session == previous.id) {
                if (selected === current) select(current.machine, next.id, next)
            }
            refresh++
        }
    }

    LaunchedEffect(model, machineId, lifecycle) {
        if (machineId == null) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            val catalog = model.catalogs[machineId]
            if (!catalog.loading && (catalog.online != true || model.routes[machineId] == null)) {
                model.catalogs.refreshCurrent(machineId)
            }
        }
    }

    val online = machineId?.let { model.catalogs[it].online }
    LaunchedEffect(machineId, online) {
        if (online == true) handling({ problem = it }) { reloadMachines() }
    }

    LaunchedEffect(machineId, id, activeTabId, refresh, lifecycle, listed?.drawer?.archived == true) {
        if (machineId == null || id == null || transcript == null || activeDraft != null) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            connecting = transcript.details == null && transcript.page == null
            try {
                while (true) {
                    var connected = false
                    handling({ connectionProblem = it }) {
                        val restored = model.call { restoreChatDetails(machineId, id) }
                        if (restored.chat.id != id) {
                            if (selected?.machine?.id == machineId && selected?.session == id) {
                                selected = Selection(current.machine, restored.chat.id, restored.chat)
                            }
                        } else {
                            transcript.details = restored
                        }
                        connectionProblem = null
                        connecting = false
                        reloadMachines()
                        connected = restored.chat.drawer.let { it.archived || !it.awaitingSession }
                    }
                    if (connected) break
                    connecting = false
                    delay(if (transcript.details?.chat?.drawer?.awaitingSession == true) 1_500 else 5_000)
                }
            } finally { connecting = false }
            if (id > 0 && transcript.details?.chat?.drawer?.archived != true) {
                while (true) {
                    handling({ count = null }) { count = model.call { checkoutFiles(machineId, id, 0u) }.count }
                    delay(12_000)
                }
            }
        }
    }

    FarcasterTheme(settings?.theme.orEmpty()) {
        val light = colors.light
        LaunchedEffect(activity, light) {
            val transparent = android.graphics.Color.TRANSPARENT
            val bars = if (light) SystemBarStyle.light(transparent, transparent) else SystemBarStyle.dark(transparent)
            activity?.enableEdgeToEdge(statusBarStyle = bars, navigationBarStyle = bars)
        }
        fun showDrawer() { if (!draftBusy) scope.launch { drawer.openWithoutOvershoot() } }
        fun closeDrawer() {
            if (drawer.isOpenOrOpening) scope.launch { drawer.close() }
        }
        fun openSheet(page: Sheet) {
            closeDrawer()
            sheet = page
        }

        val target = activity?.alertChat
        SessionNotifications(machines.takeIf { settings != null }, chatKey?.takeIf {
            target == null && sheet == null && !checkout && !drawer.isOpenOrOpening &&
                activeDraft == null && transcript?.verified == true
        })
        if (settings != null) {
            LaunchedEffect(target, draftBusy) {
                if (target == null || draftBusy || activity.alertChat != target) return@LaunchedEffect
                sheet = null
                checkout = false
                closeDrawer()
                handling({ problem = it }) {
                    fun findDesktop() = machines.firstOrNull { it.id == target.machine }
                    val machine = findDesktop() ?: run {
                        reloadMachines()
                        if (activity.alertChat != target) return@handling
                        findDesktop()
                    }
                    if (machine == null) {
                        problem = "The desktop for this notification is no longer paired."
                        if (selected == null) selected = emptySelection()
                        return@handling
                    }
                    // Keep the tap pending until the selection survives recreation.
                    select(machine, target.id).join()
                }
                if (activity.alertChat == target) activity.alertChat = null
            }
        }

        BackHandler(enabled = draftBusy && sheet == null) {}
        BackHandler(enabled = editingSetup && !draftBusy && sheet == null) { editingSetup = false }
        ModalNavigationDrawer(
            drawerState = drawer,
            gesturesEnabled = sheet == null && !checkout && !draftBusy,
            scrimColor = Color.Black.copy(alpha = 0.60f),
            drawerContent = {
                SessionDrawer(
                    model, machines, current, settings?.groupByProject == true, refresh,
                    projectTabs, activeDraft,
                    drawer = drawer,
                    close = ::closeDrawer,
                    settings = { openSheet(Sheet.Connection) },
                    create = { openSheet(if (machines.isEmpty()) Sheet.Connection else Sheet.NewChat) },
                    choose = { machine, session -> select(machine, session.id, session); closeDrawer() },
                    chooseDraft = { machine, tab ->
                        closeDrawer()
                        scope.launch { handling({ problem = it }) { openDraft(ProjectChoice(machine, tab.project), tab.id) } }
                    },
                    discardDraft = { tab ->
                        discardingDraft = tab.id
                        try {
                            selectionWrites.withLock {
                                model.discardDraftTab(tab)
                                projectTabs = projectTabs.filterNot { it.id.contentEquals(tab.id) }
                                if (activeDraft?.id?.contentEquals(tab.id) == true) {
                                    activeDraft = null
                                    selected = selected?.let { Selection(it.machine, null) }
                                }
                                for (machine in machines) {
                                    draftState.removeState("${machine.id}/${tab.id.joinToString(",")}")
                                }
                            }
                        } finally {
                            discardingDraft = null
                        }
                    },
                    setArchived = ::setArchived,
                )
            },
        ) {
            Surface(color = colors.canvas, contentColor = colors.text) {
                Column(
                    Modifier.fillMaxSize().imePadding().navigationBarsPadding()
                        .windowInsetsPadding(WindowInsets.displayCutout.only(WindowInsetsSides.Horizontal)),
                ) {
                    ChatHeader(
                        chat, machines.firstOrNull { it.id == current?.machine?.id } ?: current?.machine,
                        activeDraft, count, ::showDrawer, { checkout = true },
                    )
                    Problem(problem, Modifier.padding(horizontal = screenInset))
                    val draft = activeDraft
                    val setup = failedSetup.takeIf { editingSetup }
                    if (draft != null && current != null && (id == null || setup != null)) {
                        val choice = ProjectChoice(current.machine, draft.project)
                        val available = projects.groups[choice.key].orEmpty()
                        val latestProject = available.firstOrNull {
                            it.machine.id == choice.machine.id && it.project.id.contentEquals(choice.project.id)
                        }?.project
                        val destinations = (available + listOf(choice))
                            .distinctBy { it.machine.id }.sortedBy { it.machine.label }
                        val draftKey = "${choice.machine.id}/${draft.id.joinToString(",")}" +
                            if (setup != null) "/setup" else ""
                        draftState.SaveableStateProvider(draftKey) {
                            ProjectDraftSession(
                                model, choice.machine, draft, latestProject, destinations,
                                selectMachine = { destination -> openDraft(destination, draft.id) },
                                reloadProjects = { projectReload++ },
                                canSaveDraft = {
                                    discardingDraft?.contentEquals(draft.id) != true &&
                                        projectTabs.any { it.id.contentEquals(draft.id) }
                                },
                                busyChanged = { draftBusy = it },
                                queued = { pending ->
                                    if (activeDraft?.id?.contentEquals(draft.id) == true) {
                                        selected = Selection(choice.machine, pending.session)
                                    }
                                },
                                repair = setup,
                                closeRepair = {
                                    editingSetup = false
                                    setupRevision++
                                },
                            )
                        }
                    } else if (chatKey != null && transcript != null && current != null) {
                        key(chatKey) {
                            Conversation(
                                model, chatKey, transcript, connectionProblem, connecting || reconnecting,
                                reconnect = ::reconnectCurrent,
                                restore = if (chat?.drawer?.archived == true) ({
                                    setArchived(current.machine, chat, false)
                                }) else null,
                                awaitingSession = chat?.drawer?.awaitingSession == true,
                                editProjectSetup = if (failedSetup != null) {{ editingSetup = true }} else null,
                            )
                        }
                    } else {
                        val title = when {
                            settings == null && problem == null -> "Connecting to the paired device…"
                            machines.isEmpty() -> "Pair with another Farcaster device"
                            online == null || reconnecting -> "Connecting to the paired device…"
                            online == false -> "Paired device unavailable"
                            else -> "Choose a session"
                        }
                        val action = when {
                            settings == null && problem == null -> null
                            machines.isEmpty() -> "Open pairing"
                            online == null || reconnecting -> null
                            online == false -> "Reconnect"
                            else -> "Open sessions"
                        }
                        EmptyChat(title, Modifier.weight(1f), action = action) {
                            when {
                                machines.isEmpty() -> openSheet(Sheet.Connection)
                                online == false -> reconnectCurrent()
                                else -> showDrawer()
                            }
                        }
                    }
                }
            }
        }

        if (checkout && current != null && id != null) {
            CheckoutScreen(model, ChatKey(current.machine.id, id)) {
                checkout = false
                refresh++
            }
        }
        when (val page = sheet) {
            Sheet.Connection, Sheet.Appearance -> SettingsSheet(
                model, machines, settings, page,
                dismiss = { sheet = null },
                changed = { updated -> settings = updated },
                paired = { machine ->
                    scope.launch {
                        handling({ problem = it }) { reloadMachines() }
                        if (activeDraft == null) {
                            select(machine, selected?.takeIf { it.machine.id == machine.id }?.session)
                        }
                        refreshDevice(machine)
                    }
                },
                reconnected = ::refreshDevice,
                machinesChanged = {
                    scope.launch { handling({ problem = it }) {
                        val previous = machines
                        reloadMachines()
                        val machineIds = machines.map(Machine::id).toSet()
                        for (removed in previous) if (removed.id !in machineIds) {
                            model.catalogs.forget(removed.id)
                            model.forgetTranscripts(removed.id)
                        }
                        projectTabs = projectTabs.filter { it.machine in machineIds && it.draftMachine in machineIds }
                        if (activeDraft?.let { active -> projectTabs.none { it.id.contentEquals(active.id) } } == true) {
                            activeDraft = null
                        }
                        if (selected?.machine?.id !in machineIds) {
                            activeDraft = null
                            selected = emptySelection()
                        }
                        refresh++
                    } }
                },
            )
            Sheet.NewChat -> NewChatSheet(
                projects, dismiss = { sheet = null }, reload = { projectReload++ },
                open = { entry ->
                    if (entry.project.legacy) {
                        val next = model.call { newLegacyProjectChat(entry.machine.id, entry.project.recentSession) }
                        activeDraft = null
                        selected = Selection(entry.machine, next.id, next)
                        refresh++
                    } else {
                        val saved = projects.groups[entry.key].orEmpty().firstOrNull { choice ->
                            val claimed = projectTabs.any { tab ->
                                tab.legacyMachine == choice.machine.id &&
                                    ProjectChoice(choice.machine, tab.project).key == choice.key
                            }
                            if (claimed) return@firstOrNull false
                            model.call {
                                pendingProjectLaunch(
                                    choice.machine.id, choice.project.id, choice.project.locations?.uid ?: choice.project.id,
                                    true,
                                )
                            } != null
                        }
                        openDraft(saved ?: entry)
                    }
                    sheet = null
                },
            )
            null -> Unit
        }
    }
}

@Composable
private fun Modifier.openSessionsButton(onClick: () -> Unit): Modifier {
    // The ripple keeps redrawing the header after the drawer covers it.
    val interactions = remember { MutableInteractionSource() }
    val pressed by interactions.collectIsPressedAsState()
    val focused by interactions.collectIsFocusedAsState()
    val hovered by interactions.collectIsHoveredAsState()
    val highlight = colors.highlight
    return clickable(
        interactionSource = interactions, indication = null,
        role = Role.Button, onClickLabel = "Open sessions", onClick = onClick,
    ).drawBehind { if (pressed || focused || hovered) drawRect(highlight) }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ChatHeader(chat: Chat?, machine: Machine?, draft: ProjectTab?, count: UInt?, open: () -> Unit, diff: () -> Unit) {
    // A landscape keyboard can leave barely enough room for the editor and its controls.
    val window = windowSize
    if (window.height < 480.dp && WindowInsets.isImeVisible) {
        Spacer(Modifier.statusBarsPadding())
        return
    }
    val project = (draft?.project?.name ?: chat?.project)?.takeIf(String::isNotBlank)
    val title = chat?.title?.takeIf(String::isNotBlank) ?: if (draft != null) "New session" else "Sessions"
    Row(
        Modifier.fillMaxWidth().statusBarsPadding(),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            Modifier.weight(1f).heightIn(min = 48.dp)
                .openSessionsButton(open)
                .padding(start = screenInset, end = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Glyph(R.drawable.fc_sidebar_simple, "Sessions", 20.dp)
            Spacer(Modifier.width(4.dp))
            val context = project ?: machine?.label
            if (!context.isNullOrBlank()) {
                Text(context, Modifier.widthIn(max = minOf(window.width / 5, 100.dp)), color = colors.muted,
                    style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text("/", color = colors.subtle, style = MaterialTheme.typography.bodyMedium)
            }
            val rtl = remember(title) { containsRtlText(title) }
            val style = MaterialTheme.typography.titleMedium
            Text(title, style = if (rtl) style.copy(fontFamily = vazirmatn) else style,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        if (chat != null && !chat.drawer.archived && !chat.drawer.awaitingSession) {
            val label = when (count) { null -> "Diff"; 0u -> "Clean"; 1u -> "1 file"; else -> "$count files" }
            val tint = if ((count ?: 0u) > 0u) colors.accent else colors.muted
            Row(
                Modifier.heightIn(min = 48.dp)
                    .semantics { contentDescription = "Checkout changes, $label" }
                    .clickable(role = Role.Button, onClick = diff).padding(start = 8.dp, end = screenInset),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Glyph(R.drawable.fc_git_branch, size = 17.dp, tint = tint)
                Text(count?.takeIf { it > 0u }?.toString() ?: label, color = tint,
                    maxLines = 1, style = MaterialTheme.typography.labelLarge)
            }
        }
    }
}

@Composable
internal fun EmptyChat(
    title: String, modifier: Modifier = Modifier, detail: String? = null,
    action: String? = null, perform: () -> Unit = {},
) {
    Column(
        modifier.fillMaxWidth().padding(horizontal = 24.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Image(painterResource(R.drawable.farcaster_mark), null, Modifier.size(46.dp))
        Text(title, style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
        if (detail != null) Text(detail, color = colors.muted, textAlign = TextAlign.Center, style = MaterialTheme.typography.bodyMedium)
        if (action != null) TextButton(onClick = perform) { Text(action) }
    }
}
