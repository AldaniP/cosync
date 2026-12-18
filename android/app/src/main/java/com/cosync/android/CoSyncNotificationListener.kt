package com.cosync.android

import android.app.Notification
import android.app.PendingIntent
import android.app.RemoteInput
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Bundle
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import android.util.Log
import java.util.concurrent.ConcurrentHashMap

/**
 * Android NotificationListenerService to mirror device notifications to connected CoSync peers
 * and handle remote replies from macOS.
 */
class CoSyncNotificationListener : NotificationListenerService() {
    companion object {
        private const val TAG = "CoSyncNotifListener"

        // Map notification key -> Notification.Action that supports RemoteInput
        private val replyActions = ConcurrentHashMap<String, Notification.Action>()

        @Volatile
        private var instance: CoSyncNotificationListener? = null

        /**
         * Sends a remote reply to an active notification.
         */
        fun replyToNotification(
            key: String,
            message: String,
        ): Boolean {
            val action = replyActions[key] ?: return false
            val current = instance ?: return false

            val remoteInputs = action.remoteInputs ?: return false
            val replyBundle = Bundle()
            for (input in remoteInputs) {
                replyBundle.putCharSequence(input.resultKey, message)
            }

            val replyIntent = Intent()
            RemoteInput.addResultsToIntent(remoteInputs, replyIntent, replyBundle)

            return try {
                action.actionIntent.send(current, 0, replyIntent)
                true
            } catch (e: PendingIntent.CanceledException) {
                Log.e(TAG, "Failed to send notification reply", e)
                false
            }
        }
    }

    override fun onListenerConnected() {
        super.onListenerConnected()
        instance = this
        Log.i(TAG, "Notification listener connected")
    }

    override fun onListenerDisconnected() {
        super.onListenerDisconnected()
        instance = null
        replyActions.clear()
        Log.i(TAG, "Notification listener disconnected")
    }

    override fun onDestroy() {
        // The companion holds a reference to the instance: without this the
        // service (and the process) could never be collected.
        if (instance === this) {
            instance = null
        }
        super.onDestroy()
    }

    override fun onNotificationPosted(sbn: StatusBarNotification?) {
        if (sbn == null) return

        // Skip our own notifications
        if (sbn.packageName == packageName) return

        val notification = sbn.notification ?: return
        val extras = notification.extras ?: return

        val title = extras.getCharSequence(Notification.EXTRA_TITLE)?.toString() ?: ""
        val text =
            extras.getCharSequence(Notification.EXTRA_TEXT)?.toString()
                ?: extras.getCharSequence(Notification.EXTRA_BIG_TEXT)?.toString()
                ?: ""

        // Skip empty notifications
        if (title.isEmpty() && text.isEmpty()) return

        val pkgName = sbn.packageName
        val appName =
            try {
                val appInfo = packageManager.getApplicationInfo(pkgName, 0)
                packageManager.getApplicationLabel(appInfo).toString()
            } catch (e: PackageManager.NameNotFoundException) {
                pkgName
            }

        val convTitle = extras.getCharSequence(Notification.EXTRA_CONVERSATION_TITLE)?.toString() ?: ""
        val key = sbn.key

        // Find reply action if present
        val replyAction = findReplyAction(notification)
        val canReply = replyAction != null
        if (replyAction != null) {
            replyActions[key] = replyAction
        } else {
            // The notification was updated without a reply action: the old
            // one would send a reply through a stale PendingIntent.
            replyActions.remove(key)
        }

        // Forward to Rust core via JNI
        CoSyncNative.nativePostNotification(
            id = key,
            packageName = pkgName,
            appName = appName,
            title = title,
            text = text,
            timestamp = sbn.postTime,
            canReply = canReply,
            conversationTitle = convTitle,
        )
    }

    override fun onNotificationRemoved(sbn: StatusBarNotification?) {
        if (sbn == null) return
        val key = sbn.key
        replyActions.remove(key)
        CoSyncNative.nativeDismissNotification("", key)
    }

    private fun findReplyAction(notification: Notification): Notification.Action? {
        val actions = notification.actions ?: return null
        for (action in actions) {
            val remoteInputs = action.remoteInputs ?: continue
            for (input in remoteInputs) {
                if (input.allowFreeFormInput) {
                    return action
                }
            }
        }
        return null
    }
}
