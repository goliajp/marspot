package com.marspot.remote

import kotlinx.coroutines.CancellationException

/** What the app shows about its studio connection. */
internal sealed interface Phase {
    /** No studio is paired: the pairing form. */
    data object Unpaired : Phase

    data object Pairing : Phase

    /** Paired and not connected; unlocking asks for a fresh device proof. */
    data object Locked : Phase

    /** A fresh authenticated open; [attempt] counts retries. */
    data class Connecting(val attempt: Int) : Phase

    data object Connected : Phase

    /** The link dropped; resuming with this launch's ticket, no proof needed. */
    data class Reconnecting(val attempt: Int) : Phase

    /** Waiting [delayMs] before retry [attempt], after [reason]. */
    data class Waiting(val attempt: Int, val delayMs: Long, val reason: String) : Phase

    /** Stopped on [reason]; the person decides what next. */
    data class Failed(val reason: String) : Phase
}

/** An open connection, as the controller drives it. */
internal interface LiveConnection : AutoCloseable {
    /** The next message; throws once the link ends. */
    suspend fun receive(): String
}

/** How the controller reaches the studio; the app supplies the real calls. */
internal interface StudioAccess<C : LiveConnection> {
    suspend fun pair(code: String): Pair<PairedStudio, C>
    suspend fun open(studio: PairedStudio): C

    /**
     * Resume [previous] after its link ended, calling [resumed] with the new
     * connection as soon as the studio accepted it, before anything else is
     * sent on it. A failure that can mend by waiting leaves the last
     * connection handed out resumable: [previous], or the one given to
     * [resumed].
     */
    suspend fun resume(previous: C, studio: PairedStudio, resumed: (C) -> Unit): C

    fun forget(studio: PairedStudio)
}

/**
 * The connection's state machine. Cold start shows [Phase.Locked] for a
 * paired studio; [unlock] opens it, retrying what a wait can mend with the
 * bounded backoff [delayFor] (null once the attempts are used up). A link
 * that drops is resumed the same way; one that cannot be resumed goes back
 * to [Phase.Locked] or [Phase.Failed]. The attempt count runs on across
 * resumes and starts over only once a connection stayed up [stableMs] by
 * [now], so a link that connects and drops at once still backs off and
 * stops.
 */
internal class RemoteController<C : LiveConnection>(
    private val access: StudioAccess<C>,
    private val store: StudioStore,
    private val delayFor: (attempt: Int) -> Long?,
    private val sleep: suspend (Long) -> Unit,
    private val describe: (Throwable) -> String?,
    private val onPhase: (Phase) -> Unit,
    private val onMessage: (String) -> Unit = {},
    private val now: () -> Long = { System.nanoTime() / 1_000_000 },
    private val stableMs: Long = STABLE_MS,
) {
    var studio: PairedStudio? = store.load()
        private set

    var phase: Phase = if (studio == null) Phase.Unpaired else Phase.Locked
        private set(value) {
            field = value
            onPhase(value)
        }

    private var busy = false

    /** Pair with a code from Studio, then stay connected. */
    suspend fun pair(code: String) {
        if (busy || studio != null) return
        busy = true
        try {
            phase = Phase.Pairing
            val (paired, connection) = try {
                access.pair(code.trim())
            } catch (error: CancellationException) {
                phase = Phase.Unpaired
                throw error
            } catch (error: Exception) {
                phase = describe(error)?.let { Phase.Failed(it) } ?: Phase.Unpaired
                return
            }
            store.save(paired)
            studio = paired
            serve(paired, connection)
        } finally {
            busy = false
        }
    }

    /** Open the paired studio with a fresh device proof, then stay connected. */
    suspend fun unlock() {
        val paired = studio ?: return
        if (busy) return
        busy = true
        try {
            val (connection, _) = retrying(Phase::Connecting) { access.open(paired) } ?: return
            serve(paired, connection)
        } finally {
            busy = false
        }
    }

    /** Drop the pairing; the next start shows the pairing form. */
    fun forget() {
        val paired = studio ?: return
        if (busy) return
        store.clear()
        access.forget(paired)
        studio = null
        phase = Phase.Unpaired
    }

    private suspend fun serve(paired: PairedStudio, first: C) {
        var connection = first
        // failed attempts and short-lived connections since one last stayed up
        var retry = 0
        while (true) {
            phase = Phase.Connected
            val upSince = now()
            val ended = try {
                receiveAll(connection)
            } catch (error: CancellationException) {
                connection.close()
                phase = Phase.Locked
                throw error
            } catch (error: Exception) {
                error
            }
            if (!canMend(ended)) {
                connection.close()
                phase = failure(ended)
                return
            }
            val previous = connection
            if (now() - upSince >= stableMs) {
                retry = 0
            } else {
                val wait = delayFor(retry)
                if (wait == null) {
                    previous.close()
                    phase = failure(ended)
                    return
                }
                retry++
                phase = Phase.Waiting(retry, wait, describe(ended) ?: ended.toString())
                try {
                    sleep(wait)
                } catch (error: CancellationException) {
                    previous.close()
                    phase = Phase.Locked
                    throw error
                }
            }
            // a resume the studio accepted is the source of the next one, even if its link failed at once
            var source = previous
            val resumed = try {
                retrying(Phase::Reconnecting, retry) {
                    access.resume(source, paired) { accepted ->
                        source.close()
                        source = accepted
                    }
                }
            } catch (error: CancellationException) {
                source.close()
                throw error
            }
            val (next, tries) = resumed ?: run {
                source.close()
                return
            }
            connection = next
            retry = tries
        }
    }

    private suspend fun receiveAll(connection: C): Nothing {
        while (true) onMessage(connection.receive())
    }

    /**
     * Run [attempt] until it succeeds, waiting between tries while the
     * failure can mend, counting retries from [first]. The result and the
     * count it reached, or null after a failure that cannot mend, or once
     * the retries are used up, with the phase saying why.
     */
    private suspend fun <T> retrying(trying: (Int) -> Phase, first: Int = 0, attempt: suspend () -> T): Pair<T, Int>? {
        var retry = first
        while (true) {
            phase = trying(retry)
            try {
                return attempt() to retry
            } catch (error: CancellationException) {
                phase = Phase.Locked
                throw error
            } catch (error: Exception) {
                val wait = if (canMend(error)) delayFor(retry) else null
                if (wait == null) {
                    phase = failure(error)
                    return null
                }
                retry++
                phase = Phase.Waiting(retry, wait, describe(error) ?: error.toString())
                try {
                    sleep(wait)
                } catch (cancelled: CancellationException) {
                    phase = Phase.Locked
                    throw cancelled
                }
            }
        }
    }

    private fun failure(error: Throwable): Phase = describe(error)?.let { Phase.Failed(it) } ?: Phase.Locked

    private fun canMend(error: Throwable) = error is LinkException && error.retryable
}

/** How long a connection must stay up before reconnects count from zero again. */
private const val STABLE_MS = 30_000L

private val refusals = mapOf(
    "pairing-closed" to "the code has expired, was used already, or a newer one replaced it: make a new one on your Mac",
    "pairing-proof" to "the code is not your Mac's open pairing: make a new one on your Mac",
    "device-other-key" to "your Mac knows this device by another key: remove this device on your Mac, then pair again",
    "devices-full" to "your Mac's device table is full: remove a device on your Mac, then pair again",
)

/** A relay call's end as a person reads it; the relay names the role "studio". */
internal fun linkFailureText(error: LinkException): String {
    val reason = error.message.orEmpty()
    return when {
        reason.startsWith(REFUSED) -> "Your Mac refused: " + reason.removePrefix(REFUSED).let { refusals[it] ?: it }
        reason.startsWith(OFFLINE) -> "Your Mac is offline"
        error.status == LinkException.UNTRUSTED -> "The relay's certificate is not trusted: $reason"
        else -> "The connection to your Mac ended: $reason"
    }
}

private const val REFUSED = "studio refused: "
private const val OFFLINE = "studio offline"
