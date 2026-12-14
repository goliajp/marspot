package com.marspot.remote

import java.nio.ByteBuffer
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

private const val HELLO = """{"t":"hello"}"""

private fun framed(text: String): ByteArray =
    ByteBuffer.allocate(4 + text.length).putInt(text.length).put(text.encodeToByteArray()).array()

/** A core whose output names the call that made it; received frames are the messages. */
private class NamingCore : NativeClient {
    val steps = mutableListOf<Int>()
    val live = mutableSetOf<Long>()
    var created = 0

    override fun create(): Long = (++created).toLong().also { live += it }

    override fun destroy(handle: Long) {
        assertTrue("handle $handle freed twice", live.remove(handle))
    }

    override fun pairingOffer(handle: Long, unixMs: Double, code: ByteArray): ByteArray = error("not paired here")

    override fun handshake(handle: Long, step: Int, input: ByteArray): ByteArray {
        assertTrue(handle in live)
        steps += step
        return "step $step".encodeToByteArray()
    }

    override fun sayHello(handle: Long, nowMs: Double): ByteArray = framed("hello")

    override fun follow(
        handle: Long,
        nowMs: Double,
        session: ByteArray,
        subscribe: Boolean,
        hasCursor: Boolean,
        epoch: Long,
        revision: Long,
    ): ByteArray = framed("follow")

    override fun receive(handle: Long, nowMs: Double, frame: ByteArray): ByteArray {
        assertTrue(handle in live)
        return frame
    }
}

/**
 * A link to a studio that accepts every handshake. A message equal to
 * [refuses] fails to send; after the studio's hello and [messages] the link
 * fails with [end].
 */
private class StudioLink(
    private val end: Exception,
    private val refuses: String? = null,
    messages: List<String> = emptyList(),
) : RemoteTransport {
    val sent = mutableListOf<String>()
    var closed = false
    private val replies = ArrayDeque(
        listOf(ByteArray(7) + X25519().publicKey, HELLO.encodeToByteArray()) + messages.map { it.encodeToByteArray() },
    )

    override suspend fun send(message: ByteArray) {
        val text = message.decodeToString()
        if (text == refuses) throw lost()
        sent += text
    }

    override suspend fun receive(): ByteArray = replies.removeFirstOrNull() ?: throw end

    override fun close() {
        closed = true
    }
}

class SessionAccessTest {
    @Test
    fun aResumeWhoseSubscribeFailsOnTheLinkIsResumedFrom() = runBlocking {
        val core = NamingCore()
        val links = listOf(
            StudioLink(end = lost()),
            StudioLink(end = lost(), refuses = "follow"),
            StudioLink(end = refused(), messages = listOf("panes")),
        )
        val opened = links.iterator()
        val real = SessionAccess(
            keys = lazy { error("a resume uses no device key") },
            activity = { error("a resume asks for no biometrics") },
            openTransport = { opened.next() },
        )
        // only the first open, which needs a device key and biometrics, differs from the app's
        val access = object : StudioAccess<RemoteConnection> by real {
            override suspend fun open(studio: PairedStudio): RemoteConnection = RemoteConnection.authenticate(
                RemoteClient(core) { 0.0 }, { opened.next() }, { it }, {},
            ) { client, ephemeral, nonce -> client.start(ephemeral + nonce) }
        }
        val phases = mutableListOf<Phase>()
        val waits = mutableListOf<Long>()
        val messages = mutableListOf<String>()
        val controller = RemoteController(
            access = access,
            store = MemoryStore(studio()),
            delayFor = { 100L shl it },
            sleep = { waits += it },
            describe = { it.toString() },
            onPhase = { phases += it },
            onMessage = { messages += it },
            now = { 0 },
        )
        controller.unlock()

        assertEquals(Phase.Failed(refused().toString()), controller.phase)
        assertEquals(listOf(1, 2, 3, 4, 5, 4, 5), core.steps)
        assertEquals(listOf("step 4", "step 5", "hello"), links[1].sent)
        assertEquals(listOf("step 4", "step 5", "hello", "follow"), links[2].sent)
        assertEquals(listOf(100L, 200L), waits)
        assertEquals(listOf("panes"), messages)
        assertEquals(2, phases.count { it == Phase.Connected })
        assertTrue(links.all { it.closed })
        assertEquals(1, core.created)
        assertTrue("the native client leaked", core.live.isEmpty())
    }
}
