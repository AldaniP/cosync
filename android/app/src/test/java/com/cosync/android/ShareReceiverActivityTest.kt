package com.cosync.android

import android.content.Intent
import android.text.SpannableString
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/**
 * The share sheet receiver, started on the JVM by Robolectric.
 *
 * The activity only hands the intent to [CoSyncService], so no JNI is
 * involved: this is the one screen that can be tested without the native
 * library.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ShareReceiverActivityTest {
    /** Starts the activity with a shared text and returns what the service got. */
    private fun startedService(text: CharSequence): Intent {
        val intent =
            Intent(Intent.ACTION_SEND).apply {
                type = "text/plain"
                putExtra(Intent.EXTRA_TEXT, text)
            }

        val activity = Robolectric.buildActivity(ShareReceiverActivity::class.java, intent).setup()
        return shadowOf(activity.get().application).nextStartedService
    }

    @Test
    fun `shared text is handed to the service`() {
        val started = startedService("hello from the share sheet")

        assertEquals(CoSyncService.ACTION_SEND_TEXT, started.action)
        assertEquals(
            "hello from the share sheet",
            started.getStringExtra(CoSyncService.EXTRA_TEXT),
        )
        assertFalse(started.getBooleanExtra(CoSyncService.EXTRA_IS_URL, true))
    }

    @Test
    fun `a shared url is marked as one`() {
        val started = startedService("https://example.com/page")

        assertEquals(CoSyncService.ACTION_SEND_TEXT, started.action)
        assertTrue(started.getBooleanExtra(CoSyncService.EXTRA_IS_URL, false))
    }

    @Test
    fun `a spanned text is converted to a string`() {
        // Many apps send a Spanned, not a String.
        val started = startedService(SpannableString("styled text"))

        assertEquals("styled text", started.getStringExtra(CoSyncService.EXTRA_TEXT))
    }
}
