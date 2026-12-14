package com.marspot.remote

import android.os.SystemClock
import java.nio.ByteBuffer

internal class RemoteClientException(val status: Int) : Exception("Remote client error $status")

internal class StudioEndpoint(val relay: String, val route: ByteArray, val identity: ByteArray)

internal data class CollectionCursor(val epoch: ULong, val revision: ULong)

/** Owns a native connection and its in-process resume ticket. */
internal class RemoteClient(
    private val native: NativeClient = RemoteJni,
    private val nowMs: () -> Double = { SystemClock.elapsedRealtime().toDouble() },
) : AutoCloseable {
    private var handle = native.create()

    @Synchronized
    fun start(input: ByteArray): ByteArray = native.handshake(openHandle(), 1, input)

    @Synchronized
    fun pairingOffer(code: String): StudioEndpoint {
        val bytes = code.encodeToByteArray()
        val endpoint = try {
            native.pairingOffer(openHandle(), System.currentTimeMillis().toDouble(), bytes)
        } finally {
            bytes.fill(0)
        }
        return StudioEndpoint(
            relay = endpoint.decodeToString(startIndex = 48),
            route = endpoint.copyOfRange(0, 16),
            identity = endpoint.copyOfRange(16, 48),
        )
    }

    @Synchronized
    fun startPairing(input: ByteArray): ByteArray = native.handshake(openHandle(), 6, input)

    @Synchronized
    fun verifyStudio(input: ByteArray): ByteArray = native.handshake(openHandle(), 2, input)

    @Synchronized
    fun finish(signature: ByteArray): ByteArray = native.handshake(openHandle(), 3, signature)

    @Synchronized
    fun startResume(input: ByteArray): ByteArray = native.handshake(openHandle(), 4, input)

    @Synchronized
    fun finishResume(input: ByteArray): ByteArray = native.handshake(openHandle(), 5, input)

    @Synchronized
    fun sayHello(): List<ByteArray> = frames(native.sayHello(openHandle(), nowMs()))

    @Synchronized
    fun subscribe(session: String, cursor: CollectionCursor? = null): List<ByteArray> =
        follow(session, true, cursor)

    @Synchronized
    fun unsubscribe(session: String): List<ByteArray> = follow(session, false, null)

    @Synchronized
    fun receive(frame: ByteArray): String? =
        native.receive(openHandle(), nowMs(), frame).takeIf { it.isNotEmpty() }?.decodeToString()

    @Synchronized
    override fun close() {
        if (handle != 0L) {
            native.destroy(handle)
            handle = 0
        }
    }

    private fun follow(session: String, subscribe: Boolean, cursor: CollectionCursor?): List<ByteArray> =
        frames(
            native.follow(
                openHandle(), nowMs(), session.encodeToByteArray(), subscribe, cursor != null,
                cursor?.epoch?.toLong() ?: 0, cursor?.revision?.toLong() ?: 0,
            ),
        )

    private fun openHandle(): Long {
        check(handle != 0L) { "The native remote client is closed" }
        return handle
    }

    private fun frames(bytes: ByteArray): List<ByteArray> {
        val output = ByteBuffer.wrap(bytes)
        return buildList {
            while (output.hasRemaining()) {
                val frame = ByteArray(output.int)
                output.get(frame)
                add(frame)
            }
        }
    }
}

/** The core's bounded reconnect backoff; negative once the attempts are used up. */
internal fun reconnectDelayMs(attempt: Int, spread: Double): Long = RemoteJni.reconnectDelayMs(attempt, spread)

/** The native core's client calls, on a handle from [create] until [destroy]. */
internal interface NativeClient {
    fun create(): Long
    fun destroy(handle: Long)
    fun pairingOffer(handle: Long, unixMs: Double, code: ByteArray): ByteArray
    fun handshake(handle: Long, step: Int, input: ByteArray): ByteArray
    fun sayHello(handle: Long, nowMs: Double): ByteArray
    fun follow(
        handle: Long,
        nowMs: Double,
        session: ByteArray,
        subscribe: Boolean,
        hasCursor: Boolean,
        epoch: Long,
        revision: Long,
    ): ByteArray
    fun receive(handle: Long, nowMs: Double, frame: ByteArray): ByteArray
}

private object RemoteJni : NativeClient {
    init {
        System.loadLibrary("marspot_remote_jni")
    }

    external override fun create(): Long
    external override fun destroy(handle: Long)
    external override fun pairingOffer(handle: Long, unixMs: Double, code: ByteArray): ByteArray
    external override fun handshake(handle: Long, step: Int, input: ByteArray): ByteArray
    external override fun sayHello(handle: Long, nowMs: Double): ByteArray
    external override fun follow(
        handle: Long,
        nowMs: Double,
        session: ByteArray,
        subscribe: Boolean,
        hasCursor: Boolean,
        epoch: Long,
        revision: Long,
    ): ByteArray
    external override fun receive(handle: Long, nowMs: Double, frame: ByteArray): ByteArray
    external fun reconnectDelayMs(attempt: Int, spread: Double): Long
}
