package io.github.behzade.farcaster.mobile

import org.junit.Assert.*
import org.junit.Test

class RecordingMeterTest {
    @Test fun measuresSignedLittleEndianSamplesAndIgnoresStaleBufferTail() {
        val meter = RecordingMeter()
        val buffer = byteArrayOf(0, 0, 0, 32, 0, -128)
        meter.append(buffer, 2)
        assertEquals(0f, meter.levels.last(), 0f)
        meter.append(buffer, 4)
        val earlier = meter.levels
        assertEquals(0.5f, earlier.last(), 0.001f)
        meter.append(buffer, 6)
        assertEquals(1f, meter.levels.last(), 0f)
        assertEquals(0.5f, meter.levels[meter.levels.lastIndex - 1], 0.001f)
        assertEquals(0.5f, earlier.last(), 0.001f)
        assertEquals(12L, meter.bytes)
    }

    @Test fun tracksAudioDurationAcrossMinuteBoundaryWithBoundedHistory() {
        val meter = RecordingMeter()
        val size = meter.levels.size
        val samples = ByteArray(2048)
        meter.append(byteArrayOf(0, -128), 2)
        repeat(937) { meter.append(samples, samples.size) }
        assertEquals("0:59", meter.duration)
        meter.append(samples, 1022)
        assertEquals("1:00", meter.duration)
        assertEquals(size, meter.levels.size)
        assertTrue(meter.levels.all { it == 0f })
    }
}
