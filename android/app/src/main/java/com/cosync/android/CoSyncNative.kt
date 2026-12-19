package com.cosync.android

/**
 * JNI bindings to libcosync_core.so.
 */
object CoSyncNative {
    init {
        System.loadLibrary("cosync_core")
    }

    /**
     * Initialises the CoSync core runtime.
     * @param dataDir App's internal private storage directory (context.filesDir.absolutePath)
     * @param deviceName Name displayed to other devices (e.g. Build.MODEL)
     * @param downloadDir Directory where received files are saved (context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS) or MediaStore target)
     * @param useLan True to allow local network transport, false to force WAN-only
     */
    external fun nativeInit(
        dataDir: String,
        deviceName: String,
        downloadDir: String,
        useLan: Boolean,
    ): Boolean

    /**
     * Returns this device's unique 32-character identity string.
     */
    external fun nativeGetDeviceId(): String

    /**
     * Polls the next pending event from the Rust core.
     * Returns empty string or delimited event string:
     * - "CONNECTED|<deviceId>|<hexName>|<deviceType>"
     * - "DISCONNECTED|<deviceId>"
     * - "PAIRING_NEEDED|<deviceId>|<code>"
     * - "PAIRING_READY|<sas>|<hexPeerName>|<peerId>"
     * - "PAIRING_DONE|<peerId>|<peerName>"
     * - "PAIRING_FAILED|<error>"
     * - "PAIRED|<deviceId>"
     * - "PAIRING_EXPIRED|<deviceId>"
     * - "SHARE_RECEIVED|<kind>|<hexName>|<hexPathOrContent>|<size>"
     * - "SHARE_COMPLETED|<id>"
     * - "SHARE_FAILED|<id>|<error>"
     * - "NOTIFICATION_POSTED|<deviceId>|<hexId>|<pkg>|<app>|<hexTitle>|<hexText>|<timestamp>|<canReply>|<convTitle>"
     * - "NOTIFICATION_DISMISSED|<deviceId>|<hexId>"
     * - "NOTIFICATION_REPLY|<deviceId>|<hexId>|<text>"
     *
     * The notification id, title and text are hex encoded because they can
     * contain '|', the delimiter of these strings (an id is for example
     * "0|com.whatsapp|1|null|10043").
     * - "DEVICES|<count>|<id>|<hexName>|<type>|<connected>|<paired>..."
     * - "FIND_MY_PHONE|<deviceId>"
     * - "PING|<deviceId>|<message>"
     * - "MEDIA_COMMAND|<deviceId>|<command>"
     * - "MEDIA_INFO|<deviceId>|<hexTitle>|<hexArtist>|<playing>|<position>"
     * - "NOTICE|<message>"
     */
    external fun nativePollEvent(): String

    /**
     * Confirms a 6-digit pairing request from a peer.
     */
    external fun nativeConfirmPairing(deviceId: String): Boolean

    /**
     * Rejects a pairing request from a peer.
     */
    external fun nativeRejectPairing(deviceId: String): Boolean

    /**
     * Forgets a device: it is unpinned and disconnected, so it has to be
     * paired again before it can reconnect.
     */
    external fun nativeForgetDevice(deviceId: String): Boolean

    /**
     * Sends clipboard text to a specific peer (or all connected peers if deviceId is empty).
     */
    external fun nativeSendClipboard(
        deviceId: String,
        text: String,
    ): Boolean

    /**
     * Generates a pairing code to show on this device, grouped for reading.
     */
    external fun nativeGeneratePairCode(): String

    /**
     * Starts pairing with a device using a code the user typed.
     *
     * The progress is reported through nativePollEvent:
     * "PAIRING_READY|<sas>|<peerName>|<peerId>", "PAIRING_DONE|<peerId>|<peerName>"
     * or "PAIRING_FAILED|<error>".
     */
    external fun nativeStartPairing(code: String): Boolean

    /**
     * Answers the pairing that is waiting for the user.
     */
    external fun nativeConfirmPairingCode(accept: Boolean): Boolean

    /**
     * Reports this device's battery to every connected peer.
     */
    external fun nativeSendBattery(
        level: Int,
        charging: Boolean,
    ): Boolean

    /**
     * Reports what this device is playing to every connected peer.
     */
    external fun nativeSendMediaInfo(
        title: String,
        artist: String,
        album: String,
        playing: Boolean,
        position: Long,
        duration: Long,
    ): Boolean

    /**
     * Sends a media command to one device.
     */
    external fun nativeSendMediaCommand(
        deviceId: String,
        command: String,
    ): Boolean

    /** Moves the pointer of the peer by a delta. */
    external fun nativeSendInputMove(
        dx: Double,
        dy: Double,
    ): Boolean

    /** Clicks a button on the peer: 0 is left, 1 is right. */
    external fun nativeSendInputClick(button: Int): Boolean

    /** Scrolls on the peer. */
    external fun nativeSendInputScroll(
        dx: Double,
        dy: Double,
    ): Boolean

    /** Types text on the peer. */
    external fun nativeSendInputText(text: String): Boolean

    /**
     * Pings one device, so it shows something.
     */
    external fun nativeSendPing(deviceId: String): Boolean

    /**
     * Sends a local file to a target peer. Returns transfer ID, or empty string on error.
     */
    external fun nativeSendFile(
        deviceId: String,
        filePath: String,
    ): String

    /**
     * Sends text or a URL directly to a target peer.
     */
    external fun nativeSendText(
        deviceId: String,
        text: String,
        isUrl: Boolean,
    ): Boolean

    /**
     * Returns current clipboard text stored in memory from network sync.
     */
    external fun nativeGetClipboardText(): String

    /**
     * Posts an Android notification to connected peers.
     */
    external fun nativePostNotification(
        id: String,
        packageName: String,
        appName: String,
        title: String,
        text: String,
        timestamp: Long,
        canReply: Boolean,
        conversationTitle: String,
    ): Boolean

    /**
     * Sends a dismiss for a notification from Android to connected peers.
     */
    external fun nativeDismissNotification(
        targetDeviceId: String,
        id: String,
    ): Boolean

    /**
     * Sends a reply to an Android notification.
     */
    external fun nativeSendNotificationReply(
        targetDeviceId: String,
        id: String,
        text: String,
    ): Boolean

    /**
     * Shuts down the background node.
     */
    external fun nativeShutdown(): Boolean
}
