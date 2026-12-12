package io.unom.punktfunk.custom

import java.util.concurrent.Executor
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionMicrophoneTest {
    private var permitted = false
    private var grant = true
    private var opens = true
    private val events = mutableListOf<String>()
    private val pending = ArrayDeque<Runnable>()
    private val mic = SessionMicrophone(
        Executor { it.run() }, Executor { pending.addLast(it) },
        { permitted }, { events.add("prompt") }, { grant },
        { events.add(if (it) "mute" else "live") },
        { events.add("start"); opens },
        { events.add("stop") },
        { events.add(it.name) },
    )

    @Test
    fun grantOpensOnceUntilExplicitOffOrPeek() {
        mic.update(false, false)
        mic.update(true, true)
        assertTrue(events.isEmpty())
        mic.update(true, false)
        mic.update(true, false)
        permitted = true
        mic.permissionResult(true)
        mic.update(true, false)
        pending.removeFirst().run()
        mic.update(false, false)
        mic.update(true, false)
        pending.removeFirst().run()
        mic.update(true, true)
        assertEquals(listOf("prompt", "mute", "start", "live", "mute", "stop",
            "mute", "start", "live", "mute", "stop"), events)
    }

    @Test
    fun stalePermissionAndOpenCompletionsCannotUnmute() {
        mic.update(true, false)
        mic.update(false, false)
        permitted = true
        mic.permissionResult(true)
        assertEquals(listOf("prompt"), events)
        mic.update(true, false)
        mic.update(true, true)
        pending.removeFirst().run()
        assertEquals(listOf("prompt", "mute", "start", "mute", "stop"), events)
    }

    @Test
    fun deniedPermissionMissingGrantAndOpenFailureNeverSend() {
        mic.update(true, false)
        mic.permissionResult(false)
        grant = false
        mic.update(true, false)
        grant = true
        permitted = true
        opens = false
        mic.update(true, false)
        pending.removeFirst().run()
        assertEquals(listOf("prompt", "PERMISSION", "HOST", "mute", "start", "mute", "stop", "START"), events)
    }

    @Test
    fun grantRevokedDuringOpeningKeepsMuteLatched() {
        permitted = true
        mic.update(true, false)
        grant = false
        pending.removeFirst().run()
        assertEquals(listOf("mute", "start", "mute", "stop", "HOST"), events)
    }
}
