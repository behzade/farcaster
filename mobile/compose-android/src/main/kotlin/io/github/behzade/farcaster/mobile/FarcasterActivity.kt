package io.github.behzade.farcaster.mobile

import android.app.Application
import android.net.ConnectivityManager
import android.os.Bundle
import android.util.LruCache
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.text.TextRange
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.behzade.farcaster.mobile.core.Chat
import io.github.behzade.farcaster.mobile.core.Draft
import io.github.behzade.farcaster.mobile.core.LaunchOptions
import io.github.behzade.farcaster.mobile.core.MobileClient
import io.github.behzade.farcaster.mobile.core.ProjectTab
import io.github.behzade.farcaster.mobile.core.MobileException
import io.github.behzade.farcaster.mobile.core.PendingMessage
import io.github.behzade.farcaster.mobile.core.SendResult
import io.github.behzade.farcaster.mobile.core.WaitingMessage
import io.github.behzade.farcaster.mobile.core.openClient
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

class FarcasterActivity : ComponentActivity() {
    private lateinit var model: ChatModel

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent {
            model = viewModel()
            Farcaster(model)
        }
    }

    override fun onStop() {
        if (::model.isInitialized) model.flushDrafts()
        super.onStop()
    }
}

internal data class ChatKey(val machine: String, val id: Long)

internal class SendingMessage(
    val sequence: Int,
    val text: String,
    val attachment: String?,
    val image: ByteArray?,
    firstNewRow: ULong?,
) {
    var firstNewRow by mutableStateOf(firstNewRow)
    var submission by mutableStateOf<String?>(null)
}

internal class Editor {
    val text = TextFieldState()
    var loaded by mutableStateOf(false)
    var attachment by mutableStateOf<String?>(null)
    var attachmentImage by mutableStateOf<ByteArray?>(null)
    val loadingAttachment = mutableStateOf(false)
    var removingAttachment by mutableStateOf(false)
    val attachmentBusy get() = loadingAttachment.value || removingAttachment
    var pending by mutableStateOf(emptyList<PendingMessage>())
    var savedVoice by mutableStateOf(false)
    val unconfirmedEchoes = mutableStateMapOf<String, ULong>()
    var savingError by mutableStateOf<String?>(null)
    var outgoing by mutableStateOf<SendingMessage?>(null)
    val queued = mutableStateListOf<SendingMessage>()
    var staging by mutableStateOf(false)
    val sending get() = outgoing != null || staging
    var nextMessage = 0
    var lastDeliveryStart: ULong? = null
    val deliveryTexts = mutableSetOf<String>()
    var receipts by mutableIntStateOf(0)
    var lastSaved: Draft? = null
    val disk = Mutex()
    val delivery = Mutex()
    var saveJob: Job? = null
}

private class ProjectDraftWriter {
    val disk = Mutex()
    var pending: Job? = null
}

private data class OutboxUpdate(val key: ChatKey, val result: SendResult?, val problem: String?)

internal object AndroidDns {
    @JvmStatic external fun initialize(application: Application): Boolean
}

private object AndroidConnection {
    val promotedChats = MutableSharedFlow<Pair<ChatKey, Chat>>()
    val outboxUpdates = MutableSharedFlow<OutboxUpdate>()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val outboxWake = Channel<Unit>(Channel.CONFLATED)
    private var connection: Pair<MobileClient, AndroidLanNetwork>? = null

    @Synchronized
    fun open(application: Application): Pair<MobileClient, AndroidLanNetwork> {
        connection?.let { return it }
        System.loadLibrary("farcaster_mobile_core")
        check(AndroidDns.initialize(application)) { "Could not initialize Android networking." }
        val client = openClient(application.filesDir.absolutePath)
        val network = AndroidLanNetwork(
            application.getSystemService(ConnectivityManager::class.java),
            client,
            scope,
            ::wakeOutbox,
        )
        return (client to network).also {
            connection = it
            scope.launch { deliverOutbox(client, network) }
        }
    }

    private suspend fun deliverOutbox(client: MobileClient, network: AndroidLanNetwork) {
        while (true) {
            var waiting = false
            handling({ android.util.Log.w("Farcaster", "Could not read the message outbox.") }) {
                network.apply()
                val messages = client.waitingMessages()
                waiting = messages.isNotEmpty()
                coroutineScope {
                    for (machineMessages in messages.groupBy { it.machine }.values) launch {
                        for (message in machineMessages) {
                            val key = ChatKey(message.machine, message.session)
                            var result: SendResult? = null
                            var problem: String? = null
                            handling({ problem = it }) {
                                network.apply()
                                result = client.resumeWaitingMessage(message)
                            }
                            val completed = result
                            if (completed == SendResult.WaitingForConnection) break
                            if (completed is SendResult.Started) promotedChats.emit(key to completed.chat)
                            outboxUpdates.emit(OutboxUpdate(key, completed, problem))
                        }
                    }
                }
            }
            if (waiting) withTimeoutOrNull(15_000) { outboxWake.receive() }
            else outboxWake.receive()
        }
    }

    fun wakeOutbox() {
        outboxWake.trySend(Unit)
    }
}

internal class ChatModel(application: Application) : AndroidViewModel(application) {
    val promotedChats get() = AndroidConnection.promotedChats
    private val connection by lazy { AndroidConnection.open(application) }
    private val editors = mutableMapOf<ChatKey, Editor>()
    private val projectDrafts = mutableMapOf<Pair<String, List<Byte>>, ProjectDraftWriter>()
    // The old Android app kept the active transcript plus four parked transcripts.
    private val transcripts = object : LruCache<ChatKey, ResidentHistory>(5) {
        override fun create(key: ChatKey) = ResidentHistory()
    }

    val catalogs = SessionCatalogs(this, viewModelScope)

    init {
        viewModelScope.launch {
            AndroidConnection.outboxUpdates.collect { (key, result, problem) ->
                val editor = editors[key] ?: return@collect
                if (result == SendResult.Submitted) editor.receipts++
                val error = problem ?: (result as? SendResult.Rejected)?.reason
                if (error != null) editor.savingError = error
                if (!editor.sending) {
                    handling({ editor.savingError = it }) {
                        editor.pending = call { pendingMessages(key.machine, key.id) }
                    }
                }
            }
        }
    }

    fun wakeOutbox() = AndroidConnection.wakeOutbox()

    suspend fun stageSavedVoice(key: ChatKey, running: Boolean) {
        val editor = editor(key)
        val waiting = call { stageVoice(key.machine, key.id) }
        editor.pending = call { pendingMessages(key.machine, key.id) }
        editor.savingError = null
        if (waiting) wakeOutbox()
        else editor.pending.firstOrNull()?.let { submit(key, running, retry = it) }
    }

    suspend fun <T> call(action: suspend MobileClient.() -> T): T = withContext(Dispatchers.IO) {
        val (client, network) = connection
        network.apply()
        client.action()
    }

    fun editor(key: ChatKey): Editor = editors.getOrPut(key) {
        Editor().also { editor ->
            viewModelScope.launch {
                snapshotFlow {
                    if (editor.loaded && !editor.sending) editor.text.toNativeDraft() else null
                }.collect { draft ->
                    if (draft != null) {
                        editor.saveJob?.cancel()
                        editor.saveJob = viewModelScope.launch {
                            delay(300)
                            save(key, editor, draft)
                        }
                    }
                }
            }
        }
    }

    fun transcript(key: ChatKey): ResidentHistory = checkNotNull(transcripts.get(key))

    fun forgetTranscripts(machine: String) {
        for (key in transcripts.snapshot().keys) {
            if (key.machine == machine) transcripts.remove(key)
        }
    }

    private suspend fun save(key: ChatKey, editor: Editor, snapshot: Draft? = null) = editor.disk.withLock {
        val draft = snapshot ?: editor.text.toNativeDraft()
        if (editor.lastSaved == draft) return@withLock true
        withContext(NonCancellable) {
            var saved = false
            handling({ editor.savingError = it }) {
                call { saveDraft(key.machine, key.id, draft) }
                editor.lastSaved = draft
                editor.savingError = null
                saved = true
            }
            saved
        }
    }

    fun flushDrafts() {
        for ((key, editor) in editors) {
            if (editor.loaded && !editor.sending) {
                editor.saveJob?.cancel()
                editor.saveJob = viewModelScope.launch { save(key, editor) }
            }
        }
    }

    private fun projectWriter(machine: String, project: ByteArray) =
        projectDrafts.getOrPut(machine to project.toList(), ::ProjectDraftWriter)

    suspend fun loadProjectDraft(machine: String, project: ByteArray): Draft {
        val writer = projectWriter(machine, project)
        writer.pending?.join()
        return writer.disk.withLock { call { projectDraft(machine, project) } }
    }

    suspend fun discardDraftTab(tab: ProjectTab) {
        val writer = projectWriter(tab.draftMachine, tab.draftBuffer)
        writer.pending?.cancelAndJoin()
        writer.disk.withLock { call { discardProjectTab(tab.id) } }
    }

    fun saveProjectDraft(
        machine: String,
        project: ByteArray,
        draft: Draft,
        immediately: Boolean = false,
        onError: (String) -> Unit,
    ) {
        val writer = projectWriter(machine, project)
        writer.pending?.cancel()
        writer.pending = viewModelScope.launch {
            if (!immediately) delay(300)
            writer.disk.withLock {
                withContext(NonCancellable) {
                    handling(onError) { call { saveProjectDraft(machine, project, draft) } }
                }
            }
        }
    }

    suspend fun startProject(
        machine: String,
        project: ByteArray,
        draftMachine: String,
        draftProject: ByteArray,
        tabId: ByteArray,
        options: LaunchOptions?,
        draft: Draft,
    ) = projectWriter(draftMachine, draftProject).let { writer ->
        writer.pending?.cancelAndJoin()
        writer.disk.withLock {
            call { startProjectChat(machine, project, draftProject, tabId, options, draft) }
        }
    }

    suspend fun updateProjectAttachment(
        machine: String,
        project: ByteArray,
        media: NativeAttachment?,
        updated: (String?, ByteArray?) -> Unit,
    ) {
        projectWriter(machine, project).disk.withLock {
            withContext(NonCancellable) {
                if (media == null) call { clearProjectAttachment(machine, project) }
                else call { setProjectAttachment(machine, project, media.name, media.data, media.image) }
                updated(call { projectAttachment(machine, project) }, loadProjectAttachmentImage(machine, project))
            }
        }
    }

    suspend fun loadProjectAttachmentImage(machine: String, project: ByteArray) = call {
        projectAttachmentImage(machine, project)
    }

    suspend fun updateAttachment(key: ChatKey, editor: Editor, media: NativeAttachment?) {
        editor.disk.withLock {
            withContext(NonCancellable) {
                if (!editor.loaded || editor.sending) return@withContext
                if (media == null) call { clearAttachment(key.machine, key.id) }
                else call { setAttachment(key.machine, key.id, media.name, media.data, media.image) }
                editor.attachment = call { attachment(key.machine, key.id) }
                editor.attachmentImage = loadAttachmentImage(key)
            }
        }
    }

    suspend fun confirmTranscript(key: ChatKey, editor: Editor, submissionIds: List<String>) {
        editor.disk.withLock {
            withContext(NonCancellable) {
                if (editor.sending) return@withContext
                val pendingIds = submissionIds.filter { id -> editor.pending.any { it.key == id } }
                if (pendingIds.isEmpty()) return@withContext
                val before = editor.text.toNativeDraft()
                val name = editor.attachment
                val attachment = editor.attachmentImage
                val receipt = call { confirmPending(key.machine, key.id, pendingIds) } ?: return@withContext
                receipt.clearedDraft?.let { delivered ->
                    if (!editor.sending && editor.text.toNativeDraft() == before && before.text == delivered &&
                        editor.attachment == name && editor.attachmentImage === attachment
                    ) acknowledge(editor)
                    else editor.lastSaved = null
                }
                if (!editor.sending) {
                    editor.pending = receipt.pending
                    editor.savingError = null
                }
            }
        }
    }

    fun sendProjectMessage(
        key: ChatKey,
        draft: Draft,
        attachment: String?,
        image: ByteArray?,
    ) {
        val editor = editor(key)
        editor.text.restore(draft)
        editor.lastSaved = draft
        editor.attachment = attachment
        editor.attachmentImage = image
        editor.loaded = true
        submit(key, running = false, retry = null, staged = true)
    }

    fun submit(
        key: ChatKey,
        running: Boolean,
        retry: PendingMessage?,
        staged: Boolean = false,
    ) {
        val editor = editor(key)
        if (editor.sending || editor.attachmentBusy) return
        if (key.id > 0 && retry == null && !staged) {
            queueMessage(key, editor, running)
            return
        }
        val input = editor.text.toNativeDraft()
        val text = retry?.text ?: input.text
        val attachment = editor.attachment
        val image = editor.attachmentImage
        val firstNewRow = if (retry == null) transcripts.get(key)?.page?.total
            else editor.unconfirmedEchoes[retry.key]
        editor.outgoing = SendingMessage(
            editor.nextMessage++, text, retry?.attachment ?: attachment.takeIf { retry == null },
            image.takeIf { retry == null || input.text == text && attachment == retry.attachment }, firstNewRow,
        ).also { it.submission = retry?.key }
        editor.savingError = null
        if (retry == null) {
            editor.text.edit { replace(0, length, "") }
            editor.attachment = null
            editor.attachmentImage = null
        }
        viewModelScope.launch {
            var delivered = false
            try {
                editor.saveJob?.cancelAndJoin()
                if (!save(key, editor, input)) return@launch
                handling({ editor.savingError = it }) {
                    when (val result = call {
                        if (retry != null) deliverMessage(key.machine, key.id, retry.key)
                        else if (staged) deliverStaged(key.machine, key.id)
                        else submit(key.machine, key.id, text, running)
                    }) {
                        SendResult.Submitted -> delivered = true
                        is SendResult.Started -> {
                            delivered = true
                            AndroidConnection.promotedChats.emit(key to result.chat)
                        }
                        is SendResult.Rejected -> editor.savingError = result.reason
                        is SendResult.Unconfirmed -> Unit
                        SendResult.WaitingForConnection -> wakeOutbox()
                    }
                }
            } finally {
                try {
                    if (delivered) {
                        if (retry == null) acknowledge(editor)
                        else handling({ editor.savingError = it }) {
                            val stored = call { draft(key.machine, key.id) }
                            editor.text.restore(stored)
                            editor.lastSaved = stored
                            editor.attachment = call { attachment(key.machine, key.id) }
                            editor.attachmentImage = loadAttachmentImage(key)
                        }
                        editor.receipts++
                    } else if (retry == null) {
                        editor.text.restore(input)
                        editor.attachment = attachment
                        editor.attachmentImage = image
                    }
                    handling({ editor.savingError = it }) {
                        editor.pending = call { pendingMessages(key.machine, key.id) }
                    }
                } finally {
                    editor.outgoing = null
                }
            }
        }
    }

    private fun queueMessage(key: ChatKey, editor: Editor, steer: Boolean) {
        val draft = editor.text.toNativeDraft()
        val prompt = SendingMessage(
            editor.nextMessage++, draft.text, editor.attachment, editor.attachmentImage,
            null,
        )
        editor.staging = true
        editor.queued.add(prompt)
        editor.savingError = null
        editor.text.edit { replace(0, length, "") }
        editor.attachment = null
        editor.attachmentImage = null
        viewModelScope.launch {
            try {
                editor.saveJob?.cancelAndJoin()
                editor.disk.withLock {
                    withContext(NonCancellable) {
                        handling({ editor.savingError = it }) {
                            prompt.submission = call { stageMessage(key.machine, key.id, draft, steer) }
                            editor.lastSaved = editor.text.toNativeDraft()
                        }
                    }
                }
            } finally {
                if (prompt.submission == null) {
                    editor.text.restore(draft)
                    editor.attachment = prompt.attachment
                    editor.attachmentImage = prompt.image
                    editor.queued.remove(prompt)
                }
                editor.staging = false
            }
            val submission = prompt.submission ?: return@launch
            editor.delivery.withLock {
                val start = transcripts.get(key)?.page?.total
                if (start != editor.lastDeliveryStart) {
                    editor.lastDeliveryStart = start
                    editor.deliveryTexts.clear()
                }
                prompt.firstNewRow = start?.takeIf { editor.deliveryTexts.add(prompt.text) }
                var delivered = false
                try {
                    handling({ editor.savingError = it }) {
                        when (val result = call { resumeWaitingMessage(WaitingMessage(key.machine, key.id, submission)) }) {
                            SendResult.Submitted, is SendResult.Started -> {
                                delivered = true
                                editor.receipts++
                                if (result is SendResult.Started) AndroidConnection.promotedChats.emit(key to result.chat)
                            }
                            is SendResult.Rejected -> editor.savingError = result.reason
                            is SendResult.Unconfirmed -> Unit
                            SendResult.WaitingForConnection -> wakeOutbox()
                            null -> Unit
                        }
                    }
                } finally {
                    if (!delivered) {
                        prompt.firstNewRow?.let { editor.unconfirmedEchoes[submission] = it }
                    }
                    editor.queued.remove(prompt)
                    if (editor.queued.isEmpty()) handling({ editor.savingError = it }) {
                        val pending = call { pendingMessages(key.machine, key.id) }
                        if (editor.queued.isEmpty() && !editor.sending) {
                            editor.pending = pending
                            editor.unconfirmedEchoes.keys.retainAll(pending.map { it.key }.toSet())
                        }
                    }
                }
            }
        }
    }

    private fun acknowledge(editor: Editor) {
        editor.text.edit { replace(0, length, "") }
        editor.attachment = null
        editor.attachmentImage = null
        editor.lastSaved = editor.text.toNativeDraft()
    }

}

internal fun TextFieldState.toNativeDraft() = Draft(text.toString(), selection.start.toUInt(), selection.end.toUInt())

internal fun TextFieldState.restore(draft: Draft) = edit {
    replace(0, length, draft.text)
    selection = TextRange(
        draft.selectionStart.toLong().coerceIn(0, length.toLong()).toInt(),
        draft.selectionEnd.toLong().coerceIn(0, length.toLong()).toInt(),
    )
}

internal suspend fun handling(onError: (String) -> Unit, work: suspend () -> Unit) {
    try {
        work()
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: MobileException.Failed) {
        onError(error.reason)
    } catch (error: MobileException.DesktopUnavailable) {
        onError("The paired desktop is unavailable.")
    } catch (error: Exception) {
        onError(error.message ?: "Farcaster could not finish that action.")
    }
}
