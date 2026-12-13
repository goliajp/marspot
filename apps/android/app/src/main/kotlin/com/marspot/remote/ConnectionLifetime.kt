package com.marspot.remote

import java.io.IOException

/** Serializes ownership changes with native calls on the old transport. */
internal class ConnectionLifetime(
    client: RemoteClient,
    private val closeTransport: () -> Unit,
    private val onEnd: () -> Unit,
) : AutoCloseable {
    private enum class State { Active, Disconnecting, Disconnected, Closed }

    private val lock = Any()
    private var client: RemoteClient? = client
    private var state = State.Active

    fun ensureActive() = synchronized(lock) { requireActive() }

    fun <T> withActive(operation: (RemoteClient) -> T): T = synchronized(lock) {
        requireActive()
        operation(checkNotNull(client))
    }

    private fun requireActive() {
        if (state != State.Active) throw IOException("The remote connection is no longer active")
    }

    fun disconnect() {
        synchronized(lock) {
            if (state != State.Active) return
            state = State.Disconnecting
        }
        var transportClosed = false
        try {
            closeTransport()
            transportClosed = true
        } finally {
            if (transportClosed) {
                synchronized(lock) {
                    if (state == State.Disconnecting) state = State.Disconnected
                }
            } else {
                close()
            }
            onEnd()
        }
    }

    fun takeForResume(): RemoteClient? = synchronized(lock) {
        if (state != State.Disconnected) return null
        state = State.Closed
        client.also { client = null }
    }

    override fun close() {
        val (owned, isActive) = synchronized(lock) {
            val wasActive = state == State.Active
            state = State.Closed
            (client to wasActive).also { client = null }
        }
        try {
            if (isActive) closeTransport()
        } finally {
            owned?.close()
            if (isActive) onEnd()
        }
    }
}
