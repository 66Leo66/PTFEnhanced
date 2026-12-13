package io.unom.punktfunk.custom

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.AccessibilityServiceInfo
import android.content.Intent
import android.view.KeyEvent
import android.view.accessibility.AccessibilityEvent

/** Only a focused, resumed stream may filter hardware keys, including after a rebind. */
class KeyCaptureService : AccessibilityService() {
    companion object {
        internal val capture = CaptureFocus<KeyCaptureService, KeyEvent> { service, active ->
            service.applyFilter(active)
        }
    }

    private fun applyFilter(active: Boolean) {
        val info = checkNotNull(serviceInfo) { "read keyboard service binding" }
        val mask = AccessibilityServiceInfo.FLAG_REQUEST_FILTER_KEY_EVENTS
        val flags = if (active) info.flags or mask else info.flags and mask.inv()
        if (flags != info.flags) {
            info.flags = flags
            serviceInfo = info
        }
    }

    override fun onServiceConnected() {
        super.onServiceConnected()
        capture.connect(this)
    }

    override fun onKeyEvent(event: KeyEvent) = capture.dispatch(this, event)

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {}

    override fun onInterrupt() {}

    override fun onUnbind(intent: Intent?): Boolean {
        capture.disconnect(this)
        return super.onUnbind(intent)
    }

    override fun onDestroy() {
        capture.disconnect(this)
        super.onDestroy()
    }
}
