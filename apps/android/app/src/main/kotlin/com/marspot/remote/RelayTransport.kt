package com.marspot.remote

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.asExecutor
import kotlinx.coroutines.suspendCancellableCoroutine

/**
 * The relay call from the native core: WebTransport to the relay in the
 * pairing code, one Device call for the studio's route. The relay's
 * certificate chain is judged by [PlatformTrust].
 */
internal class RelayTransport private constructor(
    private val handle: Long,
    private val native: NativeLink,
) : RemoteTransport {
    private val lock = Any()
    private var users = 0
    private var closed = false

    override suspend fun send(message: ByteArray) = blocking { native.send(it, message) }

    override suspend fun receive(): ByteArray = blocking { native.receive(it) }

    /** Ends the call; a send or receive waiting on another thread fails. */
    override fun close() {
        synchronized(lock) {
            if (closed) return
            closed = true
            users++
        }
        try {
            native.close(handle)
        } finally {
            release()
        }
    }

    /**
     * Run a blocking native call on the IO pool. The native call cannot see
     * coroutine cancellation, so cancelling closes the link: the call
     * returns at once and the coroutine resumes with the cancellation.
     */
    private suspend fun <T> blocking(call: (Long) -> T): T = suspendCancellableCoroutine { waiting ->
        waiting.invokeOnCancellation { close() }
        Dispatchers.IO.asExecutor().execute { waiting.resumeWith(runCatching { use(call) }) }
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
        if (free) native.free(handle)
    }

    companion object {
        private const val CLOSED = 24

        suspend fun open(studio: StudioEndpoint, trust: PlatformTrust): RelayTransport =
            open(studio, LinkJni.create(trust), LinkJni)

        /** Takes over [handle]: a connect that fails or is cancelled closes and frees it. */
        internal suspend fun open(studio: StudioEndpoint, handle: Long, native: NativeLink): RelayTransport {
            val transport = RelayTransport(handle, native)
            try {
                transport.blocking { native.connect(it, studio.relay.encodeToByteArray(), studio.route) }
            } catch (error: Throwable) {
                transport.close()
                throw error
            }
            return transport
        }
    }
}

/** The native core's relay link calls, on a handle until [free]. */
internal interface NativeLink {
    fun free(handle: Long)
    fun connect(handle: Long, relay: ByteArray, route: ByteArray)
    fun send(handle: Long, message: ByteArray)
    fun receive(handle: Long): ByteArray
    fun close(handle: Long)
}

private object LinkJni : NativeLink {
    init {
        System.loadLibrary("marspot_remote_jni")
    }

    external fun create(trust: PlatformTrust): Long
    external override fun free(handle: Long)
    external override fun connect(handle: Long, relay: ByteArray, route: ByteArray)
    external override fun send(handle: Long, message: ByteArray)
    external override fun receive(handle: Long): ByteArray
    external override fun close(handle: Long)
}
