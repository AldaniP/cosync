package com.cosync.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The shared UI state: what the service writes and the activity reads.
 *
 * It has no Android dependency, so it runs as a plain JVM test - no
 * Robolectric and no emulator are needed.
 */
class CoSyncStatusTest {
    private fun notification(
        id: String,
        device: String = "aaaa",
    ) = NotificationRow(
        deviceId = device,
        id = id,
        app = "WhatsApp",
        title = "title",
        text = "text",
        time = 0L,
        canReply = true,
    )

    @Test
    fun `a connected peer is listed and removed on disconnect`() {
        CoSyncStatus.peerConnected("test-peer", "Phone")
        assertTrue(CoSyncStatus.state.peers.any { it.first == "test-peer" })

        CoSyncStatus.peerDisconnected("test-peer")
        assertFalse(CoSyncStatus.state.peers.any { it.first == "test-peer" })
    }

    @Test
    fun `a notification is stored once per id and device`() {
        CoSyncStatus.notificationReceived(notification("same-id"))
        CoSyncStatus.notificationReceived(notification("same-id"))

        val matching =
            CoSyncStatus.state.notifications.count {
                it.id == "same-id" && it.deviceId == "aaaa"
            }
        assertEquals(1, matching)
    }

    @Test
    fun `the newest notification comes first`() {
        CoSyncStatus.notificationReceived(notification("older"))
        CoSyncStatus.notificationReceived(notification("newer"))

        val newer = CoSyncStatus.state.notifications.indexOfFirst { it.id == "newer" }
        val older = CoSyncStatus.state.notifications.indexOfFirst { it.id == "older" }
        assertTrue(newer < older)
    }

    @Test
    fun `a dismissed notification is removed`() {
        CoSyncStatus.notificationReceived(notification("to-dismiss"))
        CoSyncStatus.notificationDismissed("aaaa", "to-dismiss")

        assertFalse(CoSyncStatus.state.notifications.any { it.id == "to-dismiss" })
    }

    @Test
    fun `the history keeps only the last ten entries`() {
        repeat(12) { CoSyncStatus.historyEntry("entry-$it") }

        assertEquals(10, CoSyncStatus.state.history.size)
        assertEquals("entry-11", CoSyncStatus.state.history.first())
    }

    @Test
    fun `the device list replaces the previous one`() {
        CoSyncStatus.devices(listOf(DeviceRow("id-1", "One", "phone", true, true)))
        assertEquals(1, CoSyncStatus.state.devices.size)

        CoSyncStatus.devices(listOf(DeviceRow("id-2", "Two", "laptop", false, true)))
        assertEquals(listOf("id-2"), CoSyncStatus.state.devices.map { it.deviceId })
    }
}
