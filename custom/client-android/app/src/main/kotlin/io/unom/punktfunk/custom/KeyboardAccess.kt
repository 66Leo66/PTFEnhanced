package io.unom.punktfunk.custom

import android.content.ComponentName
import android.content.Context
import android.content.ServiceConnection
import android.content.pm.PackageManager
import android.database.ContentObserver
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.SystemClock
import android.provider.Settings
import io.unom.punktfunk.custom.KeyboardRecovery.Permission
import io.unom.punktfunk.custom.KeyboardRecovery.Step
import rikka.shizuku.Shizuku

/** Only a user action may request Shizuku permission. Android can always bind on its own. */
internal class KeyboardAccess(
    private val app: Context,
    private val status: (Boolean, Boolean, Int) -> Unit
) {
    private val handler = Handler(Looper.getMainLooper())
    private val preferences = app.getSharedPreferences("keyboard", Context.MODE_PRIVATE)
    private val recovery = KeyboardRecovery(preferences.getBoolean("recover", false)) {
        preferences.edit().putBoolean("recover", it).apply()
    }
    private val services = KeyboardServices(app.packageName)
    private val retry = Runnable { refresh(graceElapsed = true) }
    private val observer = object : ContentObserver(handler) {
        override fun onChange(selfChange: Boolean) = refresh()
    }
    private val permissionResult = Shizuku.OnRequestPermissionResultListener { code, result ->
        if (code == REQUEST) {
            recovery.permissionResult(result == PackageManager.PERMISSION_GRANTED)
            refresh()
        }
    }
    private val received = Shizuku.OnBinderReceivedListener { refresh() }
    private val died = Shizuku.OnBinderDeadListener {
        recovery.permissionResult(false)
        connection?.finish(false)
        refresh()
    }
    private var foreground = false
    private var closed = false
    private var connection: Attempt? = null
    private var lastRepair: Long? = null

    init {
        Shizuku.addRequestPermissionResultListener(permissionResult)
        Shizuku.addBinderReceivedListener(received)
        Shizuku.addBinderDeadListener(died)
    }

    fun focus(active: Boolean) {
        if (closed || foreground == active) return
        foreground = active
        if (active) {
            app.contentResolver.registerContentObserver(
                Settings.Secure.getUriFor(Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES),
                false, observer
            )
            refresh()
        } else {
            app.contentResolver.unregisterContentObserver(observer)
            handler.removeCallbacks(retry)
            connection?.cancelPending()
        }
    }

    fun choose(enable: Boolean) {
        if (!foreground || connection != null) return
        recovery.choose(enable)
        refresh()
    }

    fun close() {
        focus(false)
        closed = true
        Shizuku.removeRequestPermissionResultListener(permissionResult)
        Shizuku.removeBinderReceivedListener(received)
        Shizuku.removeBinderDeadListener(died)
    }

    private fun permission() = runCatching {
        when {
            !Shizuku.pingBinder() || Shizuku.getVersion() < 13 -> Permission.UNAVAILABLE
            Shizuku.checkSelfPermission() == PackageManager.PERMISSION_GRANTED -> Permission.GRANTED
            Shizuku.shouldShowRequestPermissionRationale() -> Permission.DENIED
            else -> Permission.ASK
        }
    }.getOrDefault(Permission.UNAVAILABLE)

    private fun enabled() = services.enabled(Settings.Secure.getString(
        app.contentResolver, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES
    ).orEmpty())

    fun refresh(graceElapsed: Boolean = false) {
        if (!foreground || closed) return
        handler.removeCallbacks(retry)
        val connected = KeyCaptureService.capture.connected
        if (connection != null) return status(connected, recovery.automatic, BUSY)
        val enabled = runCatching { enabled() }.getOrNull()
            ?: return status(connected, recovery.automatic, FAILED)
        val step = recovery.next(foreground, enabled, connected, permission(), graceElapsed)
        val code = when (step) {
            Step.ASK -> {
                runCatching { Shizuku.requestPermission(REQUEST) }.onFailure {
                    recovery.permissionResult(false)
                    return refresh()
                }
                BUSY
            }
            Step.PROMPT -> BUSY
            Step.ENABLE, Step.REPAIR -> {
                if (step == Step.REPAIR) lastRepair = SystemClock.elapsedRealtime()
                status(connected, recovery.automatic, BUSY)
                val attempt = Attempt(step == Step.REPAIR)
                connection = attempt
                attempt.start()
                return
            }
            Step.WAIT -> {
                val cooldown = lastRepair?.let { it + 60_000L - SystemClock.elapsedRealtime() }
                handler.postDelayed(retry, maxOf(5_000L, cooldown ?: 0L))
                WAIT
            }
            Step.DENIED -> DENIED
            Step.UNAVAILABLE -> UNAVAILABLE
            Step.FAILED -> FAILED
            Step.IDLE -> if (enabled && !connected) DISCONNECTED else IDLE
        }
        status(connected, recovery.automatic, code)
    }

    private inner class Attempt(private val repair: Boolean) : ServiceConnection {
        private val args = Shizuku.UserServiceArgs(ComponentName(app, KeyboardAccessService::class.java))
            .daemon(false).processNameSuffix("keyboard").version(1)
        private val timeout = Runnable { finish(false) }
        private var running = false

        fun start() {
            handler.postDelayed(timeout, 10_000L)
            runCatching { Shizuku.bindUserService(args, this) }.onFailure { finish(false) }
        }

        override fun onServiceConnected(name: ComponentName, service: IBinder) {
            if (connection !== this || running) return
            if (!foreground || permission() != Permission.GRANTED) return finish(false)
            if (repair && KeyCaptureService.capture.connected) return finish(true)
            running = true
            handler.removeCallbacks(timeout)
            Thread({
                val success = runCatching {
                    IKeyboardAccess.Stub.asInterface(service).enable(repair)
                }.getOrDefault(false)
                handler.post { finish(success) }
            }, "keyboard-access").start()
        }

        override fun onServiceDisconnected(name: ComponentName) = finish(false)

        // Finish both writes of an in-flight rebind before destroying the helper.
        fun cancelPending() {
            if (!running) finish(false)
        }

        fun finish(success: Boolean) {
            if (connection !== this) return
            connection = null
            handler.removeCallbacks(timeout)
            runCatching { Shizuku.unbindUserService(args, this, true) }
            recovery.complete(success)
            refresh()
        }
    }

    private companion object {
        const val REQUEST = 7214
        const val IDLE = 0
        const val BUSY = 1
        const val WAIT = 2
        const val UNAVAILABLE = 3
        const val DENIED = 4
        const val FAILED = 5
        const val DISCONNECTED = 6
    }
}
