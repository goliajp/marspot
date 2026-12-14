package com.marspot.remote

import java.io.IOException
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

private fun offline() = LinkException(LinkException.OFFLINE, "studio offline; last seen 17", retryable = true)
private fun refused() = LinkException(LinkException.REFUSED, "studio refused: pairing-closed", retryable = false)
private fun lost() = LinkException(24, "wt: connection lost", retryable = true)

private fun studio() = PairedStudio(StudioEndpoint("relay.example:4433", ByteArray(16) { 1 }, ByteArray(32) { 2 }), byteArrayOf(9, 9), "alias-1")

/** The controller's clock in a test: sleeps and connections move it on. */
private class Clock(var ms: Long = 0)

/** A connection that hands out its messages, then fails with [end] after staying up [upMs] on [clock]. */
private class FakeConnection(
    val name: String,
    private val messages: List<String>,
    private val end: Exception,
    private val clock: Clock? = null,
    private val upMs: Long = 0,
) : LiveConnection {
    private var next = 0
    var closed = false

    override suspend fun receive(): String {
        if (next < messages.size) return messages[next++]
        clock?.let { it.ms += upMs }
        throw end
    }

    override fun close() {
        closed = true
    }
}

private class MemoryStore(var saved: PairedStudio? = null) : StudioStore {
    override fun load() = saved
    override fun save(studio: PairedStudio) {
        saved = studio
    }
    override fun clear() {
        saved = null
    }
}

/** A resume the studio accepted whose link then failed with [error] before it was used. */
private class ResumedThenFailed(val connection: FakeConnection, val error: Exception)

/** Each call takes the next scripted outcome: a connection, a failure, or [ResumedThenFailed]. */
private class ScriptedAccess(
    private val opens: MutableList<Any> = mutableListOf(),
    private val resumes: MutableList<Any> = mutableListOf(),
    private val pairs: MutableList<Any> = mutableListOf(),
) : StudioAccess<FakeConnection> {
    val calls = mutableListOf<String>()
    val resumedFrom = mutableListOf<FakeConnection>()
    var forgotten: PairedStudio? = null

    override suspend fun pair(code: String): Pair<PairedStudio, FakeConnection> {
        calls += "pair $code"
        return take(pairs).let { studio() to it }
    }

    override suspend fun open(studio: PairedStudio): FakeConnection {
        calls += "open"
        return take(opens)
    }

    override suspend fun resume(previous: FakeConnection, studio: PairedStudio, resumed: (FakeConnection) -> Unit): FakeConnection {
        calls += "resume ${previous.name}"
        resumedFrom += previous
        val next = resumes.first()
        if (next is ResumedThenFailed) {
            resumes.removeAt(0)
            resumed(next.connection)
            throw next.error
        }
        return take(resumes)
    }

    override fun forget(studio: PairedStudio) {
        forgotten = studio
    }

    private fun take(script: MutableList<Any>): FakeConnection = when (val next = script.removeAt(0)) {
        is FakeConnection -> next
        is Exception -> throw next
        else -> error("bad script")
    }
}

private class Harness(access: ScriptedAccess, store: StudioStore, attempts: Int = 3, clock: Clock = Clock()) {
    val phases = mutableListOf<Phase>()
    val waits = mutableListOf<Long>()
    val messages = mutableListOf<String>()
    val controller = RemoteController(
        access = access,
        store = store,
        delayFor = { attempt -> if (attempt < attempts) 100L shl attempt else null },
        sleep = {
            waits += it
            clock.ms += it
        },
        describe = { (it as? LinkException)?.let(::linkFailureText) ?: it.message },
        onPhase = { phases += it },
        onMessage = { messages += it },
        now = { clock.ms },
        stableMs = 30_000,
    )
}

class RemoteControllerTest {
    @Test
    fun coldStartShowsThePairingFormOrTheLockForAKeptStudio() {
        assertEquals(Phase.Unpaired, Harness(ScriptedAccess(), MemoryStore()).controller.phase)
        assertEquals(Phase.Locked, Harness(ScriptedAccess(), MemoryStore(studio())).controller.phase)
    }

    @Test
    fun pairingKeepsTheStudioAndServesTheConnection() = runBlocking {
        val store = MemoryStore()
        val connection = FakeConnection("a", listOf("hello", "panes"), refused())
        val access = ScriptedAccess(pairs = mutableListOf(connection))
        val h = Harness(access, store)
        h.controller.pair("  mp1.code \n")

        assertEquals(listOf("pair mp1.code"), access.calls)
        assertArrayEquals(studio().deviceId, store.saved!!.deviceId)
        assertSame(store.saved, h.controller.studio)
        assertEquals(listOf("hello", "panes"), h.messages)
        assertEquals(listOf(Phase.Pairing, Phase.Connected, Phase.Failed("Your Mac refused: the code has expired, was used already, or a newer one replaced it: make a new one on your Mac")), h.phases)
        assertTrue(connection.closed)
    }

    @Test
    fun aFailedPairingKeepsNothingAndSaysWhy() = runBlocking {
        val store = MemoryStore()
        val h = Harness(ScriptedAccess(pairs = mutableListOf(IOException("bad code"))), store)
        h.controller.pair("x")
        assertNull(store.saved)
        assertNull(h.controller.studio)
        assertEquals(Phase.Failed("bad code"), h.controller.phase)
    }

    @Test
    fun anOfflineStudioIsRetriedWithBackoffUntilItAnswers() = runBlocking {
        val connection = FakeConnection("a", emptyList(), refused())
        val access = ScriptedAccess(opens = mutableListOf(offline(), offline(), connection))
        val h = Harness(access, MemoryStore(studio()))
        h.controller.unlock()

        assertEquals(listOf("open", "open", "open"), access.calls)
        assertEquals(listOf(100L, 200L), h.waits)
        assertEquals(Phase.Connecting(0), h.phases[0])
        assertEquals(Phase.Waiting(1, 100, "Your Mac is offline"), h.phases[1])
        assertEquals(Phase.Connecting(2), h.phases[4])
        assertEquals(Phase.Connected, h.phases[5])
    }

    @Test
    fun retriesStopAtTheBoundAndShowTheLastFailure() = runBlocking {
        val access = ScriptedAccess(opens = MutableList(4) { offline() })
        val h = Harness(access, MemoryStore(studio()), attempts = 3)
        h.controller.unlock()
        assertEquals(4, access.calls.size)
        assertEquals(listOf(100L, 200L, 400L), h.waits)
        assertEquals(Phase.Failed("Your Mac is offline"), h.controller.phase)
    }

    @Test
    fun aRefusalIsNotRetried() = runBlocking {
        val access = ScriptedAccess(opens = mutableListOf(refused()))
        val h = Harness(access, MemoryStore(studio()))
        h.controller.unlock()
        assertEquals(listOf("open"), access.calls)
        assertTrue(h.waits.isEmpty())
        assertTrue(h.controller.phase is Phase.Failed)
    }

    @Test
    fun aDroppedLinkResumesTheSameConnectionWithoutAFreshProof() = runBlocking {
        val clock = Clock()
        val first = FakeConnection("first", listOf("one"), lost(), clock, upMs = 60_000)
        val second = FakeConnection("second", listOf("two"), refused())
        val access = ScriptedAccess(opens = mutableListOf(first), resumes = mutableListOf(offline(), second))
        val h = Harness(access, MemoryStore(studio()), clock = clock)
        h.controller.unlock()

        assertEquals(listOf("open", "resume first", "resume first"), access.calls)
        assertEquals(listOf("one", "two"), h.messages)
        assertEquals(listOf(100L), h.waits)
        assertTrue(Phase.Reconnecting(0) in h.phases && Phase.Reconnecting(1) in h.phases)
        assertTrue(second.closed)
    }

    @Test
    fun aLinkThatDropsAsSoonAsItResumesBacksOffAndStops() = runBlocking {
        val clock = Clock()
        val first = FakeConnection("first", listOf("one"), lost(), clock, upMs = 10)
        val flaps = List(3) { FakeConnection("r$it", listOf("again"), lost(), clock, upMs = 10) }
        val access = ScriptedAccess(opens = mutableListOf(first), resumes = flaps.toMutableList())
        val h = Harness(access, MemoryStore(studio()), attempts = 3, clock = clock)
        h.controller.unlock()

        assertEquals(listOf("open", "resume first", "resume r0", "resume r1"), access.calls)
        assertEquals(listOf(100L, 200L, 400L), h.waits)
        assertEquals(Phase.Failed("The connection to your Mac ended: wt: connection lost"), h.controller.phase)
        assertTrue(flaps.last().closed)
    }

    @Test
    fun aConnectionThatStayedUpStartsTheCountAgain() = runBlocking {
        val clock = Clock()
        val first = FakeConnection("first", emptyList(), lost(), clock, upMs = 10)
        val steady = FakeConnection("steady", emptyList(), lost(), clock, upMs = 60_000)
        val last = FakeConnection("last", emptyList(), refused())
        val access = ScriptedAccess(opens = mutableListOf(first), resumes = mutableListOf(steady, last))
        val h = Harness(access, MemoryStore(studio()), clock = clock)
        h.controller.unlock()

        assertEquals(listOf("open", "resume first", "resume steady"), access.calls)
        assertEquals(listOf(100L), h.waits)
        assertTrue(Phase.Reconnecting(1) in h.phases && Phase.Reconnecting(0) in h.phases)
    }

    @Test
    fun aResumeWhoseLinkFailsAtOnceIsTheSourceOfTheNextResume() = runBlocking {
        val clock = Clock()
        val first = FakeConnection("first", emptyList(), lost(), clock, upMs = 60_000)
        val second = FakeConnection("second", emptyList(), lost())
        val third = FakeConnection("third", listOf("panes"), refused())
        val access = ScriptedAccess(
            opens = mutableListOf(first),
            resumes = mutableListOf(ResumedThenFailed(second, lost()), third),
        )
        val h = Harness(access, MemoryStore(studio()), clock = clock)
        h.controller.unlock()

        assertEquals(listOf("open", "resume first", "resume second"), access.calls)
        assertEquals(listOf(100L), h.waits)
        assertEquals(listOf("panes"), h.messages)
        assertTrue(first.closed && third.closed)
        assertEquals(Phase.Failed(linkFailureText(refused())), h.controller.phase)
    }

    @Test
    fun aResumeThatCannotMendClosesTheOldConnection() = runBlocking {
        val first = FakeConnection("first", emptyList(), lost())
        val access = ScriptedAccess(opens = mutableListOf(first), resumes = mutableListOf(IOException("ticket refused")))
        val h = Harness(access, MemoryStore(studio()))
        h.controller.unlock()
        assertTrue(first.closed)
        assertEquals(Phase.Failed("ticket refused"), h.controller.phase)
    }

    @Test
    fun aCancelledApprovalGoesBackToTheLock() = runBlocking {
        val access = ScriptedAccess(opens = mutableListOf(IllegalStateException("cancelled")))
        val store = MemoryStore(studio())
        val phases = mutableListOf<Phase>()
        val controller = RemoteController(access, store, { 100L }, {}, { null }, { phases += it })
        controller.unlock()
        assertEquals(Phase.Locked, controller.phase)
    }

    @Test
    fun forgettingDropsTheStudioAndItsKey() {
        val access = ScriptedAccess()
        val store = MemoryStore(studio())
        val h = Harness(access, store)
        h.controller.forget()
        assertNull(store.saved)
        assertEquals("alias-1", access.forgotten!!.deviceKeyAlias)
        assertEquals(Phase.Unpaired, h.controller.phase)
    }
}

class PairedStudioTest {
    @Test
    fun aKeptStudioReadsBackFieldForField() {
        val fields = studio().fields()
        assertEquals("01".repeat(16), fields[PairedStudio.ROUTE])
        val back = PairedStudio.from(fields::get)!!
        assertEquals("relay.example:4433", back.endpoint.relay)
        assertArrayEquals(ByteArray(16) { 1 }, back.endpoint.route)
        assertArrayEquals(ByteArray(32) { 2 }, back.endpoint.identity)
        assertArrayEquals(byteArrayOf(9, 9), back.deviceId)
        assertEquals("alias-1", back.deviceKeyAlias)
    }

    @Test
    fun aMissingOrMalformedFieldKeepsNoStudio() {
        val good = studio().fields()
        for (key in good.keys) assertNull(key, PairedStudio.from((good - key)::get))
        for ((key, bad) in listOf(PairedStudio.ROUTE to "01", PairedStudio.IDENTITY to "zz".repeat(32), PairedStudio.DEVICE_ID to "abc")) {
            assertNull(key, PairedStudio.from((good + (key to bad))::get))
        }
    }

    @Test
    fun relayEndsReadAsAPersonWouldSayThem() {
        assertEquals("Your Mac is offline", linkFailureText(offline()))
        assertEquals(
            "Your Mac refused: your Mac's device table is full: remove a device on your Mac, then pair again",
            linkFailureText(LinkException(21, "studio refused: devices-full", false)),
        )
        assertEquals("The relay's certificate is not trusted: expired", linkFailureText(LinkException(22, "expired", false)))
    }
}
