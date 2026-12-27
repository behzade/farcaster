package io.github.behzade.farcaster.mobile

import org.junit.Assert.assertEquals
import org.junit.Test

class ComposerTest {
    @Test fun whitespaceKeepsTheMicAndOnlyAnAttachmentAddsSend() {
        assertEquals(ComposerContent.EMPTY, composerContent(" \n", false))
        assertEquals(ComposerContent.ATTACHMENT_ONLY, composerContent(" \n", true))
        assertEquals(ComposerContent.TEXT, composerContent("سلام", true))
    }
}
