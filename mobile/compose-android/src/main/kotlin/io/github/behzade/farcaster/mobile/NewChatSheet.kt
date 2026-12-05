package io.github.behzade.farcaster.mobile

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import coil3.compose.AsyncImage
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
    var query by remember { mutableStateOf("") }
    var problem by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    val available = remember(choices.groups) {
        choices.groups.values.map { it.first() }.sortedBy { it.project.name }
    }
    val nameCounts = remember(available) { available.groupingBy { it.project.name }.eachCount() }

    FarcasterSheet("New chat", 470.dp, dismiss, canDismiss = !busy) {
        Column(
            Modifier.fillMaxWidth().weight(1f, fill = false).imePadding(),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            OutlinedTextField(
                query, { query = it }, Modifier.fillMaxWidth(), singleLine = true,
                label = { Text("Search projects") },
            )
            Text("Project", color = colors.muted, style = MaterialTheme.typography.labelLarge)
            val issue = problem ?: choices.error.takeIf { available.isEmpty() && !choices.loading }
            Problem(issue)
            if ((available.isEmpty() && choices.loading) || busy) {
                LinearProgressIndicator(Modifier.fillMaxWidth())
            }
            LazyColumn(Modifier.fillMaxWidth().weight(1f, fill = false)) {
                items(
                    available.filter { it.project.name.contains(query.trim(), ignoreCase = true) },
                    key = ProjectChoice::key,
                ) { entry ->
                    Row(
                        Modifier.fillMaxWidth().clickable(enabled = !busy) {
                            if (!busy) {
                                busy = true
                                scope.launch {
                                    try { handling({ problem = it }) { open(entry) } }
                                    finally { busy = false }
                                }
                            }
                        }.padding(vertical = 13.dp, horizontal = 4.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Glyph(R.drawable.fc_folder, tint = colors.accent)
                        Text(entry.project.name)
                        if (nameCounts.getValue(entry.project.name) > 1) {
                            val duplicatesOnMachine = available.count {
                                it.project.name == entry.project.name && it.machine.id == entry.machine.id
                            }
                            val detail = if (duplicatesOnMachine > 1) {
                                entry.project.id.take(3).joinToString("") { "%02x".format(it) }
                            } else entry.machine.label
                            Text(detail, color = colors.muted)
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
    promoted: (Long, Chat) -> Unit,
    opened: (Chat, Boolean) -> Unit,
) {
    val scope = rememberCoroutineScope()
    val project = tab.project
    var locations by remember { mutableStateOf(project.locations) }
    var directoryId by rememberSaveable { mutableStateOf<ByteArray?>(null) }
    val directory = directoryId?.let { id -> locations?.directories?.firstOrNull { it.id.contentEquals(id) } }
    var harnesses by remember { mutableStateOf<HarnessList?>(null) }
    var harness by remember { mutableStateOf<Harness?>(null) }
    var harnessBackend by rememberSaveable { mutableStateOf<String?>(null) }
    var harnessProfile by rememberSaveable { mutableStateOf<String?>(null) }
    var controls by remember { mutableStateOf<ChatControls?>(null) }
    var chosen by remember { mutableStateOf<ModelOption?>(null) }
    var effort by remember { mutableStateOf<String?>(null) }
    var modelProvider by rememberSaveable { mutableStateOf<String?>(null) }
    var modelId by rememberSaveable { mutableStateOf<String?>(null) }
    var pickedEffort by rememberSaveable { mutableStateOf<String?>(null) }
    val text = remember { TextFieldState() }
    var attachment by remember { mutableStateOf<String?>(null) }
    var attachmentImage by remember { mutableStateOf<ByteArray?>(null) }
    var removingAttachment by remember { mutableStateOf(false) }
    var recording by remember { mutableStateOf(false) }
    var draftReady by remember { mutableStateOf(false) }
    var submitting by remember { mutableStateOf(false) }
    var launchDone by remember { mutableStateOf(false) }
    var recovery by remember { mutableStateOf<ProjectRecovery?>(null) }
    var changing by remember { mutableStateOf(false) }
    var problem by remember { mutableStateOf<String?>(null) }
    var loading by remember { mutableStateOf(false) }
    var reload by remember { mutableIntStateOf(0) }

    val draftProject = tab.draftBuffer
    val draftMachine = tab.draftMachine
    val importLegacy = tab.legacyMachine == machine.id
    LaunchedEffect(latestProject) {
        val latest = latestProject?.locations
        if (latest != null && latest.revision >= (locations?.revision ?: Long.MIN_VALUE)) locations = latest
    }
    LaunchedEffect(project) {
        handling({ problem = it }) {
            text.restore(model.loadProjectDraft(draftMachine, draftProject))
            attachment = model.call { projectAttachment(draftMachine, draftProject) }
            attachmentImage = model.loadProjectAttachmentImage(draftMachine, draftProject)
            val saved = model.call { pendingProjectLaunch(machine.id, tab.launchBuffer, draftProject, importLegacy) }
            recovery = saved
            saved?.draft?.let {
                text.restore(it)
                attachment = saved.attachment
            }
            draftReady = true
        }
    }
    DisposableEffect(model, draftMachine, draftProject) {
        onDispose {
            if (draftReady && !launchDone && !submitting && recovery == null && canSaveDraft()) {
                model.saveProjectDraft(draftMachine, draftProject, text.toNativeDraft(), immediately = true) {
                    android.util.Log.w("Farcaster", "Could not save the project draft.")
                }
            }
        }
    }
    LaunchedEffect(draftReady, submitting, recovery != null) {
        if (draftReady && !submitting && recovery == null) {
            snapshotFlow { text.toNativeDraft() }.collect { draft ->
                if (!submitting && !launchDone && recovery == null && canSaveDraft()) {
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
    val blockingNavigation = submitting || changing || recording || attachmentLoading || removingAttachment
    SideEffect { busyChanged(blockingNavigation) }
    DisposableEffect(Unit) { onDispose { busyChanged(false) } }

    fun launch(options: LaunchOptions?) {
        if (submitting || changing || recording || attachmentBusy()) return
        val first = text.toNativeDraft()
        submitting = true
        scope.launch {
            try {
                handling({ problem = it }) {
                    val result = model.startProject(machine.id, project.id, draftMachine, draftProject, tab.id, options, first)
                    val key = ChatKey(machine.id, result.chat.id)
                    model.editor(key).savingError = result.issue
                    launchDone = true
                    opened(result.chat, result.tabRetired)
                    result.firstMessage?.let { staged ->
                        model.sendProjectMessage(key, staged, result.attachment, attachmentImage) { promoted(key.id, it) }
                    }
                }
                if (!launchDone) handling({ problem = it }) {
                    recovery = model.call { pendingProjectLaunch(machine.id, tab.launchBuffer, draftProject, importLegacy) }
                }
            } finally {
                submitting = false
            }
        }
    }

    Column(
        Modifier.fillMaxWidth().weight(1f).verticalScroll(rememberScrollState()).padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.Bottom),
    ) {
        val saved = recovery
        if (saved != null) {
            if (text.text.isNotBlank()) Text(text.text.toString(), color = colors.text)
            attachmentImage?.let { AsyncImage(it, null, Modifier.size(width = 76.dp, height = 56.dp)) }
            attachment?.let { Text(it, color = colors.file) }
            Problem(problem ?: if (saved.missingAttachment) "Edit the saved message to replace or remove its missing attachment." else null)
            Row {
                TextButton(enabled = !submitting && !changing, onClick = {
                    changing = true
                    scope.launch {
                        try {
                            handling({ problem = it }) {
                                model.call { editProjectLaunch(machine.id, tab.launchBuffer) }
                                recovery = null
                                reload++
                            }
                        } finally { changing = false }
                    }
                }) { Text("Edit saved message") }
                Button(enabled = !submitting && !changing && !saved.missingAttachment, onClick = { launch(saved.options) }) {
                    Text("Retry first message")
                }
            }
            if (submitting) LinearProgressIndicator(Modifier.fillMaxWidth())
            return@Column
        }
        val location = locations
        val legacy = harnesses?.legacy == true
        val selectedHarness = harness
        val selectedModel = chosen
        val missingCheckout = directoryId != null && directory == null
        val configure = draftReady && !changing && !submitting && !recording && !attachmentBusy()
        val canSend = configure && !loading && !missingCheckout && (text.text.isNotBlank() || attachment != null) &&
            (legacy || selectedHarness != null && selectedModel != null)
        ComposerBox(
            text = text,
            editable = draftReady,
            readOnly = submitting || changing,
            receiver = attachments.receiver,
            attachment = attachment,
            attachmentImage = attachmentImage,
            canRemoveAttachment = draftReady && configure,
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
        ) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                ComposerMenu(
                    machine.label, "Choose machine", destinations.takeIf { it.size > 1 }.orEmpty(),
                    { it.machine.label }, configure && destinations.size > 1,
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
                        location.newDirectory -> options[1].label
                        else -> options[0].label
                    }
                    ComposerMenu(
                        checkoutLabel,
                        "Choose checkout", options, DirectoryChoice::label, configure,
                    ) { choice ->
                        if (choice.id != null) directoryId = choice.id
                        else if (choice.create == location.newDirectory) directoryId = null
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
                        configure && choices.isNotEmpty(),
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
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                ComposerAttachButton(draftReady && configure, attachments.pick)
                Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                    if (!legacy) {
                        val models = controls?.models.orEmpty()
                        ComposerMenu(selectedModel?.label ?: "Model", "Choose model", models, ModelOption::label,
                            configure && !loading && models.isNotEmpty(),
                        ) {
                            chosen = it
                            if (effort !in it.efforts) effort = it.efforts.firstOrNull()
                            modelProvider = it.provider
                            modelId = it.id
                            pickedEffort = effort
                        }
                        val efforts = selectedModel?.efforts.orEmpty()
                        if (efforts.size > 1) ComposerMenu(effort ?: "Default", "Choose effort", efforts,
                            { it ?: "Default" }, configure && !loading,
                        ) {
                            effort = it
                            modelProvider = selectedModel?.provider
                            modelId = selectedModel?.id
                            pickedEffort = it
                        }
                    }
                }
                RecordingButton(
                    key = draftProject,
                    enabled = draftReady && !changing && !submitting && !attachmentBusy(),
                    problem = { problem = it },
                    start = { model.call { beginProjectVoice(draftMachine, draftProject) }.path },
                    uploadPart = { index -> model.call { uploadProjectVoicePart(machine.id, draftMachine, draftProject, index) } },
                    load = { model.call { projectVoiceSaved(draftMachine, draftProject) } },
                    discard = { model.call { discardProjectVoice(draftMachine, draftProject) } },
                    finish = {
                        val dictated = try {
                            model.call { dictateProject(machine.id, draftMachine, draftProject) }
                        } catch (_: MobileException.DesktopUnavailable) {
                            problem = "Recording saved. Reconnect to the desktop to transcribe it."
                            return@RecordingButton
                        }
                        val selection = text.selection
                        val next = text.text.toString().replaceRange(selection.min, selection.max, dictated)
                        val cursor = (selection.min + dictated.length).toUInt()
                        val value = Draft(next, cursor, cursor)
                        model.call {
                            saveProjectDraft(draftMachine, draftProject, value)
                            discardProjectVoice(draftMachine, draftProject)
                        }
                        text.restore(value)
                    },
                    finishingLabel = "Finish recording",
                    retryLabel = "Transcribe recording",
                    onBusy = { recording = it },
                )
                ComposerSendButton(canSend, opening = submitting) {
                    if (canSend) {
                        if (legacy) launch(null)
                        else if (selectedHarness != null && selectedModel != null) {
                            launch(LaunchOptions(
                                location?.uid ?: byteArrayOf(), location?.revision ?: 0L,
                                directory == null && location?.newDirectory == true, directory?.id, byteArrayOf(),
                                selectedHarness.backend, selectedHarness.profile,
                                selectedModel.provider, selectedModel.id, effort,
                            ))
                        }
                    }
                }
            }
        }
        Problem(problem ?: if (missingCheckout) "Choose a checkout. The previous checkout is no longer available." else null)
        if (harnesses == null && problem == null || loading || changing || submitting) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (problem != null && !submitting) TextButton(onClick = { reload++; reloadProjects() }) {
            Text("Reload project options")
        }
    }
}
