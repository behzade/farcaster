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
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.content.MediaType
import androidx.compose.foundation.content.TransferableContent
import androidx.compose.foundation.content.consume
import androidx.compose.foundation.content.contentReceiver
import androidx.compose.foundation.content.hasMediaType
import androidx.compose.foundation.layout.size
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.exifinterface.media.ExifInterface
import io.github.behzade.farcaster.mobile.core.VoicePart
import kotlinx.coroutines.*
import java.io.ByteArrayOutputStream
import java.io.FileOutputStream
import java.io.IOException
import java.util.concurrent.atomic.AtomicBoolean

internal data class NativeAttachment(val name: String, val data: ByteArray, val image: Boolean)

internal data class AttachmentInput(val pick: () -> Unit, val receiver: Modifier, val loading: State<Boolean>)

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun rememberAttachmentInput(
    enabled: () -> Boolean,
    onError: (String) -> Unit,
    loading: MutableState<Boolean> = remember { mutableStateOf(false) },
    selected: suspend (NativeAttachment) -> Unit,
): AttachmentInput {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val onPicked by rememberUpdatedState(selected)
    val report by rememberUpdatedState(onError)
    val canAccept by rememberUpdatedState(enabled)
    // The IME's read permission lives in this payload until decoding finishes.
    val clipboardPayload = remember { mutableStateOf<TransferableContent?>(null) }
    fun accept(uri: Uri, content: TransferableContent? = null): Boolean {
        if (!canAccept() || loading.value) return false
        loading.value = true
        clipboardPayload.value = content
        scope.launch {
            try {
                handling(report) {
                    val media = withContext(Dispatchers.IO) {
                        readAttachment(context.contentResolver, uri, imageOnly = content != null)
                    }
                    onPicked(media)
                }
            } finally {
                clipboardPayload.value = null
                loading.value = false
            }
        }
        return true
    }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) accept(uri)
    }
    val receiver = Modifier.contentReceiver { content ->
        if (!content.hasMediaType(MediaType.Image)) content
        else {
            val description = content.clipEntry.clipData.description
            val mixed = (0 until description.mimeTypeCount).any {
                !ClipDescription.compareMimeTypes(description.getMimeType(it), "image/*")
            }
            content.consume { item ->
                val uri = item.uri
                uri != null && uri.scheme == ContentResolver.SCHEME_CONTENT && !loading.value &&
                    (!mixed || runCatching { context.contentResolver.getType(uri)?.startsWith("image/") }.getOrNull() == true) &&
                    accept(uri, content)
            }
        }
    }
    return AttachmentInput({ if (canAccept() && !loading.value) picker.launch(arrayOf("*/*")) }, receiver, loading)
}

private fun readAttachment(resolver: ContentResolver, uri: Uri, imageOnly: Boolean): NativeAttachment {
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
                    if (bytes.size <= 768 * 1024) return NativeAttachment(name, bytes, true)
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
    return NativeAttachment(name, data, false)
}

@Composable
internal fun VoiceButton(
    model: ChatModel,
    chat: ChatKey,
    enabled: Boolean,
    running: Boolean,
    problem: (String) -> Unit,
    onBusy: (Boolean) -> Unit,
) {
    val editor = model.editor(chat)
    RecordingButton(
        key = chat,
        refreshKey = editor.pending,
        enabled = enabled && !editor.unqueuedVoice,
        problem = problem,
        start = { model.local { beginVoice(chat.machine, chat.id, running) }.path },
        uploadPart = { index -> model.call { uploadVoicePart(chat.machine, chat.id, index) } },
        load = { model.local { hasUnqueuedVoice(chat.machine, chat.id) } },
        discard = { model.local { discardVoice(chat.machine, chat.id) } },
        finishingLabel = "Send voice message",
        retryLabel = "Retry voice message",
        finish = { model.stageSavedVoice(chat) },
        reportSaved = { editor.unqueuedVoice = it },
        onBusy = onBusy,
    )
}

@Composable
internal fun RecordingButton(
    key: Any,
    refreshKey: Any? = null,
    enabled: Boolean,
    problem: (String) -> Unit,
    start: suspend () -> String,
    uploadPart: suspend (ULong) -> VoicePart,
    load: suspend () -> Boolean,
    discard: suspend () -> Unit,
    finish: suspend () -> Unit,
    finishingLabel: String,
    retryLabel: String,
    onBusy: (Boolean) -> Unit = {},
    reportSaved: ((Boolean) -> Unit)? = null,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val active = remember(key) { AtomicBoolean(false) }
    var recording by remember(key) { mutableStateOf(false) }
    var saved by remember(key) { mutableStateOf(false) }
    var working by remember(key) { mutableStateOf(false) }
    var menu by remember(key) { mutableStateOf(false) }
    val window = LocalActivity.current?.window
    if (recording) {
        DisposableEffect(window) {
            window?.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            onDispose { window?.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON) }
        }
    }

    suspend fun refresh() {
        saved = load()
        reportSaved?.invoke(saved)
    }
    fun capture() {
        if (working || recording) return
        recording = true
        onBusy(true)
        active.set(true)
        scope.launch {
            try {
                handling(problem) {
                    val path = start()
                    val bytes = coroutineScope {
                        val uploading = launch {
                            var index = 0uL
                            while (isActive) {
                                var result: VoicePart? = null
                                handling({ android.util.Log.d("Farcaster", "Voice upload paused.") }) {
                                    result = uploadPart(index)
                                }
                                when (result) {
                                    VoicePart.UPLOADED -> index++
                                    VoicePart.RECORDING -> delay(1_000)
                                    VoicePart.UNSUPPORTED -> break
                                    null -> delay(5_000)
                                }
                            }
                        }
                        try {
                            withContext(Dispatchers.IO) { recordPcm(path, active) }
                        } finally {
                            uploading.cancelAndJoin()
                        }
                    }
                    recording = false
                    working = bytes > 0
                    if (bytes > 0) {
                        finish()
                    } else {
                        discard()
                    }
                }
            } finally {
                recording = false
                working = false
                active.set(false)
                onBusy(false)
                handling(problem) { refresh() }
            }
        }
    }
    LaunchedEffect(key, refreshKey) { handling(problem) { refresh() } }
    DisposableEffect(key) { onDispose { active.set(false) } }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { allowed ->
        if (allowed) capture() else problem("Microphone permission is required to record a voice message.")
    }

    Box {
        IconButton(
            enabled = (enabled || recording) && !working,
            modifier = Modifier.size(44.dp),
            onClick = {
                when {
                    recording -> active.set(false)
                    saved && reportSaved == null -> menu = true
                    context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED -> capture()
                    else -> permission.launch(Manifest.permission.RECORD_AUDIO)
                }
            },
        ) {
            if (working) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
            else if (recording) Glyph(R.drawable.fc_stop, finishingLabel, tint = colors.accent)
            else if (saved && reportSaved == null) Glyph(R.drawable.fc_hourglass, "Saved recording")
            else Microphone("Record voice message")
        }
        DropdownMenu(expanded = menu && reportSaved == null, onDismissRequest = { menu = false }) {
            DropdownMenuItem(text = { Text(retryLabel) }, onClick = {
                menu = false
                working = true
                onBusy(true)
                scope.launch {
                    try { handling(problem) { finish() } }
                    finally { working = false; onBusy(false); handling(problem) { refresh() } }
                }
            })
            DropdownMenuItem(text = { Text("Discard recording") }, onClick = {
                menu = false
                scope.launch { handling(problem) { discard(); refresh() } }
            })
        }
    }
}

@SuppressLint("MissingPermission")
private fun recordPcm(path: String, active: AtomicBoolean): Long {
    val rate = 16_000
    val mono = AudioFormat.CHANNEL_IN_MONO
    val pcm = AudioFormat.ENCODING_PCM_16BIT
    val minimum = AudioRecord.getMinBufferSize(rate, mono, pcm)
    check(minimum > 0) { "The microphone is unavailable." }
    val recording = AudioRecord(MediaRecorder.AudioSource.VOICE_RECOGNITION, rate, mono, pcm, maxOf(minimum, 4096))
    var bytes = 0L
    try {
        check(recording.state == AudioRecord.STATE_INITIALIZED) { "The microphone is unavailable." }
        FileOutputStream(path).use { output ->
            val samples = ByteArray(4096)
            recording.startRecording()
            while (active.get()) {
                val count = recording.read(samples, 0, samples.size, AudioRecord.READ_BLOCKING)
                check(count >= 0) { "Microphone recording stopped." }
                if (count > 0) {
                    output.write(samples, 0, count)
                    bytes += count
                }
            }
            output.fd.sync()
        }
    } finally {
        if (recording.recordingState == AudioRecord.RECORDSTATE_RECORDING) recording.stop()
        recording.release()
    }
    return bytes
}

@Composable
private fun Microphone(label: String) {
    val color = colors.text
    Canvas(Modifier.size(19.dp).semantics { contentDescription = label }) {
        val u = size.width / 24f
        drawRoundRect(color, Offset(9f * u, 2f * u), Size(6f * u, 12f * u),
            CornerRadius(3f * u), style = Stroke(1.7f * u))
        drawArc(color, 0f, 180f, false, Offset(5f * u, 4f * u), Size(14f * u, 14f * u),
            style = Stroke(1.7f * u, cap = StrokeCap.Round))
        drawLine(color, Offset(12f * u, 18f * u), Offset(12f * u, 22f * u), strokeWidth = 1.7f * u, cap = StrokeCap.Round)
    }
}
