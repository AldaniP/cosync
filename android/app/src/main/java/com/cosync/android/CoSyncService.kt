package com.cosync.android

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.app.admin.DevicePolicyManager
import android.content.ClipData
import android.content.ClipboardManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioAttributes
import android.media.AudioManager
import android.media.MediaMetadata
import android.media.MediaPlayer
import android.media.RingtoneManager
import android.media.session.MediaSessionManager
import android.media.session.PlaybackState
import android.os.BatteryManager
import android.os.Build
import android.os.Environment
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.util.Log
import android.view.KeyEvent
import androidx.core.app.NotificationCompat
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File

/**
 * Background ForegroundService that keeps the CoSync Rust node alive.
 */
class CoSyncService : Service() {
    private val serviceJob = Job()
    private val serviceScope = CoroutineScope(Dispatchers.IO + serviceJob)

    private lateinit var clipboardManager: ClipboardManager

    @Volatile private var isInitialized = false

    @Volatile private var initDeferred = CompletableDeferred<Boolean>()
    private var pollingJob: Job? = null

    @Volatile private var ringPlayer: MediaPlayer? = null

    companion object {
        const val CHANNEL_ID = "cosync_service_channel"
        const val PAIRING_CHANNEL_ID = "cosync_pairing_channel"
        const val NOTIFICATION_ID = 1001
        const val PAIRING_NOTIFICATION_ID = 2001
        const val RING_NOTIFICATION_ID = 2002
        const val ADMIN_NOTIFICATION_ID = 2003

        const val ACTION_START = "com.cosync.android.action.START"
        const val ACTION_STOP = "com.cosync.android.action.STOP"
        const val ACTION_SEND_CLIPBOARD = "com.cosync.android.action.SEND_CLIPBOARD"
        const val ACTION_SEND_TEXT = "com.cosync.android.action.SEND_TEXT"
        const val ACTION_CONFIRM_PAIRING = "com.cosync.android.action.CONFIRM_PAIRING"
        const val ACTION_REJECT_PAIRING = "com.cosync.android.action.REJECT_PAIRING"
        const val ACTION_START_PAIRING = "com.cosync.android.action.START_PAIRING"
        const val ACTION_FORGET_DEVICE = "com.cosync.android.action.FORGET_DEVICE"
        const val ACTION_SEND_FILE = "com.cosync.android.action.SEND_FILE"
        const val ACTION_SEND_PING = "com.cosync.android.action.SEND_PING"
        const val ACTION_STOP_RING = "com.cosync.android.action.STOP_RING"
        const val ACTION_CONFIRM_CODE_PAIRING = "com.cosync.android.action.CONFIRM_CODE_PAIRING"
        const val EXTRA_CLIPBOARD_TEXT = "extra_clipboard_text"
        const val EXTRA_DEVICE_ID = "extra_device_id"
        const val EXTRA_PAIRING_CODE = "extra_pairing_code"
        const val EXTRA_FILE_PATH = "extra_file_path"
        const val EXTRA_ACCEPT = "extra_accept"
        const val EXTRA_TEXT = "extra_text"
        const val EXTRA_IS_URL = "extra_is_url"

        const val TAG = "CoSyncService"

        fun start(context: Context) {
            val intent =
                Intent(context, CoSyncService::class.java).apply {
                    action = ACTION_START
                }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                context.startForegroundService(intent)
            } else {
                context.startService(intent)
            }
        }

        fun sendClipboard(
            context: Context,
            text: String,
        ) {
            val intent =
                Intent(context, CoSyncService::class.java).apply {
                    action = ACTION_SEND_CLIPBOARD
                    putExtra(EXTRA_CLIPBOARD_TEXT, text)
                }
            startSafely(context, intent)
        }

        fun confirmPairing(
            context: Context,
            deviceId: String,
        ) {
            sendDeviceCommand(context, ACTION_CONFIRM_PAIRING, deviceId)
        }

        fun rejectPairing(
            context: Context,
            deviceId: String,
        ) {
            sendDeviceCommand(context, ACTION_REJECT_PAIRING, deviceId)
        }

        /** Starts a pairing over the relay with a code the user typed. */
        fun startPairing(
            context: Context,
            code: String,
        ) {
            val intent =
                Intent(context, CoSyncService::class.java).apply {
                    action = ACTION_START_PAIRING
                    putExtra(EXTRA_PAIRING_CODE, code)
                }
            startSafely(context, intent)
        }

        /** Removes a device, so it has to be paired again. */
        fun forgetDevice(
            context: Context,
            deviceId: String,
        ) {
            sendDeviceCommand(context, ACTION_FORGET_DEVICE, deviceId)
        }

        /** Pings one device. */
        fun sendPing(
            context: Context,
            deviceId: String,
        ) {
            sendDeviceCommand(context, ACTION_SEND_PING, deviceId)
        }

        /** Sends a file to one device, or to every connected device when `deviceId` is empty. */
        fun sendFile(
            context: Context,
            deviceId: String,
            path: String,
        ) {
            val intent =
                Intent(context, CoSyncService::class.java).apply {
                    action = ACTION_SEND_FILE
                    putExtra(EXTRA_DEVICE_ID, deviceId)
                    putExtra(EXTRA_FILE_PATH, path)
                }
            startSafely(context, intent)
        }

        /** Shares text or a URL with every connected device. */
        fun sendText(
            context: Context,
            text: String,
            isUrl: Boolean,
        ) {
            val intent =
                Intent(context, CoSyncService::class.java).apply {
                    action = ACTION_SEND_TEXT
                    putExtra(EXTRA_TEXT, text)
                    putExtra(EXTRA_IS_URL, isUrl)
                }
            startSafely(context, intent)
        }

        /** Answers the code pairing that is waiting for the user. */
        fun confirmCodePairing(
            context: Context,
            accept: Boolean,
        ) {
            val intent =
                Intent(context, CoSyncService::class.java).apply {
                    action = ACTION_CONFIRM_CODE_PAIRING
                    putExtra(EXTRA_ACCEPT, accept)
                }
            startSafely(context, intent)
        }

        private fun sendDeviceCommand(
            context: Context,
            action: String,
            deviceId: String,
        ) {
            val intent =
                Intent(context, CoSyncService::class.java).apply {
                    this.action = action
                    putExtra(EXTRA_DEVICE_ID, deviceId)
                }
            startSafely(context, intent)
        }

        /**
         * Starts the service from any context.
         *
         * From Android 8 the plain `startService` throws when the app is in
         * the background, which is exactly where the tile and the share
         * receiver run. The service goes to the foreground immediately, so
         * `startForegroundService` is the right call.
         */
        private fun startSafely(
            context: Context,
            intent: Intent,
        ) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                context.startForegroundService(intent)
            } else {
                context.startService(intent)
            }
        }
    }

    override fun onCreate() {
        super.onCreate()
        clipboardManager = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        createNotificationChannel()
    }

    override fun onStartCommand(
        intent: Intent?,
        flags: Int,
        startId: Int,
    ): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                stopForeground(true)
                stopSelf()
                return START_NOT_STICKY
            }

            ACTION_CONFIRM_PAIRING -> {
                startInForeground()
                val deviceId = intent.getStringExtra(EXTRA_DEVICE_ID) ?: ""
                if (deviceId.isNotEmpty()) {
                    serviceScope.launch {
                        if (ensureNodeStarted().await()) {
                            CoSyncNative.nativeConfirmPairing(deviceId)
                            val manager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
                            manager.cancel(deviceId, PAIRING_NOTIFICATION_ID)
                        }
                    }
                }
                return START_STICKY
            }

            ACTION_REJECT_PAIRING -> {
                startInForeground()
                val deviceId = intent.getStringExtra(EXTRA_DEVICE_ID) ?: ""
                if (deviceId.isNotEmpty()) {
                    serviceScope.launch {
                        if (ensureNodeStarted().await()) {
                            CoSyncNative.nativeRejectPairing(deviceId)
                            val manager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
                            manager.cancel(deviceId, PAIRING_NOTIFICATION_ID)
                        }
                    }
                }
                return START_STICKY
            }

            ACTION_START_PAIRING -> {
                startInForeground()
                val code = intent.getStringExtra(EXTRA_PAIRING_CODE) ?: ""
                if (code.isNotEmpty()) {
                    serviceScope.launch {
                        if (ensureNodeStarted().await()) {
                            if (!CoSyncNative.nativeStartPairing(code)) {
                                CoSyncStatus.note("A pairing is already running")
                            }
                        }
                    }
                }
                return START_STICKY
            }

            ACTION_FORGET_DEVICE -> {
                startInForeground()
                val deviceId = intent.getStringExtra(EXTRA_DEVICE_ID) ?: ""
                if (deviceId.isNotEmpty()) {
                    serviceScope.launch {
                        if (ensureNodeStarted().await()) {
                            CoSyncNative.nativeForgetDevice(deviceId)
                        }
                    }
                }
                return START_STICKY
            }

            ACTION_STOP_RING -> {
                startInForeground()
                stopRinging()
                return START_STICKY
            }

            ACTION_SEND_PING -> {
                startInForeground()
                val deviceId = intent.getStringExtra(EXTRA_DEVICE_ID) ?: ""
                if (deviceId.isNotEmpty()) {
                    serviceScope.launch {
                        if (ensureNodeStarted().await()) {
                            CoSyncNative.nativeSendPing(deviceId)
                        }
                    }
                }
                return START_STICKY
            }

            ACTION_SEND_FILE -> {
                startInForeground()
                val deviceId = intent.getStringExtra(EXTRA_DEVICE_ID) ?: ""
                val path = intent.getStringExtra(EXTRA_FILE_PATH) ?: ""
                if (path.isNotEmpty()) {
                    serviceScope.launch {
                        if (ensureNodeStarted().await()) {
                            val id = CoSyncNative.nativeSendFile(deviceId, path)
                            if (id.isEmpty()) {
                                showToastNotification("Send failed", "The file could not be sent")
                            } else {
                                showToastNotification("Sending file", "Transfer started")
                            }
                        }
                    }
                }
                return START_STICKY
            }

            ACTION_SEND_TEXT -> {
                startInForeground()
                val text = intent.getStringExtra(EXTRA_TEXT) ?: ""
                val isUrl = intent.getBooleanExtra(EXTRA_IS_URL, false)
                if (text.isNotEmpty()) {
                    serviceScope.launch {
                        if (ensureNodeStarted().await()) {
                            if (!CoSyncNative.nativeSendText("", text, isUrl)) {
                                showToastNotification("Send failed", "No paired devices available")
                            }
                        }
                    }
                }
                return START_STICKY
            }

            ACTION_CONFIRM_CODE_PAIRING -> {
                startInForeground()
                val accept = intent.getBooleanExtra(EXTRA_ACCEPT, false)
                serviceScope.launch {
                    if (ensureNodeStarted().await()) {
                        CoSyncNative.nativeConfirmPairingCode(accept)
                    }
                }
                return START_STICKY
            }

            ACTION_SEND_CLIPBOARD -> {
                startInForeground()
                val text = intent.getStringExtra(EXTRA_CLIPBOARD_TEXT)
                if (!text.isNullOrEmpty()) {
                    serviceScope.launch {
                        if (ensureNodeStarted().await()) {
                            CoSyncNative.nativeSendClipboard("", text)
                        }
                    }
                }
                return START_STICKY
            }

            else -> {
                startInForeground()
                ensureNodeStarted()
            }
        }
        return START_STICKY
    }

    private fun startInForeground() {
        val notification = buildForegroundNotification("CoSync is active")
        startForeground(NOTIFICATION_ID, notification)
    }

    @Synchronized
    private fun ensureNodeStarted(): CompletableDeferred<Boolean> {
        if (isInitialized) {
            return initDeferred
        }
        if (initDeferred.isCompleted) {
            initDeferred = CompletableDeferred()
        }
        val current = initDeferred
        if (pollingJob != null && pollingJob?.isActive == true) {
            return current
        }
        pollingJob =
            serviceScope.launch {
                val dataDir = filesDir.absolutePath
                val deviceName = Build.MODEL ?: "Android Device"
                val externalDownloadDir = getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS)
                val downloadDir = (externalDownloadDir ?: File(filesDir, "downloads")).apply { mkdirs() }.absolutePath

                Log.i(TAG, "Initializing CoSync core: dataDir=$dataDir, name=$deviceName")
                val ok = CoSyncNative.nativeInit(dataDir, deviceName, downloadDir, true)
                isInitialized = ok
                current.complete(ok)
                if (!ok) {
                    Log.e(TAG, "Failed to initialize native CoSync node")
                    return@launch
                }

                val deviceId = CoSyncNative.nativeGetDeviceId()
                Log.i(TAG, "CoSync node running. Device ID: $deviceId")

                startBatteryReporting()
                startMediaReporting()

                // Start polling loop (only one instance per node lifecycle)
                pollEvents()
            }
        return current
    }

    /**
     * Tells the peers what this phone's battery is doing, once a minute.
     *
     * A phone is the device whose battery matters, and the report is a tiny
     * packet, so it simply repeats: a lost one costs nothing.
     */
    private fun startBatteryReporting() {
        serviceScope.launch {
            val filter = IntentFilter(Intent.ACTION_BATTERY_CHANGED)

            while (isActive) {
                try {
                    val manager = getSystemService(Context.BATTERY_SERVICE) as BatteryManager
                    val level =
                        manager
                            .getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY)
                            .coerceIn(0, 100)

                    val sticky = registerReceiver(null, filter)
                    val status = sticky?.getIntExtra(BatteryManager.EXTRA_STATUS, -1) ?: -1
                    val charging =
                        status == BatteryManager.BATTERY_STATUS_CHARGING ||
                            status == BatteryManager.BATTERY_STATUS_FULL

                    CoSyncNative.nativeSendBattery(level, charging)
                } catch (e: Exception) {
                    Log.e(TAG, "could not report the battery", e)
                }

                delay(60_000)
            }
        }
    }

    /**
     * Tells the peers what is playing, so the Mac can show it and control it.
     *
     * The media sessions are read through the notification listener, which
     * is the only way an ordinary app gets access to them. Only a change is
     * sent: the position moves constantly and would flood the link.
     */
    private fun startMediaReporting() {
        serviceScope.launch {
            val manager = getSystemService(Context.MEDIA_SESSION_SERVICE) as MediaSessionManager
            val listener = ComponentName(this@CoSyncService, CoSyncNotificationListener::class.java)
            var last = ""

            while (isActive) {
                try {
                    val session =
                        manager.getActiveSessions(listener).firstOrNull { candidate ->
                            candidate.playbackState?.state == PlaybackState.STATE_PLAYING ||
                                candidate.playbackState?.state == PlaybackState.STATE_PAUSED
                        }

                    if (session != null) {
                        val metadata = session.metadata
                        val title = metadata?.getString(MediaMetadata.METADATA_KEY_TITLE) ?: ""
                        val artist = metadata?.getString(MediaMetadata.METADATA_KEY_ARTIST) ?: ""
                        val album = metadata?.getString(MediaMetadata.METADATA_KEY_ALBUM) ?: ""
                        val playing = session.playbackState?.state == PlaybackState.STATE_PLAYING
                        val position = session.playbackState?.position ?: 0L
                        val duration = metadata?.getLong(MediaMetadata.METADATA_KEY_DURATION) ?: 0L

                        val signature = "$title|$artist|$playing|$duration"
                        if (title.isNotEmpty() && signature != last) {
                            last = signature
                            CoSyncNative.nativeSendMediaInfo(
                                title,
                                artist,
                                album,
                                playing,
                                position,
                                duration,
                            )
                        }
                    }
                } catch (e: SecurityException) {
                    Log.w(TAG, "no access to the media sessions: ${e.message}")
                } catch (e: Exception) {
                    Log.e(TAG, "could not read the media session", e)
                }

                delay(3000)
            }
        }
    }

    private suspend fun pollEvents() {
        while (serviceScope.isActive) {
            val eventStr = CoSyncNative.nativePollEvent()
            if (eventStr.isNotEmpty()) {
                handleEvent(eventStr)
            } else {
                delay(150)
            }
        }
    }

    private fun handleEvent(rawEvent: String) {
        val parts = rawEvent.split("|")
        if (parts.isEmpty()) return

        when (parts[0]) {
            "CLIPBOARD_RECEIVED" -> {
                val text = rawEvent.substringAfter("CLIPBOARD_RECEIVED|")
                serviceScope.launch(Dispatchers.Main) {
                    try {
                        val currentClip =
                            clipboardManager.primaryClip
                                ?.getItemAt(0)
                                ?.coerceToText(this@CoSyncService)
                                ?.toString()
                        if (text.isNotEmpty() && text != currentClip) {
                            clipboardManager.setPrimaryClip(ClipData.newPlainText("CoSync", text))
                            showToastNotification("Clipboard Synced", "Copied text from Mac")
                        }
                    } catch (e: Exception) {
                        Log.e(TAG, "Failed to set clipboard", e)
                    }
                }
            }

            "CONNECTED" -> {
                val deviceId = parts.getOrNull(1) ?: ""
                // The name is hex encoded: it may contain the delimiter.
                val name = hexToString(parts.getOrNull(2) ?: "").ifEmpty { "Device" }
                CoSyncStatus.peerConnected(deviceId, name)
                updateNotification("Connected to $name")
            }

            "DISCONNECTED" -> {
                CoSyncStatus.peerDisconnected(parts.getOrNull(1) ?: "")
                updateNotification("Waiting for devices...")
            }

            "DEVICES" -> {
                val count = parts.getOrNull(1)?.toIntOrNull() ?: 0
                val devices = ArrayList<DeviceRow>(count)
                var index = 2
                // A malformed event stops the parsing but still publishes
                // what was valid, instead of skipping the update entirely.
                while (devices.size < count && index + 4 < parts.size) {
                    val id = parts.getOrNull(index) ?: break
                    val name = hexToString(parts.getOrNull(index + 1) ?: "")
                    val type = parts.getOrNull(index + 2) ?: "unknown"
                    val connected = parts.getOrNull(index + 3) == "1"
                    val paired = parts.getOrNull(index + 4) == "1"
                    devices.add(DeviceRow(id, name, type, connected, paired))
                    index += 5
                }
                CoSyncStatus.devices(devices)
            }

            "LOCK" -> {
                // The flag says whether to lock (1) or leave it unlocked (0).
                if (parts.getOrNull(2) != "0") {
                    lockDevice()
                }
            }

            "MEDIA_INFO" -> {
                // Title and artist are hex encoded: they may contain '|'.
                val title = hexToString(parts.getOrNull(2) ?: "")
                val artist = hexToString(parts.getOrNull(3) ?: "")
                val playing = parts.getOrNull(4) == "true"
                val label =
                    if (title.isEmpty()) {
                        null
                    } else {
                        (if (playing) "▶ " else "⏸ ") + if (artist.isEmpty()) title else "$artist - $title"
                    }
                CoSyncStatus.mediaInfo(label)
            }

            "MEDIA_COMMAND" -> {
                val command = parts.getOrNull(2) ?: return
                val audio = getSystemService(Context.AUDIO_SERVICE) as AudioManager
                val keyCode =
                    when (command) {
                        "next" -> KeyEvent.KEYCODE_MEDIA_NEXT
                        "previous" -> KeyEvent.KEYCODE_MEDIA_PREVIOUS
                        "stop" -> KeyEvent.KEYCODE_MEDIA_STOP
                        "pause" -> KeyEvent.KEYCODE_MEDIA_PAUSE
                        else -> KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE
                    }
                audio.dispatchMediaKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, keyCode))
                audio.dispatchMediaKeyEvent(KeyEvent(KeyEvent.ACTION_UP, keyCode))
            }

            "NOTIFICATION_POSTED" -> {
                val deviceId = parts.getOrNull(1) ?: ""
                // The id is hex encoded: it contains the '|' delimiter.
                val id = hexToString(parts.getOrNull(2) ?: "")
                val app = parts.getOrNull(4) ?: "Device"
                val title = hexToString(parts.getOrNull(5) ?: "")
                val text = hexToString(parts.getOrNull(6) ?: "")
                val time = parts.getOrNull(7)?.toLongOrNull() ?: System.currentTimeMillis()
                val canReply = parts.getOrNull(8) == "1"

                CoSyncStatus.notificationReceived(
                    NotificationRow(deviceId, id, app, title, text, time, canReply),
                )
                showToastNotification("$app: $title", text)
            }

            "NOTIFICATION_DISMISSED" -> {
                val deviceId = parts.getOrNull(1) ?: ""
                val id = hexToString(parts.getOrNull(2) ?: "")
                CoSyncStatus.notificationDismissed(deviceId, id)
            }

            "PING" -> {
                val deviceId = parts.getOrNull(1) ?: ""
                val message = parts.drop(2).joinToString("|").ifEmpty { "Ping!" }
                showToastNotification("Ping from ${deviceId.take(8)}", message)
            }

            "FIND_MY_PHONE" -> {
                val deviceId = parts.getOrNull(1) ?: ""
                ringDevice(deviceId)
            }

            "FIND_MY_PHONE_STOP" -> {
                stopRinging()
            }

            "PAIRING_READY" -> {
                val sas = parts.getOrNull(1) ?: return
                // The peer name is hex encoded: it may contain '|'.
                val name = hexToString(parts.getOrNull(2) ?: "").ifEmpty { "Device" }
                CoSyncStatus.codePairingReady(sas, name)
            }

            "PAIRING_DONE" -> {
                CoSyncStatus.pairingResolved()
                CoSyncStatus.note("Paired with ${parts.getOrNull(2) ?: "device"}")
            }

            "PAIRING_FAILED" -> {
                CoSyncStatus.pairingResolved()
                CoSyncStatus.note("Pairing failed: ${parts.getOrNull(1) ?: "unknown error"}")
            }

            "PAIRING_NEEDED" -> {
                val deviceId = parts.getOrNull(1) ?: return
                val code = parts.getOrNull(2) ?: return
                CoSyncStatus.pairingNeeded(deviceId, code)
                showPairingNotification(deviceId, code)
            }

            "PAIRED" -> {
                CoSyncStatus.pairingResolved()
                updateNotification("Device paired successfully")
            }

            "PAIRING_EXPIRED" -> {
                // The node dropped the prompt, so the dialog goes too.
                CoSyncStatus.pairingResolved()
                CoSyncStatus.note("Pairing request expired")
            }

            "SHARE_RECEIVED" -> {
                val kind = parts.getOrNull(1) ?: "file"
                // Name and payload are hex encoded: both are free text.
                val name = hexToString(parts.getOrNull(2) ?: "item")
                val payload = hexToString(parts.getOrNull(3) ?: "")
                CoSyncStatus.historyEntry("$kind: $name")
                handleShareReceived(kind, name, payload)
            }

            "NOTIFICATION_REPLY" -> {
                // The id is hex encoded: it contains the '|' delimiter.
                val notifKey = hexToString(parts.getOrNull(2) ?: return)
                // Reconstruct replyText in case it contains delimiter characters
                val replyText = parts.drop(3).joinToString("|")
                Log.i(TAG, "Executing remote reply to notification $notifKey")
                val success = CoSyncNotificationListener.replyToNotification(notifKey, replyText)
                if (success) {
                    showToastNotification("CoSync Reply Sent", "Reply dispatched to app")
                } else {
                    Log.w(TAG, "Notification $notifKey not found or does not support remote reply")
                }
            }

            "NOTICE" -> {
                // The notice is free text and may itself contain '|'.
                val notice = rawEvent.substringAfter("NOTICE|")
                Log.i(TAG, "Notice: $notice")
                CoSyncStatus.note(notice)
            }
        }
    }

    private fun handleShareReceived(
        kind: String,
        name: String,
        payload: String,
    ) {
        when (kind) {
            "text", "url" -> {
                // Copy received text/URL to Android clipboard on main thread
                if (payload.isNotEmpty()) {
                    serviceScope.launch(Dispatchers.Main) {
                        try {
                            val clip = ClipData.newPlainText("CoSync", payload)
                            clipboardManager.setPrimaryClip(clip)
                            showToastNotification("Received $kind", "Copied to clipboard: $name")
                        } catch (e: Exception) {
                            Log.e(TAG, "Failed to set clipboard from share", e)
                        }
                    }
                }
            }

            "file" -> {
                // The core writes into the app's private storage, because a
                // modern Android app may not write to the public Downloads
                // folder directly. The file is copied there through
                // MediaStore, into Downloads/cosystem.
                serviceScope.launch(Dispatchers.IO) {
                    val source = File(payload)
                    val saved = saveToPublicDownloads(source, name)
                    if (saved != null) {
                        showToastNotification("File Received", "$name saved to Download/cosystem")
                    } else {
                        showToastNotification("File Received", "$name could not be saved")
                    }
                }
            }
        }
    }

    /**
     * Copies a received file into the public Downloads/cosystem folder.
     *
     * MediaStore is used on Android 10 and later, where an app may not write
     * to the public Downloads folder directly. Older versions write the file
     * itself.
     */
    private fun saveToPublicDownloads(
        source: File,
        displayName: String,
    ): String? {
        if (!source.exists()) {
            return null
        }

        val folder = "cosystem"
        // The name comes from the sending device: only its last component
        // may be used as a file name.
        val rawName = File(displayName).name
        val safeName =
            if (rawName.isEmpty() || rawName == "." || rawName == "..") {
                "received_file"
            } else {
                rawName
            }
        val mime = mimeTypeOf(safeName)

        return try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                val values =
                    android.content.ContentValues().apply {
                        put(android.provider.MediaStore.MediaColumns.DISPLAY_NAME, safeName)
                        put(android.provider.MediaStore.MediaColumns.MIME_TYPE, mime)
                        put(
                            android.provider.MediaStore.MediaColumns.RELATIVE_PATH,
                            Environment.DIRECTORY_DOWNLOADS + "/" + folder,
                        )
                        // The row is hidden from other apps until the copy is done.
                        put(android.provider.MediaStore.MediaColumns.IS_PENDING, 1)
                    }

                val uri =
                    contentResolver.insert(
                        android.provider.MediaStore.Downloads.EXTERNAL_CONTENT_URI,
                        values,
                    ) ?: return null

                try {
                    val out = contentResolver.openOutputStream(uri)
                    if (out == null) {
                        contentResolver.delete(uri, null, null)
                        return null
                    }
                    out.use { stream ->
                        source.inputStream().use { input -> input.copyTo(stream) }
                    }
                } catch (e: Exception) {
                    // No half written row is left behind.
                    contentResolver.delete(uri, null, null)
                    throw e
                }

                values.clear()
                values.put(android.provider.MediaStore.MediaColumns.IS_PENDING, 0)
                contentResolver.update(uri, values, null, null)

                source.delete()
                "Download/$folder/$safeName"
            } else {
                @Suppress("DEPRECATION")
                val dir =
                    File(
                        Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS),
                        folder,
                    ).apply { mkdirs() }

                val destination = File(dir, safeName)
                source.copyTo(destination, overwrite = true)
                source.delete()
                destination.absolutePath
            }
        } catch (e: Exception) {
            Log.e(TAG, "could not save $displayName", e)
            null
        }
    }

    /** The MIME type for a file name. */
    private fun mimeTypeOf(name: String): String =
        when (name.substringAfterLast('.', "").lowercase()) {
            "jpg", "jpeg" -> "image/jpeg"
            "png" -> "image/png"
            "gif" -> "image/gif"
            "webp" -> "image/webp"
            "heic" -> "image/heic"
            "mp4" -> "video/mp4"
            "pdf" -> "application/pdf"
            "txt", "md" -> "text/plain"
            "json" -> "application/json"
            "zip" -> "application/zip"
            else -> "application/octet-stream"
        }

    /** Decodes the hex encoded device name. */
    private fun hexToString(hex: String): String {
        if (hex.length % 2 != 0) return hex
        return try {
            val bytes = ByteArray(hex.length / 2)
            for (i in bytes.indices) {
                bytes[i] = hex.substring(i * 2, i * 2 + 2).toInt(16).toByte()
            }
            String(bytes, Charsets.UTF_8)
        } catch (_: NumberFormatException) {
            hex
        }
    }

    /**
     * Makes the phone ring, because another device asked.
     *
     * The alarm stream is used so it is audible even when the media volume
     * is low. It loops until it is stopped, either from the notification on
     * this phone or by the device that asked, and it gives up by itself after
     * a minute so a lost phone does not ring forever.
     */
    private fun ringDevice(deviceId: String) {
        serviceScope.launch(Dispatchers.Main) {
            stopRinging()

            try {
                val uri =
                    RingtoneManager.getDefaultUri(RingtoneManager.TYPE_ALARM)
                        ?: RingtoneManager.getDefaultUri(RingtoneManager.TYPE_RINGTONE)

                val player =
                    MediaPlayer().apply {
                        setDataSource(this@CoSyncService, uri)
                        setAudioAttributes(
                            AudioAttributes
                                .Builder()
                                .setUsage(AudioAttributes.USAGE_ALARM)
                                .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                                .build(),
                        )
                        isLooping = true
                        prepare()
                        start()
                    }

                ringPlayer = player
                showRingNotification(deviceId)

                // A safety net: the ring ends by itself.
                delay(60_000)
                if (ringPlayer === player) {
                    stopRinging()
                }
            } catch (e: Exception) {
                Log.e(TAG, "could not ring", e)
                stopRinging()
            }
        }
    }

    /** Stops the ring, if it is going, and removes its notification. */
    private fun stopRinging() {
        // The player is created and used on the main thread. Requests can
        // come from the polling thread, so they are moved over instead of
        // touching the player from two threads.
        if (Looper.myLooper() == Looper.getMainLooper()) {
            stopRingingOnMain()
        } else {
            Handler(Looper.getMainLooper()).post { stopRingingOnMain() }
        }
    }

    private fun stopRingingOnMain() {
        ringPlayer?.let { player ->
            try {
                if (player.isPlaying) {
                    player.stop()
                }
            } catch (e: Exception) {
                Log.w(TAG, "could not stop the ring", e)
            }
            player.release()
        }
        ringPlayer = null

        val manager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        manager.cancel(RING_NOTIFICATION_ID)
    }

    /** A notification with a button that stops the ring. */
    private fun showRingNotification(deviceId: String) {
        val stopIntent =
            Intent(this, CoSyncService::class.java).apply {
                action = ACTION_STOP_RING
            }
        val stopPending =
            PendingIntent.getService(
                this,
                42,
                stopIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )

        val notif =
            NotificationCompat
                .Builder(this, PAIRING_CHANNEL_ID)
                .setContentTitle("Find my device")
                .setContentText("Ringing because ${deviceId.take(8)} asked")
                .setSmallIcon(R.drawable.ic_cosync)
                .setPriority(NotificationCompat.PRIORITY_HIGH)
                .setOngoing(true)
                .addAction(android.R.drawable.ic_media_pause, "Stop", stopPending)
                .build()

        val manager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        manager.notify(RING_NOTIFICATION_ID, notif)
    }

    /**
     * Locks the screen because a paired device asked.
     *
     * Locking needs the device administrator policy. If the user has not
     * enabled it yet, the activation screen is opened once, with an
     * explanation of why.
     */
    private fun lockDevice() {
        val manager = getSystemService(DevicePolicyManager::class.java)
        val admin = ComponentName(this, CoSyncDeviceAdmin::class.java)

        if (manager.isAdminActive(admin)) {
            manager.lockNow()
            return
        }

        // A service may not open an activity in the background (Android 10+),
        // so the activation screen is offered as a notification the user taps
        // instead of a direct `startActivity`.
        try {
            val intent =
                Intent(this, MainActivity::class.java).apply {
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    putExtra(MainActivity.EXTRA_ENABLE_ADMIN, true)
                }
            val pending =
                PendingIntent.getActivity(
                    this,
                    43,
                    intent,
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                )

            val notif =
                NotificationCompat
                    .Builder(this, PAIRING_CHANNEL_ID)
                    .setContentTitle("Enable device admin")
                    .setContentText("Tap to allow CoSync to lock the screen")
                    .setSmallIcon(R.drawable.ic_cosync)
                    .setPriority(NotificationCompat.PRIORITY_HIGH)
                    .setContentIntent(pending)
                    .setAutoCancel(true)
                    .build()

            val notificationManager =
                getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            notificationManager.notify(ADMIN_NOTIFICATION_ID, notif)
        } catch (e: Exception) {
            Log.e(TAG, "could not ask for the device admin policy", e)
        }
    }

    private fun buildForegroundNotification(status: String): Notification {
        val launchIntent = packageManager.getLaunchIntentForPackage(packageName)
        val pendingIntent =
            PendingIntent.getActivity(
                this,
                0,
                launchIntent,
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )

        return NotificationCompat
            .Builder(this, CHANNEL_ID)
            .setContentTitle("CoSync")
            .setContentText(status)
            // Our own mark, not a system upload icon: this notification
            // only says that CoSync is running.
            .setSmallIcon(R.drawable.ic_cosync)
            .setContentIntent(pendingIntent)
            .setOngoing(true)
            .setPriority(NotificationCompat.PRIORITY_LOW)
            .build()
    }

    private fun updateNotification(status: String) {
        val manager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        manager.notify(NOTIFICATION_ID, buildForegroundNotification(status))
    }

    private fun showPairingNotification(
        deviceId: String,
        code: String,
    ) {
        val manager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager

        val acceptIntent =
            Intent(this, CoSyncService::class.java).apply {
                action = ACTION_CONFIRM_PAIRING
                putExtra(EXTRA_DEVICE_ID, deviceId)
                data = android.net.Uri.parse("cosync://pair/confirm/$deviceId")
            }
        val acceptPendingIntent =
            PendingIntent.getService(
                this,
                deviceId.hashCode(),
                acceptIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )

        val rejectIntent =
            Intent(this, CoSyncService::class.java).apply {
                action = ACTION_REJECT_PAIRING
                putExtra(EXTRA_DEVICE_ID, deviceId)
                data = android.net.Uri.parse("cosync://pair/reject/$deviceId")
            }
        val rejectPendingIntent =
            PendingIntent.getService(
                this,
                deviceId.hashCode() xor 1,
                rejectIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )

        val notif =
            NotificationCompat
                .Builder(this, PAIRING_CHANNEL_ID)
                .setContentTitle("CoSync Pairing Request")
                .setContentText("Pairing Code: $code - Verify this code matches your Mac")
                .setSmallIcon(android.R.drawable.ic_dialog_alert)
                .setPriority(NotificationCompat.PRIORITY_HIGH)
                .addAction(android.R.drawable.ic_input_add, "Accept", acceptPendingIntent)
                .addAction(android.R.drawable.ic_delete, "Reject", rejectPendingIntent)
                .setAutoCancel(true)
                .build()
        manager.notify(deviceId, PAIRING_NOTIFICATION_ID, notif)
    }

    private fun showToastNotification(
        title: String,
        message: String,
    ) {
        val manager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val notif =
            NotificationCompat
                .Builder(this, CHANNEL_ID)
                .setContentTitle(title)
                .setContentText(message)
                .setSmallIcon(R.drawable.ic_cosync)
                .setPriority(NotificationCompat.PRIORITY_DEFAULT)
                .setAutoCancel(true)
                .build()
        manager.notify(3001, notif)
    }

    private fun createNotificationChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val manager = getSystemService(NotificationManager::class.java)

            val service =
                NotificationChannel(
                    CHANNEL_ID,
                    "CoSync Background Service",
                    NotificationManager.IMPORTANCE_LOW,
                ).apply {
                    description = "Keeps CoSync sync connection active"
                }
            manager.createNotificationChannel(service)

            // A pairing request has to be noticed, so it gets its own high
            // importance channel instead of the quiet service one.
            val pairing =
                NotificationChannel(
                    PAIRING_CHANNEL_ID,
                    "CoSync Pairing Requests",
                    NotificationManager.IMPORTANCE_HIGH,
                ).apply {
                    description = "Asks you to confirm a new device"
                }
            manager.createNotificationChannel(pairing)
        }
    }

    override fun onDestroy() {
        // The ring must not outlive the service: the scope cancellation
        // below would also cancel its one-minute safety net.
        stopRinging()
        serviceJob.cancel()
        // The native node is process-wide, not service-wide. It is left
        // running on purpose: a re-created service (START_STICKY, or the
        // notification listener keeping the process alive) cannot build a
        // second one (`nativeInit` refuses), so shutting it down here would
        // leave the new service with a dead node and no way back.
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null
}
