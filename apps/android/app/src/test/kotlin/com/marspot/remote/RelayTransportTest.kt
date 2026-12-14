package com.marspot.remote

import java.util.Collections
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.supervisorScope
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

private const val HANDLE = 7L

/** Records the link's native calls; [onConnect] decides how a connect ends. */
private class RecordingLink(private val onConnect: RecordingLink.() -> Unit) : NativeLink {
    val calls: MutableList<String> = Collections.synchronizedList(mutableListOf())
    val connecting = CountDownLatch(1)
    val closed = CountDownLatch(1)

    override fun connect(handle: Long, relay: ByteArray, route: ByteArray) {
        record("connect", handle)
        connecting.countDown()
        onConnect()
        calls += "connect ended"
    }

    override fun close(handle: Long) {
        record("close", handle)
        closed.countDown()
    }

    override fun free(handle: Long) = record("free", handle)
    override fun send(handle: Long, message: ByteArray) = record("send", handle)
    override fun receive(handle: Long): ByteArray = throw lost()

    private fun record(call: String, handle: Long) {
        assertEquals(HANDLE, handle)
        calls += call
    }
}

class RelayTransportTest {
    private fun CoroutineScope.opening(native: NativeLink): Deferred<RelayTransport> =
        async { RelayTransport.open(studio().endpoint, HANDLE, native) }

    @Test
    fun aFailedConnectFreesTheNativeLink() = runBlocking {
        val failure = lost()
        val native = RecordingLink { throw failure }
        val error = runCatching { RelayTransport.open(studio().endpoint, HANDLE, native) }.exceptionOrNull()
        // coroutines may rethrow a copy that names the original as its cause
        assertSame(failure, error?.cause ?: error)
        assertEquals(listOf("connect", "close", "free"), native.calls)
    }

    @Test
    fun cancellingAConnectClosesTheLinkAndFreesItOnceTheCallHasLeft() = runBlocking {
        val native = RecordingLink { assertTrue("the link was not closed", closed.await(10, TimeUnit.SECONDS)) }
        supervisorScope {
            val opening = opening(native)
            while (native.connecting.count > 0) delay(1)
            opening.cancel()
        }
        withTimeout(10_000) { while ("free" !in native.calls) delay(1) }
        assertEquals(listOf("close", "connect", "connect ended", "free"), native.calls.sorted())
        assertEquals("free", native.calls.last())
    }

    @Test
    fun cancellingAfterTheConnectSucceededFreesTheLinkNobodyReceives() = runBlocking {
        val mayEnd = CountDownLatch(1)
        val native = RecordingLink { assertTrue(mayEnd.await(10, TimeUnit.SECONDS)) }
        supervisorScope {
            val opening = opening(native)
            while (native.connecting.count > 0) delay(1)
            // hold the only thread the result can be delivered on until it is waiting there
            mayEnd.countDown()
            Thread.sleep(200)
            opening.cancel()
        }
        assertEquals(listOf("connect", "connect ended", "close", "free"), native.calls)
    }
}
