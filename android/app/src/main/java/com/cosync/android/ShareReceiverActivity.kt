package com.cosync.android

import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.widget.Toast
import androidx.appcompat.app.AppCompatActivity
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import java.io.File
import java.io.FileOutputStream

/**
 * Handles incoming ACTION_SEND intents from Android's system Share Sheet.
 *
 * Allows users to share text, URLs, or files directly from any Android app
 * to their Mac through CoSync.
 */
class ShareReceiverActivity : AppCompatActivity() {

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        // Make sure background service is up
        CoSyncService.start(this)

        when (intent?.action) {
            Intent.ACTION_SEND -> {
                handleSendIntent(intent)
            }
            else -> finish()
        }
    }

    private fun handleSendIntent(intent: Intent) {
        val type = intent.type ?: ""

        if (intent.hasExtra(Intent.EXTRA_TEXT)) {
            val text = intent.getStringExtra(Intent.EXTRA_TEXT) ?: ""
            val isUrl = text.startsWith("http://") || text.startsWith("https://")
            CoroutineScope(Dispatchers.IO).launch {
                val ok = CoSyncNative.nativeSendText("", text, isUrl)
                runOnUiThread {
                    if (ok) {
                        Toast.makeText(this@ShareReceiverActivity, "Shared via CoSync", Toast.LENGTH_SHORT).show()
                    } else {
                        Toast.makeText(this@ShareReceiverActivity, "No paired devices available", Toast.LENGTH_SHORT).show()
                    }
                    finish()
                }
            }
            return
        }

        if (intent.hasExtra(Intent.EXTRA_STREAM)) {
            val uri = if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.TIRAMISU) {
                intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
            } else {
                @Suppress("DEPRECATION")
                intent.getParcelableExtra(Intent.EXTRA_STREAM)
            }

            if (uri != null) {
                shareFileUri(uri)
                return
            }
        }

        finish()
    }

    private fun shareFileUri(uri: Uri) {
        CoroutineScope(Dispatchers.IO).launch {
            try {
                // Copy stream to cache file for native reading
                val inputStream = contentResolver.openInputStream(uri)
                val fileName = uri.lastPathSegment ?: "shared_file"
                val tempFile = File(cacheDir, fileName)

                inputStream?.use { input ->
                    FileOutputStream(tempFile).use { output ->
                        input.copyTo(output)
                    }
                }

                val transferId = CoSyncNative.nativeSendFile("", tempFile.absolutePath)
                runOnUiThread {
                    if (transferId.isNotEmpty()) {
                        Toast.makeText(this@ShareReceiverActivity, "Sending file to CoSync...", Toast.LENGTH_SHORT).show()
                    } else {
                        Toast.makeText(this@ShareReceiverActivity, "Transfer failed or no devices", Toast.LENGTH_SHORT).show()
                    }
                    finish()
                }
            } catch (e: Exception) {
                runOnUiThread {
                    Toast.makeText(this@ShareReceiverActivity, "Error: ${e.message}", Toast.LENGTH_SHORT).show()
                    finish()
                }
            }
        }
    }
}
