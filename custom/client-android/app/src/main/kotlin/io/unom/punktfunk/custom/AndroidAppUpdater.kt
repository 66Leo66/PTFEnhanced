package io.unom.punktfunk.custom

import android.content.Context
import android.os.Build
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

/**
 * Checks GitHub Releases (`66Leo66/PTFEnhanced`) for newer arm64-v8a APKs, downloads with
 * streaming progress and SHA-256 verification against `SHA256SUMS.txt`, and hands the verified
 * APK file to the Activity for Android package installation via `FileProvider`.
 */
class AndroidAppUpdater(
    private val context: Context,
    private val currentVersion: String,
    private val onState: (
        phase: Int,
        latestVersion: String,
        notesUrl: String,
        downloadPct: Int,
        detail: String
    ) -> Unit
) {
    companion object {
        const val RELEASE_API_URL =
            "https://api.github.com/repos/66Leo66/PTFEnhanced/releases/latest"
        private const val APK_PREFIX = "ptfenhanced-android-arm64-v8a-"
        private const val MAX_REDIRECTS = 6

        const val PHASE_IDLE = 0
        const val PHASE_CHECKING = 1
        const val PHASE_UP_TO_DATE = 2
        const val PHASE_AVAILABLE = 3
        const val PHASE_DOWNLOADING = 4
        const val PHASE_VERIFYING = 5
        const val PHASE_READY_TO_INSTALL = 6
        const val PHASE_PERMISSION_NEEDED = 7
        const val PHASE_ERROR = 8

        private data class ParsedVersion(
            val major: Long,
            val minor: Long,
            val patch: Long,
            val ptfRev: Long?
        )

        private fun parseVersion(raw: String): ParsedVersion? {
            val s = raw.trim().removePrefix("v").removePrefix("V")
            val dash = s.indexOf('-')
            val core = if (dash >= 0) s.substring(0, dash) else s
            val suffix = if (dash >= 0) s.substring(dash + 1) else null
            val parts = core.split('.')
            if (parts.size != 3) return null
            val major = parts[0].toLongOrNull() ?: return null
            val minor = parts[1].toLongOrNull() ?: return null
            val patch = parts[2].toLongOrNull() ?: return null
            val ptfRev = suffix?.lowercase()?.let { lower ->
                if (!lower.startsWith("ptfenhanced")) {
                    null
                } else {
                    val rest = lower.removePrefix("ptfenhanced")
                    when {
                        rest.isEmpty() -> 0L
                        rest.startsWith('.') -> {
                            val digits = rest.substring(1).takeWhile { it.isDigit() }
                            digits.toLongOrNull()
                        }
                        else -> null
                    }
                }
            }
            return ParsedVersion(major, minor, patch, ptfRev)
        }

        fun isPtfVersionNewer(candidate: String, current: String): Boolean {
            val c = parseVersion(candidate) ?: return false
            val k = parseVersion(current) ?: return false
            if (c.major != k.major) return c.major > k.major
            if (c.minor != k.minor) return c.minor > k.minor
            if (c.patch != k.patch) return c.patch > k.patch
            return when {
                c.ptfRev != null && k.ptfRev != null -> c.ptfRev > k.ptfRev
                c.ptfRev != null && k.ptfRev == null -> true
                else -> false
            }
        }

        fun parseSha256Entry(sumsText: String, filename: String): String? {
            for (rawLine in sumsText.lineSequence()) {
                val line = rawLine.trim()
                if (line.isEmpty()) continue
                val parts = line.split(Regex("\\s+"), limit = 2)
                if (parts.size < 2) continue
                val hash = parts[0].trim()
                val rawName = parts[1].trim().removePrefix("*")
                val baseName = rawName.substringAfterLast('/').substringAfterLast('\\')
                if (hash.length == 64 &&
                    hash.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' } &&
                    baseName.equals(filename, ignoreCase = true)
                ) {
                    return hash.lowercase()
                }
            }
            return null
        }
    }

    private data class ReleaseCandidate(
        val version: String,
        val notesUrl: String,
        val apkName: String,
        val apkUrl: String,
        val sha256Url: String?
    )

    private val executor: ExecutorService = Executors.newSingleThreadExecutor()
    private val userAgent = "PTFEnhanced-Android/${currentVersion.ifBlank { "dev" }}"

    @Volatile
    private var busy = false

    @Volatile
    private var candidate: ReleaseCandidate? = null

    @Volatile
    private var downloadedApk: File? = null

    fun checkForUpdate() {
        if (busy) return
        busy = true
        onState(PHASE_CHECKING, "", "", 0, "")
        executor.execute {
            try {
                val jsonText = fetchText(
                    RELEASE_API_URL,
                    extraHeaders = mapOf(
                        "Accept" to "application/vnd.github+json",
                        "X-GitHub-Api-Version" to "2022-11-28"
                    )
                )
                val obj = JSONObject(jsonText)
                val rawTag = obj.optString("tag_name", "").trim()
                val latestVersion = rawTag.removePrefix("v").removePrefix("V")
                val notesUrl = obj.optString("html_url", "").trim()
                if (latestVersion.isEmpty()) {
                    onState(PHASE_ERROR, "", notesUrl, 0, "GitHub release tag_name is empty.")
                    return@execute
                }

                val assets = obj.optJSONArray("assets")
                var apkName: String? = null
                var apkUrl: String? = null
                var shaUrl: String? = null
                if (assets != null) {
                    for (i in 0 until assets.length()) {
                        val a = assets.optJSONObject(i) ?: continue
                        val name = a.optString("name", "").trim()
                        val url = a.optString("browser_download_url", "").trim()
                        if (!url.startsWith("https://")) continue
                        if (name.startsWith(APK_PREFIX, ignoreCase = true) &&
                            name.endsWith(".apk", ignoreCase = true)
                        ) {
                            apkName = name
                            apkUrl = url
                        } else if (name.equals("SHA256SUMS.txt", ignoreCase = true)) {
                            shaUrl = url
                        }
                    }
                }

                if (!isPtfVersionNewer(latestVersion, currentVersion)) {
                    candidate = null
                    onState(PHASE_UP_TO_DATE, latestVersion, notesUrl, 0, "")
                    return@execute
                }

                if (apkName == null || apkUrl == null) {
                    onState(
                        PHASE_ERROR,
                        latestVersion,
                        notesUrl,
                        0,
                        "Release v$latestVersion does not include an arm64-v8a APK asset yet."
                    )
                    return@execute
                }

                val prev = candidate
                if (prev == null || prev.apkName != apkName) {
                    downloadedApk = null
                }
                candidate = ReleaseCandidate(
                    version = latestVersion,
                    notesUrl = notesUrl,
                    apkName = apkName,
                    apkUrl = apkUrl,
                    sha256Url = shaUrl
                )
                onState(PHASE_AVAILABLE, latestVersion, notesUrl, 0, "")
            } catch (t: Throwable) {
                val msg = t.message?.take(220)?.ifBlank { null } ?: t.javaClass.simpleName
                onState(PHASE_ERROR, "", "", 0, msg)
            } finally {
                busy = false
            }
        }
    }

    fun downloadAndInstall(
        requestUnknownSourcesPermission: () -> Unit,
        launchInstaller: (File) -> Unit
    ) {
        val cand = candidate
        if (cand == null) {
            checkForUpdate()
            return
        }
        if (busy) return

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
            !context.packageManager.canRequestPackageInstalls()
        ) {
            onState(PHASE_PERMISSION_NEEDED, cand.version, cand.notesUrl, 0, "")
            requestUnknownSourcesPermission()
            return
        }

        val existing = downloadedApk
        if (existing != null && existing.isFile && existing.name == cand.apkName && existing.length() > 0L) {
            onState(PHASE_READY_TO_INSTALL, cand.version, cand.notesUrl, 100, "")
            launchInstaller(existing)
            return
        }

        busy = true
        onState(PHASE_DOWNLOADING, cand.version, cand.notesUrl, 0, "")
        executor.execute {
            val updatesDir = File(context.cacheDir, "updates").apply { mkdirs() }
            val partFile = File(updatesDir, "${cand.apkName}.part")
            val finalFile = File(updatesDir, cand.apkName)
            try {
                if (partFile.exists()) partFile.delete()

                val conn = openHttpsFollowingRedirects(cand.apkUrl, emptyMap())
                val actualSha256: String
                try {
                    val total = conn.contentLengthLong
                    val md = MessageDigest.getInstance("SHA-256")
                    var received = 0L
                    var lastPct = -1
                    conn.inputStream.use { input ->
                        FileOutputStream(partFile).use { output ->
                            val buf = ByteArray(64 * 1024)
                            while (true) {
                                val n = input.read(buf)
                                if (n <= 0) break
                                output.write(buf, 0, n)
                                md.update(buf, 0, n)
                                received += n
                                val pct = if (total > 0L) {
                                    ((received * 100L) / total).toInt().coerceIn(0, 100)
                                } else {
                                    0
                                }
                                if (pct != lastPct) {
                                    lastPct = pct
                                    onState(PHASE_DOWNLOADING, cand.version, cand.notesUrl, pct, "")
                                }
                            }
                            output.fd.sync()
                        }
                    }
                    if (total > 0L && received != total) {
                        throw IllegalStateException("APK download truncated ($received of $total bytes)")
                    }
                    actualSha256 = md.digest().joinToString("") { "%02x".format(it) }
                } finally {
                    conn.disconnect()
                }

                onState(PHASE_VERIFYING, cand.version, cand.notesUrl, 100, "")
                val sumsUrl = cand.sha256Url
                if (sumsUrl != null) {
                    val sumsText = fetchText(sumsUrl, emptyMap())
                    val expected = parseSha256Entry(sumsText, cand.apkName)
                        ?: throw IllegalStateException("SHA256SUMS.txt does not list ${cand.apkName}")
                    if (!actualSha256.equals(expected, ignoreCase = true)) {
                        partFile.delete()
                        throw IllegalStateException("APK SHA-256 verification failed.")
                    }
                }

                // Clear older cached APKs before activating the newly verified one.
                updatesDir.listFiles()?.forEach { f ->
                    if (f != partFile && f.isFile) {
                        f.delete()
                    }
                }
                if (finalFile.exists()) finalFile.delete()
                if (!partFile.renameTo(finalFile)) {
                    throw IllegalStateException("Couldn't finalize downloaded APK file.")
                }

                downloadedApk = finalFile
                onState(PHASE_READY_TO_INSTALL, cand.version, cand.notesUrl, 100, "")
                launchInstaller(finalFile)
            } catch (t: Throwable) {
                partFile.delete()
                val msg = t.message?.take(220)?.ifBlank { null } ?: t.javaClass.simpleName
                onState(PHASE_ERROR, cand.version, cand.notesUrl, 0, msg)
            } finally {
                busy = false
            }
        }
    }

    fun shutdown() {
        executor.shutdownNow()
    }

    private fun fetchText(url: String, extraHeaders: Map<String, String>): String {
        val conn = openHttpsFollowingRedirects(url, extraHeaders)
        try {
            return conn.inputStream.bufferedReader().use { it.readText() }
        } finally {
            conn.disconnect()
        }
    }

    private fun openHttpsFollowingRedirects(
        initialUrl: String,
        extraHeaders: Map<String, String>
    ): HttpURLConnection {
        var current = initialUrl
        for (hop in 0..MAX_REDIRECTS) {
            if (!current.startsWith("https://")) {
                throw IllegalArgumentException("Refusing non-HTTPS update URL.")
            }
            val conn = (URL(current).openConnection() as HttpURLConnection).apply {
                instanceFollowRedirects = false
                connectTimeout = 15_000
                readTimeout = 30_000
                requestMethod = "GET"
                setRequestProperty("User-Agent", userAgent)
                for ((k, v) in extraHeaders) {
                    setRequestProperty(k, v)
                }
            }
            val code = conn.responseCode
            if (code in 300..399) {
                val loc = conn.getHeaderField("Location")
                conn.disconnect()
                if (loc.isNullOrBlank()) {
                    throw IllegalStateException("HTTP $code redirect without Location header")
                }
                current = URL(URL(current), loc).toString()
                continue
            }
            if (code !in 200..299) {
                conn.disconnect()
                throw IllegalStateException("Server returned HTTP $code")
            }
            return conn
        }
        throw IllegalStateException("Too many HTTP redirects while downloading update.")
    }
}
