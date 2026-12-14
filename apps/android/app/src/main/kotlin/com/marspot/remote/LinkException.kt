package com.marspot.remote

import java.io.IOException

/**
 * A relay call that failed. [status] is the native link status; [retryable]
 * says whether waiting can mend it (the studio offline, the call ended, the
 * network lost). The message is the relay's or the platform's reason.
 */
internal class LinkException(val status: Int, reason: String, val retryable: Boolean) : IOException(reason) {
    // the native layer hands the reason over as UTF-8 bytes
    constructor(status: Int, reason: ByteArray, retryable: Boolean) : this(status, reason.decodeToString(), retryable)

    companion object {
        const val OFFLINE = 20
        const val REFUSED = 21
        const val UNTRUSTED = 22
    }
}
