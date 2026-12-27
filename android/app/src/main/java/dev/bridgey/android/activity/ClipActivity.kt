package dev.bridgey.android.activity

/** "A", "A and B", "A, B and C". */
fun joinDeviceNames(names: List<String>, and: String = " and "): String = when (names.size) {
    0 -> ""
    1 -> names[0]
    else -> names.dropLast(1).joinToString(", ") + and + names.last()
}
