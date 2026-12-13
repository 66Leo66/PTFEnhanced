package io.unom.punktfunk.custom

/** Manual consent may enable the service. Recovery can only rebind an enabled service. */
internal class KeyboardRecovery(initial: Boolean, private val save: (Boolean) -> Unit) {
    enum class Permission { UNAVAILABLE, ASK, DENIED, GRANTED }
    enum class Step { IDLE, ASK, PROMPT, WAIT, ENABLE, REPAIR, UNAVAILABLE, DENIED, FAILED }

    var automatic = initial
        private set(value) {
            if (field != value) save(value)
            field = value
        }
    private var explicit = false
    private var waiting = false
    private var attempted = false
    private var failure = Step.IDLE

    fun choose(enable: Boolean) {
        explicit = enable
        if (!enable) automatic = false
        waiting = false
        attempted = false
        failure = Step.IDLE
    }

    fun permissionResult(granted: Boolean) {
        if (!waiting) return
        waiting = false
        if (!granted) fail(Step.DENIED)
    }

    fun complete(success: Boolean) {
        if (!success) return fail(Step.FAILED)
        if (explicit) automatic = true
        explicit = false
        failure = Step.IDLE
    }

    private fun fail(reason: Step) {
        failure = reason
        explicit = false
        waiting = false
    }

    fun next(
        foreground: Boolean,
        enabled: Boolean,
        connected: Boolean,
        permission: Permission,
        graceElapsed: Boolean = false
    ): Step {
        if (!foreground) return Step.IDLE
        if (!enabled) automatic = false
        if (connected) {
            attempted = false
            if (failure == Step.FAILED) failure = Step.IDLE
        }
        if (waiting) return Step.PROMPT
        if (!explicit && (!automatic || connected)) return failure
        when (permission) {
            Permission.UNAVAILABLE -> {
                if (explicit) fail(Step.UNAVAILABLE)
                return Step.UNAVAILABLE
            }
            Permission.ASK -> {
                if (explicit) {
                    waiting = true
                    return Step.ASK
                }
                return Step.DENIED
            }
            Permission.DENIED -> {
                if (explicit) fail(Step.DENIED)
                return Step.DENIED
            }
            Permission.GRANTED -> Unit
        }
        if (explicit) {
            if (!enabled) return Step.ENABLE
            if (!connected) {
                attempted = true
                return Step.REPAIR
            }
            complete(true)
            return Step.IDLE
        }
        if (!graceElapsed && failure != Step.FAILED) return Step.WAIT
        if (attempted) return Step.FAILED
        attempted = true
        return Step.REPAIR
    }
}
