package com.marspot.remote

/**
 * The studio this device paired with and the device's own key: what a cold
 * start needs to reach it again. None of it is secret; the pairing key is
 * never kept.
 */
internal class PairedStudio(
    val endpoint: StudioEndpoint,
    val deviceId: ByteArray,
    val deviceKeyAlias: String,
) {
    fun fields(): Map<String, String> = mapOf(
        RELAY to endpoint.relay,
        ROUTE to hex(endpoint.route),
        IDENTITY to hex(endpoint.identity),
        DEVICE_ID to hex(deviceId),
        KEY_ALIAS to deviceKeyAlias,
    )

    companion object {
        const val RELAY = "relay"
        const val ROUTE = "route"
        const val IDENTITY = "identity"
        const val DEVICE_ID = "device_id"
        const val KEY_ALIAS = "key_alias"
        private const val HEX = "0123456789abcdef"

        /** Null unless every field is there and well formed. */
        fun from(field: (String) -> String?): PairedStudio? {
            val relay = field(RELAY)?.takeIf { it.isNotEmpty() } ?: return null
            val route = bytes(field(ROUTE), 16) ?: return null
            val identity = bytes(field(IDENTITY), 32) ?: return null
            val deviceId = field(DEVICE_ID)?.let { bytes(it, it.length / 2) }?.takeIf { it.size in 1..64 } ?: return null
            val alias = field(KEY_ALIAS)?.takeIf { it.isNotEmpty() } ?: return null
            return PairedStudio(StudioEndpoint(relay, route, identity), deviceId, alias)
        }

        private fun bytes(text: String?, size: Int): ByteArray? {
            if (text == null || text.length != size * 2) return null
            val digits = text.map { HEX.indexOf(it) }
            if (digits.any { it < 0 }) return null
            return ByteArray(size) { (digits[2 * it] * 16 + digits[2 * it + 1]).toByte() }
        }

        // java.util.HexFormat needs API 34
        private fun hex(bytes: ByteArray): String = bytes.joinToString("") { b -> HEX[(b.toInt() shr 4) and 15].toString() + HEX[b.toInt() and 15] }
    }
}

/** Where the paired studio is kept across launches. */
internal interface StudioStore {
    fun load(): PairedStudio?
    fun save(studio: PairedStudio)
    fun clear()
}
