package io.github.behzade.farcaster.mobile

import android.app.Application
import android.content.Intent
import android.net.ConnectivityManager
import android.os.Bundle
import android.util.LruCache
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.contentcapture.ContentCaptureManager
import androidx.compose.ui.text.TextRange
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.behzade.farcaster.mobile.core.Chat
import io.github.behzade.farcaster.mobile.core.ConnectionRoute
import io.github.behzade.farcaster.mobile.core.Draft
import io.github.behzade.farcaster.mobile.core.LaunchOptions
import io.github.behzade.farcaster.mobile.core.MobileClient
import io.github.behzade.farcaster.mobile.core.ProjectTab
import io.github.behzade.farcaster.mobile.core.MobileException
import io.github.behzade.farcaster.mobile.core.PendingMessage
import io.github.behzade.farcaster.mobile.core.ProjectLaunchDelivery
import io.github.behzade.farcaster.mobile.core.ProjectStart
import io.github.behzade.farcaster.mobile.core.SendResult
import io.github.behzade.farcaster.mobile.core.WaitingMessage
import io.github.behzade.farcaster.mobile.core.WaitingProjectLaunch
import io.github.behzade.farcaster.mobile.core.openClient
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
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
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

private const val LAUNCH_ALERT = "launchAlert"
private const val PENDING_MACHINE = "pendingAlertMachine"
private const val PENDING_SESSION = "pendingAlertSession"

// Recreation repeats the launch intent, but a newer tap may still be waiting for its desktop.
internal fun restoredAlertChat(launch: AlertTarget?, previousLaunch: String?, pending: ChatKey?): ChatKey? =
    if (launch != null && launch.key != previousLaunch) launch.chat else pending

class FarcasterActivity : ComponentActivity() {
    private lateinit var model: ChatModel
    private val launchAlert by lazy { intent.alertTarget(this) }
    internal var alertChat by mutableStateOf<ChatKey?>(null)

    @OptIn(ExperimentalComposeUiApi::class)
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val pending = savedInstanceState?.getString(PENDING_MACHINE)?.let {
            ChatKey(it, savedInstanceState.getLong(PENDING_SESSION))
        }
        alertChat = restoredAlertChat(launchAlert, savedInstanceState?.getString(LAUNCH_ALERT), pending)
        enableEdgeToEdge()
        // Content capture checks chat text on the UI thread as the drawer moves.
        ContentCaptureManager.isEnabled = false
        setContent {
            model = viewModel()
            Farcaster(model)
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        intent.alertTarget(this)?.let { alertChat = it.chat }
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putString(LAUNCH_ALERT, launchAlert?.key)
        alertChat?.let {
            outState.putString(PENDING_MACHINE, it.machine)
            outState.putLong(PENDING_SESSION, it.id)
        }
    }

    override fun onStop() {
        if (::model.isInitialized) model.flushDrafts()
        super.onStop()
    }
}

internal data class ChatKey(val machine: String, val id: Long)

internal data class StagingMessage(val text: String, val attachment: String?, val image: ByteArray?)

internal class Editor {
    val text = TextFieldState()
    var loaded by mutableStateOf(false)
    var attachment by mutableStateOf<String?>(null)
    var attachmentImage by mutableStateOf<ByteArray?>(null)
    val loadingAttachment = mutableStateOf(false)
    var removingAttachment by mutableStateOf(false)
    val attachmentBusy get() = loadingAttachment.value || removingAttachment
    var pending by mutableStateOf(emptyList<PendingMessage>())
    val pendingImages = mutableStateMapOf<String, ByteArray>()
    var unqueuedVoice by mutableStateOf(false)
    var voiceBusy by mutableStateOf(false)
    var dismissing by mutableStateOf(false)
    var savingError by mutableStateOf<String?>(null)
    var stagingMessage by mutableStateOf<StagingMessage?>(null)
    var retrying by mutableStateOf(false)
    val staging get() = stagingMessage != null
    var receipts by mutableIntStateOf(0)
    var lastSaved: Draft? = null
    val disk = Mutex()
    var sharedSubmission = 0L
    var sharedDrafts = false
    val syncLock = Mutex()
    var conflictingDraft by mutableStateOf<io.github.behzade.farcaster.mobile.core.SharedComposerDraft?>(null)
    var saveJob: Job? = null
}

private class ProjectDraftWriter {
    val disk = Mutex()
    var pending: Job? = null
    var flush: CompletableDeferred<Unit>? = null
}

private data class OutboxUpdate(val key: ChatKey, val result: SendResult?, val problem: String?)

internal data class ProjectOutboxUpdate(
    val machine: String,
    val tabId: ByteArray,
    val start: ProjectStart? = null,
    val queuedSession: Long? = null,
)

internal object AndroidDns {
    @JvmStatic external fun initialize(application: Application): Boolean
}

private object AndroidConnection {
    val promotedChats = MutableSharedFlow<Pair<ChatKey, Chat>>()
    val outboxUpdates = MutableSharedFlow<OutboxUpdate>()
    val projectOutboxUpdates = MutableSharedFlow<ProjectOutboxUpdate>()
    private val sending = MutableStateFlow<Map<ChatKey, String>>(emptyMap())
    val activeSends = sending.asStateFlow()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val outboxWake = Channel<Unit>(Channel.CONFLATED)
    private var connection: Pair<MobileClient, AndroidLanNetwork>? = null

    @Synchronized
    fun open(application: Application): Pair<MobileClient, AndroidLanNetwork> {
        connection?.let { return it }
        System.loadLibrary("farcaster_mobile_core")
        check(AndroidDns.initialize(application)) { "Could not initialize Android networking." }
        val client = openClient(application.filesDir.absolutePath, application.cacheDir.absolutePath)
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

    private suspend fun deliverOutbox(client: MobileClient, network: AndroidLanNetwork) = coroutineScope {
        val chats = mutableMapOf<ChatKey, Job>()
        val drafts = mutableMapOf<Pair<String, List<Byte>>, Job>()
        fun <K> schedule(workers: MutableMap<K, Job>, key: K, deliver: suspend () -> Boolean) {
            if (key in workers) return
            val progressed = AtomicBoolean(false)
            workers[key] = launch { progressed.set(deliver()) }.also { job ->
                job.invokeOnCompletion { if (progressed.get()) wakeOutbox() }
            }
        }
        while (true) {
            chats.entries.removeAll { it.value.isCompleted }
            drafts.entries.removeAll { it.value.isCompleted }
            var waiting = true
            handling({ android.util.Log.w("Farcaster", "Could not read the message outbox.") }) {
                val messages = client.waitingMessages().groupBy { ChatKey(it.machine, it.session) }
                val projects = client.waitingProjectLaunches()
                waiting = messages.isNotEmpty() || projects.isNotEmpty()
                for ((chat, batch) in messages) {
                    schedule(chats, chat) { deliverChat(client, network, chat, batch) }
                }
                for (project in projects) {
                    schedule(drafts, project.machine to project.tabId.toList()) {
                        deliverProject(client, network, project)
                    }
                }
            }
            if (waiting || chats.isNotEmpty() || drafts.isNotEmpty()) withTimeoutOrNull(15_000) { outboxWake.receive() }
            else outboxWake.receive()
        }
    }

    private suspend fun deliverChat(
        client: MobileClient,
        network: AndroidLanNetwork,
        key: ChatKey,
        messages: List<WaitingMessage>,
    ): Boolean {
        for (message in messages) {
            var result: SendResult? = null
            var problem: String? = null
            sending.update { it + (key to message.key) }
            try {
                handling({ problem = it }) {
                    network.apply()
                    result = client.resumeWaitingMessage(message)
                }
                val completed = result
                if (completed == SendResult.WaitingForConnection) return false
                if (completed is SendResult.Started) promotedChats.emit(key to completed.chat)
                if (completed != null || problem != null) {
                    outboxUpdates.emit(OutboxUpdate(key, completed, problem))
                }
            } finally {
                sending.update { it - key }
            }
            if (problem != null) return false
        }
        return true
    }

    private suspend fun deliverProject(
        client: MobileClient,
        network: AndroidLanNetwork,
        project: WaitingProjectLaunch,
    ): Boolean {
        var result: ProjectLaunchDelivery? = null
        handling({ android.util.Log.w("Farcaster", "Could not read the queued project send.") }) {
            network.apply()
            result = client.resumeProjectLaunch(project)
        }
        if (result == null || result == ProjectLaunchDelivery.Waiting) return false
        projectOutboxUpdates.emit(ProjectOutboxUpdate(
            project.machine, project.tabId, (result as? ProjectLaunchDelivery.Started)?.start,
        ))
        return true
    }

    fun wakeOutbox() {
        outboxWake.trySend(Unit)
    }

    fun outboxChanged(key: ChatKey) {
        wakeOutbox()
        scope.launch { outboxUpdates.emit(OutboxUpdate(key, null, null)) }
    }

    fun projectQueued(machine: String, tabId: ByteArray, session: Long) {
        scope.launch { projectOutboxUpdates.emit(ProjectOutboxUpdate(machine, tabId, queuedSession = session)) }
    }
}

internal val Application.onlineNetworks get() = AndroidConnection.open(this).second.onlineGeneration

internal suspend fun <T> Application.callMobile(action: suspend MobileClient.() -> T): T = withContext(Dispatchers.IO) {
    val (client, network) = AndroidConnection.open(this@callMobile)
    network.apply()
    client.action()
}

internal class ChatModel(application: Application) : AndroidViewModel(application) {
    val promotedChats get() = AndroidConnection.promotedChats
    val projectOutboxUpdates get() = AndroidConnection.projectOutboxUpdates
    val activeSends get() = AndroidConnection.activeSends
    private val connection by lazy { AndroidConnection.open(application) }
    private val editors = mutableMapOf<ChatKey, Editor>()
    private val projectDrafts = mutableMapOf<Pair<String, List<Byte>>, ProjectDraftWriter>()
    // The old Android app kept the active transcript plus four parked transcripts.
    private val transcripts = object : LruCache<ChatKey, ResidentHistory>(5) {
        override fun create(key: ChatKey) = ResidentHistory()
    }

    val catalogs = SessionCatalogs(this, viewModelScope)
    var routes by mutableStateOf(emptyMap<String, ConnectionRoute>())
        private set

    init {
        viewModelScope.launch {
            handling({ android.util.Log.w("Farcaster", "Could not read device connections.") }) {
                while (true) {
                    val previous = routes
                    routes = local { connectionRoutes(previous) }
                    for ((device, route) in routes) {
                        val old = previous[device]
                        if (old == null) AlertRetries.wake(device)
                        if (route is ConnectionRoute.Direct && old is ConnectionRoute.Relay) {
                            wakeOutbox()
                            if (catalogs[device].online != true) catalogs.refreshCurrent(device)
                        }
                    }
                }
            }
        }
        viewModelScope.launch {
            AndroidConnection.outboxUpdates.collect { (key, result, problem) ->
                val editor = editors[key] ?: return@collect
                if (result is SendResult.Submitted) editor.receipts++
                editor.disk.withLock {
                    handling({ editor.savingError = it }) {
                        val cleared = (result as? SendResult.Submitted)?.clearedDraft
                        val before = editor.text.toNativeDraft()
                        if (editor.loaded && !editor.staging && cleared != null && before.text == cleared &&
                            editor.lastSaved == before && local { draft(key.machine, key.id).text.isEmpty() } &&
                            editor.text.toNativeDraft() == before
                        ) {
                            acknowledge(editor)
                        }
                        refreshPending(key, editor)
                        if (problem != null) editor.savingError = problem
                    }
                }
            }
        }
    }

    fun wakeOutbox() = AndroidConnection.wakeOutbox()

    suspend fun retryDirect(device: String) {
        var interval = 30_000L
        while (routes[device] is ConnectionRoute.Relay) {
            delay(interval)
            // A failed probe leaves the relay in use.
            handling({}) { call { preferDirect(device) } }
            interval = (interval * 2).coerceAtMost(300_000L)
        }
    }

    private suspend fun refreshPending(key: ChatKey, editor: Editor) {
        val (pending, unqueuedVoice) = local {
            pendingMessages(key.machine, key.id) to hasUnqueuedVoice(key.machine, key.id)
        }
        editor.pending = pending
        editor.unqueuedVoice = unqueuedVoice
        val keys = pending.map { it.key }.toSet()
        editor.pendingImages.keys.retainAll(keys)
    }

    suspend fun reloadPending(key: ChatKey) {
        val editor = editors[key] ?: return
        editor.disk.withLock { refreshPending(key, editor) }
    }

    suspend fun loadEditor(key: ChatKey, editor: Editor) = editor.disk.withLock {
        if (editor.loaded) return@withLock
        val draft = local { draft(key.machine, key.id) }
        refreshPending(key, editor)
        editor.attachment = local { attachment(key.machine, key.id) }
        editor.attachmentImage = loadAttachmentImage(key)
        editor.text.restore(draft)
        editor.lastSaved = draft
        editor.loaded = true
    }

    suspend fun stageSavedVoice(key: ChatKey) {
        val editor = editor(key)
        editor.disk.withLock {
            withContext(NonCancellable) {
                val staged = local { stageVoice(key.machine, key.id) }
                if (staged.movedAttachment) {
                    editor.attachmentImage?.let { editor.pendingImages[staged.key] = it }
                    editor.attachment = null
                    editor.attachmentImage = null
                }
                AndroidConnection.outboxChanged(key)
                refreshPending(key, editor)
                editor.savingError = null
            }
        }
    }

    fun dismissMessage(key: ChatKey, message: PendingMessage?) {
        val editor = editor(key)
        if (editor.dismissing) return
        editor.dismissing = true
        viewModelScope.launch {
            try {
                handling({ editor.savingError = it }) {
                    editor.disk.withLock {
                        try {
                            local {
                                if (message == null) discardVoice(key.machine, key.id)
                                else discardPending(key.machine, key.id, message.key)
                            }
                            AndroidConnection.outboxChanged(key)
                        } catch (_: MobileException.MessageSending) {
                            // The send started while the dismiss confirmation was open.
                        }
                        refreshPending(key, editor)
                        editor.savingError = null
                    }
                }
            } finally {
                editor.dismissing = false
            }
        }
    }

    suspend fun <T> local(action: suspend MobileClient.() -> T): T = withContext(Dispatchers.IO) {
        connection.first.action()
    }

    suspend fun <T> call(action: suspend MobileClient.() -> T): T = getApplication<Application>().callMobile(action)

    fun editor(key: ChatKey): Editor = editors.getOrPut(key) {
        Editor().also { editor ->
            viewModelScope.launch {
                snapshotFlow {
                    if (editor.loaded && !editor.staging) editor.text.toNativeDraft() else null
                }.collect { draft ->
                    if (draft != null) {
                        editor.saveJob?.cancel()
                        editor.saveJob = viewModelScope.launch {
                            delay(300)
                            if (save(key, editor, draft)) syncDraft(key, editor)
                        }
                    }
                }
            }
        }
    }

    fun transcript(key: ChatKey): ResidentHistory = checkNotNull(transcripts.get(key))

    fun forgetTranscript(key: ChatKey) {
        transcripts.remove(key)
    }

    fun forgetTranscripts(machine: String) {
        sharedDrafts.forget(machine)
        editors.filterKeys { it.machine == machine }.values.forEach { it.sharedDrafts = false }
        for (key in transcripts.snapshot().keys) {
            if (key.machine == machine) transcripts.remove(key)
        }
    }

    private suspend fun save(key: ChatKey, editor: Editor, snapshot: Draft? = null) = editor.disk.withLock {
        val current = editor.text.toNativeDraft()
        if (snapshot != null && snapshot != current) return@withLock false
        val draft = current
        if (editor.lastSaved == draft) return@withLock true
        withContext(NonCancellable) {
            var saved = false
            handling({ editor.savingError = it }) {
                if (editor.sharedDrafts && draft.text != editor.lastSaved?.text) sharedDrafts.markPending(key)
                local { saveDraft(key.machine, key.id, draft) }
                editor.lastSaved = draft
                editor.savingError = null
                saved = true
            }
            saved
        }
    }

    val sharedDrafts = SharedDrafts(application)

    suspend fun applySharedDraft(key: ChatKey, editor: Editor, expected: String, text: String): Boolean =
        editor.disk.withLock {
            if (editor.staging || !editor.sharedDrafts || editor.text.text.toString() != expected) return@withLock false
            val end = text.length.toUInt()
            val draft = Draft(text, end, end)
            // Persist first. A crash before recording the base will compare the saved text again.
            local { saveDraft(key.machine, key.id, draft) }
            editor.lastSaved = draft
            if (editor.staging || !editor.sharedDrafts || editor.text.text.toString() != expected) return@withLock false
            editor.text.restore(draft)
            true
        }

    fun resolveDraft(key: ChatKey, editor: Editor, desktop: io.github.behzade.farcaster.mobile.core.SharedComposerDraft, useDesktop: Boolean) {
        viewModelScope.launch {
            handling({ editor.savingError = it }) {
                sharedDrafts.resolve(key, editor, desktop, useDesktop, this@ChatModel)
            }
        }
    }

    suspend fun retryDrafts() {
        for (key in sharedDrafts.pending()) {
            val editor = editor(key)
            if (editor.conflictingDraft != null) continue
            editor.sharedDrafts = true
            handling({ editor.savingError = it }) { loadEditor(key, editor) }
            syncDraft(key, editor)
        }
    }

    fun flushEditor(key: ChatKey, editor: Editor) {
        if (!editor.loaded || editor.staging) return
        editor.saveJob?.cancel()
        editor.saveJob = viewModelScope.launch { if (save(key, editor)) syncDraft(key, editor) }
    }

    fun syncDraft(key: ChatKey, editor: Editor) {
        if (key.id <= 0 || !editor.sharedDrafts || !editor.loaded) return
        viewModelScope.launch {
            try {
                sharedDrafts.sync(key, editor, this@ChatModel)
            } catch (_: MobileException) {
                // Local drafts stay available. Retry on resume or the next refresh.
            }
        }
    }

    fun flushDrafts() {
        for (writer in projectDrafts.values) writer.flush?.complete(Unit)
        for ((key, editor) in editors) {
            flushEditor(key, editor)
        }
    }

    private fun projectWriter(machine: String, project: ByteArray) =
        projectDrafts.getOrPut(machine to project.toList(), ::ProjectDraftWriter)

    suspend fun loadProjectDraft(machine: String, project: ByteArray): Draft {
        val writer = projectWriter(machine, project)
        writer.pending?.join()
        return writer.disk.withLock { local { projectDraft(machine, project) } }
    }

    suspend fun discardDraftTab(tab: ProjectTab) {
        val writer = projectWriter(tab.draftMachine, tab.draftBuffer)
        writer.pending?.cancelAndJoin()
        writer.disk.withLock { local { discardProjectTab(tab.id) } }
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
        val flush = CompletableDeferred<Unit>()
        writer.flush = flush
        writer.pending = viewModelScope.launch {
            if (!immediately) withTimeoutOrNull(300) { flush.await() }
            writer.disk.withLock {
                withContext(NonCancellable) {
                    handling(onError) { local { saveProjectDraft(machine, project, draft) } }
                }
            }
        }
    }

    suspend fun queueProject(
        draftMachine: String,
        draftProject: ByteArray,
        tabId: ByteArray,
        options: LaunchOptions?,
        draft: Draft,
    ) = projectWriter(draftMachine, draftProject).let { writer ->
        writer.pending?.cancelAndJoin()
        writer.disk.withLock {
            withContext(NonCancellable) {
                local { queueProjectChat(tabId, options, draft) }
            }
        }
    }

    fun projectQueued(machine: String, tabId: ByteArray, session: Long) =
        AndroidConnection.projectQueued(machine, tabId, session)

    suspend fun carryEditor(previous: ChatKey, next: ChatKey) {
        if (previous == next) return
        val source = editors[previous] ?: return
        source.saveJob?.cancelAndJoin()
        if (source.loaded && !source.staging) save(previous, source)
        val target = editor(next)
        target.pendingImages.putAll(source.pendingImages)
    }

    suspend fun transcribeProjectRecording(
        machine: String,
        draftMachine: String,
        project: ByteArray,
        draft: Draft,
    ): Draft? {
        val writer = projectWriter(draftMachine, project)
        writer.pending?.cancelAndJoin()
        return writer.disk.withLock {
            call {
                saveProjectDraft(draftMachine, project, draft)
                dictateProject(machine, draftMachine, project, draft)
            }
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
                if (media == null) local { clearProjectAttachment(machine, project) }
                else local { setProjectAttachment(machine, project, media.name, media.data, media.image) }
                updated(local { projectAttachment(machine, project) }, loadProjectAttachmentImage(machine, project))
            }
        }
    }

    suspend fun loadProjectAttachmentImage(machine: String, project: ByteArray) = local {
        projectAttachmentImage(machine, project)
    }

    suspend fun updateAttachment(key: ChatKey, editor: Editor, media: NativeAttachment?) {
        editor.disk.withLock {
            withContext(NonCancellable) {
                if (!editor.loaded || editor.staging) return@withContext
                if (media == null) local { clearAttachment(key.machine, key.id) }
                else local { setAttachment(key.machine, key.id, media.name, media.data, media.image) }
                editor.attachment = local { attachment(key.machine, key.id) }
                editor.attachmentImage = loadAttachmentImage(key)
            }
        }
    }

    suspend fun confirmTranscript(key: ChatKey, editor: Editor, submissionIds: List<String>) {
        editor.disk.withLock {
            withContext(NonCancellable) {
                if (editor.staging) return@withContext
                val pendingIds = submissionIds.filter { id -> editor.pending.any { it.key == id } }
                if (pendingIds.isEmpty()) return@withContext
                val before = editor.text.toNativeDraft()
                val name = editor.attachment
                val attachment = editor.attachmentImage
                val receipt = local { confirmPending(key.machine, key.id, pendingIds) } ?: return@withContext
                receipt.clearedDraft?.let { delivered ->
                    if (!editor.staging && editor.text.toNativeDraft() == before && before.text == delivered &&
                        editor.attachment == name && editor.attachmentImage === attachment
                    ) acknowledge(editor)
                    else editor.lastSaved = null
                }
                if (!editor.staging) {
                    editor.pending = receipt.pending
                    editor.savingError = null
                }
            }
        }
    }

    fun submit(key: ChatKey, steer: Boolean) {
        val editor = editor(key)
        if (editor.staging || editor.dismissing || editor.attachmentBusy || editor.voiceBusy) return
        val draft = editor.text.toNativeDraft()
        val staging = StagingMessage(draft.text, editor.attachment, editor.attachmentImage)
        editor.sharedSubmission++
        editor.stagingMessage = staging
        editor.savingError = null
        viewModelScope.launch {
            try {
                editor.saveJob?.cancelAndJoin()
                editor.disk.withLock {
                    withContext(NonCancellable) {
                        handling({ editor.savingError = it }) {
                            val submission = local { stageMessage(key.machine, key.id, draft, steer) }
                            staging.image?.let { editor.pendingImages[submission] = it }
                            if (editor.sharedDrafts) sharedDrafts.staged(key, draft.text)
                            acknowledge(editor)
                            AndroidConnection.outboxChanged(key)
                            refreshPending(key, editor)
                        }
                    }
                }
            } finally {
                editor.stagingMessage = null
            }
        }
    }

    fun retryMessage(key: ChatKey, message: PendingMessage) {
        val editor = editor(key)
        if (editor.retrying || editor.dismissing) return
        editor.retrying = true
        viewModelScope.launch {
            try {
                handling({ editor.savingError = it }) {
                    editor.disk.withLock {
                        local {
                            requestRetry(key.machine, key.id, message.key)
                        }
                        AndroidConnection.outboxChanged(key)
                        refreshPending(key, editor)
                        editor.savingError = null
                    }
                }
            } finally {
                editor.retrying = false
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
