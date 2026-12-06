package io.unom.punktfunk.custom

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.util.Log
import io.unom.punktfunk.kit.NativeBridge

/**
 * Bidirectional text clipboard sync for an active PTFEnhanced Android stream.
 * Announces local copies lazily (`nativeClipOfferText`), serves them on `fetch:`, and pulls
 * host offers into Android's clipboard with a loop guard and secret-clip filter.
 */
class CustomClipboardSync(
    private val context: Context,
    private val handle: Long,
) {
    private val main = Handler(Looper.getMainLooper())
    private val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager

    @Volatile
    private var running = false
    private var seq = 0
    private var lastOffered: String? = null
    private var lastFromHost: String? = null
    private var pendingFetch = -1
    private var thread: Thread? = null

    private val clipListener = ClipboardManager.OnPrimaryClipChangedListener { offerLocal() }

    fun start() {
        if (running) return
        running = true
        NativeBridge.nativeClipControl(handle, true)
        cm.addPrimaryClipChangedListener(clipListener)
        thread = Thread({ pollLoop() }, "ptfe-clipboard").also { it.start() }
        offerLocal()
    }

    fun stop() {
        if (!running) return
        running = false
        cm.removePrimaryClipChangedListener(clipListener)
        NativeBridge.nativeClipControl(handle, false)
        thread?.join(600)
        thread = null
    }

    private fun offerLocal() {
        if (!running) return
        val text = currentClipText() ?: return
        if (text == lastOffered || text == lastFromHost) return
        lastOffered = text
        seq += 1
        NativeBridge.nativeClipOfferText(handle, seq)
    }

    private fun currentClipText(): String? = runCatching {
        if (isSecretClip(cm.primaryClipDescription)) return@runCatching null
        cm.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)
            ?.coerceToText(context)?.toString()?.takeIf { it.isNotEmpty() }
    }.getOrNull()

    private fun pollLoop() {
        while (running) {
            val ev = NativeBridge.nativeNextClip(handle) ?: continue
            if (ev == "closed") return
            main.post { handleEvent(ev) }
        }
    }

    private fun handleEvent(ev: String) {
        if (!running) return
        val parts = ev.split(":", limit = 3)
        when (parts[0]) {
            "offer" -> {
                val offerSeq = parts.getOrNull(1)?.toIntOrNull() ?: return
                if (parts.getOrNull(2) == "1") {
                    pendingFetch = NativeBridge.nativeClipFetchText(handle, offerSeq)
                }
            }
            "fetch" -> {
                val req = parts.getOrNull(1)?.toIntOrNull() ?: return
                val text = currentClipText()
                if (text != null) {
                    NativeBridge.nativeClipServeText(handle, req, text)
                } else {
                    NativeBridge.nativeClipCancel(handle, req)
                }
            }
            "data" -> {
                val xfer = parts.getOrNull(1)?.toIntOrNull() ?: return
                if (xfer != pendingFetch) return
                pendingFetch = -1
                val text = parts.getOrNull(2)?.takeIf { it.isNotEmpty() } ?: return
                lastFromHost = text
                runCatching { cm.setPrimaryClip(ClipData.newPlainText("PTFEnhanced", text)) }
                    .onFailure { Log.w("CustomClipboardSync", "setPrimaryClip refused", it) }
            }
        }
    }
}

private const val EXTRA_IS_SENSITIVE = "android.content.extra.IS_SENSITIVE"

private fun isSecretClip(description: ClipDescription?): Boolean =
    description?.extras?.getBoolean(EXTRA_IS_SENSITIVE) == true
