package io.github.behzade.farcaster.mobile

import android.Manifest
import android.annotation.SuppressLint
import android.content.ClipDescription
import android.content.ContentResolver
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.net.Uri
import android.provider.OpenableColumns
import android.view.WindowManager
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.content.MediaType
import androidx.compose.foundation.content.TransferableContent
import androidx.compose.foundation.content.consume
import androidx.compose.foundation.content.contentReceiver
import androidx.compose.foundation.content.hasMediaType
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.exifinterface.media.ExifInterface
import io.github.behzade.farcaster.mobile.core.AttachmentChange
import io.github.behzade.farcaster.mobile.core.VoicePart
import kotlinx.coroutines.*
import java.io.ByteArrayOutputStream
import java.io.FileOutputStream
import java.io.IOException
import java.util.concurrent.atomic.AtomicBoolean

internal data class AttachmentInput(
    val pick: () -> Unit,
    val receiver: Modifier,
    val loading: State<Boolean>,
    val change: (AttachmentChange) -> Unit,
)

internal fun longTextPaste(text: CharSequence?): String? {
    if (text == null || text.length <= 1000) return null
    val normalized = text.toString().replace("\r\n", "\n").replace('\r', '\n')
    return normalized.takeIf { it.codePointCount(0, it.length) > 1000 }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun rememberAttachmentInput(
    enabled: () -> Boolean,
    onError: (String) -> Unit,
    hasAttachment: () -> Boolean,
    loading: MutableState<Boolean> = remember { mutableStateOf(false) },
    update: suspend (AttachmentChange) -> Unit,
): AttachmentInput {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val onChange by rememberUpdatedState(update)
    val report by rememberUpdatedState(onError)
    val canAccept by rememberUpdatedState(enabled)
    val attached by rememberUpdatedState(hasAttachment)
    // The IME's read permission lives in this payload until decoding finishes.
    val clipboardPayload = remember { mutableStateOf<TransferableContent?>(null) }
    fun accept(content: TransferableContent? = null, load: () -> AttachmentChange): Boolean {
        if (!canAccept() || loading.value) return false
        loading.value = true
        clipboardPayload.value = content
        scope.launch {
            try {
                handling(report) {
                    onChange(withContext(Dispatchers.IO) { load() })
                }
            } finally {
                clipboardPayload.value = null
                loading.value = false
            }
        }
        return true
    }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) accept { readAttachment(context.contentResolver, uri, imageOnly = false) }
    }
    val receiver = Modifier.contentReceiver { content ->
        val clip = content.clipEntry.clipData
        if (content.hasMediaType(MediaType.Image)) {
            val description = clip.description
            val mixed = (0 until description.mimeTypeCount).any {
                !ClipDescription.compareMimeTypes(description.getMimeType(it), "image/*")
            }
            content.consume { item ->
                val uri = item.uri
                uri != null && uri.scheme == ContentResolver.SCHEME_CONTENT && !loading.value &&
                    (!mixed || runCatching { context.contentResolver.getType(uri)?.startsWith("image/") }.getOrNull() == true) &&
                    accept(content) { readAttachment(context.contentResolver, uri, imageOnly = true) }
            }
        } else if (content.source == TransferableContent.Source.Clipboard && clip.itemCount == 1 && !attached()) {
            // A paste must never replace a file already selected in this draft.
            val text = longTextPaste(clip.getItemAt(0).text)
            if (text != null && accept {
                AttachmentChange.Replace("pasted-text.txt", text.toByteArray(), image = false)
            }) null else content
        } else content
    }
    return AttachmentInput(
        pick = { if (canAccept() && !loading.value) picker.launch(arrayOf("*/*")) },
        receiver = receiver,
        loading = loading,
        change = { change -> accept { change } },
    )
}

private fun readAttachment(resolver: ContentResolver, uri: Uri, imageOnly: Boolean): AttachmentChange.Replace {
    val name = if (imageOnly) "Pasted image" else runCatching {
        resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
            if (it.moveToFirst()) it.getString(0) else null
        }
    }.getOrNull() ?: "Attachment"
    val image = imageOnly || resolver.getType(uri)?.startsWith("image/") == true
    val readError = if (imageOnly) "Could not paste this image." else "Could not read this file."
    val maximum = if (image) 16 * 1024 * 1024 else 4 * 1024 * 1024
    val data = resolver.openInputStream(uri)?.use { stream ->
        val output = ByteArrayOutputStream()
        val buffer = ByteArray(16 * 1024)
        while (true) {
            val read = stream.read(buffer)
            if (read < 0) break
            check(output.size() + read <= maximum) {
                if (image) "This image is too large to attach." else "Files must be 4 MB or smaller."
            }
            output.write(buffer, 0, read)
        }
        output.toByteArray()
    } ?: error(readError)
    if (image) {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(data, 0, data.size, bounds)
        if (bounds.outWidth > 0 && bounds.outHeight > 0) {
            var sample = 1
            while (maxOf(bounds.outWidth, bounds.outHeight) / sample > 2048) sample *= 2
            val options = BitmapFactory.Options().apply { inSampleSize = sample }
            val decoded = BitmapFactory.decodeByteArray(data, 0, data.size, options) ?: error(readError)
            var bitmap = decoded
            try {
                val exif = try {
                    ExifInterface(data.inputStream())
                } catch (_: IOException) {
                    null
                }
                if (exif != null && (exif.isFlipped || exif.rotationDegrees != 0)) {
                    val transform = Matrix().apply {
                        if (exif.isFlipped) setScale(-1f, 1f)
                        postRotate(exif.rotationDegrees.toFloat())
                    }
                    bitmap = Bitmap.createBitmap(decoded, 0, 0, decoded.width, decoded.height, transform, true)
                }
                for (quality in listOf(90, 75, 58, 42)) {
                    val bytes = ByteArrayOutputStream().use { output ->
                        check(bitmap.compress(Bitmap.CompressFormat.JPEG, quality, output)) { "Could not read the image." }
                        output.toByteArray()
                    }
                    if (bytes.size <= 768 * 1024) return AttachmentChange.Replace(name, bytes, true)
                }
                error("This image is too large to attach.")
            } finally {
                if (bitmap !== decoded) bitmap.recycle()
                decoded.recycle()
            }
        }
    }
    if (imageOnly) error(readError)
    check(data.size <= 4 * 1024 * 1024) { "Files must be 4 MB or smaller." }
    return AttachmentChange.Replace(name, data, false)
}

@Composable
internal fun rememberChatRecorder(
    model: ChatModel,
    chat: ChatKey,
    enabled: Boolean,
    running: Boolean,
    problem: (String) -> Unit,
): VoiceRecorder {
    val editor = model.editor(chat)
    return rememberVoiceRecorder(
        key = chat,
        refreshKey = editor.pending,
        enabled = enabled && !editor.unqueuedVoice,
        problem = problem,
        start = { model.local { beginVoice(chat.machine, chat.id, running) }.path },
        uploadPart = { index -> model.call { uploadVoicePart(chat.machine, chat.id, index) } },
        load = { model.local { hasUnqueuedVoice(chat.machine, chat.id) } },
        discard = { model.local { discardVoice(chat.machine, chat.id) } },
        finish = { model.stageSavedVoice(chat) },
        reportSaved = { editor.unqueuedVoice = it },
        onBusy = { editor.voiceBusy = it },
    )
}

internal class VoiceRecorder(
    val dictation: Boolean,
    val meter: RecordingMeter?,
    val working: Boolean,
    val canRecord: Boolean,
    val saved: Boolean,
    val record: () -> Unit,
    val finish: () -> Unit,
    val retry: () -> Unit,
    val discard: () -> Unit,
)

@Composable
internal fun rememberVoiceRecorder(
    key: Any,
    refreshKey: Any? = null,
    dictation: Boolean = false,
    enabled: Boolean,
    problem: (String) -> Unit,
    start: suspend () -> String,
    uploadPart: suspend (ULong) -> VoicePart,
    load: suspend () -> Boolean,
    discard: suspend () -> Unit,
    finish: suspend () -> Unit,
    onBusy: (Boolean) -> Unit,
    reportSaved: ((Boolean) -> Unit)? = null,
): VoiceRecorder {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val active = remember(key) { AtomicBoolean(false) }
    var recording by remember(key) { mutableStateOf<RecordingMeter?>(null) }
    var saved by remember(key) { mutableStateOf(false) }
    var busy by remember(key) { mutableStateOf(false) }
    val window = LocalActivity.current?.window
    if (recording != null) {
        DisposableEffect(window) {
            window?.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            onDispose { window?.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON) }
        }
    }

    suspend fun refresh() {
        saved = load()
        reportSaved?.invoke(saved)
    }

    fun stopCapture() {
        active.set(false)
        recording = null
    }

    fun perform(meter: RecordingMeter? = null, action: suspend () -> Unit) {
        if (!enabled || busy) return
        busy = true
        onBusy(true)
        recording = meter
        active.set(meter != null)
        scope.launch {
            try {
                handling(problem) { action() }
            } finally {
                stopCapture()
                try {
                    handling(problem) { refresh() }
                } finally {
                    busy = false
                    onBusy(false)
                }
            }
        }
    }

    fun capture() {
        if (dictation && saved) return
        val meter = RecordingMeter()
        perform(meter) {
            val path = start()
            coroutineScope {
                val uploading = launch { uploadVoiceParts(uploadPart) }
                try {
                    withContext(Dispatchers.IO) { recordPcm(path, active, meter) }
                } finally {
                    uploading.cancelAndJoin()
                }
            }
            if (meter.bytes > 0) finish() else discard()
        }
    }

    LaunchedEffect(key, refreshKey) { handling(problem) { refresh() } }
    DisposableEffect(key) { onDispose { active.set(false) } }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { allowed ->
        if (allowed) capture() else problem("Microphone permission is required to record a voice message.")
    }

    return VoiceRecorder(
        dictation = dictation,
        meter = recording,
        working = busy && recording == null,
        canRecord = enabled && !busy && !(dictation && saved),
        saved = saved,
        record = {
            if (context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) capture()
            else permission.launch(Manifest.permission.RECORD_AUDIO)
        },
        finish = ::stopCapture,
        retry = { perform(action = finish) },
        discard = { perform(action = discard) },
    )
}

private suspend fun uploadVoiceParts(uploadPart: suspend (ULong) -> VoicePart) {
    var index = 0uL
    while (currentCoroutineContext().isActive) {
        var result: VoicePart? = null
        handling({ android.util.Log.d("Farcaster", "Voice upload paused.") }) {
            result = uploadPart(index)
        }
        when (result) {
            VoicePart.UPLOADED -> index++
            VoicePart.RECORDING -> delay(1_000)
            VoicePart.UNSUPPORTED -> return
            null -> delay(5_000)
        }
    }
}

@SuppressLint("MissingPermission")
private fun recordPcm(path: String, active: AtomicBoolean, meter: RecordingMeter) {
    val rate = RecordingMeter.SAMPLE_RATE
    val mono = AudioFormat.CHANNEL_IN_MONO
    val pcm = AudioFormat.ENCODING_PCM_16BIT
    val minimum = AudioRecord.getMinBufferSize(rate, mono, pcm)
    check(minimum > 0) { "The microphone is unavailable." }
    val recording = AudioRecord(MediaRecorder.AudioSource.VOICE_RECOGNITION, rate, mono, pcm, maxOf(minimum, 4096))
    try {
        check(recording.state == AudioRecord.STATE_INITIALIZED) { "The microphone is unavailable." }
        FileOutputStream(path).use { output ->
            val samples = ByteArray(2048)
            recording.startRecording()
            while (active.get()) {
                val count = recording.read(samples, 0, samples.size, AudioRecord.READ_BLOCKING)
                check(count >= 0) { "Microphone recording stopped." }
                if (count > 0) {
                    output.write(samples, 0, count)
                    meter.append(samples, count)
                }
            }
            output.fd.sync()
        }
    } finally {
        if (recording.recordingState == AudioRecord.RECORDSTATE_RECORDING) recording.stop()
        recording.release()
    }
}
