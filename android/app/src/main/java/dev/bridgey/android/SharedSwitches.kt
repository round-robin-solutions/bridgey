package dev.bridgey.android

/**
 * The features one switch turns on and off together. Each keeps its own stored value, its own sync key and its own line in
 * features.update, so older devices see no difference. The switch shows on while any of them is on, so one that was off
 * alone stays off until the person uses the switch.
 */
internal fun featuresBehind(feature: BridgeyFeature): List<BridgeyFeature> = when (feature) {
    BridgeyFeature.FIND_DEVICE -> listOf(BridgeyFeature.FIND_DEVICE, BridgeyFeature.PING)
    else -> listOf(feature)
}
