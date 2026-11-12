package com.cosync.android

import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.graphics.drawable.Icon
import android.os.Build
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import android.widget.Toast
import androidx.annotation.RequiresApi

/**
 * Quick Settings Tile that enables 1-tap clipboard sync from Android to macOS.
 *
 * This completely avoids the background clipboard restrictions introduced in Android 10+
 * without requiring the user to switch to a custom third-party IME/keyboard.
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

    override fun onClick() {
        super.onClick()
        val clipboard = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager

        if (!clipboard.hasPrimaryClip()) {
            Toast.makeText(this, "Clipboard is empty", Toast.LENGTH_SHORT).show()
            return
        }

        val clip = clipboard.primaryClip
        val item = clip?.getItemAt(0)
        val text = item?.coerceToText(this)?.toString()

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
