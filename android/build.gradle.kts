plugins {
    id("com.android.application") version "8.2.2" apply false
    id("org.jetbrains.kotlin.android") version "1.9.22" apply false
    // Renders the layouts on the JVM, so a broken screen is caught without a device.
    id("app.cash.paparazzi") version "1.3.5" apply false
}
