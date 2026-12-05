package io.github.behzade.farcaster.mobile

import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.RouteInfo
import android.os.Build
import io.github.behzade.farcaster.mobile.core.LanNetwork
import io.github.behzade.farcaster.mobile.core.LanRoute
import io.github.behzade.farcaster.mobile.core.MobileClient
import java.net.Inet4Address
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

internal class AndroidLanNetwork(
    private val manager: ConnectivityManager,
    private val client: MobileClient,
    scope: CoroutineScope,
    private val networkChanged: () -> Unit,
) : AutoCloseable {
    private var active = manager.activeNetwork
    private val snapshots = MutableStateFlow(
        LanNetwork(1uL, active?.let(manager::getLinkProperties).lanRoutes()),
    )

    @Volatile
    private var applied = 0uL
    private val applyLock = Mutex()

    private val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            available(network)
        }

        override fun onLinkPropertiesChanged(network: Network, properties: LinkProperties) {
            update(network, properties.lanRoutes())
        }

        override fun onLost(network: Network) {
            forget(network)
        }
    }

    init {
        manager.registerDefaultNetworkCallback(callback)
    }

    private val observer = scope.launch(Dispatchers.IO) {
        snapshots.collect { apply() }
    }

    suspend fun apply() {
        if (snapshots.value.generation == applied) return
        applyLock.withLock {
            val current = snapshots.value
            if (current.generation != applied) {
                client.setLanNetwork(current)
                applied = current.generation
                networkChanged()
            }
        }
    }

    @Synchronized
    private fun available(network: Network) {
        if (active != network) update(network, emptyList())
    }

    @Synchronized
    private fun update(network: Network?, routes: List<LanRoute>) {
        val current = snapshots.value
        if (active == network && current.routes == routes) return
        active = network
        snapshots.value = LanNetwork(current.generation + 1uL, routes)
    }

    @Synchronized
    private fun forget(network: Network) {
        if (network == active) update(null, emptyList())
    }

    override fun close() {
        observer.cancel()
        manager.unregisterNetworkCallback(callback)
    }
}

private fun LinkProperties?.lanRoutes(): List<LanRoute> = this?.routes.orEmpty().mapNotNull { route ->
    val destination = route.destination
    val ip = destination.address as? Inet4Address ?: return@mapNotNull null
    if (destination.prefixLength == 0) return@mapNotNull null
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && route.type != RouteInfo.RTN_UNICAST) {
        return@mapNotNull null
    }
    val address = ip.address.fold(0u) { value, byte -> (value shl 8) or (byte.toUInt() and 0xffu) }
    LanRoute(address, destination.prefixLength.toUByte())
}.distinct().sortedWith(compareBy(LanRoute::address, LanRoute::prefixLength))
