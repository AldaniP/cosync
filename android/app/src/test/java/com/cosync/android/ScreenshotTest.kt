package com.cosync.android

import android.view.View
import android.view.ViewGroup
import app.cash.paparazzi.DeviceConfig
import app.cash.paparazzi.Paparazzi
import org.junit.Rule
import org.junit.Test

/**
 * Renders the screens of the app on the JVM, without a device or an emulator.
 *
 * A compiler cannot see a broken layout, a missing style or a colour that
 * makes the text unreadable; a rendered snapshot can. The images land in
 * `app/build/reports/paparazzi/images`.
 */
class ScreenshotTest {
    @get:Rule
    val paparazzi =
        Paparazzi(
            deviceConfig = DeviceConfig.PIXEL_5,
            theme = "Theme.CoSync",
        )

    /** Renders one of the five screens of the main layout. */
    private fun render(screen: Int) {
        val view = paparazzi.inflate<ViewGroup>(R.layout.activity_main)

        val screens =
            listOf(
                R.id.screenHome,
                R.id.screenShare,
                R.id.screenRemote,
                R.id.screenNotif,
                R.id.screenDevices,
            )
        screens.forEachIndexed { index, id ->
            view.findViewById<View>(id).visibility =
                if (index == screen) View.VISIBLE else View.GONE
        }

        paparazzi.snapshot(view)
    }

    @Test
    fun beranda() = render(0)

    @Test
    fun kirim() = render(1)

    @Test
    fun remote() = render(2)

    @Test
    fun notifikasi() = render(3)

    @Test
    fun perangkat() = render(4)
}
