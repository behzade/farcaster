package io.github.behzade.farcaster.mobile

import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import io.github.behzade.farcaster.mobile.core.*
import kotlinx.coroutines.launch

private data class DirectoryChoice(val label: String, val id: ByteArray?, val create: Boolean)
internal data class ProjectChoice(val machine: Machine, val project: Project) {
    val key: String
        get() = project.locations?.uid?.joinToString(",") ?: if (project.legacy) {
            "${machine.id}/${project.recentSession ?: "current"}"
        } else {
            "${machine.id}/${project.id.joinToString(",")}"
        }
}

internal data class ProjectChoices(
    val groups: Map<String, List<ProjectChoice>>,
    val loading: Boolean,
    val error: String?,
)

@Composable
internal fun rememberProjectChoices(
    model: ChatModel,
    machines: List<Machine>,
    visible: Boolean,
    reload: Int,
): ProjectChoices {
    val projects = remember { mutableStateMapOf<String, List<Project>>() }
    val errors = remember { mutableStateMapOf<String, String>() }
    for (machine in machines) key(machine.id) {
        LaunchedEffect(visible, reload) {
            if (visible) {
                errors.remove(machine.id)
                if (machine.id !in projects) {
                    handling({ android.util.Log.d("Farcaster", "Could not read the saved project list.") }) {
                        val cached = model.local { cachedProjects(machine.id) }
                        if (cached.isNotEmpty()) projects[machine.id] = cached
                    }
                }
                handling({ errors[machine.id] = it }) {
                    projects[machine.id] = model.call { projects(machine.id) }
                }
            }
        }
    }
    val loaded = projects.toMap()
    val groups = remember(machines, loaded) {
        machines.sortedBy(Machine::id).flatMap { machine ->
            loaded[machine.id].orEmpty().map { ProjectChoice(machine, it) }
        }.groupBy(ProjectChoice::key)
    }
    return ProjectChoices(
        groups,
        machines.any { it.id !in loaded && it.id !in errors },
        machines.mapNotNull { errors[it.id] }.firstOrNull(),
    )
}

@Composable
internal fun NewChatSheet(
    choices: ProjectChoices,
    dismiss: () -> Unit,
    reload: () -> Unit,
    open: suspend (ProjectChoice) -> Unit,
) {
    val scope = rememberCoroutineScope()
    val search = rememberTextFieldState()
    var problem by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    val groups = choices.groups.values.toList()
    val available = remember(groups) {
        groups.sortedByDescending { group -> group.mapNotNull { it.project.updatedMs }.maxOrNull() }
            .map { it.first() }
    }
    val nameCounts = remember(available) { available.groupingBy { it.project.name }.eachCount() }

    FarcasterSheet("New session", 470.dp, dismiss, canDismiss = !busy) {
        Column(
            Modifier.fillMaxWidth().weight(1f, fill = false).imePadding(),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            SearchField(search, "Search projects")
            val query = search.text.toString().trim()
            val matches = available.filter { it.project.name.contains(query, ignoreCase = true) }
            val issue = problem ?: choices.error.takeIf { available.isEmpty() && !choices.loading }
            Problem(issue)
            if ((available.isEmpty() && choices.loading) || busy) {
                LinearProgressIndicator(Modifier.fillMaxWidth())
            }
            if (matches.isEmpty() && !choices.loading && issue == null) {
                Text(if (query.isEmpty()) "No projects available" else "No matching projects",
                    Modifier.padding(vertical = 12.dp), color = colors.muted, style = MaterialTheme.typography.bodyMedium)
            }
            LazyColumn(Modifier.fillMaxWidth().weight(1f, fill = false)) {
                items(matches, key = ProjectChoice::key) { entry ->
                    Row(
                        Modifier.fillMaxWidth().clickable(enabled = !busy) {
                            if (!busy) {
                                busy = true
                                scope.launch {
                                    try { handling({ problem = it }) { open(entry) } }
                                    finally { busy = false }
                                }
                            }
                        }.heightIn(min = 48.dp).padding(horizontal = 4.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Glyph(R.drawable.fc_folder)
                        Text(entry.project.name, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                        if (nameCounts.getValue(entry.project.name) > 1) {
                            val duplicatesOnMachine = available.count {
                                it.project.name == entry.project.name && it.machine.id == entry.machine.id
                            }
                            val detail = if (duplicatesOnMachine > 1) {
                                entry.project.id.take(3).joinToString("") { "%02x".format(it) }
                            } else entry.machine.label
                            Text(detail, color = colors.muted, style = MaterialTheme.typography.bodySmall)
                        }
                    }
                }
            }
            if (issue != null && !busy) TextButton(onClick = { problem = null; reload() }) { Text("Retry") }
        }
    }
}

@Composable
internal fun ColumnScope.ProjectDraftSession(
    model: ChatModel,
    machine: Machine,
    tab: ProjectTab,
    latestProject: Project?,
    destinations: List<ProjectChoice>,
    selectMachine: suspend (ProjectChoice) -> Unit,
    reloadProjects: () -> Unit,
    canSaveDraft: () -> Boolean,
    busyChanged: (Boolean) -> Unit,
    queued: (QueuedProject) -> Unit,
    repair: ProjectRecovery? = null,
    closeRepair: () -> Unit = {},
) {
    val scope = rememberCoroutineScope()
    val project = tab.project
    var locations by remember { mutableStateOf(project.locations) }
    val repairing = repair != null
    val savedOptions = repair?.options
    var directoryId by rememberSaveable { mutableStateOf(savedOptions?.directory) }
    var repairDirectoryMode by rememberSaveable { mutableStateOf(savedOptions?.newDirectory) }
    val directory = directoryId?.let { id -> locations?.directories?.firstOrNull { it.id.contentEquals(id) } }
    var harnesses by remember { mutableStateOf<HarnessList?>(null) }
    var harness by remember { mutableStateOf<Harness?>(null) }
    var harnessBackend by rememberSaveable { mutableStateOf(savedOptions?.backend) }
    var harnessProfile by rememberSaveable { mutableStateOf(savedOptions?.profile) }
    var controls by remember { mutableStateOf<ChatControls?>(null) }
    var chosen by remember { mutableStateOf<ModelOption?>(null) }
    var effort by remember { mutableStateOf<String?>(null) }
    var modelProvider by rememberSaveable { mutableStateOf(savedOptions?.provider) }
    var modelId by rememberSaveable { mutableStateOf(savedOptions?.model) }
    var pickedEffort by rememberSaveable { mutableStateOf(savedOptions?.effort) }
    val text = remember { TextFieldState() }
    var attachment by remember { mutableStateOf<String?>(null) }
    var attachmentImage by remember { mutableStateOf<ByteArray?>(null) }
    var removingAttachment by remember { mutableStateOf(false) }
    var recording by remember { mutableStateOf(false) }
    var applyingDictation by remember { mutableStateOf(false) }
    var draftReady by remember { mutableStateOf(repairing) }
    var submitting by remember { mutableStateOf(false) }
    var recovery by remember { mutableStateOf<ProjectRecovery?>(null) }
    var confirmRetry by remember { mutableStateOf(false) }
    var dismissQueued by remember { mutableStateOf(false) }
    var showDeliveryDetails by remember { mutableStateOf(false) }
    var changing by remember { mutableStateOf(false) }
    var problem by remember { mutableStateOf<String?>(null) }
    var loading by remember { mutableStateOf(false) }
    var reload by remember { mutableIntStateOf(0) }

    val draftProject = tab.draftBuffer
    val draftProjectKey = draftProject.toList()
    val draftMachine = tab.draftMachine
    val importLegacy = tab.legacyMachine == machine.id
    suspend fun savedMessage() = model.local {
        pendingProjectLaunch(machine.id, tab.launchBuffer, draftProject, importLegacy)
    }
    LaunchedEffect(model, machine.id, tab.id.toList(), draftProjectKey, repairing) {
        if (repairing) return@LaunchedEffect
        model.projectOutboxUpdates.collect { update ->
            if (update.machine == machine.id && update.tabId.contentEquals(tab.id) &&
                update.start == null && update.queuedSession == null
            ) {
                handling({ problem = it }) { recovery = savedMessage() }
            }
        }
    }
    LaunchedEffect(latestProject) {
        val latest = latestProject?.locations
        if (latest != null && latest.revision >= (locations?.revision ?: Long.MIN_VALUE)) locations = latest
    }
    LaunchedEffect(project) {
        if (repairing) return@LaunchedEffect
        handling({ problem = it }) {
            text.restore(model.loadProjectDraft(draftMachine, draftProject))
            attachment = model.local { projectAttachment(draftMachine, draftProject) }
            attachmentImage = model.loadProjectAttachmentImage(draftMachine, draftProject)
            val saved = savedMessage()
            recovery = saved
            saved?.draft?.let {
                text.restore(it)
                attachment = saved.attachment
            }
            draftReady = true
        }
    }
    DisposableEffect(model, draftMachine, draftProjectKey) {
        onDispose {
            if (!repairing && draftReady && !submitting && recovery == null && canSaveDraft()) {
                model.saveProjectDraft(draftMachine, draftProject, text.toNativeDraft(), immediately = true) {
                    android.util.Log.w("Farcaster", "Could not save the project draft.")
                }
            }
        }
    }
    LaunchedEffect(draftReady, submitting, recovery != null) {
        if (!repairing && draftReady && !submitting && recovery == null) {
            snapshotFlow { text.toNativeDraft() }.collect { draft ->
                if (!submitting && recovery == null && canSaveDraft()) {
                    model.saveProjectDraft(draftMachine, draftProject, draft) { problem = it }
                }
            }
        }
    }
    LaunchedEffect(project, reload) {
        problem = null
        handling({ problem = it }) {
            val result = model.call { harnesses(machine.id, project.id) }
            harnesses = result
            harness = result.choices.firstOrNull { it.backend == harnessBackend && it.profile == harnessProfile }
                ?: result.preferred?.toInt()?.let(result.choices::getOrNull)
                ?: result.choices.firstOrNull()
        }
    }
    LaunchedEffect(harness, directory, reload) {
        val choice = harness ?: return@LaunchedEffect
        loading = true
        controls = null
        chosen = null
        try {
            handling({ problem = it }) {
                val result = model.call { projectModels(machine.id, project.id, directory?.id, choice, reload > 0) }
                controls = result
                val saved = result.models.firstOrNull { it.provider == modelProvider && it.id == modelId }
                chosen = saved ?: result.selected
                effort = if (saved != null && pickedEffort in saved.efforts) pickedEffort else result.effort
            }
        } finally { loading = false }
    }

    val attachments = rememberAttachmentInput(
        { draftReady && !changing && !submitting && !recording && !removingAttachment }, { problem = it },
    ) { media ->
        model.updateProjectAttachment(draftMachine, draftProject, media) { label, image ->
            attachment = label
            attachmentImage = image
        }
    }
    val attachmentLoading by attachments.loading
    fun attachmentBusy() = attachmentLoading || removingAttachment
    val blockingNavigation = submitting || changing || recording && !applyingDictation || attachmentLoading || removingAttachment
    SideEffect { busyChanged(blockingNavigation) }
    DisposableEffect(Unit) { onDispose { busyChanged(false) } }

    fun launch(options: LaunchOptions?) {
        if (submitting || changing || recording || attachmentBusy()) return
        val first = text.toNativeDraft()
        submitting = true
        scope.launch {
            try {
                handling({ problem = it }) {
                    if (repairing) {
                        if (options == null) return@handling
                        model.local { reconfigureProjectLaunch(tab.id, options) }
                        closeRepair()
                    } else {
                        val result = model.queueProject(draftMachine, draftProject, tab.id, options, first)
                        attachmentImage?.let { model.editor(ChatKey(machine.id, result.session)).pendingImages[result.message] = it }
                        queued(result)
                        model.projectQueued(machine.id, tab.id, result.session)
                    }
                    problem = null
                }
            } finally {
                model.wakeOutbox()
                submitting = false
            }
        }
    }

    Column(
        Modifier.fillMaxWidth().weight(1f).verticalScroll(rememberScrollState()).padding(horizontal = screenInset, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.Bottom),
    ) {
        val saved = recovery
        if (saved != null) {
            val unconfirmed = !saved.queued && !saved.missingAttachment && saved.failureReason == null
            PendingMessageRow(
                text.text.toString(), saved.attachment, attachmentImage,
                status = when {
                    saved.queued -> "Queued for delivery"
                    saved.missingAttachment -> "Attachment missing"
                    unconfirmed -> "Delivery unconfirmed"
                    else -> "Message not sent"
                },
                retry = if (!saved.queued && !saved.missingAttachment) {{
                    if (unconfirmed) confirmRetry = true else launch(saved.options)
                }} else null,
                dismiss = { dismissQueued = true },
                enabled = !submitting && !changing,
                details = if (saved.failureReason != null || saved.missingAttachment) {{ showDeliveryDetails = true }} else null,
            )
            if (confirmRetry && unconfirmed) {
                ConfirmDeliveryRetry(dismiss = { confirmRetry = false }, enabled = !submitting && !changing) {
                    confirmRetry = false
                    launch(saved.options)
                }
            }
            if (dismissQueued) {
                AlertDialog(
                    onDismissRequest = { dismissQueued = false },
                    title = { Text("Dismiss pending message?") },
                    text = { Text("The message will return to the draft.") },
                    confirmButton = {
                        TextButton(onClick = {
                            dismissQueued = false
                            changing = true
                            scope.launch {
                                try {
                                    handling({ problem = it }) {
                                        model.local { editProjectLaunch(machine.id, tab.launchBuffer) }
                                        recovery = null
                                        reload++
                                    }
                                } finally { changing = false }
                            }
                        }) { Text("Dismiss") }
                    },
                    dismissButton = { TextButton(onClick = { dismissQueued = false }) { Text("Cancel") } },
                )
            }
            if (showDeliveryDetails) {
                AlertDialog(
                    onDismissRequest = { showDeliveryDetails = false },
                    title = { Text("Message not sent") },
                    text = { Text(saved.failureReason ?: "Replace or remove the missing attachment.") },
                    confirmButton = { TextButton(onClick = { showDeliveryDetails = false }) { Text("Done") } },
                )
            }
            Problem(problem)
            if (submitting) LinearProgressIndicator(Modifier.fillMaxWidth())
            return@Column
        }
        val location = locations
        val legacy = harnesses?.legacy == true
        val selectedHarness = harness
        val selectedModel = chosen
        val missingCheckout = directoryId != null && directory == null
        val configure = draftReady && !changing && !submitting && !recording && !attachmentBusy()
        val content = composerContent(text.text, attachment != null)
        val canSend = configure && !missingCheckout && content != ComposerContent.EMPTY
        val newDirectory = repairDirectoryMode ?: (location?.newDirectory == true)
        fun launchOptions() = LaunchOptions(
            location?.uid ?: byteArrayOf(), location?.revision ?: 0L,
            directory == null && newDirectory, directory?.id, byteArrayOf(),
            selectedHarness?.backend ?: harnessBackend.orEmpty(),
            selectedHarness?.profile ?: harnessProfile,
            selectedModel?.provider ?: modelProvider.orEmpty(),
            selectedModel?.id ?: modelId.orEmpty(),
            if (selectedModel != null) effort else pickedEffort,
        )
        val voice = if (repairing) null else {
            rememberVoiceRecorder(
                key = draftProjectKey,
                dictation = true,
                enabled = draftReady && !changing && !submitting && !attachmentBusy(),
                problem = { problem = it },
                start = { model.local { beginProjectVoice(draftMachine, draftProject) }.path },
                uploadPart = { index -> model.call { uploadProjectVoicePart(machine.id, draftMachine, draftProject, index) } },
                load = { model.local { projectVoiceSaved(draftMachine, draftProject) } },
                discard = { model.local { discardProjectVoice(draftMachine, draftProject) } },
                finish = {
                    applyingDictation = true
                    try {
                        model.transcribeProjectRecording(
                            machine.id, draftMachine, draftProject, text.toNativeDraft(),
                        )?.let { text.restore(it) }
                        attachment = model.local { projectAttachment(draftMachine, draftProject) }
                        attachmentImage = model.loadProjectAttachmentImage(draftMachine, draftProject)
                    } catch (_: MobileException.DesktopUnavailable) {
                        // The saved recording is still available for retry.
                    } finally {
                        applyingDictation = false
                    }
                },
                onBusy = { recording = it },
            )
        }
        val controlsContent: @Composable () -> Unit = {
            Row(
                Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(start = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                val menuWidth = Modifier.widthIn(max = 240.dp)
                if (!repairing) ComposerMenu(
                    machine.label, "Choose machine", destinations.takeIf { it.size > 1 }.orEmpty(),
                    { it.machine.label }, configure && destinations.size > 1, modifier = menuWidth,
                ) { destination ->
                    if (destination.machine.id != machine.id && !changing && !submitting && !recording && !attachmentBusy()) {
                        changing = true
                        scope.launch {
                            try { handling({ problem = it }) { selectMachine(destination) } }
                            finally { changing = false }
                        }
                    }
                }
                if (location != null && !legacy) {
                    val options = listOf(
                        DirectoryChoice("Open in default", null, false),
                        DirectoryChoice("Open in new directory", null, true),
                    ) + location.directories.map { DirectoryChoice(it.path, it.id, false) }
                    val checkoutLabel = when {
                        missingCheckout -> "Checkout unavailable"
                        directory != null -> directory.path
                        newDirectory -> options[1].label
                        else -> options[0].label
                    }
                    ComposerMenu(
                        checkoutLabel,
                        "Choose checkout", options, DirectoryChoice::label, configure, modifier = menuWidth,
                    ) { choice ->
                        if (choice.id != null) directoryId = choice.id
                        else if (repairing) {
                            directoryId = null
                            repairDirectoryMode = choice.create
                        } else if (choice.create == location.newDirectory) directoryId = null
                        else {
                            changing = true
                            scope.launch {
                                try {
                                    handling({ problem = it }) {
                                        locations = model.call {
                                            setProjectMode(machine.id, project.id, location.uid, location.revision, choice.create)
                                        }
                                        directoryId = null
                                    }
                                } finally { changing = false }
                            }
                        }
                    }
                }
                if (!legacy) {
                    val choices = harnesses?.choices.orEmpty()
                    ComposerMenu(selectedHarness?.label ?: "Harness", "Choose harness", choices, Harness::label,
                        configure && choices.isNotEmpty(), modifier = menuWidth,
                    ) {
                        if (harness != it) {
                            harness = it
                            harnessBackend = it.backend
                            harnessProfile = it.profile
                            modelProvider = null
                            modelId = null
                            pickedEffort = null
                        }
                    }
                }
            }
            ComposerToolbar(
                attachment = { if (!repairing) ComposerAttachButton(configure, attachments.pick) },
                choices = {
                    if (!legacy) ModelMenus(
                        controls?.models.orEmpty(), selectedModel, effort, configure && !loading,
                    ) { option, level ->
                        chosen = option
                        effort = level
                        modelProvider = option.provider
                        modelId = option.id
                        pickedEffort = level
                    }
                },
            ) {
                if (voice == null) {
                    TextButton(onClick = closeRepair, enabled = !submitting) { Text("Cancel") }
                    FilledTonalButton(
                        shape = MaterialTheme.shapes.small,
                        enabled = configure && !missingCheckout && !loading &&
                            !legacy && selectedHarness != null && selectedModel != null,
                        onClick = { launch(launchOptions()) },
                    ) { Text("Retry") }
                } else ComposerActions(
                    voice, content, canSend, submitting = submitting,
                ) {
                    if (canSend) launch(if (legacy) null else launchOptions())
                }
            }
        }
        if (voice == null) {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                controlsContent()
            }
        } else {
            if (voice.saved && !recording) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    Text("Recording saved", Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                    TextButton(onClick = voice.retry, enabled = configure) { Text("Transcribe") }
                    TextButton(onClick = voice.discard, enabled = configure) { Text("Discard") }
                }
            }
            ComposerBox(
                voice = voice,
                text = text,
                editable = draftReady,
                readOnly = submitting || changing || applyingDictation,
                receiver = attachments.receiver,
                attachment = attachment,
                attachmentImage = attachmentImage,
                canRemoveAttachment = configure,
                removeAttachment = {
                    if (!submitting && !changing && !recording && !attachmentBusy()) {
                        removingAttachment = true
                        scope.launch {
                            try {
                                handling({ problem = it }) {
                                    model.updateProjectAttachment(draftMachine, draftProject, null) { label, image ->
                                        attachment = label
                                        attachmentImage = image
                                    }
                                }
                            } finally {
                                removingAttachment = false
                            }
                        }
                    }
                },
                scrollableParent = true,
                toolbar = { controlsContent() },
            )
        }
        Problem(problem ?: if (missingCheckout) "Choose a checkout. The previous checkout is no longer available." else null)
        if (harnesses == null && problem == null || loading || changing || submitting) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (problem != null && !submitting) TextButton(onClick = { reload++; reloadProjects() }) {
            Text("Reload project options")
        }
    }
}
