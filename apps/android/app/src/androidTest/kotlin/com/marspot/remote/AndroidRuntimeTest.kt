package com.marspot.remote

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.net.http.X509TrustManagerExtensions
import android.util.Base64
import android.view.WindowManager
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.io.IOException
import java.net.DatagramSocket
import java.net.InetAddress
import java.nio.ByteBuffer
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.cert.X509Certificate
import javax.net.ssl.X509TrustManager
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith

// a P-256 leaf for relay.marspot.test, issued by a test root (DER, base64)
private const val TEST_LEAF =
    "MIIBkDCCATWgAwIBAgIUa9ge2jFRaoL0BT8J+WAJhm1ehMcwCgYIKoZIzj0EAwIwHDEaMBgGA1UEAwwRTWFyc3BvdCBUZXN0" +
    "IFJvb3QwHhcNMjYxMjEzMjM1MDA2WhcNMjcxMjEzMjM1MDA2WjAdMRswGQYDVQQDDBJyZWxheS5tYXJzcG90LnRlc3QwWTAT" +
    "BgcqhkjOPQIBBggqhkjOPQMBBwNCAARSoZ9doO0WsOgP1af6tll0+ncZHDxvhwsjBQemQwI8nRhOrkEjt7zR6/8btzRXVKO+" +
    "UBYhEqQes+3iiXy55Px8o1QwUjAdBgNVHREEFjAUghJyZWxheS5tYXJzcG90LnRlc3QwEwYDVR0lBAwwCgYIKwYBBQUHAwEw" +
    "DgYDVR0PAQH/BAQDAgeAMAwGA1UdEwEB/wQCMAAwCgYIKoZIzj0EAwIDSQAwRgIhAI4m6dqFJnp5AjsLCSPqGCCrnfcm1F7n" +
    "1Gej+pIuBostAiEAilN20hn8mQejBt6faxxen7jCar5tJVcZ25C8tctNH6I="

/** Accepts any chain, so that only the host name check can refuse one. */
class AcceptingTrustManager : X509TrustManager {
    var checked = 0

    override fun checkClientTrusted(chain: Array<X509Certificate>, authType: String) = Unit
    override fun checkServerTrusted(chain: Array<X509Certificate>, authType: String) = Unit
    override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()

    // the form X509TrustManagerExtensions calls
    @Suppress("unused")
    fun checkServerTrusted(chain: Array<X509Certificate>, authType: String, host: String): List<X509Certificate> {
        checked++
        return chain.toList()
    }
}

@RunWith(AndroidJUnit4::class)
class AndroidRuntimeTest {
    @Test
    fun coldStartWindowBlocksScreenshots() {
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            scenario.onActivity { activity ->
                assertTrue(activity.window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE != 0)
            }
        }
    }

    @Test
    fun jniCopiesHandshakeOutputAndReportsNativeErrors() {
        val ephemeral = ByteArray(32) { it.toByte() }
        val nonce = ByteArray(32) { (it + 32).toByte() }
        val input = ByteArray(32) + ephemeral + nonce + byteArrayOf(0, 1)

        RemoteClient().use { client ->
            val hello = client.start(input)
            assertEquals(70, hello.size)
            assertEquals(1, hello[0].toInt())
            assertArrayEquals(ephemeral, hello.copyOfRange(6, 38))
            assertArrayEquals(nonce, hello.copyOfRange(38, 70))
            val error = assertThrows(RemoteClientException::class.java) { client.verifyStudio(ByteArray(1)) }
            assertNotEquals(0, error.status)
            assertArrayEquals(nonce, hello.copyOfRange(38, 70))
        }
    }

    @Test
    fun jniDecodesPairingMetadataAndStartsPairing() {
        val route = ByteArray(16) { 2 }
        val identity = ByteArray(32) { 3 }
        val relay = "remote.example:4433"
        val address = relay.encodeToByteArray()
        fun offer(expires: Long): String {
            val payload = ByteBuffer.allocate(91 + address.size)
                .put(1.toByte()).put(route).put(identity).put(ByteArray(32) { 42 })
                .putLong(expires).put(0.toByte()).put(address.size.toByte()).put(address).array()
            return "mp1." + Base64.encodeToString(payload, Base64.URL_SAFE or Base64.NO_PADDING or Base64.NO_WRAP)
        }

        RemoteClient().use { client ->
            val studio = client.pairingOffer(offer(Long.MAX_VALUE))
            assertEquals(relay, studio.relay)
            assertArrayEquals(route, studio.route)
            assertArrayEquals(identity, studio.identity)
            val ephemeral = ByteArray(32) { it.toByte() }
            val start = ephemeral + ByteArray(32) + ByteArray(65) + byteArrayOf(1)
            val hello = client.startPairing(start)
            assertEquals(1, hello[5].toInt())
            assertArrayEquals(ephemeral, hello.copyOfRange(6, 38))

            val error = assertThrows(RemoteClientException::class.java) { client.pairingOffer(offer(0)) }
            assertEquals(14, error.status)
            assertEquals(12, assertThrows(RemoteClientException::class.java) { client.startPairing(start) }.status)
        }
    }

    @Test
    fun disconnectedClientCanBeTransferredOnlyOnce() {
        RemoteClient().use { client ->
            lateinit var lifetime: ConnectionLifetime
            var closed = 0
            var notified = 0
            lifetime = ConnectionLifetime(client, {
                closed++
                assertNull(lifetime.takeForResume())
                assertThrows(IOException::class.java) { lifetime.withActive { assertSame(client, it) } }
            }) { notified++ }

            lifetime.use {
                assertNull(it.takeForResume())
                it.disconnect()
                val transferred = it.takeForResume()
                assertSame(client, transferred)
                assertNull(it.takeForResume())
            }

            assertEquals(1, closed)
            assertEquals(1, notified)
            val start = assertThrows(RemoteClientException::class.java) { client.startResume(ByteArray(64)) }
            val finish = assertThrows(RemoteClientException::class.java) { client.finishResume(ByteArray(32)) }
            assertEquals(12, start.status)
            assertEquals(12, finish.status)
        }
    }

    @Test
    fun explicitCloseDuringDisconnectDiscardsTheTicket() {
        RemoteClient().use { client ->
            lateinit var lifetime: ConnectionLifetime
            var closed = 0
            var notified = 0
            lifetime = ConnectionLifetime(client, {
                closed++
                lifetime.close()
            }) { notified++ }

            lifetime.disconnect()
            assertNull(lifetime.takeForResume())
            assertThrows(IllegalStateException::class.java) { client.startResume(ByteArray(64)) }
            assertEquals(1, closed)
            assertEquals(1, notified)
        }
    }

    @Test
    fun platformXdhAgreesOnA32ByteSharedSecret() {
        val first = X25519()
        val second = X25519()
        val sharedSecret = first.agree(second.publicKey)
        assertEquals(32, sharedSecret.size)
        assertTrue(sharedSecret.any { it != 0.toByte() })
        assertArrayEquals(sharedSecret, second.agree(first.publicKey))
    }

    @Test
    fun platformTrustRefusesASelfSignedRelayCertificate() {
        val alias = "marspot-test-self-signed"
        KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, "AndroidKeyStore").apply {
            initialize(KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_SIGN).setDigests(KeyProperties.DIGEST_SHA256).build())
        }.generateKeyPair()
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        try {
            val leaf = store.getCertificate(alias).encoded
            val reason = PlatformTrust().verify(arrayOf(leaf), "remote.marspot.com")
            assertTrue(reason, reason!!.startsWith("Android does not trust the relay's certificate"))
            assertTrue(PlatformTrust().verify(arrayOf(byteArrayOf(1, 2, 3)), "remote.marspot.com")!!.startsWith("The relay sent"))
        } finally {
            store.deleteEntry(alias)
        }
    }

    @Test
    fun platformTrustChecksTheHostNameOnAChainItTrusts() {
        val accepting = AcceptingTrustManager()
        val trust = PlatformTrust(X509TrustManagerExtensions(accepting))
        val chain = arrayOf(Base64.decode(TEST_LEAF, Base64.DEFAULT))
        assertNull(trust.verify(chain, "relay.marspot.test"))
        assertEquals("The relay's certificate is not issued for other.marspot.test", trust.verify(chain, "other.marspot.test"))
        assertEquals(2, accepting.checked)
    }

    @Test
    fun aRelayThatNeverAnswersEndsTheLinkAsRetryable() = runBlocking {
        val endpoint = StudioEndpoint("127.0.0.1:9", ByteArray(16), ByteArray(32))
        val transport = RelayTransport.open(endpoint, PlatformTrust())
        try {
            // a refused port can fail the send already; otherwise the receive fails
            val error = assertThrows(LinkException::class.java) {
                runBlocking {
                    transport.send(byteArrayOf(1))
                    transport.receive()
                }
            }
            assertTrue(error.message, error.retryable)
        } finally {
            transport.close()
        }
        val closed = assertThrows(LinkException::class.java) { runBlocking { transport.receive() } }
        assertTrue(!closed.retryable)
    }

    @Test
    fun cancellingAReceiveClosesTheLinkInsteadOfWaitingForIt() = runBlocking {
        // a peer that never answers keeps the native receive blocked
        DatagramSocket(0, InetAddress.getByName("127.0.0.1")).use { silent ->
            val endpoint = StudioEndpoint("127.0.0.1:${silent.localPort}", ByteArray(16), ByteArray(32))
            val transport = RelayTransport.open(endpoint, PlatformTrust())
            val receiving = async(Dispatchers.Default) { runCatching { transport.receive() } }
            delay(300)
            assertTrue("the receive ended before the cancel", receiving.isActive)
            withTimeout(5_000) { receiving.cancelAndJoin() }
            assertTrue(receiving.isCancelled)
            val closed = assertThrows(LinkException::class.java) { runBlocking { transport.receive() } }
            assertTrue(!closed.retryable)
        }
    }

    /** The test run starts a relay with a self-signed certificate on the host. */
    @Test
    fun theRelaysCertificateGoesToThePlatformTrustStore() = runBlocking {
        val port = InstrumentationRegistry.getArguments().getString("relayPort")
        assumeTrue("no relay on the host", port != null)
        // 10.0.2.2 is the emulator's address for the host
        val transport = RelayTransport.open(StudioEndpoint("10.0.2.2:$port", ByteArray(16), ByteArray(32)), PlatformTrust())
        try {
            val error = assertThrows(LinkException::class.java) {
                runBlocking {
                    transport.send(byteArrayOf(1))
                    transport.receive()
                }
            }
            assertEquals(error.message, LinkException.UNTRUSTED, error.status)
            assertTrue(error.message, error.message!!.startsWith("Android does not trust the relay's certificate"))
            assertTrue(!error.retryable)
        } finally {
            transport.close()
        }
    }

    /** The test run enrols a fingerprint on an emulator, whose keys are in software. */
    @Test
    fun aKeyOutsideSecureHardwareIsRefusedAndDropped() {
        val arguments = InstrumentationRegistry.getArguments()
        assumeTrue("no fingerprint enrolled", arguments.getString("fingerprint") == "enrolled" && acceptsSoftwareKeys)
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val alias = "marspot-test-software"
        val keys = DeviceKeyStore(context, acceptsSoftware = false)
        val refused = assertThrows(SecureHardwareUnavailableException::class.java) { keys.enroll(alias) }
        assertEquals("This device cannot keep its key in secure hardware", failureText(context, refused))
        assertThrows(DeviceKeyUnavailableException::class.java) { keys.publicKey(alias) }
    }

    @Test
    fun theCoreBacksOffBoundedly() {
        assertEquals(250L, reconnectDelayMs(0, 0.0))
        assertEquals(15_000L, reconnectDelayMs(7, 0.0))
        assertEquals(-1L, reconnectDelayMs(8, 0.0))
        assertEquals(-1L, reconnectDelayMs(-1, 0.0))
    }
}
