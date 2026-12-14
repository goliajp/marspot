package com.marspot.remote

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * The relay call from the native core: WebTransport to the relay in the
 * pairing code, one Device call for the studio's route. The relay's
 * certificate chain is judged by [PlatformTrust].
 */
internal class RelayTransport private constructor(private val handle: Long) : RemoteTransport {
    private val lock = Any()
    private var users = 0
    private var closed = false

    override suspend fun send(message: ByteArray) = withContext(Dispatchers.IO) {
        use { LinkJni.send(it, message) }
    }

    override suspend fun receive(): ByteArray = withContext(Dispatchers.IO) {
        use { LinkJni.receive(it) }
    }

    /** Ends the call; a send or receive waiting on another thread fails. */
    override fun close() {
        synchronized(lock) {
            if (closed) return
            closed = true
            users++
        }
        try {
            LinkJni.close(handle)
        } finally {
            release()
        }
    }

    private inline fun <T> use(call: (Long) -> T): T {
        synchronized(lock) {
            if (closed) throw LinkException(CLOSED, "The relay call is closed", retryable = false)
            users++
        }
        try {
            return call(handle)
        } finally {
            release()
        }
    }

    // the native link is freed once it is closed and no call is in it
    private fun release() {
        val free = synchronized(lock) {
            users--
            closed && users == 0
        }
        if (free) LinkJni.free(handle)
    }

    companion object {
        private const val CLOSED = 24

        suspend fun open(studio: StudioEndpoint, trust: PlatformTrust): RelayTransport = withContext(Dispatchers.IO) {
            val handle = LinkJni.create(trust)
            try {
                LinkJni.connect(handle, studio.relay.encodeToByteArray(), studio.route)
            } catch (error: Throwable) {
                LinkJni.free(handle)
                throw error
            }
            RelayTransport(handle)
        }
    }
}

private object LinkJni {
    init {
        System.loadLibrary("marspot_remote_jni")
    }

    external fun create(trust: PlatformTrust): Long
    external fun free(handle: Long)
    external fun connect(handle: Long, relay: ByteArray, route: ByteArray)
    external fun send(handle: Long, message: ByteArray)
    external fun receive(handle: Long): ByteArray
    external fun close(handle: Long)
}
