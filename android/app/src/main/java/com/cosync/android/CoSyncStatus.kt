package com.cosync.android

/**
 * The state of the background node, shared between the service and the UI.
 *
 * The service is the only writer and the Activity reads it while it is
 * resumed. Both run in the same process, so a plain object is enough: no
 * binder and no broadcast are needed.
 *
 * The whole state is one immutable value behind a `@Volatile` field, so the
 * reader always sees a consistent snapshot instead of a half-updated list.
 */
/** One device as the device list shows it. */
data class DeviceRow(
    val deviceId: String,
    val name: String,
    val type: String,
    val connected: Boolean,
    val paired: Boolean
)

data class CoSyncState(
    val text: String,
    val peers: List<Pair<String, String>>,
    val pairingDevice: String?,
    val pairingCode: String?,
    /** True when the code comes from a pairing over the relay, not from a LAN link. */
    val codePairing: Boolean,
    /** The devices that are connected or were paired. */
    val devices: List<DeviceRow>,
    /** What the Mac is playing, when it said so. */
    val media: String? = null
)

object CoSyncStatus {

    @Volatile
    var state = CoSyncState(
        text = "Starting node...",
        peers = emptyList(),
        pairingDevice = null,
        pairingCode = null,
        codePairing = false,
        devices = emptyList()
    )
        private set

    @Synchronized
    fun peerConnected(deviceId: String, name: String) {
        val peers = state.peers.filterNot { it.first == deviceId } + (deviceId to name)
        state = state.copy(
            peers = peers,
            text = "Connected to " + peers.joinToString { it.second }
        )
    }

    @Synchronized
    fun peerDisconnected(deviceId: String) {
        val peers = state.peers.filterNot { it.first == deviceId }
        state = state.copy(
            peers = peers,
            text = if (peers.isEmpty()) {
                "Waiting for devices..."
            } else {
                "Connected to " + peers.joinToString { it.second }
            }
        )
    }

    @Synchronized
    fun pairingNeeded(deviceId: String, code: String) {
        state = state.copy(
            text = "Pairing request from $deviceId (code $code)",
            pairingDevice = deviceId,
            pairingCode = code,
            codePairing = false
        )
    }

    /**
     * A pairing over the relay has reached the point where the user has to
     * compare the code.
     */
    @Synchronized
    fun codePairingReady(sas: String, peerName: String) {
        state = state.copy(
            text = "Pairing with $peerName (code $sas)...",
            pairingDevice = peerName,
            pairingCode = sas,
            codePairing = true
        )
    }

    @Synchronized
    fun pairingResolved() {
        state = state.copy(pairingDevice = null, pairingCode = null, codePairing = false)
    }

    @Synchronized
    fun note(message: String) {
        state = state.copy(text = message)
    }

    /** Records what the Mac is playing. */
    @Synchronized
    fun mediaInfo(label: String?) {
        state = state.copy(media = label)
    }

    /** Replaces the device list. */
    @Synchronized
    fun devices(list: List<DeviceRow>) {
        state = state.copy(devices = list)
    }
}
