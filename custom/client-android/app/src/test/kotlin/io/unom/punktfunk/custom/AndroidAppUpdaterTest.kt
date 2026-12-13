package io.unom.punktfunk.custom

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AndroidAppUpdaterTest {
    @Test
    fun currentApkDoesNotOfferItselfAgain() {
        val installed = "0.48.0-ptfenhanced.13"
        assertFalse(AndroidAppUpdater.isPtfVersionNewer("v$installed", installed))
        assertFalse(AndroidAppUpdater.isPtfVersionNewer("v0.48.0-ptfenhanced.8", installed))
        assertTrue(AndroidAppUpdater.isPtfVersionNewer("v0.48.0-ptfenhanced.14", installed))
        assertTrue(AndroidAppUpdater.isPtfVersionNewer("v0.49.0-ptfenhanced", installed))
        assertTrue(AndroidAppUpdater.isPtfVersionNewer("v0.49.0-ptfenhanced.1", "0.49.0-ptfenhanced"))
    }

    @Test
    fun extractsTagFromLatestRedirect() {
        assertEquals(
            "v0.49.0-ptfenhanced.1",
            AndroidAppUpdater.extractTagFromRedirect(
                "https://github.com/66Leo66/PTFEnhanced/releases/tag/v0.49.0-ptfenhanced.1"
            )
        )
        assertNull(AndroidAppUpdater.extractTagFromRedirect("https://github.com/66Leo66/PTFEnhanced/releases"))
    }

    @Test
    fun parsesTagAndSumsIntoApkCandidate() {
        val hex = "a".repeat(64)
        val sums = """
            ${"b".repeat(64)}  ptfenhanced-host-updater-win-x64-0.49.0-ptfenhanced.1.exe
            $hex  ptfenhanced-android-arm64-v8a-0.49.0-ptfenhanced.1.apk
        """.trimIndent()
        val cand = AndroidAppUpdater.parseTagAndSums("v0.49.0-ptfenhanced.1", sums)
        assertEquals("0.49.0-ptfenhanced.1", cand.version)
        assertEquals("ptfenhanced-android-arm64-v8a-0.49.0-ptfenhanced.1.apk", cand.apkName)
        assertEquals(hex, cand.expectedSha256)
        assertEquals(
            "https://github.com/66Leo66/PTFEnhanced/releases/download/v0.49.0-ptfenhanced.1/ptfenhanced-android-arm64-v8a-0.49.0-ptfenhanced.1.apk",
            cand.apkUrl
        )
    }

    @Test
    fun appendsMirrorFallbacksOnlyForReleaseDownloads() {
        val direct = "https://github.com/66Leo66/PTFEnhanced/releases/download/v0.49.0-ptfenhanced.1/ptfenhanced-android-arm64-v8a-0.49.0-ptfenhanced.1.apk"
        val urls = AndroidAppUpdater.downloadCandidates(direct, listOf("https://gh-proxy.com/"))
        assertEquals(listOf(direct, "https://gh-proxy.com/$direct"), urls)

        val other = "https://example.com/app.apk"
        assertEquals(listOf(other), AndroidAppUpdater.downloadCandidates(other, listOf("https://gh-proxy.com/")))
    }
}
