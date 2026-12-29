package io.github.behzade.farcaster.mobile

import io.github.behzade.farcaster.mobile.SessionCatalogs.Connection
import io.github.behzade.farcaster.mobile.core.MobileException
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test

class ConnectionTest {
    @Test fun onlyTypedIncompatibilitiesUseTheUpdateHandler() = runBlocking {
        val reason = "Update the desktop"
        val updates = mutableListOf<String>()
        val errors = mutableListOf<String>()
        for (error in listOf(
            MobileException.Failed(reason),
            MobileException.DesktopUnavailable(),
            MobileException.SessionMissing(),
            MobileException.UpdateRequired(reason),
        )) {
            handling({ errors.add(it) }, onUpdateRequired = { updates.add(it) }) { throw error }
        }
        assertEquals(listOf(reason), updates)
        assertEquals(3, errors.size)
        assertEquals(reason, errors.first())
        handling({ errors.add(it) }) { throw MobileException.UpdateRequired(reason) }
        assertEquals(reason, errors.last())
    }

    @Test fun updateStatusIsScopedToOnePeerAndClearsOnRecovery() {
        val home = SessionCatalogs.Catalog()
        val work = SessionCatalogs.Catalog()
        home.connection = Connection.UpdateRequired("Update home")
        work.connection = Connection.Online
        assertEquals(false, home.online)
        assertEquals("Update home", home.updateRequired)
        assertNull(work.updateRequired)
        home.connection = Connection.Online
        assertEquals(true, home.online)
        assertNull(home.updateRequired)
    }
}
