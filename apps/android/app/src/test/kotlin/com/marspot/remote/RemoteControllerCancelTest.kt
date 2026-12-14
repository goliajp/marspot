package com.marspot.remote

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class RemoteControllerCancelTest {
    @Test
    fun cancellingTheSecondReconnectWaitClosesTheConnection() = runBlocking {
        val first = FakeConnection("first", emptyList(), lost())
        val access = ScriptedAccess(opens = mutableListOf(first), resumes = mutableListOf(offline()))
        val store = MemoryStore(studio())
        val waiting = CompletableDeferred<Unit>()
        var waits = 0
        val h = Harness(access, store, sleep = {
            if (++waits == 2) {
                waiting.complete(Unit)
                awaitCancellation()
            }
        })
        val running = launch { h.controller.unlock() }
        waiting.await()
        assertEquals(Phase.Waiting(2, 200, "Your Mac is offline"), h.controller.phase)
        assertFalse(first.closed)

        running.cancelAndJoin()
        assertTrue(first.closed)
        assertEquals(Phase.Locked, h.controller.phase)

        h.controller.forget()
        assertNull(store.saved)
        assertEquals(Phase.Unpaired, h.controller.phase)
    }

    @Test
    fun cancellingAnAcceptedResumeClosesTheNewConnection() = runBlocking {
        val first = FakeConnection("first", emptyList(), lost())
        val second = FakeConnection("second", emptyList(), lost())
        val accepted = CompletableDeferred<Unit>()
        val script = ScriptedAccess(opens = mutableListOf(first))
        val access = object : StudioAccess<FakeConnection> by script {
            override suspend fun resume(
                previous: FakeConnection,
                studio: PairedStudio,
                resumed: (FakeConnection) -> Unit,
            ): FakeConnection {
                resumed(second)
                accepted.complete(Unit)
                awaitCancellation()
            }
        }
        val h = Harness(access, MemoryStore(studio()))
        val running = launch { h.controller.unlock() }
        accepted.await()
        assertTrue(first.closed)
        assertFalse(second.closed)

        running.cancelAndJoin()
        assertTrue(second.closed)
        assertEquals(Phase.Locked, h.controller.phase)
    }
}
