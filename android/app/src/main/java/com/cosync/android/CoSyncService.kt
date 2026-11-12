package com.cosync.android

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.IBinder
import android.util.Log
import androidx.core.app.NotificationCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import java.io.File

/**
 * Background ForegroundService that keeps the CoSync Rust node alive.
 */
class CoSyncService : Service() {

    private val serviceJob = Job()
    private val serviceScope = CoroutineScope(Dispatchers.IO + serviceJob)

    private lateinit var clipboardManager: ClipboardManager
    private var lastReceivedClipboardHash = ""

    companion object {
        const val CHANNEL_ID = "cosync_service_channel"
        const val NOTIFICATION_ID = 1001

        const val ACTION_START = "com.cosync.android.action.START"
        const val ACTION_STOP = "com.cosync.android.action.STOP"
        const val ACTION_SEND_CLIPBOARD = "com.cosync.android.action.SEND_CLIPBOARD"
        const val EXTRA_CLIPBOARD_TEXT = "extra_clipboard_text"

        const val TAG = "CoSyncService"

        fun start(context: Context) {
            val intent = Intent(context, CoSyncService::class.java).apply {
                action = ACTION_START
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                context.startForegroundService(intent)
            } else {
                context.startService(intent)
            }
        }

        fun sendClipboard(context: Context, text: String) {
            val intent = Intent(context, CoSyncService::class.java).apply {
                action = ACTION_SEND_CLIPBOARD
                putExtra(EXTRA_CLIPBOARD_TEXT, text)
            }
            context.startService(intent)
        }
    }

    override fun onCreate() {
        super.onCreate()
        clipboardManager = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        createNotificationChannel()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                stopForeground(true)
                stopSelf()
                return START_NOT_STICKY
            }
            ACTION_SEND_CLIPBOARD -> {
                val text = intent.getStringExtra(EXTRA_CLIPBOARD_TEXT)
                if (!text.isNullOrEmpty()) {
                    serviceScope.launch {
                        CoSyncNative.nativeSendClipboard("", text)
                    }
                }
                return START_STICKY
            }
            else -> {
                startInForeground()
                startNodeIfNeeded()
            }
        }
        return START_STICKY
    }

    private fun startInForeground() {
        val notification = buildForegroundNotification("CoSync is active")
        startForeground(NOTIFICATION_ID, notification)
    }

    private fun startNodeIfNeeded() {
        serviceScope.launch {
            val dataDir = filesDir.absolutePath
            val deviceName = Build.MODEL ?: "Android Device"
            val downloadDir = File(filesDir, "downloads").apply { mkdirs() }.absolutePath

            Log.i(TAG, "Initializing CoSync core: dataDir=$dataDir, name=$deviceName")
            val ok = CoSyncNative.nativeInit(dataDir, deviceName, downloadDir, true)
            if (!ok) {
                Log.e(TAG, "Failed to initialize native CoSync node")
                return@launch
            }

            val deviceId = CoSyncNative.nativeGetDeviceId()
            Log.i(TAG, "CoSync node running. Device ID: $deviceId")

            // Start polling loop
            pollEvents()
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
            "CONNECTED" -> {
                val name = parts.getOrNull(2) ?: "Device"
                updateNotification("Connected to $name")
            }
            "DISCONNECTED" -> {
                updateNotification("Waiting for devices...")
            }
            "PAIRING_NEEDED" -> {
                val deviceId = parts.getOrNull(1) ?: return
                val code = parts.getOrNull(2) ?: return
                showPairingNotification(deviceId, code)
            }
            "PAIRED" -> {
                updateNotification("Device paired successfully")
            }
            "SHARE_RECEIVED" -> {
                val kind = parts.getOrNull(1) ?: "file"
                val name = parts.getOrNull(2) ?: "item"
                val payload = parts.getOrNull(3) ?: ""
                handleShareReceived(kind, name, payload)
            }
            "NOTIFICATION_REPLY" -> {
                val notifKey = parts.getOrNull(2) ?: return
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
                val notice = parts.getOrNull(1) ?: ""
                Log.i(TAG, "Notice: $notice")
            }
        }
    }

    private fun handleShareReceived(kind: String, name: String, payload: String) {
        when (kind) {
            "text", "url" -> {
                // Copy received text/URL to Android clipboard
                if (payload.isNotEmpty()) {
                    val clip = ClipData.newPlainText("CoSync", payload)
                    clipboardManager.setPrimaryClip(clip)
                    showToastNotification("Received $kind", "Copied to clipboard: $name")
                }
            }
            "file" -> {
                showToastNotification("File Received", "$name ($payload)")
            }
        }
    }

    private fun buildForegroundNotification(status: String): Notification {
        val launchIntent = packageManager.getLaunchIntentForPackage(packageName)
        val pendingIntent = PendingIntent.getActivity(
            this, 0, launchIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )

        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setContentTitle("CoSync")
            .setContentText(status)
            .setSmallIcon(android.R.drawable.stat_sys_upload_done)
            .setContentIntent(pendingIntent)
            .setOngoing(true)
            .setPriority(NotificationCompat.PRIORITY_LOW)
            .build()
    }

    private fun updateNotification(status: String) {
        val manager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        manager.notify(NOTIFICATION_ID, buildForegroundNotification(status))
    }

    private fun showPairingNotification(deviceId: String, code: String) {
        val manager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val notif = NotificationCompat.Builder(this, CHANNEL_ID)
            .setContentTitle("CoSync Pairing Request")
            .setContentText("Pairing Code: $code")
            .setSmallIcon(android.R.drawable.ic_dialog_alert)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setAutoCancel(true)
            .build()
        manager.notify(2001, notif)
    }

    private fun showToastNotification(title: String, message: String) {
        val manager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val notif = NotificationCompat.Builder(this, CHANNEL_ID)
            .setContentTitle(title)
            .setContentText(message)
            .setSmallIcon(android.R.drawable.stat_sys_download_done)
            .setPriority(NotificationCompat.PRIORITY_DEFAULT)
            .setAutoCancel(true)
            .build()
        manager.notify(3001, notif)
    }

    private fun createNotificationChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                "CoSync Background Service",
                NotificationManager.IMPORTANCE_LOW
            ).apply {
                description = "Keeps CoSync sync connection active"
            }
            val manager = getSystemService(NotificationManager::class.java)
            manager.createNotificationChannel(channel)
        }
    }

    override fun onDestroy() {
        serviceJob.cancel()
        CoSyncNative.nativeShutdown()
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null
}
