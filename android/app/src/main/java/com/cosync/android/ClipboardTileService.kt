package com.cosync.android

import android.annotation.SuppressLint
import android.app.PendingIntent
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.os.Build
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import android.widget.Toast
import androidx.annotation.RequiresApi

/**
 * Quick Settings Tile that enables 1-tap clipboard sync from Android to macOS.
 *
 * Since Android 10 the clipboard can only be read by an app with a focused
 * window (or the default IME), and a tile has no window at all. On those
 * versions the tile opens [MainActivity], which reads the clipboard while it
 * is in the foreground and sends it. Older versions read it right here.
 */
@RequiresApi(Build.VERSION_CODES.N)
class ClipboardTileService : TileService() {
    override fun onStartListening() {
        super.onStartListening()
        val tile = qsTile ?: return
        tile.state = Tile.STATE_INACTIVE
        tile.label = "Send Clipboard"
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            tile.subtitle = "Send to CoSync"
        }
        tile.updateTile()
    }

    // The Intent overload is deprecated, but the PendingIntent one only
    // exists from Android 14, and this is the branch for older versions.
    @SuppressLint("StartActivityAndCollapseDeprecated")
    override fun onClick() {
        super.onClick()

        // A tile cannot read the clipboard on Android 10+: the activity is
        // opened and does it while it has the focus.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val intent =
                Intent(this, MainActivity::class.java).apply {
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    putExtra(MainActivity.EXTRA_SEND_CLIPBOARD_ONCE, true)
                }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                startActivityAndCollapse(
                    PendingIntent.getActivity(this, 0, intent, PendingIntent.FLAG_IMMUTABLE),
                )
            } else {
                @Suppress("DEPRECATION")
                startActivityAndCollapse(intent)
            }
            return
        }

        val clipboard = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager

        if (!clipboard.hasPrimaryClip()) {
            Toast.makeText(this, "Clipboard is empty", Toast.LENGTH_SHORT).show()
            return
        }

        val text =
            clipboard.primaryClip
                ?.getItemAt(0)
                ?.coerceToText(this)
                ?.toString()
        if (text.isNullOrEmpty()) {
            Toast.makeText(this, "No text in clipboard", Toast.LENGTH_SHORT).show()
            return
        }

        // Trigger send through ForegroundService
        CoSyncService.sendClipboard(this, text)

        val tile = qsTile
        if (tile != null) {
            tile.state = Tile.STATE_ACTIVE
            tile.updateTile()
        }

        Toast.makeText(this, "Clipboard sent to connected devices", Toast.LENGTH_SHORT).show()
    }
}
