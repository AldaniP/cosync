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
 *
 * The work is handed to [CoSyncService], which waits for the native node to
 * be ready: calling the JNI functions directly would silently do nothing on
 * a cold start, when the service has not finished initialising yet.
 */
class ShareReceiverActivity : AppCompatActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        when (intent?.action) {
            Intent.ACTION_SEND -> handleSendIntent(intent)
            else -> finish()
        }
    }

    private fun handleSendIntent(intent: Intent) {
        // EXTRA_TEXT is often a Spanned, not a String.
        val text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()
        if (!text.isNullOrEmpty()) {
            val isUrl = text.startsWith("http://") || text.startsWith("https://")
            CoSyncService.sendText(this, text, isUrl)
            Toast.makeText(this, "Shared via CoSync", Toast.LENGTH_SHORT).show()
            finish()
            return
        }

        if (intent.hasExtra(Intent.EXTRA_STREAM)) {
            val uri =
                if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.TIRAMISU) {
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
                // Copy the stream to a cache file the native side can read.
                val tempFile = File(cacheDir, safeCacheName(uri))
                contentResolver.openInputStream(uri)?.use { input ->
                    FileOutputStream(tempFile).use { output ->
                        input.copyTo(output)
                    }
                } ?: throw IllegalStateException("the shared file could not be opened")

                CoSyncService.sendFile(this@ShareReceiverActivity, "", tempFile.absolutePath)
                runOnUiThread {
                    Toast
                        .makeText(
                            this@ShareReceiverActivity,
                            "Sending file via CoSync...",
                            Toast.LENGTH_SHORT,
                        ).show()
                    finish()
                }
            } catch (e: Exception) {
                runOnUiThread {
                    Toast
                        .makeText(
                            this@ShareReceiverActivity,
                            "Error: ${e.message}",
                            Toast.LENGTH_SHORT,
                        ).show()
                    finish()
                }
            }
        }
    }

    /**
     * A file name that is safe to use inside the cache directory.
     *
     * The URI comes from another app, so it may contain path separators or
     * `..`: only the last component is kept and the dot entries are replaced.
     * Without this, a crafted URI could write over the app's private files.
     */
    private fun safeCacheName(uri: Uri): String {
        val name = File(uri.lastPathSegment ?: "").name
        return if (name.isEmpty() || name == "." || name == "..") "shared_file" else name
    }
}
