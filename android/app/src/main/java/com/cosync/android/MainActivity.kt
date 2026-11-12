package com.cosync.android

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.os.Bundle
import android.widget.Button
import android.widget.TextView
import android.widget.Toast
import androidx.appcompat.app.AppCompatActivity
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch

/**
 * Main Activity showing CoSync status, device identity, and manual controls.
 */
class MainActivity : AppCompatActivity() {

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        // Ensure background service is running
        CoSyncService.start(this)

        setContentView(R.layout.activity_main)

        val txtDeviceId = findViewById<TextView>(R.id.txtDeviceId)
        val btnSendClipboard = findViewById<Button>(R.id.btnSendClipboard)
        val btnRefresh = findViewById<Button>(R.id.btnRefresh)

        fun updateUi() {
            val deviceId = CoSyncNative.nativeGetDeviceId()
            txtDeviceId.text = if (deviceId.isNotEmpty()) deviceId else "Starting node..."
        }

        updateUi()

        btnRefresh.setOnClickListener {
            updateUi()
        }

        btnSendClipboard.setOnClickListener {
            val clipboard = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
            val text = clipboard.primaryClip?.getItemAt(0)?.coerceToText(this)?.toString()
            if (!text.isNullOrEmpty()) {
                CoSyncService.sendClipboard(this, text)
                Toast.makeText(this, "Clipboard sent!", Toast.LENGTH_SHORT).show()
            } else {
                Toast.makeText(this, "Clipboard is empty", Toast.LENGTH_SHORT).show()
            }
        }
    }
}
