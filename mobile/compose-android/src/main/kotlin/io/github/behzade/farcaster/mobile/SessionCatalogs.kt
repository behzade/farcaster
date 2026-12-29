package io.github.behzade.farcaster.mobile

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import io.github.behzade.farcaster.mobile.core.Chat
import io.github.behzade.farcaster.mobile.core.DrawerCounts
import io.github.behzade.farcaster.mobile.core.MobileClient
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

internal fun Chat.withArchived(archived: Boolean) = copy(
    running = false, drawer = drawer.copy(archived = archived, working = null),
)

internal class SessionCatalogs(private val model: ChatModel, private val scope: CoroutineScope) {
    sealed interface Connection {
        data object Online : Connection
        data object Offline : Connection
        data class UpdateRequired(val reason: String) : Connection
    }

    class Results(
        val query: String, val chats: List<Chat>, val next: UInt?,
        val counts: DrawerCounts? = null, val lastOffset: UInt = 0u,
    )

    class Catalog {
        var sessions by mutableStateOf<Results?>(null)
        var search by mutableStateOf<Results?>(null)
        var connection by mutableStateOf<Connection?>(null)
        val online get() = connection?.let { it == Connection.Online }
        val updateRequired get() = (connection as? Connection.UpdateRequired)?.reason
        var loading by mutableStateOf(false)
        var query by mutableStateOf("")
        var request: Job? = null

        fun results(query: String): Results? =
            if (query.isEmpty()) sessions else search?.takeIf { it.query == query }

        fun find(id: Long): Chat? =
            search?.takeIf { it.query == query }?.chats?.find { it.id == id }
                ?: sessions?.chats?.find { it.id == id }
    }

    private val catalogs = mutableMapOf<String, Catalog>()

    operator fun get(machine: String): Catalog = catalogs.getOrPut(machine, ::Catalog)

    fun refresh(machine: String, query: String) {
        val catalog = this[machine]
        if (catalog.loading && catalog.query == query) return
        read(machine, catalog, query, 0u)
    }

    fun refreshCurrent(machine: String) {
        val catalog = this[machine]
        read(machine, catalog, catalog.query, 0u)
    }

    fun sidebarChanged(machine: String) {
        val catalog = this[machine]
        if (catalog.query.isEmpty()) catalog.search = null else catalog.sessions = null
        refreshCurrent(machine)
    }

    fun archiveChanged(machine: String, id: Long, archived: Boolean) {
        // Keep both views usable if the desktop goes offline after confirming.
        // The next page supplies the new totals and saved position.
        fun Results.updated(): Results {
            if (chats.none { it.id == id }) return this
            val updated = chats.map { if (it.id == id) it.withArchived(archived) else it }
            return Results(query, updated, next, lastOffset = lastOffset)
        }
        val catalog = this[machine]
        catalog.sessions = catalog.sessions?.updated()
        catalog.search = catalog.search?.updated()
        refreshCurrent(machine)
    }

    fun loadMore(machine: String, query: String) {
        val catalog = this[machine]
        val next = catalog.results(query)?.next ?: return
        if (!catalog.loading && catalog.query == query && catalog.online == true) {
            read(machine, catalog, query, next)
        }
    }

    fun removeChat(machine: String, id: Long) {
        val catalog = this[machine]
        catalog.request?.cancel()
        catalog.loading = false
        catalog.sessions = catalog.sessions?.let { Results(it.query, it.chats.filterNot { chat -> chat.id == id }, null) }
        catalog.search = catalog.search?.let { Results(it.query, it.chats.filterNot { chat -> chat.id == id }, null) }
    }

    fun forget(machine: String) {
        catalogs.remove(machine)?.request?.cancel()
    }

    // On refresh, reload through the last page already visible in the drawer.
    // On "More", keep the visible rows and read only the next page.
    private suspend fun MobileClient.loadPages(
        machine: String, query: String, offset: UInt, previous: Results?,
    ): Results {
        val pages = ArrayList<Chat>()
        if (offset > 0u) pages.addAll(previous?.chats.orEmpty())
        var cursor = offset
        while (true) {
            val page = catalog(machine, query, cursor)
            pages.addAll(page.chats)
            val next = page.nextOffset
            if (next != null && next > cursor && next <= (previous?.lastOffset ?: 0u)) {
                cursor = next
                continue
            }
            val chats = pages.distinctBy(Chat::id)
            return previous?.takeIf {
                it.lastOffset == cursor && it.next == next && it.chats == chats && it.counts == page.counts
            } ?: Results(query, chats, next, page.counts, cursor)
        }
    }

    private fun read(machine: String, catalog: Catalog, query: String, offset: UInt) {
        catalog.request?.cancel()
        catalog.query = query
        catalog.loading = true
        val request = scope.launch(start = CoroutineStart.LAZY) {
            try {
                if (query.isNotEmpty() && offset == 0u) delay(180)
                if (query.isEmpty() && catalog.sessions == null) {
                    handling({}) {
                        model.local { cachedCatalog(machine) }?.let {
                            if (catalog.request === coroutineContext[Job]) {
                                catalog.sessions = Results(query, it.chats, it.nextOffset, it.counts)
                            }
                        }
                    }
                }
                fun failed(state: Connection) {
                    if (catalog.request === coroutineContext[Job]) catalog.connection = state
                }
                handling({ failed(Connection.Offline) }, onUpdateRequired = { failed(Connection.UpdateRequired(it)) }) {
                    val previous = catalog.results(query)
                    val results = model.call { loadPages(machine, query, offset, previous) }
                    if (catalog.request === coroutineContext[Job]) {
                        if (query.isEmpty()) catalog.sessions = results else catalog.search = results
                        catalog.connection = Connection.Online
                    }
                }
            } finally {
                if (catalog.request === coroutineContext[Job]) catalog.loading = false
            }
        }
        catalog.request = request
        request.start()
    }
}
