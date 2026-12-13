package io.unom.punktfunk.custom

import android.content.Context
import android.os.Binder
import android.provider.Settings
import java.util.concurrent.TimeUnit
import kotlin.system.exitProcess

/** Shizuku creates this short-lived helper with the requesting package's user context. */
class KeyboardAccessService(context: Context) : IKeyboardAccess.Stub() {
    private val appUid = context.applicationInfo.uid
    private val services = KeyboardServices(context.packageName)

    @Synchronized
    override fun enable(repairOnly: Boolean): Boolean {
        if (Binder.getCallingUid() != appUid) return false
        return runCatching {
            services.enable(
                repairOnly,
                read = { settings("get").let { if (it == "null") "" else it } },
                write = { settings("put", it).isEmpty() },
                settle = { Thread.sleep(300L) }
            )
        }.getOrDefault(false)
    }

    // The user-service context has no working content resolver. Each Android user owns 100000 UIDs.
    private fun settings(operation: String, vararg value: String): String {
        val process = ProcessBuilder(
            "/system/bin/settings", "--user", (appUid / 100000).toString(),
            operation, "secure", Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES, *value
        ).redirectErrorStream(true).start()
        try {
            check(process.waitFor(2, TimeUnit.SECONDS) && process.exitValue() == 0)
            val output = process.inputStream.bufferedReader().use { it.readText().trimEnd('\n', '\r') }
            check(output.isEmpty() || output == "null" ||
                output.split(':').all { it.isEmpty() || ('/' in it && it.none(Char::isWhitespace)) })
            return output
        } finally {
            process.destroy()
        }
    }

    override fun destroy() = exitProcess(0)
}
