package io.unom.punktfunk.custom

/** Android binds the service independently of the stream and activity lifetimes. */
internal class CaptureFocus<S : Any, Event>(private val filter: (S, Boolean) -> Unit) {
    private var service: S? = null
    private var owner: Any? = null
    private var focused = false
    private var forward: ((Event) -> Boolean)? = null
    private var notify: (() -> Unit)? = null

    val connected get() = service != null
    val active get() = connected && focused && owner != null

    fun resume(activity: Any, onChange: () -> Unit, onKey: (Event) -> Boolean) {
        owner = activity
        forward = onKey
        notify = onChange
        focus(activity, false)
    }

    fun focus(activity: Any, streamHasFocus: Boolean) {
        if (owner !== activity) return
        focused = streamHasFocus
        service?.let { apply(it, active) }
    }

    private fun apply(instance: S, active: Boolean) {
        try {
            filter(instance, active)
        } catch (_: RuntimeException) {
            // Android can withdraw a binding before it delivers onUnbind.
            disconnect(instance)
        }
    }

    fun pause(activity: Any) {
        if (owner !== activity) return
        focus(activity, false)
        owner = null
        forward = null
        notify = null
    }

    fun connect(instance: S) {
        val old = service
        if (old != null && old !== instance) apply(old, false)
        service = instance
        apply(instance, active)
        if (connected) notify?.invoke()
    }

    fun disconnect(instance: S) {
        if (service !== instance) return
        service = null
        notify?.invoke()
    }

    fun dispatch(instance: S, event: Event): Boolean {
        if (service !== instance || !active) return false
        return forward?.invoke(event) == true
    }
}
