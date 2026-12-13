package com.marspot.remote

import java.io.IOException
import java.security.SecureRandom
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.json.JSONObject

/** The relay adapter supplies whole binary messages and reports call failure as IOException. */
internal interface RemoteTransport : AutoCloseable {
    suspend fun send(message: ByteArray)
    suspend fun receive(): ByteArray
}

internal data class ConnectionRequest(
    val studioIdentity: ByteArray,
    val deviceId: ByteArray,
    val deviceKeyAlias: String,
    val pairingKey: ByteArray? = null,
    val openTransport: suspend () -> RemoteTransport,
)

internal class RemoteConnection private constructor(
    private val client: RemoteClient,
    private val transport: RemoteTransport,
    val firstMessage: String,
    private val onClose: (RemoteConnection) -> Unit,
) : AutoCloseable {
    private val writes = Mutex()
    private val closed = AtomicBoolean()

    suspend fun subscribe(session: String = "", cursor: CollectionCursor? = null) = writes.withLock {
        send(client.subscribe(session, cursor))
    }

    suspend fun unsubscribe(session: String) = writes.withLock {
        send(client.unsubscribe(session))
    }

    /** Call from the connection's single receive loop. */
    suspend fun receive(): String = try {
        receiveMessage(client, transport)
    } catch (error: IOException) {
        endWith(error)
    } catch (error: RemoteClientException) {
        endWith(error)
    }

    private suspend fun send(frames: List<ByteArray>) {
        try {
            for (frame in frames) transport.send(frame)
        } catch (error: IOException) {
            endWith(error)
        } catch (error: CancellationException) {
            endWith(error)
        }
    }

    private fun endWith(error: Exception): Nothing {
        try {
            close()
        } finally {
            throw error
        }
    }

    override fun close() {
        if (!closed.compareAndSet(false, true)) return
        try {
            transport.close()
        } finally {
            client.close()
            onClose(this)
        }
    }

    companion object {
        /** Returns a connection once Studio acknowledges the negotiated protocol. */
        suspend fun open(
            request: ConnectionRequest,
            keys: DeviceKeyStore,
            signer: BiometricSigner,
            onClose: (RemoteConnection) -> Unit,
        ): RemoteConnection {
            val client = RemoteClient()
            val transport = try {
                request.openTransport()
            } catch (error: Exception) {
                client.close()
                throw error
            }
            var isOpen = false
            try {
                val challenge = startHandshake(client, transport, request, keys)
                val signature = signer.sign(request.deviceKeyAlias, challenge)
                transport.send(client.finish(signature))
                for (frame in client.sayHello()) transport.send(frame)
                val hello = receiveMessage(client, transport)
                if (JSONObject(hello).optString("t") != "hello") throw IOException("Studio refused the protocol hello")
                currentCoroutineContext().ensureActive()
                val connection = RemoteConnection(client, transport, hello, onClose)
                isOpen = true
                return connection
            } finally {
                if (!isOpen) {
                    try {
                        transport.close()
                    } finally {
                        client.close()
                    }
                }
            }
        }

        private suspend fun receiveMessage(client: RemoteClient, transport: RemoteTransport): String {
            while (true) {
                client.receive(transport.receive())?.let { return it }
            }
        }

        private suspend fun startHandshake(
            client: RemoteClient,
            transport: RemoteTransport,
            request: ConnectionRequest,
            keys: DeviceKeyStore,
        ): ByteArray {
            val ephemeral = X25519()
            val nonce = ByteArray(32).also { SecureRandom().nextBytes(it) }
            val start = handshakeInput(request, keys, ephemeral.publicKey, nonce)
            val message1 = try {
                client.start(start)
            } finally {
                start.fill(0)
            }
            transport.send(message1)

            val message2 = transport.receive()
            // keep the responder ephemeral offset in sync with the wire handshake header
            if (message2.size < 39) throw IOException("Truncated Studio handshake")
            val sharedSecret = ephemeral.agree(message2.copyOfRange(7, 39))
            val input = ByteArray(sharedSecret.size + message2.size)
            sharedSecret.copyInto(input)
            sharedSecret.fill(0)
            message2.copyInto(input, destinationOffset = 32)
            return try {
                client.verifyStudio(input)
            } finally {
                input.fill(0)
            }
        }

        private fun handshakeInput(
            request: ConnectionRequest,
            keys: DeviceKeyStore,
            ephemeral: ByteArray,
            nonce: ByteArray,
        ): ByteArray {
            require(request.studioIdentity.size == 32)
            require(request.deviceId.size in 1..64)
            val pairingKey = request.pairingKey ?: return request.studioIdentity + ephemeral +
                nonce + byteArrayOf(0) + request.deviceId
            require(pairingKey.size == 32)
            val devicePublic = keys.publicKey(request.deviceKeyAlias)
            return ByteArray(97 + pairingKey.size + devicePublic.size + request.deviceId.size).also {
                request.studioIdentity.copyInto(it)
                ephemeral.copyInto(it, 32)
                nonce.copyInto(it, 64)
                it[96] = 1
                pairingKey.copyInto(it, 97)
                devicePublic.copyInto(it, 129)
                request.deviceId.copyInto(it, 194)
            }
        }
    }
}
