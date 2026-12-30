package dev.bridgey.android.tailscale

import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import dev.bridgey.android.account.TailscaleReach
import dev.bridgey.android.agents.isTailnetAddress

/**
 * What Android can tell about Tailscale: whether its app is here, and whether a VPN with one of its addresses is up. Never
 * who is signed in, and never proof of anything: only a computer's own Tailscale can say who a device belongs to.
 */
object TailscaleNetwork {
    fun reach(context: Context): TailscaleReach = when {
        runCatching { AndroidTailscaleAppAccess(context).installed() }.getOrDefault(false).not() -> TailscaleReach.MISSING
        connected(context) -> TailscaleReach.ON
        else -> TailscaleReach.OFF
    }

    private fun connected(context: Context): Boolean = runCatching {
        val connectivity = context.getSystemService(ConnectivityManager::class.java)
        @Suppress("DEPRECATION")
        connectivity.allNetworks.any { network ->
            connectivity.getNetworkCapabilities(network)?.hasTransport(NetworkCapabilities.TRANSPORT_VPN) == true &&
                connectivity.getLinkProperties(network)?.linkAddresses.orEmpty().any { isTailnetAddress(it.address.hostAddress.orEmpty()) }
        }
    }.getOrDefault(false)
}
