package io.github.behzade.farcaster.mobile

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import io.github.behzade.farcaster.mobile.core.Chat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

internal class SessionCatalogs(private val model: ChatModel, private val scope: CoroutineScope) {
    data class Results(val query: String, val chats: List<Chat>, val next: UInt?)

    class Catalog {
        var sessions by mutableStateOf<Results?>(null)
        var search by mutableStateOf<Results?>(null)
        var online by mutableStateOf<Boolean?>(null)
        var loading by mutableStateOf(false)
        var query by mutableStateOf("")
        var request: Job? = null

        fun results(query: String): Results? =
            if (query.isEmpty()) sessions else search?.takeIf { it.query == query }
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

    private fun read(machine: String, catalog: Catalog, query: String, offset: UInt) {
        catalog.request?.cancel()
        catalog.query = query
        catalog.loading = true
        val request = scope.launch(start = CoroutineStart.LAZY) {
            try {
                if (offset == 0u) delay(180)
                handling({ if (catalog.request === coroutineContext[Job]) catalog.online = false }) {
                    val page = model.call { catalog(machine, query, offset) }
                    if (catalog.request === coroutineContext[Job]) {
                        val chats = if (offset == 0u) page.chats
                            else (catalog.results(query)?.chats.orEmpty() + page.chats).distinctBy(Chat::id)
                        val results = Results(query, chats, page.nextOffset)
                        if (query.isEmpty()) catalog.sessions = results else catalog.search = results
                        catalog.online = true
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
