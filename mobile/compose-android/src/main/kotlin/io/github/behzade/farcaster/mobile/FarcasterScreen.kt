package io.github.behzade.farcaster.mobile

import androidx.activity.SystemBarStyle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import io.github.behzade.farcaster.mobile.core.*
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.onSubscription
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

internal data class Selection(val machine: Machine, val session: Long?, val summary: Chat? = null)
internal enum class Sheet { Connection, Appearance, NewChat }

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun Farcaster(model: ChatModel) {
    val scope = rememberCoroutineScope()
    val drawer = rememberDrawerState(DrawerValue.Closed)
    val focus = LocalFocusManager.current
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
    val chat = transcript?.details?.chat ?: current?.summary
    val activeTabId = activeDraft?.id?.toList()
    var setupRevision by remember { mutableIntStateOf(0) }
    var failedSetup by remember(activeTabId, chatKey) { mutableStateOf<ProjectRecovery?>(null) }
    var editingSetup by remember(activeTabId, chatKey) { mutableStateOf(false) }
    var connectionProblem by remember(chatKey) { mutableStateOf<String?>(null) }
    var connecting by remember(chatKey) { mutableStateOf(false) }
    var count by remember(chatKey) { mutableStateOf<UInt?>(null) }

    LaunchedEffect(model, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            while (true) {
                model.retryDrafts()
                delay(10_000)
            }
        }
    }

    suspend fun reloadMachines() {
        machines = model.local { machines() }
    }

    fun select(machine: Machine, session: Long?, summary: Chat? = null) {
        navigationIntent.intValue++
        activeDraft = null
        selected = Selection(machine, session, summary)
        scope.launch { handling({ problem = it }) {
            selectionWrites.withLock { model.local { selectChat(machine.id, session) } }
        } }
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
                val active = machines.firstOrNull { it.id == saved.machine }
                val projectId = saved.activeProjectTab
                if (active != null && projectId != null) {
                    activeDraft = projectTabs.firstOrNull {
                        it.machine == active.id && it.id.contentEquals(projectId)
                    }
                }
                selected = active?.let { Selection(it, saved.session) } ?: machines.firstOrNull()?.let { Selection(it, null) }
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

    LaunchedEffect(model, machineId) {
        if (machineId != null && model.catalogs[machineId].online == null && !model.catalogs[machineId].loading) {
            model.catalogs.refresh(machineId, "")
        }
    }

    LaunchedEffect(machineId, id, activeTabId, refresh, lifecycle) {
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
                        connected = true
                    }
                    if (connected) break
                    connecting = false
                    delay(5_000)
                }
            } finally { connecting = false }
            if (id > 0) {
                while (true) {
                    handling({ count = null }) { count = model.call { checkoutFiles(machineId, id, 0u) }.count }
                    delay(12_000)
                }
            }
        }
    }

    val activity = LocalActivity.current as? FarcasterActivity
    FarcasterTheme(settings?.theme.orEmpty()) {
        val light = colors.light
        LaunchedEffect(activity, light) {
            val transparent = android.graphics.Color.TRANSPARENT
            val bars = if (light) SystemBarStyle.light(transparent, transparent) else SystemBarStyle.dark(transparent)
            activity?.enableEdgeToEdge(statusBarStyle = bars, navigationBarStyle = bars)
        }
        fun showDrawer() { if (!draftBusy) scope.launch { drawer.open() } }
        fun closeDrawer() { scope.launch { drawer.close() } }
        fun openSheet(page: Sheet) {
            focus.clearFocus()
            sheet = page
            if (drawer.isOpen || drawer.targetValue == DrawerValue.Open) {
                closeDrawer()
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
                    archived = { machine, session ->
                        if (selected?.machine?.id == machine.id && selected?.session == session.id) select(machine, null)
                        refresh++
                    },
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
                    Problem(problem, Modifier.padding(horizontal = 14.dp))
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
                                model, chatKey, transcript, connectionProblem, connecting,
                                reconnect = { openSheet(Sheet.Connection) },
                                editProjectSetup = if (failedSetup != null) {{ editingSetup = true }} else null,
                            )
                        }
                    } else {
                        val online = machineId?.let { model.catalogs[it].online }
                        val title = when {
                            settings == null && problem == null -> "Connecting to the paired device…"
                            machines.isEmpty() -> "Pair with another Farcaster device"
                            online == null -> "Connecting to the paired device…"
                            online == false -> "Paired device unavailable"
                            else -> "Choose a session"
                        }
                        val action = when {
                            settings == null && problem == null -> null
                            machines.isEmpty() -> "Open pairing"
                            online == null -> null
                            online == false -> "Find machine"
                            else -> "Open sessions"
                        }
                        EmptyChat(title, Modifier.weight(1f), action = action) {
                            if (machines.isEmpty() || online == false) openSheet(Sheet.Connection)
                            else showDrawer()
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
                model, machines, current?.machine, settings, page,
                dismiss = { sheet = null },
                changed = { updated -> settings = updated },
                paired = { machine ->
                    scope.launch {
                        handling({ problem = it }) { reloadMachines() }
                        if (activeDraft == null) {
                            select(machine, selected?.takeIf { it.machine.id == machine.id }?.session)
                        }
                        model.catalogs.refreshCurrent(machine.id)
                        refresh++
                    }
                },
                reconnected = { machine ->
                    scope.launch {
                        handling({ problem = it }) { reloadMachines() }
                        model.catalogs.refreshCurrent(machine.id)
                        if (selected?.machine?.id == machine.id && selected?.session != null) refresh++
                    }
                },
                machinesChanged = {
                    scope.launch { handling({ problem = it }) {
                        val previous = machines
                        reloadMachines()
                        for (removed in previous.filter { old -> machines.none { it.id == old.id } }) {
                            model.catalogs.forget(removed.id)
                            model.forgetTranscripts(removed.id)
                        }
                        val machineIds = machines.map(Machine::id).toSet()
                        projectTabs = projectTabs.filter { it.machine in machineIds && it.draftMachine in machineIds }
                        if (activeDraft?.let { active -> projectTabs.none { it.id.contentEquals(active.id) } } == true) {
                            activeDraft = null
                        }
                        if (machines.none { it.id == selected?.machine?.id }) {
                            activeDraft = null
                            selected = machines.firstOrNull()?.let { Selection(it, null) }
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
private fun ChatHeader(chat: Chat?, machine: Machine?, draft: ProjectTab?, count: UInt?, open: () -> Unit, diff: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().background(colors.composer).statusBarsPadding()
            .heightIn(min = 56.dp).padding(horizontal = 14.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(
            Modifier.weight(1f).heightIn(min = 44.dp).clip(RoundedCornerShape(8.dp))
                .semantics { contentDescription = "Open sessions" }.clickable(role = Role.Button, onClick = open),
            verticalArrangement = Arrangement.Center,
        ) {
            val context = listOfNotNull(machine?.label, draft?.project?.name ?: chat?.project?.takeIf(String::isNotBlank))
            if (context.isNotEmpty()) Text(
                context.joinToString(" · "), maxLines = 1, overflow = TextOverflow.Ellipsis,
                color = colors.muted, fontSize = 11.sp, lineHeight = 14.sp,
            )
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                Text(
                    chat?.title?.takeIf(String::isNotBlank) ?: if (draft != null) "New session" else "Sessions",
                    Modifier.weight(1f, fill = false),
                    fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
                Glyph(R.drawable.fc_caret_down, size = 13.dp)
            }
        }
        if (chat != null) {
            val label = when (count) { null -> "Diff"; 0u -> "Clean"; 1u -> "1 file"; else -> "$count files" }
            Box(
                Modifier.heightIn(min = 44.dp).clip(RoundedCornerShape(8.dp)).background(colors.surface)
                    .border(1.dp, colors.border.copy(alpha = 0.5f), RoundedCornerShape(8.dp))
                    .semantics { contentDescription = "Checkout changes, $label" }
                    .clickable(role = Role.Button, onClick = diff).padding(horizontal = 10.dp),
                contentAlignment = Alignment.Center,
            ) { Text(label, color = if ((count ?: 0u) > 0u) colors.accent else colors.muted, style = MaterialTheme.typography.labelLarge) }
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
        Text(title, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center)
        if (detail != null) Text(detail, color = colors.muted, textAlign = TextAlign.Center, style = MaterialTheme.typography.bodyMedium)
        if (action != null) TextButton(
            onClick = perform, shape = RoundedCornerShape(8.dp),
            colors = ButtonDefaults.textButtonColors(containerColor = colors.panel),
        ) { Text(action) }
    }
}
