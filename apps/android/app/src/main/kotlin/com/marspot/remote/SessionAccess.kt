package com.marspot.remote

import android.app.Activity
import java.io.IOException
import java.security.SecureRandom
import java.util.UUID

/**
 * The real calls behind the controller: Keystore keys, biometrics and the
 * authenticated session over the call [openTransport] opens.
 */
internal class SessionAccess(
    keys: Lazy<DeviceKeyStore>,
    private val activity: () -> Activity?,
    private val openTransport: suspend (StudioEndpoint) -> RemoteTransport,
) : StudioAccess<RemoteConnection> {
    private val keys by keys

    private fun signer(): BiometricSigner {
        val resumed = activity() ?: throw IOException("Open Marspot to approve with biometrics")
        return BiometricSigner(resumed, keys)
    }

    override suspend fun pair(code: String): Pair<PairedStudio, RemoteConnection> {
        val alias = "marspot-device-${UUID.randomUUID()}"
        val deviceId = ByteArray(16).also { SecureRandom().nextBytes(it) }
        keys.enroll(alias)
        try {
            val request = PairingRequest(deviceId, alias, openTransport)
            val paired = RemoteConnection.pair(code, request, keys, signer()) {}
            follow(paired.connection)
            return PairedStudio(paired.studio, deviceId, alias) to paired.connection
        } catch (error: Throwable) {
            keys.forget(alias)
            throw error
        }
    }

    override suspend fun open(studio: PairedStudio): RemoteConnection {
        val request = ConnectionRequest(
            studioIdentity = studio.endpoint.identity,
            deviceId = studio.deviceId,
            deviceKeyAlias = studio.deviceKeyAlias,
            openTransport = { openTransport(studio.endpoint) },
        )
        return RemoteConnection.open(request, keys, signer()) {}.also { follow(it) }
    }

    override suspend fun resume(
        previous: RemoteConnection,
        studio: PairedStudio,
        resumed: (RemoteConnection) -> Unit,
    ): RemoteConnection {
        val connection = previous.resume(openTransport(studio.endpoint))
        resumed(connection)
        // a link failure here leaves the connection disconnected and resumable;
        // the controller resumes or closes it
        connection.subscribe()
        return connection
    }

    override fun forget(studio: PairedStudio) = keys.forget(studio.deviceKeyAlias)

    // the pane list is what the app follows once connected
    private suspend fun follow(connection: RemoteConnection) {
        try {
            connection.subscribe()
        } catch (error: Throwable) {
            connection.close()
            throw error
        }
    }
}
