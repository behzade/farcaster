package io.github.behzade.farcaster.mobile

import androidx.compose.runtime.*
import kotlin.math.abs
import kotlin.math.sqrt

internal class RecordingMeter {
    companion object {
        const val SAMPLE_RATE = 16_000
    }

    var bytes = 0L
        private set
    var seconds by mutableLongStateOf(0L)
        private set
    var levels by mutableStateOf(FloatArray(160))
        private set

    // Each read contains up to 64 ms of mono PCM16. Publish a new, bounded
    // snapshot so drawing never reads the audio thread's reusable buffer.
    fun append(pcm: ByteArray, count: Int) {
        var peak = 0
        for (i in 0 until count - 1 step 2) {
            val sample = (pcm[i].toInt() and 0xff) or (pcm[i + 1].toInt() shl 8)
            peak = maxOf(peak, abs(sample))
        }
        bytes += count
        seconds = bytes / (2 * SAMPLE_RATE)
        val previous = levels
        levels = FloatArray(previous.size).also {
            previous.copyInto(it, startIndex = 1)
            // Compress the range to keep quieter speech visible.
            it[it.lastIndex] = sqrt(peak / 32768f)
        }
    }

    val duration get() = "${seconds / 60}:${(seconds % 60).toString().padStart(2, '0')}"
}
