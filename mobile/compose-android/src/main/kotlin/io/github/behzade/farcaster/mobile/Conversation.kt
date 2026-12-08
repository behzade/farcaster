package io.github.behzade.farcaster.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import coil3.compose.AsyncImage
import io.github.behzade.farcaster.mobile.core.*
import io.github.behzade.farcaster.mobile.core.Row as TranscriptRow
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.launch

internal class ResidentHistory {
    val list = LazyListState()
    var details by mutableStateOf<ChatDetails?>(null)
    var rows by mutableStateOf(emptyList<TranscriptRow>())
    var page by mutableStateOf<HistoryPage?>(null)
    var missing by mutableStateOf(false)
    var answered by mutableStateOf<Questions?>(null)
    var questionForm: QuestionForm? = null
    val expandedActivity = mutableStateMapOf<ULong, Boolean>()
    val expandedActivityItems = mutableStateMapOf<ULong, Boolean>()
    val first get() = rows.lastOrNull()?.index ?: page?.first ?: 0uL
    val segments by derivedStateOf { groupRows(rows) }
    val submissionIds by derivedStateOf {
        rows.asSequence().filter { it.kind == RowKind.USER }.mapNotNull { it.submissionId }.toSet()
    }
}

@Composable
internal fun ColumnScope.Conversation(
    model: ChatModel,
    key: ChatKey,
    transcript: ResidentHistory,
    connectionProblem: String?,
    connecting: Boolean,
    reconnect: () -> Unit,
    editProjectSetup: (() -> Unit)? = null,
) {
    val details = transcript.details
    val editor = remember(key) { model.editor(key) }
    val scope = rememberCoroutineScope()
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val list = transcript.list
    val page = transcript.page
    val first = transcript.first
    var problem by remember { mutableStateOf<String?>(null) }
    var historyRetry by remember { mutableIntStateOf(0) }
    var slowHistory by remember(historyRetry) { mutableStateOf(false) }
    var earlierProblem by remember { mutableStateOf<String?>(null) }
    var earlier by remember { mutableStateOf(false) }
    var discard by remember(key) { mutableStateOf<PendingMessage?>(null) }
    var deliveryDetails by remember(key) { mutableStateOf<PendingMessage?>(null) }
    var pendingRetry by remember(key) { mutableStateOf<String?>(null) }
    var discardSavedVoice by remember(key) { mutableStateOf(false) }
    val jump by remember { derivedStateOf { list.firstVisibleItemIndex > 0 || list.firstVisibleItemScrollOffset > 80 } }
    val running = page?.running ?: (details?.chat?.running == true)

    LaunchedEffect(model, key, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            handling({ editor.savingError = it }) { model.loadEditor(key, editor) }
        }
    }

    DisposableEffect(key) { onDispose { model.flushEditor(key, editor) } }

    LaunchedEffect(model, key, lifecycle, details?.controls?.composerDrafts, editor.loaded) {
        editor.sharedDrafts = key.id > 0 && (details?.controls?.composerDrafts ?: model.sharedDrafts.known(key))
        if (!editor.sharedDrafts || !editor.loaded) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            while (true) {
                model.syncDraft(key, editor)
                delay(3_000)
            }
        }
    }

    LaunchedEffect(key, historyRetry, page == null, transcript.missing) {
        if (key.id > 0 && page == null && !transcript.missing) {
            delay(8_000)
            slowHistory = true
        } else {
            slowHistory = false
        }
    }

    LaunchedEffect(model, key, lifecycle, editor.receipts, historyRetry) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            if (key.id < 0) return@repeatOnLifecycle
            while (true) {
                handling({ problem = it }) {
                    val previous = transcript.page
                    when (val update = model.call { history(key.machine, key.id, null, previous?.revision) }) {
                        HistoryUpdate.Unchanged -> Unit
                        HistoryUpdate.Missing -> {
                            transcript.missing = true
                            transcript.page = null
                            transcript.rows = emptyList()
                        }
                        is HistoryUpdate.Page -> {
                            val current = update.page
                            val follow = list.firstVisibleItemIndex == 0 && list.firstVisibleItemScrollOffset < 24
                            val latest = transcript.rows.firstOrNull()?.index
                            val overlap = previous != null && current.first <= previous.total && current.total >= previous.total
                            transcript.rows = current.rows.asReversed() +
                                if (overlap) transcript.rows.filter { it.index < current.first } else emptyList()
                            transcript.page = current
                            transcript.missing = false
                            if (follow && transcript.rows.firstOrNull()?.index?.let { it != latest } == true) {
                                list.requestScrollToItem(0)
                            }
                        }
                    }
                    problem = null
                }
                delay(if (transcript.page?.running == true) 300 else 1_500)
            }
        }
    }

    LaunchedEffect(model, key, lifecycle, transcript, editor) {
        if (key.id < 0) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            snapshotFlow {
                if (!editor.loaded || editor.staging) emptyList()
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
        if (earlier || before == 0uL) return
        earlier = true
        earlierProblem = null
        scope.launch {
            try {
                handling({ earlierProblem = it }) {
                    val update = model.call { history(key.machine, key.id, before, null) }
                    if (update !is HistoryUpdate.Page) {
                        earlierProblem = "Earlier history could not be loaded."
                    } else if (transcript.first == before) {
                        val older = update.page.rows.filter { it.index < before }
                        if (older.isEmpty() || older.last().index + 1uL != before) {
                            earlierProblem = "Earlier history could not be joined to the current transcript."
                        } else {
                            if (transcript.rows.lastOrNull()?.isActivity() == true && older.last().isActivity()) {
                                val previous = transcript.expandedActivity.remove(before)
                                val merged = older.asReversed().takeWhile { it.isActivity() }
                                if (previous == true) transcript.expandedActivity[merged.last().index] = true
                                val anchor = list.firstVisibleItemIndex
                                if (list.layoutInfo.visibleItemsInfo.any { it.index == anchor && it.key == before.toLong() }) {
                                    val shift = if (previous == true) merged.size else 0
                                    list.requestScrollToItem(anchor + shift, list.firstVisibleItemScrollOffset)
                                }
                            }
                            transcript.rows = transcript.rows + older.asReversed()
                        }
                    }
                }
            } finally { earlier = false }
        }
    }

    val questions = page?.questions?.takeUnless { it == transcript.answered }
    val form = remember(transcript, questions) {
        questions?.let { request ->
            transcript.questionForm?.takeIf { it.request == request }
                ?: QuestionForm(request).also { transcript.questionForm = it }
        }
    }
    val segments = transcript.segments
    LaunchedEffect(first, earlier, earlierProblem) {
        if (first == 0uL || earlier || earlierProblem != null) return@LaunchedEffect
        snapshotFlow {
            val layout = list.layoutInfo
            layout.visibleItemsInfo.lastOrNull()?.index?.let { it >= layout.totalItemsCount - 3 } == true
        }.collect { nearEnd -> if (nearEnd) loadEarlier() }
    }
    val staging = editor.stagingMessage
    val pending = editor.pending
    val activeSends by model.activeSends.collectAsState()
    val sendingKey = activeSends[key]
    val recoveredVoice = editor.unqueuedVoice && !editor.voiceBusy
    var retryingVoice by remember(key) { mutableStateOf(false) }
    val visibleSubmissions = if (pending.isEmpty()) emptySet() else transcript.submissionIds
    val unresolved = pending.filterNot { it.key in visibleSubmissions }
    val echoed = buildMap {
        unresolved.mapNotNull { message ->
            if (message.voice || message.attachment != null) return@mapNotNull null
            legacyEchoIndex(transcript.rows, editor.unconfirmedEchoes[message.key], message.text)
                ?.let { it to message }
        }.groupBy({ it.first }, { it.second }).forEach { (index, matches) ->
            matches.singleOrNull()?.let { put(index, it) }
        }
    }
    val echoedKeys = echoed.values.mapTo(hashSetOf()) { it.key }
    val retryCandidate = unresolved.firstOrNull {
        it.key == pendingRetry && it.key != sendingKey && !it.waitingForConnection && it.canRetry && !it.failed
    }
    val canChangeDelivery = editor.loaded && !editor.staging && !editor.dismissing && !editor.retrying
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
    LaunchedEffect(staging) {
        if (staging != null) list.requestScrollToItem(0)
    }
    val pendingVoice = pending.lastOrNull { it.voice }?.key
    LaunchedEffect(pendingVoice) {
        if (pendingVoice != null) list.requestScrollToItem(0)
    }
    Box(Modifier.weight(1f).fillMaxWidth()) {
        if (segments.isEmpty() && page?.status == null && staging == null && pending.isEmpty() && !recoveredVoice) {
            val message = when {
                transcript.missing -> "This chat is no longer available."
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
                Problem(problem, Modifier.padding(horizontal = 12.dp))
                LazyColumn(
                    state = list, reverseLayout = true, modifier = Modifier.weight(1f).fillMaxWidth(),
                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 14.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp, Alignment.Bottom),
                ) {
                    page?.status?.let { status ->
                        item(key = "run-status") {
                            Row(
                                Modifier.fillMaxWidth().padding(start = 4.dp, end = 4.dp, top = 8.dp),
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                val color = when (status) {
                                    "Failed" -> colors.error
                                    "Needs input" -> colors.warning
                                    else -> colors.indicator
                                }
                                Box(Modifier.size(7.dp).background(color, CircleShape))
                                Text(status, color = colors.muted, style = MaterialTheme.typography.bodySmall)
                            }
                        }
                    }
                    if (staging != null) item(key = "staging") {
                        Column(Modifier.padding(top = 8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Message(TranscriptRow(
                                0uL, RowKind.USER, "", staging.text, listOfNotNull(staging.attachment),
                                "", false, null, null, tool = null, submissionId = null,
                            ), staging.image)
                            Text(
                                "Saving…",
                                Modifier.padding(start = 4.dp)
                                    .semantics { liveRegion = LiveRegionMode.Polite },
                                color = colors.muted, style = MaterialTheme.typography.bodySmall,
                            )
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
                    items(unresolved.asReversed().filterNot { it.key in echoedKeys }, key = { "pending:${it.key}" }) { message ->
                        PendingBubble(message.text, message.attachment, editor.pendingImages[message.key], actions(message))
                    }
                    for (group in segments) {
                        val id = group.last().index
                        if (group.first().isActivity()) {
                            val expanded = transcript.expandedActivity[id] == true
                            if (expanded) {
                                items(group, key = { "activity-detail:${it.index}" }, contentType = { "activity-detail" }) { row ->
                                    val showing = transcript.expandedActivityItems[row.index] == true
                                    ActivityDetail(row, showing) {
                                        if (showing) transcript.expandedActivityItems.remove(row.index)
                                        else transcript.expandedActivityItems[row.index] = true
                                    }
                                }
                            }
                            item(key = id.toLong(), contentType = "activity-heading") {
                                ActivityHeading(group, expanded) {
                                    val heading = list.layoutInfo.visibleItemsInfo.firstOrNull { it.key == id.toLong() }
                                    if (expanded) transcript.expandedActivity.remove(id)
                                    else transcript.expandedActivity[id] = true
                                    if (heading != null) {
                                        // In the reversed list the details precede the heading in index order.
                                        val shift = if (expanded) -group.size else group.size
                                        list.requestScrollToItem(heading.index + shift, -heading.offset)
                                    }
                                }
                            }
                        } else item(key = id.toLong(), contentType = group.first().kind) {
                            Box(Modifier.padding(top = 8.dp)) {
                                Message(group.first(), actions = echoed[id]?.let(::actions))
                            }
                        }
                    }
                    if (first > 0uL) item(key = "earlier") {
                        Column {
                            TextButton(onClick = ::loadEarlier, enabled = !earlier) {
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

    if (questions != null && form != null) {
        QuestionsCard(questions, form, !connecting && connectionProblem == null && problem == null) { answers, cancelled ->
            model.call { answerQuestions(key.machine, key.id, questions.id, answers, cancelled) }
            transcript.answered = questions
        }
    }
    val queued = page?.queued.orEmpty().size
    val steering = page?.steering.orEmpty().size
    if (queued > 0 || steering > 0) {
        Text(
            listOfNotNull(steering.takeIf { it > 0 }?.let { "$it steering" }, queued.takeIf { it > 0 }?.let { "$it queued" }).joinToString(" · "),
            Modifier.padding(start = 16.dp, bottom = 4.dp), color = colors.muted, style = MaterialTheme.typography.bodySmall,
        )
    }
    editor.conflictingDraft?.let { desktop ->
        Column(Modifier.fillMaxWidth().padding(horizontal = 14.dp)) {
            Text("This draft was also edited on the desktop.")
            SelectionContainer { Text(desktop.text.ifEmpty { "(Empty draft)" }, Modifier.heightIn(max = 100.dp).verticalScroll(rememberScrollState())) }
            Row {
                TextButton(onClick = { model.resolveDraft(key, editor, desktop, useDesktop = false) }) { Text("Keep mine") }
                TextButton(onClick = { model.resolveDraft(key, editor, desktop, useDesktop = true) }) { Text("Use desktop") }
            }
        }
    }
    Problem(editor.savingError, Modifier.padding(horizontal = 14.dp, vertical = 2.dp))
    Composer(model, key, editor, details?.controls, page?.contextPercent, running, transcript.missing, connecting,
        connectionProblem != null, reconnect, { transcript.details = it })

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
        modifier = Modifier.padding(horizontal = 12.dp).padding(bottom = 10.dp),
    ) {
        Row(Modifier.fillMaxWidth().heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
            ComposerAttachButton(enabled && !editor.attachmentBusy, attachments.pick)
            Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                val selected = controls?.selected
                if (disconnected && !connecting) {
                    TextButton(onClick = reconnect) { Text("Find machine", maxLines = 1) }
                } else {
                    if (controls != null && (controls.models.isNotEmpty() || selected != null)) {
                        ComposerMenu(
                            selected?.label ?: "Model", "Choose model", controls.models, ModelOption::label,
                            !running && !updating,
                        ) { choice -> setModel(choice, controls.effort.takeIf { it in choice.efforts } ?: choice.efforts.firstOrNull()) }
                    }
                    if (selected != null && selected.efforts.size > 1) ComposerMenu(
                        controls.effort ?: "Default", "Choose effort", selected.efforts, { it ?: "Default" },
                        !running && !updating,
                    ) { effort -> setModel(selected, effort) }
                }
                if (contextPercent != null) Text(
                    "$contextPercent%", Modifier.padding(horizontal = 4.dp),
                    color = colors.muted, style = MaterialTheme.typography.bodySmall, maxLines = 1,
                )
            }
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
                    Box(Modifier.size(30.dp).background(colors.highlight, CircleShape), contentAlignment = Alignment.Center) {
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
                        FilledTonalIconButton(
                            onClick = { model.submit(key, true) },
                            enabled = canSend,
                        ) {
                            Glyph(R.drawable.fc_arrow_up, "Steer message", tint = LocalContentColor.current)
                        }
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

private fun TranscriptRow.isActivity() = activity != null
private fun groupRows(rows: List<TranscriptRow>): List<List<TranscriptRow>> {
    val result = mutableListOf<MutableList<TranscriptRow>>()
    for (row in rows) {
        val group = result.lastOrNull()
        if (group?.lastOrNull()?.isActivity() == true && row.isActivity()) group.add(row)
        else result.add(mutableListOf(row))
    }
    return result
}

@Composable
private fun ActivityHeading(group: List<TranscriptRow>, expanded: Boolean, toggle: () -> Unit) {
    val parts = remember(group) { group.asReversed().mapNotNull(TranscriptRow::activity) }
    val heading = remember(parts) { activityHeading(parts) }
    val action = if (expanded) "Collapse" else "Expand"
    Text(
        heading,
        Modifier.fillMaxWidth()
            .semantics { stateDescription = if (expanded) "Expanded" else "Collapsed" }
            .clickable(onClickLabel = "$action activity details", role = Role.Button, onClick = toggle)
            .padding(horizontal = 4.dp, vertical = 2.dp),
        color = colors.text, maxLines = 1, overflow = TextOverflow.Ellipsis,
        style = MaterialTheme.typography.labelLarge,
    )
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
            if (expandable) Glyph(if (expanded) R.drawable.fc_arrow_up else R.drawable.fc_caret_down, size = 14.dp)
        }
        if (expanded) {
            if (details.isNotEmpty()) SelectionContainer {
                Text(details.joinToString("\n"), fontFamily = lilex, fontSize = 12.sp)
            }
            if (row.text.isNotBlank() || row.attachments.isNotEmpty()) Message(row)
            if (row.output.isNotBlank()) SelectionContainer {
                Text(row.output, fontFamily = lilex, fontSize = 12.sp)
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
    Text(status, Modifier.weight(1f).semantics { liveRegion = LiveRegionMode.Polite },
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
) {
    val user = row.kind == RowKind.USER
    var imageReady by remember(image) { mutableStateOf(false) }
    val tint = when (row.kind) {
        RowKind.ERROR -> colors.error
        RowKind.NOTICE, RowKind.THINKING -> colors.muted
        else -> colors.text
    }
    val shape = RoundedCornerShape(12.dp)
    val bubble = if (user) Modifier.fillMaxWidth()
        .clip(shape).background(colors.highlight).border(1.dp, colors.border.copy(alpha = 0.35f), shape)
        .padding(horizontal = 14.dp)
    else Modifier.fillMaxWidth().padding(horizontal = 4.dp)
    Row(bubble, verticalAlignment = Alignment.CenterVertically) {
        Column(
            Modifier.weight(1f).padding(vertical = 11.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            if (row.label.isNotBlank() && row.label != row.text &&
                (row.kind == RowKind.ERROR || row.kind == RowKind.NOTICE || row.kind == RowKind.ASSISTANT || user && row.text.isBlank())
            ) Text(row.label, color = tint, style = MaterialTheme.typography.labelLarge)
            if (row.text.isNotBlank()) SelectionContainer {
                val style = MaterialTheme.typography.bodyLarge
                MarkdownMessage(row.text, row.html, tint, if (user) style.copy(fontWeight = FontWeight.Medium) else style)
            }
            if (image != null) {
                AsyncImage(
                    image, "Attached image",
                    Modifier.widthIn(max = 220.dp).heightIn(max = 152.dp),
                    onSuccess = { imageReady = true },
                    onError = { imageReady = false },
                )
            }
            for (file in row.attachments.takeUnless { imageReady }.orEmpty()) Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(5.dp),
            ) {
                Glyph(R.drawable.fc_paperclip, size = 14.dp, tint = colors.file)
                Text(file, color = colors.file, style = MaterialTheme.typography.labelMedium)
            }
            if (actions != null) Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, content = actions)
        }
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
    val maxHeight = (LocalConfiguration.current.screenHeightDp * 0.4f).dp
    val scroll = key(form, question.id) { rememberScrollState() }
    Column(
        Modifier.fillMaxWidth().heightIn(max = maxHeight)
            .background(colors.panel).verticalScroll(scroll).padding(12.dp),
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
                    OutlinedTextField(
                        entered, { values[question.id] = it }, Modifier.weight(1f),
                        enabled = enabled, label = { Text("Your answer") },
                        visualTransformation = if (question.secret) PasswordVisualTransformation() else VisualTransformation.None,
                    )
                    Button(enabled = enabled && entered.isNotBlank(), onClick = { choose(entered) }) { Text("Submit") }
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
