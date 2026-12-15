package com.cosync.android

import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.View
import android.widget.Button
import android.widget.EditText
import android.widget.ProgressBar
import android.widget.TextView
import android.widget.Toast
import androidx.appcompat.app.AlertDialog
import androidx.appcompat.app.AppCompatActivity
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/**
 * Main Activity showing CoSync status, device identity, manual controls, and auto-updater.
 */
class MainActivity : AppCompatActivity() {

    private val activityJob = Job()
    private val activityScope = CoroutineScope(Dispatchers.Main + activityJob)

    private val uiHandler = Handler(Looper.getMainLooper())
    private var statusView: TextView? = null
    private var pairingDialog: AlertDialog? = null

    /** Keeps the status block in step with the service while the screen is visible. */
    private val refreshStatus = object : Runnable {
        override fun run() {
            showStatus()
            uiHandler.postDelayed(this, 1000)
        }
    }

    override fun onDestroy() {
        super.onDestroy()
        activityJob.cancel()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        // Ensure background service is running
        CoSyncService.start(this)

        setContentView(R.layout.activity_main)

        val txtDeviceId = findViewById<TextView>(R.id.txtDeviceId)
        statusView = findViewById(R.id.txtStatus)
        val btnSendClipboard = findViewById<Button>(R.id.btnSendClipboard)
        val btnPairCode = findViewById<Button>(R.id.btnPairCode)
        val btnShowPairCode = findViewById<Button>(R.id.btnShowPairCode)
        val btnRefresh = findViewById<Button>(R.id.btnRefresh)
        val txtAppVersion = findViewById<TextView>(R.id.txtAppVersion)
        val btnCheckUpdates = findViewById<Button>(R.id.btnCheckUpdates)
        val progressUpdate = findViewById<ProgressBar>(R.id.progressUpdate)
        val txtUpdateStatus = findViewById<TextView>(R.id.txtUpdateStatus)

        val currentVer = UpdateManager.getCurrentVersion(this)
        txtAppVersion.text = "Version: $currentVer"

        // Allow long-clicking the version to configure optional GitHub Token or custom release feed URL
        txtAppVersion.setOnLongClickListener {
            showUpdateSettingsDialog()
            true
        }

        fun updateUi() {
            val deviceId = CoSyncNative.nativeGetDeviceId()
            txtDeviceId.text = if (deviceId.isNotEmpty()) deviceId else "Starting node..."
        }

        updateUi()

        btnRefresh.setOnClickListener {
            updateUi()
        }

        // This device shows the code, the other one types it.
        btnShowPairCode.setOnClickListener {
            val code = CoSyncNative.nativeGeneratePairCode()
            if (code.isEmpty()) {
                Toast.makeText(this, "Could not generate a code", Toast.LENGTH_SHORT).show()
                return@setOnClickListener
            }

            CoSyncService.startPairing(this, code)

            val shown = TextView(this).apply {
                text = code
                textSize = 22f
                setPadding(0, 30, 0, 30)
                setTextIsSelectable(true)
                gravity = android.view.Gravity.CENTER
            }

            AlertDialog.Builder(this)
                .setTitle("Pairing code")
                .setMessage("Type this code on the other device.")
                .setView(shown)
                .setPositiveButton("Close", null)
                .show()
        }

        // This device types the code the other one shows.
        btnPairCode.setOnClickListener {
            val input = EditText(this).apply {
                hint = "abcd-efgh-ijkl-mnop"
                inputType = android.text.InputType.TYPE_CLASS_TEXT
            }

            AlertDialog.Builder(this)
                .setTitle("Pair with code")
                .setMessage(
                    "Type the code shown on the other device.\n\n" +
                        "The two devices do not have to be on the same network."
                )
                .setView(input)
                .setPositiveButton("Start") { _, _ ->
                    val code = input.text.toString().trim()
                    if (code.isEmpty()) {
                        Toast.makeText(this, "Enter the code first", Toast.LENGTH_SHORT).show()
                    } else {
                        CoSyncService.startPairing(this, code)
                    }
                }
                .setNegativeButton("Cancel", null)
                .show()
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

        btnCheckUpdates.setOnClickListener {
            btnCheckUpdates.isEnabled = false
            txtUpdateStatus.visibility = View.VISIBLE
            txtUpdateStatus.text = "Checking for updates..."
            progressUpdate.visibility = View.VISIBLE
            progressUpdate.isIndeterminate = true

            activityScope.launch {
                val result = UpdateManager.checkForUpdate(this@MainActivity)
                if (isFinishing || isDestroyed) return@launch
                progressUpdate.visibility = View.GONE
                btnCheckUpdates.isEnabled = true

                result.onSuccess { info ->
                    if (isFinishing || isDestroyed) return@onSuccess
                    if (info.isNewer) {
                        txtUpdateStatus.text = "Update available: v${info.version}"
                        AlertDialog.Builder(this@MainActivity)
                            .setTitle("Update Available: v${info.version}")
                            .setMessage(
                                "A new version of CoSync is available.\n\n" +
                                        (info.releaseNotes ?: "Bug fixes and improvements.") +
                                        "\n\nWould you like to download and install it now?"
                            )
                            .setPositiveButton("Download & Install") { _, _ ->
                                startUpdateDownload(info, btnCheckUpdates, progressUpdate, txtUpdateStatus)
                            }
                            .setNegativeButton("Later", null)
                            .show()
                    } else {
                        txtUpdateStatus.text = "CoSync is up to date (v$currentVer)"
                        Toast.makeText(this@MainActivity, "You have the latest version", Toast.LENGTH_SHORT).show()
                    }
                }.onFailure { err ->
                    if (isFinishing || isDestroyed) return@onFailure
                    val errorMsg = err.message ?: "Unknown error"
                    txtUpdateStatus.text = "Update check failed"
                    AlertDialog.Builder(this@MainActivity)
                        .setTitle("Update check failed")
                        .setMessage(
                            "$errorMsg\n\n" +
                                "A private repository needs a GitHub token: long-press the version " +
                                "number below to add one.\n\n" +
                                "You can also download the APK from the release page."
                        )
                        .setPositiveButton("Open release page") { _, _ ->
                            startActivity(
                                Intent(Intent.ACTION_VIEW, Uri.parse(UpdateManager.RELEASES_PAGE))
                            )
                        }
                        .setNegativeButton("Close", null)
                        .show()
                }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        // If returning from "Install unknown apps" settings screen, resume installation immediately
        UpdateManager.resumePendingInstall(this)
        uiHandler.post(refreshStatus)
    }

    override fun onPause() {
        super.onPause()
        uiHandler.removeCallbacks(refreshStatus)
    }

    /**
     * Shows the connection state and asks about a pairing request.
     *
     * The state comes from the service, which is the only writer, so this
     * method only has to render it.
     */
    private fun showStatus() {
        val state = CoSyncStatus.state
        statusView?.text = buildString {
            append(state.text)
            if (state.peers.isNotEmpty()) {
                append("\n\n")
                for ((id, name) in state.peers) {
                    append("- ")
                    append(name)
                    append("  (")
                    append(id.take(8))
                    append(")")
                    append('\n')
                }
            }
        }

        val device = state.pairingDevice
        val code = state.pairingCode

        // The request may have been answered from the notification.
        if (device == null || code == null) {
            if (pairingDialog?.isShowing == true) {
                pairingDialog?.dismiss()
            }
            return
        }

        if (pairingDialog == null) {
            val codePairing = state.codePairing

            pairingDialog = AlertDialog.Builder(this)
                .setTitle("Pairing request")
                .setMessage(
                    if (codePairing) {
                        "Pair with $device?\n\nCode: $code\n\n" +
                            "Check that the same code is shown on the other device."
                    } else {
                        "A device wants to pair:\n\n$device\n\n" +
                            "Code: $code\n\n" +
                            "Check that the same code is shown on the other device."
                    }
                )
                .setPositiveButton("Accept") { _, _ ->
                    if (codePairing) {
                        CoSyncService.confirmCodePairing(this, true)
                    } else {
                        CoSyncService.confirmPairing(this, device)
                    }
                    CoSyncStatus.pairingResolved()
                }
                .setNegativeButton("Reject") { _, _ ->
                    if (codePairing) {
                        CoSyncService.confirmCodePairing(this, false)
                    } else {
                        CoSyncService.rejectPairing(this, device)
                    }
                    CoSyncStatus.pairingResolved()
                }
                .setOnDismissListener { pairingDialog = null }
                .show()
        }
    }

    private fun startUpdateDownload(
        info: UpdateInfo,
        btnCheckUpdates: Button,
        progressUpdate: ProgressBar,
        txtUpdateStatus: TextView
    ) {
        btnCheckUpdates.isEnabled = false
        progressUpdate.visibility = View.VISIBLE
        progressUpdate.isIndeterminate = false
        progressUpdate.progress = 0
        txtUpdateStatus.visibility = View.VISIBLE
        txtUpdateStatus.text = "Downloading v${info.version} (0%)..."

        activityScope.launch {
            val downloadResult = UpdateManager.downloadApk(
                context = this@MainActivity,
                downloadUrl = info.downloadUrl,
                checksumUrl = info.checksumUrl
            ) { percent ->
                activityScope.launch(Dispatchers.Main) {
                    progressUpdate.progress = percent
                    txtUpdateStatus.text = "Downloading v${info.version} ($percent%)..."
                }
            }

            btnCheckUpdates.isEnabled = true
            progressUpdate.visibility = View.GONE
            if (isFinishing || isDestroyed) return@launch

            downloadResult.onSuccess { apkFile ->
                if (isFinishing || isDestroyed) return@onSuccess
                txtUpdateStatus.text = "Download complete. Starting installer..."
                UpdateManager.installApk(this@MainActivity, apkFile)
            }.onFailure { err ->
                if (isFinishing || isDestroyed) return@onFailure
                txtUpdateStatus.text = "Download failed"
                Toast.makeText(
                    this@MainActivity,
                    "Failed to download update: ${err.message}",
                    Toast.LENGTH_LONG
                ).show()
            }
        }
    }

    private fun showUpdateSettingsDialog() {
        val currentToken = UpdateManager.getSavedToken(this) ?: ""
        val currentUrl = UpdateManager.getCustomUpdateUrl(this) ?: ""

        val layout = android.widget.LinearLayout(this).apply {
            orientation = android.widget.LinearLayout.VERTICAL
            setPadding(50, 20, 50, 10)
        }

        val tokenInput = EditText(this).apply {
            hint = "GitHub Token (optional, for private repo)"
            inputType = android.text.InputType.TYPE_CLASS_TEXT or android.text.InputType.TYPE_TEXT_VARIATION_PASSWORD
            setText(currentToken)
        }
        val urlInput = EditText(this).apply {
            hint = "Custom Update API URL (optional)"
            setText(currentUrl)
        }

        layout.addView(tokenInput)
        layout.addView(urlInput)

        AlertDialog.Builder(this)
            .setTitle("Update Settings")
            .setView(layout)
            .setPositiveButton("Save") { _, _ ->
                UpdateManager.saveToken(this, tokenInput.text.toString())
                UpdateManager.saveCustomUpdateUrl(this, urlInput.text.toString())
                Toast.makeText(this, "Update settings saved", Toast.LENGTH_SHORT).show()
            }
            .setNegativeButton("Cancel", null)
            .show()
    }
}
