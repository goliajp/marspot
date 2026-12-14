package com.marspot.remote

internal fun offline() = LinkException(LinkException.OFFLINE, "studio offline; last seen 17", retryable = true)
internal fun refused() = LinkException(LinkException.REFUSED, "studio refused: pairing-closed", retryable = false)
internal fun lost() = LinkException(24, "wt: connection lost", retryable = true)

internal fun studio() = PairedStudio(StudioEndpoint("relay.example:4433", ByteArray(16) { 1 }, ByteArray(32) { 2 }), byteArrayOf(9, 9), "alias-1")

/** The controller's clock in a test: sleeps and connections move it on. */
internal class Clock(var ms: Long = 0)

/** A connection that hands out its messages, then fails with [end] after staying up [upMs] on [clock]. */
internal class FakeConnection(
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

internal class MemoryStore(var saved: PairedStudio? = null) : StudioStore {
    override fun load() = saved
    override fun save(studio: PairedStudio) {
        saved = studio
    }
    override fun clear() {
        saved = null
    }
}

/** A resume the studio accepted whose link then failed with [error] before it was used. */
internal class ResumedThenFailed(val connection: FakeConnection, val error: Exception)

/** Each call takes the next scripted outcome: a connection, a failure, or [ResumedThenFailed]. */
internal class ScriptedAccess(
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

internal class Harness(
    access: StudioAccess<FakeConnection>,
    store: StudioStore,
    attempts: Int = 3,
    clock: Clock = Clock(),
    sleep: suspend (Long) -> Unit = { clock.ms += it },
) {
    val phases = mutableListOf<Phase>()
    val waits = mutableListOf<Long>()
    val messages = mutableListOf<String>()
    val controller = RemoteController(
        access = access,
        store = store,
        delayFor = { attempt -> if (attempt < attempts) 100L shl attempt else null },
        sleep = {
            waits += it
            sleep(it)
        },
        describe = { (it as? LinkException)?.let(::linkFailureText) ?: it.message },
        onPhase = { phases += it },
        onMessage = { messages += it },
        now = { clock.ms },
        stableMs = 30_000,
    )
}
