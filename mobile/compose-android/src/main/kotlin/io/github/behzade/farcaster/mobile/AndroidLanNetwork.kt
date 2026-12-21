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
import java.net.InetAddress
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

internal class AndroidLanNetwork(
    private val manager: ConnectivityManager,
    private val client: MobileClient,
    scope: CoroutineScope,
    private val networkChanged: () -> Unit,
) : AutoCloseable {
    private data class Snapshot(val generation: ULong, val network: Network?, val properties: NetworkProperties)

    private var announced = manager.activeNetwork
    private val snapshots = MutableStateFlow(
        Snapshot(1uL, announced, announced?.let(manager::getLinkProperties).networkProperties()),
    )
    // A mobile data connection can reach a relay even with no local IPv4 routes.
    val onlineGeneration = snapshots.map { if (it.network != null) it.generation else null }

    @Volatile
    private var applied = 0uL
    private val applyLock = Mutex()

    private val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            available(network)
        }

        override fun onLinkPropertiesChanged(network: Network, properties: LinkProperties) {
            linksChanged(network, properties)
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
                client.setLanNetwork(LanNetwork(current.generation, current.properties.routes))
                applied = current.generation
                networkChanged()
            }
        }
    }

    @Synchronized
    private fun available(network: Network) {
        // Android follows onAvailable with the link properties for this network.
        announced = network
    }

    @Synchronized
    private fun linksChanged(network: Network, links: LinkProperties) {
        if (network == announced) update(network, links.networkProperties())
    }

    private fun update(network: Network?, properties: NetworkProperties) {
        val current = snapshots.value
        if (current.network == network && current.properties == properties) return
        snapshots.value = Snapshot(current.generation + 1uL, network, properties)
    }

    @Synchronized
    private fun forget(network: Network) {
        if (network != announced) return
        announced = null
        update(null, null.networkProperties())
    }

    override fun close() {
        observer.cancel()
        manager.unregisterNetworkCallback(callback)
    }
}

private data class NetworkProperties(
    val routes: List<LanRoute>,
    val dnsServers: List<InetAddress>,
    val dnsSearchDomains: String?,
    val privateDnsActive: Boolean,
    val privateDnsServer: String?,
)

private fun LinkProperties?.networkProperties() = NetworkProperties(
    routes = lanRoutes(),
    dnsServers = this?.dnsServers.orEmpty(),
    dnsSearchDomains = this?.domains,
    privateDnsActive = Build.VERSION.SDK_INT >= Build.VERSION_CODES.P && this?.isPrivateDnsActive == true,
    privateDnsServer = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) this?.privateDnsServerName else null,
)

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
