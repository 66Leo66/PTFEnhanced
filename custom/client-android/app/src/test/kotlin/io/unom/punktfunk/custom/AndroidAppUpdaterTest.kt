package io.unom.punktfunk.custom

import org.junit.Assert.assertFalse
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
    }
}
