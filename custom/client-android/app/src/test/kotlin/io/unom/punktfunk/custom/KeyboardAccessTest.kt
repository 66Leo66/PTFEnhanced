package io.unom.punktfunk.custom

import io.unom.punktfunk.custom.KeyboardRecovery.Permission
import io.unom.punktfunk.custom.KeyboardRecovery.Step
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class KeyboardAccessTest {
    private val services = KeyboardServices("app.id")
    private val component = "app.id/app.id.KeyCaptureService"
    private val short = "app.id/.KeyCaptureService"

    @Test
    fun serviceJoiningOrRebindingDuringAStreamInheritsFocus() {
        val filters = mutableMapOf<Any, Boolean>()
        val focus = CaptureFocus<Any, Int> { service, active -> filters[service] = active }
        val owner = Any()
        val first = Any()
        val second = Any()
        val keys = mutableListOf<Int>()
        var changes = 0
        focus.resume(owner, { changes++ }, keys::add)
        focus.focus(owner, true)
        focus.connect(first)
        assertEquals(true, filters[first])
        assertTrue(focus.dispatch(first, 1))
        focus.connect(second)
        assertEquals(false, filters[first])
        focus.disconnect(first)
        assertFalse(focus.dispatch(first, 2))
        assertTrue(focus.dispatch(second, 3))
        focus.focus(owner, false)
        assertFalse(focus.dispatch(second, 4))
        focus.disconnect(second)
        assertFalse(focus.connected)
        focus.connect(first)
        assertEquals(false, filters[first])
        assertEquals(listOf(1, 3), keys)
        assertEquals(4, changes)
    }

    @Test
    fun failedFilterUpdateDropsTheDeadBinding() {
        val broken = Any()
        val focus = CaptureFocus<Any, Int> { service, enabled ->
            check(service !== broken || !enabled)
        }
        val owner = Any()
        focus.resume(owner, {}, { true })
        focus.connect(broken)
        focus.focus(owner, true)
        assertFalse(focus.connected)
        assertFalse(focus.dispatch(broken, 1))
        val replacement = Any()
        focus.connect(replacement)
        assertTrue(focus.dispatch(replacement, 2))
    }

    @Test
    fun pausedAndStaleActivitiesCannotFilterKeys() {
        val focus = CaptureFocus<Any, Int> { _, _ -> }
        val a = Any()
        val b = Any()
        val service = Any()
        focus.connect(service)
        assertFalse(focus.dispatch(service, 0))
        focus.resume(a, {}, { true })
        focus.focus(a, true)
        focus.pause(a)
        focus.focus(a, true)
        assertFalse(focus.dispatch(service, 1))
        focus.resume(b, {}, { it == 3 })
        focus.focus(b, true)
        focus.pause(a)
        assertFalse(focus.dispatch(service, 2))
        assertTrue(focus.dispatch(service, 3))
        focus.disconnect(service)
        assertFalse(focus.active)
    }

    @Test
    fun onlyManualConsentCanEnableAndItSurvivesThePermissionDialog() {
        val saved = mutableListOf<Boolean>()
        val policy = KeyboardRecovery(false) { saved += it }
        fun step(focus: Boolean, permission: Permission) =
            policy.next(focus, false, false, permission)
        assertEquals(Step.IDLE, step(true, Permission.GRANTED))
        policy.choose(true)
        assertEquals(Step.ASK, step(true, Permission.ASK))
        assertEquals(Step.PROMPT, step(true, Permission.ASK))
        policy.permissionResult(true)
        assertEquals(Step.IDLE, step(false, Permission.GRANTED))
        assertEquals(Step.ENABLE, step(true, Permission.GRANTED))
        policy.complete(true)
        assertTrue(policy.automatic)
        assertEquals(Step.IDLE, step(true, Permission.GRANTED))
        assertFalse(policy.automatic)
        assertEquals(listOf(true, false), saved)
    }

    @Test
    fun deniedUnavailableAndCanceledNeverBecomeConsent() {
        val policy = KeyboardRecovery(false) { error("unexpected change") }
        fun step(permission: Permission) = policy.next(true, false, false, permission)
        policy.choose(true)
        assertEquals(Step.UNAVAILABLE, step(Permission.UNAVAILABLE))
        assertEquals(Step.UNAVAILABLE, step(Permission.GRANTED))
        policy.choose(true)
        assertEquals(Step.ASK, step(Permission.ASK))
        policy.permissionResult(false)
        assertEquals(Step.DENIED, step(Permission.GRANTED))
        policy.choose(true)
        assertEquals(Step.DENIED, step(Permission.DENIED))
        policy.choose(true)
        assertEquals(Step.ASK, step(Permission.ASK))
        policy.choose(false)
        policy.permissionResult(true)
        assertEquals(Step.IDLE, step(Permission.GRANTED))
        assertFalse(policy.automatic)
    }

    @Test
    fun automaticRepairWaitsForAndroidAndAttemptsOncePerDisconnection() {
        val policy = KeyboardRecovery(true) {}
        fun step(connected: Boolean, ready: Boolean) =
            policy.next(true, true, connected, Permission.GRANTED, ready)
        assertEquals(Step.IDLE, policy.next(false, true, false, Permission.GRANTED, true))
        assertEquals(Step.DENIED, policy.next(true, true, false, Permission.ASK, true))
        assertEquals(Step.WAIT, step(false, false))
        assertEquals(Step.IDLE, step(true, true))
        assertEquals(Step.REPAIR, step(false, true))
        policy.complete(true)
        assertEquals(Step.FAILED, step(false, true))
        assertEquals(Step.IDLE, step(true, true))
        assertEquals(Step.REPAIR, step(false, true))
        policy.complete(false)
        assertEquals(Step.FAILED, step(false, true))
        policy.choose(false)
        assertEquals(Step.IDLE, step(false, true))
    }

    @Test
    fun repairTouchesOnlyOurServiceAndHonorsBothAndroidSpellings() {
        val others = "reader/.Reader:app.id/.Other:input/.Keyboard"
        assertFalse(services.enabled(others))
        for (name in listOf(short, component)) {
            var list = "$others:$name"
            val writes = mutableListOf<String>()
            assertTrue(services.enable(true, { list }, { list = it; writes.add(it) }, {}))
            assertEquals(listOf(others, "$others:$name"), writes)
            assertTrue(services.enable(false, { list }, { error("duplicate") }, {}))
        }
        var list = others
        assertFalse(services.enable(true, { list }, { error("disabled") }, {}))
        assertTrue(services.enable(false, { list }, { list = it; true }, {}))
        assertEquals("$others:$component", list)
        list = ""
        assertTrue(services.enable(false, { list }, { list = it; true }, {}))
        assertEquals(component, list)
    }

    @Test
    fun aConcurrentSettingsChangeWins() {
        val reads = listOf(short, "reader/.Reader").iterator()
        assertFalse(services.enable(true, { reads.next() }, { error("changed") }, {}))
        var list = short
        val writes = mutableListOf<String>()
        assertFalse(services.enable(true, { list }, { list = it; writes.add(it) }) {
            list = "input/.New"
        })
        assertEquals(listOf(""), writes)
        assertEquals("input/.New", list)
    }
}
