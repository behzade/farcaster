package io.github.behzade.farcaster.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class AttachmentInputTest {
    @Test fun onlyLongPastesBecomeAttachmentsAfterLineEndingNormalization() {
        assertNull(longTextPaste(null))
        assertNull(longTextPaste("a".repeat(1000)))
        assertNull(longTextPaste("🌻".repeat(1000)))
        assertNull(longTextPaste("a\r\n".repeat(500)))
        val paste = "🌻".repeat(1000) + "\r\n"
        assertEquals("🌻".repeat(1000) + "\n", longTextPaste(paste))
        assertEquals("سلام\n".repeat(201), longTextPaste("سلام\r".repeat(201)))
    }
}
