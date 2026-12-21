package io.github.behzade.farcaster.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import coil3.compose.AsyncImage
import io.github.behzade.farcaster.mobile.core.*
import io.github.behzade.farcaster.mobile.core.Row as TranscriptRow
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.launch

@Composable
internal fun ColumnScope.Conversation(
    model: ChatModel,
    key: ChatKey,
    transcript: ResidentHistory,
    connectionProblem: String?,
    connecting: Boolean,
    reconnect: () -> Unit,
    restore: (suspend () -> Unit)? = null,
    awaitingSession: Boolean = false,
    editProjectSetup: (() -> Unit)? = null,
) {
    val readOnly = restore != null || awaitingSession
    val details = transcript.details
    val editor = remember(key) { model.editor(key) }
    val scope = rememberCoroutineScope()
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val list = transcript.list
    val page = transcript.page
    val first = transcript.first
    var problem by remember { mutableStateOf<String?>(null) }
    var readingCache by remember(key) { mutableStateOf(key.id > 0 && page == null && !transcript.missing) }
    var historyRetry by remember { mutableIntStateOf(0) }
    var slowHistory by remember(historyRetry) { mutableStateOf(false) }
    var earlierProblem by remember { mutableStateOf<String?>(null) }
    var earlier by remember { mutableStateOf(false) }
    var discard by remember(key) { mutableStateOf<PendingMessage?>(null) }
    var deliveryDetails by remember(key) { mutableStateOf<PendingMessage?>(null) }
    var pendingRetry by remember(key) { mutableStateOf<String?>(null) }
    var discardSavedVoice by remember(key) { mutableStateOf(false) }
    val jump by remember { derivedStateOf { list.firstVisibleItemIndex > 0 || list.firstVisibleItemScrollOffset > 80 } }
    val live = transcript.livePage

    LaunchedEffect(model, key, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            handling({ editor.savingError = it }) { model.loadEditor(key, editor) }
        }
    }

    LifecycleResumeEffect(key) {
        onPauseOrDispose { transcript.verified = false }
    }

    DisposableEffect(key) { onDispose { model.flushEditor(key, editor) } }

    LaunchedEffect(model, key, lifecycle, details?.controls?.composerDrafts, editor.loaded, readOnly) {
        editor.sharedDrafts = !readOnly && key.id > 0 && (details?.controls?.composerDrafts ?: model.sharedDrafts.known(key))
        if (!editor.sharedDrafts || !editor.loaded) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            while (true) {
                model.syncDraft(key, editor)
                delay(3_000)
            }
        }
    }

    LaunchedEffect(key, historyRetry, page == null, transcript.missing, transcript.verified) {
        slowHistory = false
        if (key.id > 0 && !transcript.verified && !transcript.missing) {
            delay(if (page == null) 8_000 else 350)
            slowHistory = true
        }
    }

    val palette = colors
    LaunchedEffect(model, key, lifecycle, editor.receipts, historyRetry, palette) {
        if (key.id < 0) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            transcript.restyle(palette)
            if (readingCache) {
                handling({}) {
                    model.local { cachedHistory(key.machine, key.id) }?.let {
                        transcript.replace(it, palette, saved = true)
                    }
                }
                readingCache = false
            }
            while (!transcript.missing) {
                handling({
                    problem = it
                    transcript.verified = false
                }) {
                    val revision = transcript.revision
                    when (val update = model.call { history(key.machine, key.id, null, revision) }) {
                        HistoryUpdate.Unchanged -> transcript.verified = true
                        HistoryUpdate.Missing -> {
                            transcript.unavailable()
                            model.forgetTranscript(key)
                            model.catalogs.removeChat(key.machine, key.id)
                        }
                        is HistoryUpdate.Page -> transcript.replace(update.page, palette)
                    }
                    problem = null
                }
                delay(if (transcript.livePage?.running == true) 300 else 1_500)
            }
        }
    }

    LaunchedEffect(model, key, lifecycle, transcript, editor) {
        if (key.id < 0) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            snapshotFlow {
                if (!editor.loaded || editor.staging || !transcript.verified) emptyList()
                else editor.pending.mapNotNull { it.key.takeIf(transcript.submissionIds::contains) }
            }.collectLatest { ids ->
                if (ids.isNotEmpty()) while (true) {
                    handling({ editor.savingError = it }) {
                        model.confirmTranscript(key, editor, ids)
                    }
                    delay(1_500)
                }
            }
        }
    }

    fun loadEarlier() {
        val before = first
        if (earlier || before == 0uL || !transcript.verified) return
        earlier = true
        earlierProblem = null
        scope.launch {
            try {
                handling({ earlierProblem = it }) {
                    val update = model.call { history(key.machine, key.id, before, null) }
                    if (update !is HistoryUpdate.Page) {
                        earlierProblem = "Earlier history could not be loaded."
                    } else if (update.page.rows.isEmpty() || update.page.rows.last().index + 1uL != before) {
                        earlierProblem = "Earlier history could not be joined to the current transcript."
                    } else {
                        transcript.prepend(update.page, before, palette)
                    }
                }
            } finally { earlier = false }
        }
    }

    val questions = live?.questions?.takeUnless { it == transcript.answered }
    val form = remember(transcript, questions) {
        questions?.let { request ->
            transcript.questionForm?.takeIf { it.request == request }
                ?: QuestionForm(request).also { transcript.questionForm = it }
        }
    }
    val entries = transcript.entries
    LaunchedEffect(first, earlier, earlierProblem, transcript.verified) {
        if (!transcript.verified || first == 0uL || earlier || earlierProblem != null) return@LaunchedEffect
        snapshotFlow {
            val layout = list.layoutInfo
            layout.visibleItemsInfo.lastOrNull()?.index?.let { it >= layout.totalItemsCount - 3 } == true
        }.collect { nearEnd -> if (nearEnd) loadEarlier() }
    }
    val staging = editor.stagingMessage
    val pending = editor.pending
    val activeSends by model.activeSends.collectAsState()
    val sendingKey = activeSends[key]
    val recoveredVoice = !readOnly && editor.unqueuedVoice && !editor.voiceBusy
    var retryingVoice by remember(key) { mutableStateOf(false) }
    val visibleSubmissions = if (pending.isEmpty()) emptySet() else transcript.submissionIds
    val unresolved = pending.filterNot { it.key in visibleSubmissions }
    val retryCandidate = unresolved.firstOrNull {
        it.key == pendingRetry && it.key != sendingKey && !it.waitingForConnection && it.canRetry && !it.failed
    }
    val canChangeDelivery = !readOnly && editor.loaded && !editor.staging && !editor.dismissing && !editor.retrying
    fun actions(message: PendingMessage): @Composable RowScope.() -> Unit = {
        if (message.key == sendingKey) {
            Text(
                "Sending…", Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                color = colors.muted, style = MaterialTheme.typography.bodySmall,
            )
        } else {
            PendingMessageActions(
                status = when {
                    message.waitingForConnection -> "Queued for delivery"
                    message.failed -> "Message not sent"
                    else -> "Delivery unconfirmed"
                },
                retry = if (!message.waitingForConnection && message.canRetry) {
                    {
                        if (message.failed) model.retryMessage(key, message)
                        else pendingRetry = message.key
                    }
                } else null,
                dismiss = { discard = message },
                enabled = canChangeDelivery,
                details = if (!message.waitingForConnection) {{ deliveryDetails = message }} else null,
            )
        }
    }
    LaunchedEffect(sendingKey) {
        if (discard?.key == sendingKey) discard = null
        if (deliveryDetails?.key == sendingKey) deliveryDetails = null
    }
    LaunchedEffect(retryCandidate == null) {
        if (retryCandidate == null) pendingRetry = null
    }
    // Saving can finish between two frames. Follow the durable row even if
    // Compose never saw "Saving…" or anchored the list on the previous reply.
    val newestPending = pending.lastOrNull()?.key
    LaunchedEffect(staging, newestPending) {
        if (staging != null || newestPending != null) list.requestScrollToItem(0)
    }
    Box(Modifier.weight(1f).fillMaxWidth()) {
        // Publish saved history and the outbox together. A cache miss must
        // still show queued messages without waiting for the network.
        val empty = entries.isEmpty() && page?.status == null && staging == null && pending.isEmpty() && !recoveredVoice
        if (readingCache || empty) {
            val message = when {
                transcript.missing -> "This chat is no longer available."
                awaitingSession -> "Waiting for the desktop to save the conversation…"
                page != null && !transcript.verified -> if (problem != null) "Offline · No saved messages" else "Checking for new messages…"
                page != null || key.id < 0 && editor.loaded -> "No messages yet"
                problem != null || connectionProblem != null -> "Could not load session"
                slowHistory -> "Still waiting for the desktop"
                else -> "Loading history…"
            }
            val retry = !transcript.missing && page == null && key.id > 0 &&
                (problem != null || connectionProblem != null || slowHistory)
            EmptyChat(message, Modifier.fillMaxSize(), problem ?: connectionProblem, if (retry) "Retry" else null) {
                problem = null
                historyRetry++
            }
        } else {
            Column(Modifier.fillMaxSize()) {
                val historyNotice = when {
                    key.id < 0 || transcript.verified -> null
                    transcript.missing -> "This chat is no longer available."
                    page != null && problem != null -> "Showing saved history"
                    page != null -> if (slowHistory) "Checking for new messages…" else null
                    problem == null -> "Loading history…"
                    else -> null
                }
                historyNotice?.let {
                    Text(it, Modifier.padding(horizontal = screenInset, vertical = 4.dp),
                        color = colors.muted, style = MaterialTheme.typography.bodySmall)
                }
                Problem(problem, Modifier.padding(horizontal = screenInset))
                LazyColumn(
                    state = list, reverseLayout = true, modifier = Modifier.weight(1f).fillMaxWidth(),
                    contentPadding = PaddingValues(horizontal = screenInset, vertical = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp, Alignment.Top),
                ) {
                    live?.status?.let { status ->
                        item(key = "run-status") {
                            Row(
                                Modifier.fillMaxWidth().padding(top = 8.dp),
                                horizontalArrangement = Arrangement.spacedBy(4.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) { SessionStatus(status) }
                        }
                    }
                    if (staging != null) item(key = "staging") {
                        PendingBubble(staging.text, staging.attachment, staging.image) {
                            Text("Saving…", Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                                color = colors.muted, style = MaterialTheme.typography.bodySmall)
                        }
                    }
                    if (recoveredVoice) item(key = "saved-voice") {
                        PendingMessageRow(
                            "Voice message", null, null, "Recording saved",
                            retry = {
                                retryingVoice = true
                                scope.launch {
                                    try {
                                        handling({ editor.savingError = it }) { model.stageSavedVoice(key) }
                                    } finally { retryingVoice = false }
                                }
                            },
                            dismiss = { discardSavedVoice = true },
                            enabled = !retryingVoice && !editor.dismissing,
                            dismissLabel = "Discard recording",
                        )
                    }
                    val waiting = unresolved.asReversed()
                    items(waiting, key = { "pending:${it.key}" }) { message ->
                        PendingBubble(message.text, message.attachment, editor.pendingImages[message.key], actions(message))
                    }
                    val hasOutgoing = staging != null || recoveredVoice || waiting.isNotEmpty()
                    itemsIndexed(entries, key = { _, entry -> entry.key }, contentType = { _, entry -> entry.contentType }) { index, entry ->
                        val row = entry.row
                        val id = row.index
                        if (entry.detail) {
                            val showing = transcript.expandedActivityItems[id] == true
                            ActivityDetail(row, showing) {
                                if (showing) transcript.expandedActivityItems.remove(id)
                                else transcript.expandedActivityItems[id] = true
                            }
                        } else if (entry.activity != null) {
                            val expanded = transcript.expandedActivity[id] == true
                            ActivityHeading(checkNotNull(entry.heading), expanded) {
                                val heading = list.layoutInfo.visibleItemsInfo.firstOrNull { it.key == entry.key }
                                if (expanded) transcript.expandedActivity.remove(id)
                                else transcript.expandedActivity[id] = true
                                if (heading != null) {
                                    val shift = if (expanded) -entry.activity.size else entry.activity.size
                                    list.requestScrollToItem(heading.index + shift, -heading.offset)
                                }
                            }
                        } else {
                            val next = entries.getOrNull(index - 1)
                            val nextKind = next?.kind ?: RowKind.USER.takeIf { hasOutgoing }
                            val gap = when {
                                nextKind == null || next?.activity != null -> 0.dp
                                row.kind == RowKind.USER && nextKind == RowKind.USER -> 0.dp
                                else -> 12.dp
                            }
                            Box(Modifier.padding(bottom = gap)) { Message(row, body = entry.body) }
                        }
                    }
                    if (first > 0uL) item(key = "earlier") {
                        Column {
                            TextButton(onClick = ::loadEarlier, enabled = !earlier && transcript.verified) {
                                Text(if (earlier) "Loading earlier messages…" else "Load earlier messages")
                            }
                            Problem(earlierProblem)
                        }
                    }
                }
            }
            if (jump) FilledTonalIconButton(
                onClick = { scope.launch { list.animateScrollToItem(0) } },
                modifier = Modifier.align(Alignment.BottomEnd).padding(10.dp),
            ) { Glyph(R.drawable.fc_arrow_down, "Jump to latest") }
        }
    }

    if (restore != null) {
        var restoring by remember { mutableStateOf(false) }
        var restoreError by remember { mutableStateOf<String?>(null) }
        HorizontalDivider()
        Problem(restoreError, Modifier.padding(horizontal = screenInset))
        Row(Modifier.fillMaxWidth().padding(horizontal = screenInset), verticalAlignment = Alignment.CenterVertically) {
            Glyph(R.drawable.fc_archive)
            Text("Archived", Modifier.weight(1f).padding(start = 8.dp), color = colors.muted)
            TextButton(enabled = !restoring, onClick = {
                restoring = true
                scope.launch {
                    try {
                        handling({ restoreError = it }, restore)
                    } finally { restoring = false }
                }
            }) { Text("Restore") }
        }
        return
    }
    if (awaitingSession) return
    if (questions != null && form != null) {
        QuestionsCard(questions, form, !connecting && connectionProblem == null && problem == null) { answers, cancelled ->
            model.call { answerQuestions(key.machine, key.id, questions.id, answers, cancelled) }
            transcript.answered = questions
        }
    }
    val queued = live?.queued?.toInt() ?: 0
    val steering = live?.steering?.toInt() ?: 0
    if (queued > 0 || steering > 0) {
        Text(
            listOfNotNull(steering.takeIf { it > 0 }?.let { "$it steering" }, queued.takeIf { it > 0 }?.let { "$it queued" }).joinToString(" · "),
            Modifier.padding(start = screenInset, bottom = 4.dp), color = colors.muted, style = MaterialTheme.typography.bodySmall,
        )
    }
    editor.conflictingDraft?.let { desktop ->
        Column(Modifier.fillMaxWidth().padding(horizontal = screenInset)) {
            Text("This draft was also edited on the desktop.")
            SelectionContainer { Text(desktop.text.ifEmpty { "(Empty draft)" }, Modifier.heightIn(max = 100.dp).verticalScroll(rememberScrollState())) }
            Row {
                TextButton(onClick = { model.resolveDraft(key, editor, desktop, useDesktop = false) }) { Text("Keep mine") }
                TextButton(onClick = { model.resolveDraft(key, editor, desktop, useDesktop = true) }) { Text("Use desktop") }
            }
        }
    }
    Problem(editor.savingError, Modifier.padding(horizontal = screenInset, vertical = 2.dp))
    val offline = connectionProblem != null || problem != null
    val checking = key.id > 0 && !transcript.verified && !offline
    Composer(model, key, editor, details?.controls, page?.contextPercent, live?.running == true, transcript.missing,
        connecting || checking, offline, reconnect, { transcript.details = it })

    retryCandidate?.let { message ->
        ConfirmDeliveryRetry(dismiss = { pendingRetry = null }, enabled = canChangeDelivery) {
            pendingRetry = null
            model.retryMessage(key, message)
        }
    }

    deliveryDetails?.let { details ->
        AlertDialog(
            onDismissRequest = { deliveryDetails = null },
            title = { Text(if (details.failed) "Message not sent" else "Delivery unconfirmed") },
            text = details.failureReason?.let { reason -> { Text(reason) } },
            confirmButton = { TextButton(onClick = { deliveryDetails = null }) { Text("Done") } },
            dismissButton = {
                if (details.failed && editProjectSetup != null) TextButton(onClick = {
                    deliveryDetails = null
                    editProjectSetup()
                }) { Text("Edit chat setup") }
            },
        )
    }

    val message = discard?.takeIf { it.key != sendingKey }
    if (message != null || discardSavedVoice) {
        fun dismissDiscard() {
            discard = null
            discardSavedVoice = false
        }
        AlertDialog(
            onDismissRequest = ::dismissDiscard,
            title = { Text(if (message == null) "Discard voice message?" else "Dismiss pending message?") },
            text = {
                if (message != null) Text(when {
                    message.waitingForConnection -> "Remove this message from the send queue?"
                    message.failed -> "Discard this unsent message?"
                    else -> "Check the transcript first. The desktop may already have received this message."
                })
            },
            confirmButton = {
                TextButton(onClick = {
                    dismissDiscard()
                    model.dismissMessage(key, message)
                }) { Text(if (message == null) "Discard" else "Dismiss") }
            },
            dismissButton = { TextButton(onClick = ::dismissDiscard) { Text("Cancel") } },
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Composer(
    model: ChatModel,
    key: ChatKey,
    editor: Editor,
    controls: ChatControls?,
    contextPercent: UByte?,
    running: Boolean,
    missing: Boolean,
    connecting: Boolean,
    disconnected: Boolean,
    reconnect: () -> Unit,
    detailsChanged: (ChatDetails) -> Unit,
) {
    val scope = rememberCoroutineScope()
    var updating by remember { mutableStateOf(false) }
    val voiceBusy = editor.voiceBusy
    val enabled = editor.loaded && !editor.staging && !editor.dismissing && !missing
    val onError = { error: String -> editor.savingError = error }
    val attachments = rememberAttachmentInput(
        { editor.loaded && !editor.staging && !missing && !voiceBusy && !editor.removingAttachment },
        onError, editor.loadingAttachment,
    ) { media ->
        model.updateAttachment(key, editor, media)
    }
    fun setModel(choice: ModelOption, effort: String?) {
        if (updating) return
        updating = true
        scope.launch {
            try {
                handling(onError) {
                    detailsChanged(model.call { setControls(key.machine, key.id, choice.provider, choice.id, effort) })
                    editor.savingError = null
                }
            } finally { updating = false }
        }
    }
    ComposerBox(
        text = editor.text,
        editable = editor.loaded && !missing,
        readOnly = editor.staging,
        receiver = attachments.receiver,
        attachment = editor.attachment,
        attachmentImage = editor.attachmentImage,
        canRemoveAttachment = enabled && !editor.attachmentBusy,
        removeAttachment = {
            if (!editor.attachmentBusy && !editor.staging) {
                editor.removingAttachment = true
                scope.launch {
                    try {
                        handling(onError) { model.updateAttachment(key, editor, null) }
                    } finally {
                        editor.removingAttachment = false
                    }
                }
            }
        },
        modifier = Modifier.padding(horizontal = screenInset).padding(bottom = 8.dp),
    ) {
        ComposerToolbar(
            attachment = { ComposerAttachButton(enabled && !editor.attachmentBusy, attachments.pick) },
            choices = {
                if (disconnected && !connecting) {
                    TextButton(onClick = reconnect) { Text("Reconnect", maxLines = 1) }
                } else if (controls != null && (controls.models.isNotEmpty() || controls.selected != null)) {
                    ModelMenus(controls.models, controls.selected, controls.effort, !connecting && !running && !updating, ::setModel)
                }
                if (contextPercent != null) Text(
                    "$contextPercent%", Modifier.padding(horizontal = 4.dp),
                    color = colors.muted, style = MaterialTheme.typography.bodySmall, maxLines = 1,
                )
            },
        ) {
            val populated = editor.text.text.isNotBlank() || editor.attachment != null
            val canSend = enabled && !updating &&
                !voiceBusy && !editor.attachmentBusy
            val connected = !connecting && !disconnected
            val action = if (editor.loaded) primaryAction(populated, populated || connected, connected && running)
                else MobileAction.NONE
            if (action == MobileAction.STOP && controls?.canStop != false && !voiceBusy) {
                IconButton(onClick = {
                    scope.launch { handling(onError) { model.call { stop(key.machine, key.id) } } }
                }, modifier = Modifier.size(44.dp)) {
                    Box(Modifier.size(30.dp).background(colors.highlight, MaterialTheme.shapes.medium), contentAlignment = Alignment.Center) {
                        Glyph(R.drawable.fc_stop, "Stop", 17.dp, colors.error)
                    }
                }
            } else {
                if (action == MobileAction.STEER) {
                    val tooltipPosition = TooltipDefaults.rememberTooltipPositionProvider(TooltipAnchorPosition.Above)
                    TextButton(
                        onClick = { model.submit(key, false) },
                        enabled = canSend,
                    ) { Text("Queue") }
                    TooltipBox(
                        positionProvider = tooltipPosition,
                        tooltip = { PlainTooltip { Text("Steer") } },
                        state = rememberTooltipState(),
                    ) {
                        ComposerSendButton(canSend, label = "Steer message") { model.submit(key, true) }
                    }
                } else if (action == MobileAction.SEND) {
                    ComposerSendButton(canSend) { model.submit(key, false) }
                }
            }
            VoiceButton(
                model, key, enabled && !editor.attachmentBusy,
                running, onError,
            ) { editor.voiceBusy = it }
        }
    }
}

@Composable
private fun ActivityHeading(heading: String, expanded: Boolean, toggle: () -> Unit) {
    val action = if (expanded) "Collapse" else "Expand"
    Row(
        Modifier.fillMaxWidth().heightIn(min = 40.dp)
            .semantics { stateDescription = if (expanded) "Expanded" else "Collapsed" }
            .clickable(onClickLabel = "$action activity details", role = Role.Button, onClick = toggle),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Glyph(if (expanded) R.drawable.fc_caret_down else R.drawable.fc_caret_right, size = 14.dp)
        Text(heading, color = colors.text, maxLines = 1, overflow = TextOverflow.Ellipsis,
            style = MaterialTheme.typography.labelLarge)
    }
}

@Composable
private fun ActivityDetail(row: TranscriptRow, expanded: Boolean, toggle: () -> Unit) {
    val tool = row.tool
    val status = when (tool?.status) {
        ActivityToolStatus.AWAITING_APPROVAL -> "Awaiting approval" to colors.warning
        ActivityToolStatus.REJECTED -> "Rejected" to colors.warning
        ActivityToolStatus.RUNNING -> "Running" to colors.indicator
        ActivityToolStatus.SUCCEEDED -> "Succeeded" to colors.success
        ActivityToolStatus.FAILED -> "Failed" to colors.error
        null -> null
    }
    val details = remember(tool) {
        tool?.let { (listOfNotNull(it.command) + it.targets + listOfNotNull(it.reviewDetail)).distinct().filter(String::isNotBlank) }
            .orEmpty()
    }
    val title = row.label.ifBlank { if (row.kind == RowKind.THINKING) "Thinking" else "Activity" }
    val preview = tool?.command ?: tool?.targets?.firstOrNull()
    val expandable = details.isNotEmpty() || row.text.isNotBlank() || row.output.isNotBlank() || row.attachments.isNotEmpty()
    val label = if (expanded) "Collapse $title" else "Expand $title"
    val additions = tool?.additions ?: 0uL
    val deletions = tool?.deletions ?: 0uL
    Column(Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp)) {
        val disclosure = if (expandable) Modifier
            .semantics { stateDescription = if (expanded) "Expanded" else "Collapsed" }
            .clickable(onClickLabel = label, role = Role.Button, onClick = toggle)
        else Modifier
        Row(
            Modifier.fillMaxWidth().then(disclosure).heightIn(min = 40.dp).padding(vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Column(Modifier.weight(1f)) {
                Text(title, color = colors.muted, style = MaterialTheme.typography.labelLarge)
                if (!expanded && !preview.isNullOrBlank()) {
                    Text(preview, color = colors.muted, style = MaterialTheme.typography.bodySmall,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                if (status != null) Text(status.first, color = status.second, style = MaterialTheme.typography.labelSmall)
            }
            if (additions != 0uL || deletions != 0uL) {
                Text("+$additions", color = colors.success, style = MaterialTheme.typography.labelSmall)
                Text("−$deletions", color = colors.error, style = MaterialTheme.typography.labelSmall)
            }
            if (expandable) Glyph(if (expanded) R.drawable.fc_caret_down else R.drawable.fc_caret_right, size = 14.dp)
        }
        if (expanded) {
            if (details.isNotEmpty()) SelectionContainer {
                Text(details.joinToString("\n"), fontFamily = lilex, style = MaterialTheme.typography.bodySmall)
            }
            if (row.text.isNotBlank() || row.attachments.isNotEmpty()) Message(row)
            if (row.output.isNotBlank()) SelectionContainer {
                Text(row.output, fontFamily = lilex, style = MaterialTheme.typography.bodySmall)
            }
        }
    }
}

@Composable
internal fun ConfirmDeliveryRetry(dismiss: () -> Unit, enabled: Boolean, retry: () -> Unit) {
    AlertDialog(
        onDismissRequest = dismiss,
        title = { Text("Retry unconfirmed message?") },
        text = { Text("The desktop may already have received this message. Check the chat before retrying.") },
        confirmButton = { TextButton(onClick = retry, enabled = enabled) { Text("Retry") } },
        dismissButton = { TextButton(onClick = dismiss) { Text("Cancel") } },
    )
}

@Composable
internal fun PendingMessageRow(
    message: String,
    attachment: String?,
    image: ByteArray?,
    status: String,
    retry: (() -> Unit)?,
    dismiss: () -> Unit,
    enabled: Boolean,
    details: (() -> Unit)? = null,
    dismissLabel: String = "Dismiss message",
) {
    PendingBubble(message, attachment, image) {
        PendingMessageActions(status, retry, dismiss, enabled, details, dismissLabel)
    }
}

@Composable
private fun RowScope.PendingMessageActions(
    status: String,
    retry: (() -> Unit)?,
    dismiss: () -> Unit,
    enabled: Boolean,
    details: (() -> Unit)?,
    dismissLabel: String = "Dismiss message",
) {
    Text(status, Modifier.weight(1f, fill = false).semantics { liveRegion = LiveRegionMode.Polite },
        color = colors.muted, style = MaterialTheme.typography.bodySmall)
    if (details != null) {
        IconButton(onClick = details, modifier = Modifier.size(36.dp)) {
            Glyph(R.drawable.fc_warning_circle, "Delivery details", 16.dp, colors.muted)
        }
    }
    if (retry != null) {
        IconButton(onClick = retry, enabled = enabled, modifier = Modifier.size(36.dp)) {
            Glyph(R.drawable.fc_arrows_clockwise, "Retry message", 16.dp, if (enabled) colors.muted else colors.subtle)
        }
    }
    IconButton(onClick = dismiss, enabled = enabled, modifier = Modifier.size(36.dp)) {
        Glyph(R.drawable.fc_x, dismissLabel, 16.dp, if (enabled) colors.muted else colors.subtle)
    }
}

@Composable
private fun PendingBubble(
    message: String,
    attachment: String?,
    image: ByteArray?,
    actions: @Composable RowScope.() -> Unit,
) {
    Message(
        TranscriptRow(0uL, RowKind.USER, "", message, listOfNotNull(attachment), "",
            false, null, null, tool = null, submissionId = null),
        image, actions,
    )
}

@Composable
private fun Message(
    row: TranscriptRow,
    image: ByteArray? = null,
    actions: (@Composable RowScope.() -> Unit)? = null,
    body: List<MessageSection>? = null,
) {
    val user = row.kind == RowKind.USER
    val tint = when (row.kind) {
        RowKind.ERROR -> colors.error
        RowKind.NOTICE, RowKind.THINKING -> colors.muted
        else -> colors.text
    }
    val sections = body ?: remember(row.text) { plainMessage(row.text) }
    val showLabel = row.label.isNotBlank() && row.label != row.text && when (row.kind) {
        RowKind.ERROR, RowKind.NOTICE, RowKind.ASSISTANT -> true
        RowKind.USER -> row.text.isBlank()
        else -> false
    }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        for ((index, section) in sections.withIndex()) {
            val bubble = user && !section.quoted
            Column(
                if (bubble) Modifier.align(Alignment.End).background(colors.highlight, MaterialTheme.shapes.large)
                    .padding(horizontal = 14.dp, vertical = 10.dp) else Modifier.fillMaxWidth(),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                if (index == 0 && showLabel) Text(row.label, color = tint, style = MaterialTheme.typography.labelLarge)
                if (section.blocks.isNotEmpty() && row.text.isNotBlank()) SelectionContainer {
                    MarkdownMessage(section, tint, wrap = bubble)
                }
                if (index == sections.lastIndex) {
                    if (image != null || row.attachments.isNotEmpty()) MessageAttachments(row.attachments, image)
                    if (actions != null) Row(verticalAlignment = Alignment.CenterVertically, content = actions)
                }
            }
        }
    }
}

@Composable
private fun MessageAttachments(files: List<String>, image: ByteArray?) {
    var imageReady by remember(image) { mutableStateOf(false) }
    if (image != null) {
        AsyncImage(
            image, "Attached image",
            Modifier.widthIn(max = 220.dp).heightIn(max = 152.dp),
            onSuccess = { imageReady = true },
            onError = { imageReady = false },
        )
    }
    for (file in files.takeUnless { imageReady }.orEmpty()) Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(5.dp),
    ) {
        Glyph(R.drawable.fc_paperclip, size = 14.dp, tint = colors.file)
        Text(file, color = colors.file, style = MaterialTheme.typography.labelMedium)
    }
}

internal class QuestionForm(val request: Questions) {
    val values = mutableStateMapOf<String, String>()
    var index by mutableIntStateOf(0)
    var sending by mutableStateOf(false)
    var failure by mutableStateOf<String?>(null)
}

@Composable
private fun QuestionsCard(
    questions: Questions,
    form: QuestionForm,
    connected: Boolean,
    answer: suspend (Map<String, List<String>>, Boolean) -> Unit,
) {
    val scope = rememberCoroutineScope()
    val values = form.values
    val question = questions.items.getOrNull(form.index) ?: return
    val enabled = connected && !form.sending
    fun finish(cancelled: Boolean) {
        if (!connected || form.sending) return
        form.sending = true
        form.failure = null
        scope.launch {
            try {
                handling({ form.failure = it }) {
                    answer(if (cancelled) emptyMap() else values.mapValues { listOf(it.value) }, cancelled)
                }
            } finally { form.sending = false }
        }
    }
    fun choose(value: String) {
        if (!connected || form.sending || value.isBlank() || questions.items.getOrNull(form.index)?.id != question.id) return
        values[question.id] = value
        if (form.index == questions.items.lastIndex) finish(false)
        else form.index++
    }
    val maxHeight = windowSize.height * 0.4f
    val scroll = key(form, question.id) { rememberScrollState() }
    Column(
        Modifier.fillMaxWidth().heightIn(max = maxHeight)
            .background(colors.panel).verticalScroll(scroll).padding(horizontal = screenInset, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        key(question.id) {
            val counter = "${form.index + 1}/${questions.items.size}"
            val heading = if (questions.items.size == 1) question.header.ifBlank { "Question" }
                else if (question.header.isBlank()) counter else "${question.header} · $counter"
            Text(
                heading,
                style = MaterialTheme.typography.titleMedium,
            )
            Text(question.prompt)
            for (choice in question.options) OutlinedButton(
                onClick = { choose(choice.label) }, enabled = enabled, modifier = Modifier.fillMaxWidth(),
                shape = MaterialTheme.shapes.small,
            ) {
                Column(Modifier.fillMaxWidth()) {
                    Text(choice.label)
                    if (choice.description.isNotBlank()) {
                        Text(choice.description, color = colors.muted, style = MaterialTheme.typography.bodySmall)
                    }
                }
            }
            if (question.freeText) {
                val entered = values[question.id].orEmpty()
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    PanelTextField(
                        entered, { values[question.id] = it }, "Your answer", Modifier.weight(1f),
                        enabled = enabled, singleLine = false,
                        visualTransformation = if (question.secret) PasswordVisualTransformation() else VisualTransformation.None,
                    )
                    Button(enabled = enabled && entered.isNotBlank(), shape = MaterialTheme.shapes.small,
                        onClick = { choose(entered) }) { Text("Submit") }
                }
            }
        }
        Problem(form.failure)
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            if (form.index > 0) TextButton(enabled = enabled, onClick = { form.index-- }) { Text("Back") }
            TextButton(enabled = enabled, onClick = { finish(true) }) { Text("Cancel") }
        }
    }
}

internal suspend fun ChatModel.loadAttachmentImage(key: ChatKey) = local {
    attachmentImage(key.machine, key.id)
}
