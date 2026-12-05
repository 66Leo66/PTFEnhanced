package io.unom.punktfunk.custom

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.AccessibilityServiceInfo
import android.view.KeyEvent
import android.view.accessibility.AccessibilityEvent

/**
 * Intercepts external hardware keyboard chords (`Alt+Tab`, `Win/Meta`, `Esc`, language switch)
 * strictly while a streaming session holds foreground focus, preventing Android system policy from
 * stealing desktop shortcuts. Never captures key events outside an active stream.
 */
class KeyCaptureService : AccessibilityService() {

    companion object {
        @Volatile
        private var instance: KeyCaptureService? = null

        @Volatile
        var onStreamKeyEvent: ((KeyEvent) -> Boolean)? = null

        fun isConnected(): Boolean = instance != null

        /** Dynamically toggle `FLAG_REQUEST_FILTER_KEY_EVENTS` only while streaming is foreground. */
        fun setStreamingFocus(active: Boolean) {
            val svc = instance ?: return
            val info = svc.serviceInfo ?: return
            val want = if (active) {
                info.flags or AccessibilityServiceInfo.FLAG_REQUEST_FILTER_KEY_EVENTS
            } else {
                info.flags and AccessibilityServiceInfo.FLAG_REQUEST_FILTER_KEY_EVENTS.inv()
            }
            if (info.flags != want) {
                info.flags = want
                svc.serviceInfo = info
            }
        }
    }

    override fun onServiceConnected() {
        super.onServiceConnected()
        instance = this
        // Start passive until a stream enters the foreground.
        setStreamingFocus(false)
    }

    override fun onKeyEvent(event: KeyEvent): Boolean {
        val handler = onStreamKeyEvent ?: return false
        return handler(event)
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {
        // No accessibility event inspection needed.
    }

    override fun onInterrupt() {}

    override fun onDestroy() {
        if (instance === this) {
            instance = null
        }
        super.onDestroy()
    }
}
