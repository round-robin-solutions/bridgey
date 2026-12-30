package dev.bridgey.android.account

import dev.bridgey.android.BridgeyFeature

/** A pairing record as the list sees it. */
data class AccountRecord(
    val deviceId: String,
    val key: String,
    /** A guest keeps its own rules until its time ends. */
    val guest: Boolean = false,
    /** Marked `account`: the device is on the list. */
    val marked: Boolean = false,
    /** The list made this record; no person compared a code for it on this phone. */
    val fromList: Boolean = false,
)

/** What to change so that the pairing records match the list. Carried out in this order. */
data class TrustPlan(
    val remove: List<AccountPin>,
    val add: List<AccountMember>,
    val mark: List<String>,
    val unmark: List<String>,
    /** Listed with another key than the one a person confirmed here: that device has to pair again. */
    val clashes: List<AccountMember>,
    /** Devices to take account.* from and nothing else. */
    val pins: List<AccountWaiting>,
)

/** The kinds of device a list can hold. There is none for a server or the bridgey command. */
private val LISTED_PLATFORMS = setOf("android", "ios", "macos", "windows", "linux")

/**
 * Off for a device this phone trusts through the list, until the person turns them on here. Phone control and unattended
 * access have a grant of their own, which such a device never has.
 */
val ACCOUNT_HELD_FEATURES = listOf(BridgeyFeature.SCREEN, BridgeyFeature.SCREEN_CONTROL, BridgeyFeature.REMOTE_INPUT, BridgeyFeature.MAC_ACTIONS)

/** Section A9 of the accounts contract. A list never replaces a key a person confirmed, and never touches a guest. */
fun trustPlan(records: List<AccountRecord>, trust: AccountTrust): TrustPlan {
    val removed = trust.removed.toSet()
    val members = trust.members.filter { !it.self && it.platform in LISTED_PLATFORMS }.associateBy { it.deviceId }
    val remove = records.filter { record ->
        AccountPin(record.deviceId, record.key) in removed ||
            // Off the list without a removal (a clean list, or this phone left): what only the list trusted goes.
            record.marked && record.fromList && members[record.deviceId]?.key != record.key
    }.map { AccountPin(it.deviceId, it.key) }
    val gone = remove.mapTo(HashSet()) { it.deviceId }
    val kept = records.filterNot { it.deviceId in gone }.associateBy { it.deviceId }
    val known = members.values.filter { it.deviceId in kept }
    val (same, other) = known.partition { kept.getValue(it.deviceId).key == it.key }
    return TrustPlan(
        remove = remove,
        add = members.values.filter { it.deviceId !in kept },
        mark = same.filter { kept.getValue(it.deviceId).let { record -> !record.marked && !record.guest } }.map { it.deviceId },
        unmark = kept.values.filter { it.marked && members[it.deviceId]?.key != it.key }.map { it.deviceId },
        clashes = other,
        // Also one that is in `removed`: its pairing goes, and it may still come and hear why.
        pins = trust.waiting.filter { it.pin.deviceId !in kept && it.pin.deviceId !in members },
    )
}
