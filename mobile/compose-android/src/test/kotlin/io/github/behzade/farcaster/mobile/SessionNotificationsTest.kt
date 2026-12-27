package io.github.behzade.farcaster.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class SessionNotificationsTest {
    private val launch = AlertTarget(ChatKey("desktop", 41), "1")
    private val pending = ChatKey("desktop", 42)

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
