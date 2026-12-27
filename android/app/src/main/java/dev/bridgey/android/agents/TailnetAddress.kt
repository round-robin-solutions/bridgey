package dev.bridgey.android.agents

/** What pairing over the tailnet dials: an address on the tailnet, and the name that was typed for it. */
data class TailnetAddress(val address: String, val port: Int, val name: String)

/**
 * The typed name or address on the tailnet, or null. Only tailnet addresses: a name is looked up first and dialled
 * only where it points into the tailnet. [lookup] blocks, so call this off the main thread.
 */
fun tailnetAddress(typed: String, lookup: (String) -> List<String>): TailnetAddress? {
    val (host, port) = tailnetTarget(typed)
    if (host.isBlank() || refusedTailnetLiteral(host)) return null
    val address = runCatching { lookup(host) }.getOrDefault(emptyList()).firstOrNull(::isTailnetAddress) ?: return null
    return TailnetAddress(address, port, host)
}
