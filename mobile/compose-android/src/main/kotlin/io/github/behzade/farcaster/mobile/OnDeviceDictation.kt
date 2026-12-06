package io.github.behzade.farcaster.mobile

import android.annotation.TargetApi
import android.content.Context
import android.content.Intent
import android.media.AudioFormat
import android.os.Build
import android.os.Bundle
import android.os.ParcelFileDescriptor
import android.speech.RecognitionListener
import android.speech.RecognitionSupport
import android.speech.RecognitionSupportCallback
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import java.io.IOException
import java.util.Locale
import java.util.concurrent.atomic.AtomicBoolean

// AudioRecord keeps writing the original even if Android stops reading the pipe.
@TargetApi(33)
internal class OnDeviceDictation private constructor(
    context: Context,
    private val scope: CoroutineScope,
) : RecognitionListener {
    private val samples = Channel<ByteArray>(16)
    private val incomplete = AtomicBoolean(false)
    private val complete = CompletableDeferred<String?>()
    private val segments = mutableListOf<String>()
    private var ending = false
    private var recognizer: SpeechRecognizer? = null
    private var pipe: Array<ParcelFileDescriptor>? = null
    private var writer: Job? = null
    private val setup = scope.launch { prepare(context) }

    fun accept(buffer: ByteArray, count: Int) {
        if (!incomplete.get() && samples.trySend(buffer.copyOf(count)).isFailure) {
            abandon()
        }
    }

    private fun abandon() {
        incomplete.set(true)
        samples.cancel()
        complete.complete(null)
    }

    suspend fun finish(): String? {
        ending = true
        samples.close()
        val result = withTimeoutOrNull(1_800) { complete.await() }
        return result?.takeUnless { incomplete.get() }
    }

    fun close() {
        setup.cancel()
        samples.cancel()
        try { recognizer?.destroy() } catch (_: RuntimeException) { }
        pipe?.forEach { try { it.close() } catch (_: IOException) { } }
        writer?.cancel()
    }

    private suspend fun prepare(context: Context) {
        try {
            if (!SpeechRecognizer.isOnDeviceRecognitionAvailable(context)) {
                abandon()
                return
            }
            val service = SpeechRecognizer.createOnDeviceSpeechRecognizer(context)
            recognizer = service
            val locale = Locale.getDefault()
            val intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
                .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
                .putExtra(RecognizerIntent.EXTRA_LANGUAGE, locale.toLanguageTag())
            val supported = CompletableDeferred<List<String>>()
            service.checkRecognitionSupport(intent, context.mainExecutor, object : RecognitionSupportCallback {
                override fun onSupportResult(support: RecognitionSupport) {
                    supported.complete(support.installedOnDeviceLanguages)
                }
                override fun onError(error: Int) { supported.complete(emptyList()) }
            })
            val installed = withTimeoutOrNull(800) { supported.await() }.orEmpty()
            val language = installed.firstOrNull { it.equals(locale.toLanguageTag(), ignoreCase = true) }
                ?: installed.firstOrNull { Locale.forLanguageTag(it).language == locale.language }
            if (language == null || incomplete.get()) {
                abandon()
                return
            }
            val (readEnd, writeEnd) = ParcelFileDescriptor.createPipe().also { pipe = it }
            service.setRecognitionListener(this)
            service.startListening(intent
                .putExtra(RecognizerIntent.EXTRA_LANGUAGE, language)
                .putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE, readEnd)
                .putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_SAMPLING_RATE, 16_000)
                .putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_CHANNEL_COUNT, 1)
                .putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_ENCODING, AudioFormat.ENCODING_PCM_16BIT)
                .putExtra(RecognizerIntent.EXTRA_SEGMENTED_SESSION, RecognizerIntent.EXTRA_AUDIO_SOURCE))
            writer = scope.launch(Dispatchers.IO) {
                try {
                    ParcelFileDescriptor.AutoCloseOutputStream(writeEnd).use { output ->
                        for (bytes in samples) output.write(bytes)
                    }
                } catch (_: IOException) {
                    abandon()
                }
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: IOException) {
            abandon()
        } catch (_: RuntimeException) {
            abandon()
        }
    }

    override fun onSegmentResults(results: Bundle) {
        result(results)?.let(segments::add)
    }

    override fun onEndOfSegmentedSession() {
        complete.complete(segments.joinToString(" ").trim().takeIf { ending && it.isNotEmpty() })
    }

    override fun onResults(results: Bundle) {
        if (segments.isEmpty()) result(results)?.let(segments::add)
        onEndOfSegmentedSession()
    }

    private fun result(bundle: Bundle): String? =
        bundle.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull()?.trim()

    override fun onError(error: Int) { abandon() }
    override fun onReadyForSpeech(params: Bundle?) {}
    override fun onBeginningOfSpeech() {}
    override fun onRmsChanged(rmsdB: Float) {}
    override fun onBufferReceived(buffer: ByteArray?) {}
    override fun onEndOfSpeech() {}
    override fun onPartialResults(partialResults: Bundle?) {}
    override fun onEvent(eventType: Int, params: Bundle?) {}

    companion object {
        fun start(context: Context, scope: CoroutineScope): OnDeviceDictation? =
            if (Build.VERSION.SDK_INT >= 33) OnDeviceDictation(context, scope) else null
    }
}
