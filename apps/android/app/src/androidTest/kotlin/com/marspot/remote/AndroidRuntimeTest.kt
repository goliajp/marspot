package com.marspot.remote

import android.view.WindowManager
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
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
    fun platformXdhAgreesOnA32ByteSharedSecret() {
        val first = X25519()
        val second = X25519()
        val sharedSecret = first.agree(second.publicKey)
        assertEquals(32, sharedSecret.size)
        assertTrue(sharedSecret.any { it != 0.toByte() })
        assertArrayEquals(sharedSecret, second.agree(first.publicKey))
    }
}
