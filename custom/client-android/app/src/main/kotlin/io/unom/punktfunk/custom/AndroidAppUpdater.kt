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
 * Checks GitHub Releases (`66Leo66/PTFEnhanced`) for newer arm64-v8a APKs without relying on
 * the rate-limited GitHub REST API, downloads with mirror fallback and SHA-256 verification,
 * and hands the verified APK file to the Activity for Android installation via `FileProvider`.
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
        const val REPO = "66Leo66/PTFEnhanced"
        const val STATIC_MANIFEST_URL =
            "https://github.com/$REPO/releases/latest/download/ptfenhanced-release.json"
        const val RELEASES_LATEST_URL = "https://github.com/$REPO/releases/latest"
        const val RELEASE_API_URL = "https://api.github.com/repos/$REPO/releases/latest"
        const val RELEASE_DOWNLOAD_PREFIX = "https://github.com/$REPO/releases/download/"

        val GITHUB_MIRRORS = listOf(
            "https://gh-proxy.com/",
            "https://ghfast.top/",
            "https://hk.gh-proxy.com/"
        )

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

        internal data class ReleaseCandidate(
            val version: String,
            val notesUrl: String,
            val apkName: String?,
            val apkUrl: String?,
            val sha256Url: String?,
            val expectedSha256: String?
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

        fun isValidSha256(hash: String): Boolean =
            hash.length == 64 && hash.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' }

        fun parseSha256Entry(sumsText: String, filename: String): String? {
            for (rawLine in sumsText.lineSequence()) {
                val entry = parseSha256Line(rawLine) ?: continue
                if (entry.first.equals(filename, ignoreCase = true)) {
                    return entry.second
                }
            }
            return null
        }

        private fun parseSha256Line(rawLine: String): Pair<String, String>? {
            val line = rawLine.trim()
            if (line.isEmpty()) return null
            val parts = line.split(Regex("\\s+"), limit = 2)
            if (parts.size < 2) return null
            val hash = parts[0].trim()
            val rawName = parts[1].trim().removePrefix("*")
            val baseName = rawName.substringAfterLast('/').substringAfterLast('\\')
            if (!isValidSha256(hash) || baseName.isEmpty()) return null
            return baseName to hash.lowercase()
        }

        internal fun extractTagFromRedirect(location: String): String? {
            val marker = "/releases/tag/"
            val idx = location.indexOf(marker)
            if (idx < 0) return null
            val rest = location.substring(idx + marker.length)
            val tag = rest.takeWhile { it != '?' && it != '#' && it != '/' }.trim()
            return if (tag.isEmpty() || tag.length > 64) null else tag
        }

        internal fun parseTagAndSums(tag: String, sumsText: String): ReleaseCandidate {
            val cleanTag = tag.trim()
            val version = cleanTag.removePrefix("v").removePrefix("V")
            val notesUrl = "https://github.com/$REPO/releases/tag/$cleanTag"
            var apkName: String? = null
            var apkSha: String? = null
            for (rawLine in sumsText.lineSequence()) {
                val (name, hash) = parseSha256Line(rawLine) ?: continue
                if (name.startsWith(APK_PREFIX, ignoreCase = true) &&
                    name.endsWith(".apk", ignoreCase = true)
                ) {
                    apkName = name
                    apkSha = hash
                    break
                }
            }
            val apkUrl = apkName?.let { "$RELEASE_DOWNLOAD_PREFIX$cleanTag/$it" }
            val shaUrl = "$RELEASE_DOWNLOAD_PREFIX$cleanTag/SHA256SUMS.txt"
            return ReleaseCandidate(
                version = version,
                notesUrl = notesUrl,
                apkName = apkName,
                apkUrl = apkUrl,
                sha256Url = shaUrl,
                expectedSha256 = apkSha
            )
        }

        internal fun downloadCandidates(
            directUrl: String,
            mirrors: List<String> = GITHUB_MIRRORS
        ): List<String> {
            val urls = mutableListOf(directUrl)
            if (directUrl.startsWith(RELEASE_DOWNLOAD_PREFIX)) {
                for (mirror in mirrors) {
                    urls.add(mirror + directUrl)
                }
            }
            return urls
        }
    }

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
                val found = resolveLatestRelease()
                if (found.version.isEmpty()) {
                    onState(PHASE_ERROR, "", found.notesUrl, 0, "GitHub release tag is empty.")
                    return@execute
                }

                if (!isPtfVersionNewer(found.version, currentVersion)) {
                    candidate = null
                    onState(PHASE_UP_TO_DATE, found.version, found.notesUrl, 0, "")
                    return@execute
                }

                if (found.apkName == null || found.apkUrl == null) {
                    onState(
                        PHASE_ERROR,
                        found.version,
                        found.notesUrl,
                        0,
                        "Release v${found.version} does not include an arm64-v8a APK asset yet."
                    )
                    return@execute
                }

                val prev = candidate
                if (prev == null || prev.apkName != found.apkName) {
                    downloadedApk = null
                }
                candidate = found
                onState(PHASE_AVAILABLE, found.version, found.notesUrl, 0, "")
            } catch (t: Throwable) {
                val msg = t.message?.take(220)?.ifBlank { null } ?: t.javaClass.simpleName
                onState(PHASE_ERROR, "", "", 0, msg)
            } finally {
                busy = false
            }
        }
    }

    private fun resolveLatestRelease(): ReleaseCandidate {
        val errors = mutableListOf<String>()

        // 1. Direct static manifest on github.com (avoids api.github.com 60/hr 403 rate limit).
        try {
            return parseReleaseJson(fetchText(STATIC_MANIFEST_URL, emptyMap()))
        } catch (t: Throwable) {
            errors.add("static manifest: ${shortError(t)}")
        }

        // 2. Direct github.com/releases/latest redirect + SHA256SUMS.txt (works on older releases).
        try {
            return fetchViaLatestRedirect()
        } catch (t: Throwable) {
            errors.add("latest redirect: ${shortError(t)}")
        }

        // 3. GitHub REST API fallback.
        try {
            val jsonText = fetchText(
                RELEASE_API_URL,
                extraHeaders = mapOf(
                    "Accept" to "application/vnd.github+json",
                    "X-GitHub-Api-Version" to "2022-11-28"
                )
            )
            return parseReleaseJson(jsonText)
        } catch (t: Throwable) {
            errors.add("GitHub API: ${shortError(t)}")
        }

        // 4. Public GitHub mirrors for static manifest when direct github.com is blocked or 403s.
        for (mirror in GITHUB_MIRRORS) {
            try {
                return parseReleaseJson(fetchText(mirror + STATIC_MANIFEST_URL, emptyMap()))
            } catch (t: Throwable) {
                errors.add("$mirror: ${shortError(t)}")
            }
        }

        throw IllegalStateException(errors.joinToString("; "))
    }

    private fun fetchViaLatestRedirect(): ReleaseCandidate {
        val conn = (URL(RELEASES_LATEST_URL).openConnection() as HttpURLConnection).apply {
            instanceFollowRedirects = false
            connectTimeout = 12_000
            readTimeout = 20_000
            requestMethod = "GET"
            setRequestProperty("User-Agent", userAgent)
        }
        val location = try {
            val code = conn.responseCode
            if (code !in 300..399) {
                throw IllegalStateException("HTTP $code")
            }
            conn.getHeaderField("Location")
                ?: throw IllegalStateException("missing Location header")
        } finally {
            conn.disconnect()
        }
        val tag = extractTagFromRedirect(location)
            ?: throw IllegalStateException("unexpected redirect target")
        val sumsText = fetchText("$RELEASE_DOWNLOAD_PREFIX$tag/SHA256SUMS.txt", emptyMap())
        return parseTagAndSums(tag, sumsText)
    }

    private fun parseReleaseJson(jsonText: String): ReleaseCandidate {
        val obj = JSONObject(jsonText)
        val rawTag = obj.optString("tag_name", "").trim()
        val latestVersion = rawTag.removePrefix("v").removePrefix("V")
        val notesUrl = obj.optString("html_url", "").trim()
            .ifEmpty { "https://github.com/$REPO/releases/tag/$rawTag" }

        val assets = obj.optJSONArray("assets")
        var apkName: String? = null
        var apkUrl: String? = null
        var apkSha: String? = null
        var shaUrl: String? = null
        if (assets != null) {
            for (i in 0 until assets.length()) {
                val a = assets.optJSONObject(i) ?: continue
                val name = a.optString("name", "").trim()
                val rawUrl = a.optString("browser_download_url", "").trim()
                val url = if (rawUrl.startsWith("https://")) {
                    rawUrl
                } else if (rawTag.isNotEmpty() && name.isNotEmpty()) {
                    "$RELEASE_DOWNLOAD_PREFIX$rawTag/$name"
                } else {
                    continue
                }
                if (name.startsWith(APK_PREFIX, ignoreCase = true) &&
                    name.endsWith(".apk", ignoreCase = true)
                ) {
                    apkName = name
                    apkUrl = url
                    val embeddedSha = a.optString("sha256", "").trim()
                    if (isValidSha256(embeddedSha)) {
                        apkSha = embeddedSha.lowercase()
                    }
                } else if (name.equals("SHA256SUMS.txt", ignoreCase = true)) {
                    shaUrl = url
                }
            }
        }
        return ReleaseCandidate(
            version = latestVersion,
            notesUrl = notesUrl,
            apkName = apkName,
            apkUrl = apkUrl,
            sha256Url = shaUrl,
            expectedSha256 = apkSha
        )
    }

    fun downloadAndInstall(
        requestUnknownSourcesPermission: () -> Unit,
        launchInstaller: (File) -> Unit
    ) {
        val cand = candidate
        if (cand == null || cand.apkName == null || cand.apkUrl == null) {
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
                val actualSha256 = downloadWithMirrors(cand, partFile)

                onState(PHASE_VERIFYING, cand.version, cand.notesUrl, 100, "")
                val expected = cand.expectedSha256 ?: fetchExpectedSha256(cand)
                if (expected != null && !actualSha256.equals(expected, ignoreCase = true)) {
                    partFile.delete()
                    throw IllegalStateException("APK SHA-256 verification failed.")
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

    private fun downloadWithMirrors(cand: ReleaseCandidate, partFile: File): String {
        val urls = downloadCandidates(cand.apkUrl!!)
        var lastError: Throwable? = null
        for (url in urls) {
            if (partFile.exists()) partFile.delete()
            try {
                return downloadSingle(url, cand, partFile)
            } catch (t: Throwable) {
                lastError = t
            }
        }
        throw lastError ?: IllegalStateException("APK download failed")
    }

    private fun downloadSingle(url: String, cand: ReleaseCandidate, partFile: File): String {
        val conn = openHttpsFollowingRedirects(url, emptyMap())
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
            return md.digest().joinToString("") { "%02x".format(it) }
        } finally {
            conn.disconnect()
        }
    }

    private fun fetchExpectedSha256(cand: ReleaseCandidate): String? {
        val sumsUrl = cand.sha256Url ?: return null
        val apkName = cand.apkName ?: return null
        var lastError: Throwable? = null
        for (url in downloadCandidates(sumsUrl)) {
            try {
                val sumsText = fetchText(url, emptyMap())
                return parseSha256Entry(sumsText, apkName)
                    ?: throw IllegalStateException("SHA256SUMS.txt does not list $apkName")
            } catch (t: Throwable) {
                lastError = t
            }
        }
        throw lastError ?: IllegalStateException("Couldn't fetch SHA256SUMS.txt")
    }

    fun shutdown() {
        executor.shutdownNow()
    }

    private fun shortError(t: Throwable): String =
        t.message?.take(80)?.ifBlank { null } ?: t.javaClass.simpleName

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
