package com.cosync.android

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The version comparison of the in-app updater.
 *
 * `isVersionNewer` is pure Kotlin, so a plain JVM test covers it without
 * Android or Robolectric.
 */
class UpdateManagerTest {
    @Test
    fun `a newer patch version wins`() {
        assertTrue(UpdateManager.isVersionNewer("0.3.10", "0.3.9"))
        assertFalse(UpdateManager.isVersionNewer("0.3.9", "0.3.10"))
    }

    @Test
    fun `a release beats its prerelease`() {
        assertTrue(UpdateManager.isVersionNewer("1.0.0", "1.0.0-rc1"))
        assertFalse(UpdateManager.isVersionNewer("1.0.0-rc1", "1.0.0"))
    }

    @Test
    fun `prereleases are ordered`() {
        assertTrue(UpdateManager.isVersionNewer("1.0.0-rc2", "1.0.0-rc1"))
        assertFalse(UpdateManager.isVersionNewer("1.0.0-rc1", "1.0.0-rc2"))
    }

    @Test
    fun `build metadata does not count`() {
        assertFalse(UpdateManager.isVersionNewer("1.2.3+build5", "1.2.3"))
        assertTrue(UpdateManager.isVersionNewer("1.2.4+build1", "1.2.3+build9"))
    }

    @Test
    fun `the same version is not newer`() {
        assertFalse(UpdateManager.isVersionNewer("0.3.9", "0.3.9"))
        assertFalse(UpdateManager.isVersionNewer("v0.3.9", "0.3.9"))
    }
}
