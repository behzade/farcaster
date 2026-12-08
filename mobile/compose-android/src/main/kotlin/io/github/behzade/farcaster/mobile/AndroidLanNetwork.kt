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
    private var announced = active
    private var properties = active?.let(manager::getLinkProperties).networkProperties()
    private val snapshots = MutableStateFlow(
        LanNetwork(1uL, properties.routes),
    )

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
                client.setLanNetwork(current)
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

    private fun update(network: Network?, incoming: NetworkProperties) {
        if (active == network && properties == incoming) return
        active = network
        properties = incoming
        snapshots.value = LanNetwork(snapshots.value.generation + 1uL, incoming.routes)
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
