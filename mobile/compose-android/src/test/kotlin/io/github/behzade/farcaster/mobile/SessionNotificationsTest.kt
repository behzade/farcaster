package io.github.behzade.farcaster.mobile

import io.github.behzade.farcaster.mobile.core.AlertKind
import io.github.behzade.farcaster.mobile.core.ChatAlert
import io.github.behzade.farcaster.mobile.core.Machine
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class SessionNotificationsTest {
    private val launch = AlertTarget(ChatKey("desktop", 41), "1")
    private val pending = ChatKey("desktop", 42)

    @Test fun previewsKeepFailureAndDesktopContextAndFallBackForOlderPeers() {
        fun lines(kind: AlertKind, preview: String?) = SessionNotice(
            Machine("desktop", "Mac"), ChatAlert(1uL, 41, kind, "Build", preview),
        ).let { it.title to it.body }

        assertEquals("Build" to "Tests passed", lines(AlertKind.COMPLETED, "Tests passed"))
        assertEquals("Failed · Build" to "Disk full", lines(AlertKind.FAILED, "Disk full"))
        assertEquals("Desktop input · Build" to "Pick a model", lines(AlertKind.INPUT, "Pick a model"))
        assertEquals("Build" to "Turn completed", lines(AlertKind.COMPLETED, null))
        assertEquals("Build" to "Turn failed", lines(AlertKind.FAILED, "  "))
    }

    @Test fun recreationKeepsPendingTapsWithoutReplayingTheLaunch() {
        assertNull(restoredAlertChat(launch, launch.key, null))
        assertEquals(pending, restoredAlertChat(launch, launch.key, pending))
        assertEquals(pending, restoredAlertChat(null, null, pending))
    }

    @Test fun aNewTapOverridesSavedStateEvenWhenIdsOverlap() {
        val nextTurn = AlertTarget(launch.chat, "2")
        val otherDesktop = AlertTarget(ChatKey("other", 41), "1")
        assertEquals(launch.chat, restoredAlertChat(nextTurn, launch.key, pending))
        assertEquals(otherDesktop.chat, restoredAlertChat(otherDesktop, launch.key, pending))
    }
}
