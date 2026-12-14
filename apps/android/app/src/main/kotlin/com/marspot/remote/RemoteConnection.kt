package com.marspot.remote

import java.io.IOException
import java.security.SecureRandom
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

internal class PairingRequest(
    val deviceId: ByteArray,
    val deviceKeyAlias: String,
    val openTransport: suspend (StudioEndpoint) -> RemoteTransport,
)

internal class PairedConnection(val studio: StudioEndpoint, val connection: RemoteConnection)

/**
 * An authenticated connection. After a transport failure, the owner can
 * resume the disconnected connection or close it to release the ticket.
 */
internal class RemoteConnection private constructor(
    client: RemoteClient,
    private val transport: RemoteTransport,
    val firstMessage: String,
    private val onClose: (RemoteConnection) -> Unit,
) : LiveConnection {
    private val writes = Mutex()
    private val lifetime = ConnectionLifetime(client, transport::close) { onClose(this) }

    suspend fun subscribe(session: String = "", cursor: CollectionCursor? = null) = writes.withLock {
        send(lifetime.withActive { it.subscribe(session, cursor) })
    }

    suspend fun unsubscribe(session: String) = writes.withLock {
        send(lifetime.withActive { it.unsubscribe(session) })
    }

    /** Call from the connection's single receive loop. */
    override suspend fun receive(): String = try {
        lifetime.ensureActive()
        receiveMessage(transport) { frame -> lifetime.withActive { it.receive(frame) } }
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
            try {
                close()
            } finally {
                throw error
            }
        }
    }

    private fun endWith(error: Exception): Nothing {
        try {
            disconnect()
        } finally {
            throw error
        }
    }

    /** End the old transport, keeping its authenticated launch for resume or close. */
    fun disconnect() = lifetime.disconnect()

    override fun close() = lifetime.close()

    /**
     * Transfer a disconnected connection's native state onto a fresh transport.
     * This takes ownership of the fresh transport. When the relay call fails in
     * a way waiting can mend, this connection stays disconnected and can resume
     * again; any other failure releases the state, and only a new authenticated
     * open reaches the studio after it.
     */
    suspend fun resume(over: RemoteTransport): RemoteConnection {
        require(over !== transport) { "Resume requires a fresh transport" }
        val client = lifetime.takeForResume()
        if (client == null) {
            over.close()
            throw IllegalStateException("The connection must be disconnected before resuming")
        }

        val resumed = try {
            establish(client, over, onClose, ownsClient = false) {
                val proof = handshake(
                    client, over,
                    { core, ephemeral, nonce -> core.startResume(ephemeral + nonce) },
                    RemoteClient::finishResume,
                )
                over.send(proof)
            }
        } catch (error: Throwable) {
            if (!(error is LinkException && error.retryable && lifetime.returnFromResume(client))) {
                lifetime.close()
                client.close()
            }
            throw error
        }
        lifetime.resumed()
        return resumed
    }

    companion object {
        /** Returns a connection once Studio acknowledges the negotiated protocol. */
        suspend fun open(
            request: ConnectionRequest,
            keys: DeviceKeyStore,
            signer: BiometricSigner,
            onClose: (RemoteConnection) -> Unit,
        ): RemoteConnection = authenticate(
            RemoteClient(),
            request.openTransport,
            { challenge -> signer.sign(request.deviceKeyAlias, challenge) },
            onClose,
        ) { client, ephemeral, nonce ->
            val input = handshakeInput(request, keys, ephemeral, nonce)
            try {
                client.start(input)
            } finally {
                input.fill(0)
            }
        }

        /** Pair using a Studio code and an Android Keystore key created for enrollment. */
        suspend fun pair(
            code: String,
            request: PairingRequest,
            keys: DeviceKeyStore,
            signer: BiometricSigner,
            onClose: (RemoteConnection) -> Unit,
        ): PairedConnection {
            val client = RemoteClient()
            val studio = try {
                client.pairingOffer(code)
            } catch (error: Exception) {
                client.close()
                throw error
            }
            val connection = authenticate(
                client,
                { request.openTransport(studio) },
                { challenge -> signer.sign(request.deviceKeyAlias, challenge) },
                onClose,
            ) { core, ephemeral, nonce ->
                core.startPairing(ephemeral + nonce + keys.publicKey(request.deviceKeyAlias) + request.deviceId)
            }
            return PairedConnection(studio, connection)
        }

        /** Takes over [client]: it is closed unless a connection is returned. */
        internal suspend fun authenticate(
            client: RemoteClient,
            openTransport: suspend () -> RemoteTransport,
            sign: suspend (ByteArray) -> ByteArray,
            onClose: (RemoteConnection) -> Unit,
            begin: (RemoteClient, ByteArray, ByteArray) -> ByteArray,
        ): RemoteConnection {
            val transport = try {
                openTransport()
            } catch (error: Exception) {
                client.close()
                throw error
            }
            return establish(client, transport, onClose) {
                val challenge = handshake(client, transport, begin, RemoteClient::verifyStudio)
                transport.send(client.finish(sign(challenge)))
            }
        }

        private suspend fun establish(
            client: RemoteClient,
            transport: RemoteTransport,
            onClose: (RemoteConnection) -> Unit,
            ownsClient: Boolean = true,
            authenticate: suspend () -> Unit,
        ): RemoteConnection {
            var isOpen = false
            try {
                authenticate()
                for (frame in client.sayHello()) transport.send(frame)
                val hello = receiveMessage(transport, client::receive)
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
                        if (ownsClient) client.close()
                    }
                }
            }
        }

        private suspend fun receiveMessage(
            transport: RemoteTransport,
            decode: (ByteArray) -> String?,
        ): String {
            while (true) {
                decode(transport.receive())?.let { return it }
            }
        }

        private suspend fun handshake(
            client: RemoteClient,
            transport: RemoteTransport,
            begin: (RemoteClient, ByteArray, ByteArray) -> ByteArray,
            verify: (RemoteClient, ByteArray) -> ByteArray,
        ): ByteArray {
            val ephemeral = X25519()
            val nonce = ByteArray(32).also { SecureRandom().nextBytes(it) }
            transport.send(begin(client, ephemeral.publicKey, nonce))

            val message2 = transport.receive()
            // keep the responder ephemeral offset in sync with the wire handshake header
            if (message2.size < 39) throw IOException("Truncated Studio handshake")
            val sharedSecret = ephemeral.agree(message2.copyOfRange(7, 39))
            val input = ByteArray(sharedSecret.size + message2.size)
            sharedSecret.copyInto(input)
            sharedSecret.fill(0)
            message2.copyInto(input, destinationOffset = 32)
            return try {
                verify(client, input)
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
