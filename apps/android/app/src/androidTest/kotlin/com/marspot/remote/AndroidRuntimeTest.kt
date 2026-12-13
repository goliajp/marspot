package com.marspot.remote

import android.util.Base64
import android.view.WindowManager
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import java.io.IOException
import java.nio.ByteBuffer
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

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
}
