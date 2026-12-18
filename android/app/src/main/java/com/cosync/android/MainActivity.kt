package com.cosync.android

import android.Manifest
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.BatteryManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.OpenableColumns
import android.view.MotionEvent
import android.view.View
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import android.widget.Toast
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AlertDialog
import androidx.appcompat.app.AppCompatActivity
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import kotlin.math.abs

/**
 * Main Activity showing CoSync status, device identity, manual controls, and auto-updater.
 */
class MainActivity : AppCompatActivity() {
    companion object {
        /** Set when a lock request needs the device administrator policy. */
        const val EXTRA_ENABLE_ADMIN = "enable_admin"

        /** Set by the Quick Settings tile: read and send the clipboard once. */
        const val EXTRA_SEND_CLIPBOARD_ONCE = "send_clipboard_once"

        /** The device whose file picker was open, kept across a rotation. */
        private const val STATE_PENDING_FILE_DEVICE = "pending_file_device"
    }

    private val activityJob = Job()
    private val activityScope = CoroutineScope(Dispatchers.Main + activityJob)

    private val uiHandler = Handler(Looper.getMainLooper())
    private var statusView: TextView? = null
    private var deviceIdView: TextView? = null
    private var mediaView: TextView? = null
    private var deviceList: LinearLayout? = null
    private var pairingDialog: AlertDialog? = null

    /** What the pairing dialog currently shows, so a new request replaces it. */
    private var pairingDialogSignature: String? = null

    /** The device the file picker is opening a file for. */
    private var pendingFileDevice: String? = null

    /** The device id, read from disk once instead of every second. */
    private var cachedDeviceId: String? = null

    /** The screens of the tab bar and their navigation items. */
    private var screens: List<Screen> = emptyList()

    /** The Perangkat detail screen, which has no tab of its own. */
    private var devicesScreen: View? = null

    /** What the notification list was last drawn from. */
    private var lastNotifSignature: String? = null

    /** What the transfer history was last drawn from. */
    private var lastHistorySignature: String? = null

    private var connStatusView: TextView? = null
    private var heroNameView: TextView? = null
    private var heroMetaView: TextView? = null
    private var shareTargetView: TextView? = null
    private var remoteTargetView: TextView? = null
    private var macStateView: TextView? = null
    private var phoneBatteryView: TextView? = null
    private var clipboardWellView: TextView? = null
    private var clipboardShareView: TextView? = null
    private var notifListView: LinearLayout? = null
    private var notifEmptyView: TextView? = null
    private var shareHistoryView: LinearLayout? = null
    private var shareHistoryEmptyView: TextView? = null

    /** What the device list was last drawn from, so it is not rebuilt every second. */
    private var lastDeviceSignature: String? = null

    /** The last touch position, for the touchpad deltas. */
    private var touchX = 0f
    private var touchY = 0f
    private var touchDownAt = 0L
    private var touchMoved = 0f

    /** The file picker of the "Send File" buttons. */
    private val openFileForDevice =
        registerForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
            val deviceId = pendingFileDevice
            pendingFileDevice = null

            if (uri == null || deviceId == null) {
                return@registerForActivityResult
            }

            // Copying a large document takes a while: it runs off the main
            // thread, and only the message comes back to it.
            activityScope.launch {
                val path = withContext(Dispatchers.IO) { copyToCache(uri) }
                if (path == null) {
                    Toast.makeText(this@MainActivity, "Could not read the file", Toast.LENGTH_SHORT).show()
                } else {
                    CoSyncService.sendFile(this@MainActivity, deviceId, path)
                    Toast.makeText(this@MainActivity, "Sending file...", Toast.LENGTH_SHORT).show()
                }
            }
        }

    /** Keeps the status block in step with the service while the screen is visible. */
    private val refreshStatus =
        object : Runnable {
            override fun run() {
                showStatus()
                uiHandler.postDelayed(this, 1000)
            }
        }

    override fun onDestroy() {
        super.onDestroy()
        activityJob.cancel()
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putString(STATE_PENDING_FILE_DEVICE, pendingFileDevice)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        // The picker result can arrive after the activity was re-created.
        pendingFileDevice = savedInstanceState?.getString(STATE_PENDING_FILE_DEVICE)

        // Ensure background service is running
        CoSyncService.start(this)

        maybeEnableAdmin(intent)

        // Notifications are how the service shows its state and how a peer's
        // ping or ring is announced, so the permission is asked for once.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
        }

        // Received files are copied into the public Downloads folder on old
        // versions, which needs the legacy storage permission there.
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q &&
            checkSelfPermission(Manifest.permission.WRITE_EXTERNAL_STORAGE) !=
            PackageManager.PERMISSION_GRANTED
        ) {
            requestPermissions(arrayOf(Manifest.permission.WRITE_EXTERNAL_STORAGE), 2)
        }

        setContentView(R.layout.activity_main)

        val txtDeviceId = findViewById<TextView>(R.id.txtDeviceId)
        deviceIdView = txtDeviceId
        statusView = findViewById(R.id.txtStatus)
        deviceList = findViewById(R.id.deviceList)
        val btnSendClipboard = findViewById<Button>(R.id.btnSendClipboard)
        val touchpad = findViewById<View>(R.id.touchpad)
        mediaView = findViewById(R.id.mediaNow)
        val btnRightClick = findViewById<Button>(R.id.btnRightClick)
        val inputText = findViewById<EditText>(R.id.inputText)
        val btnSendText = findViewById<Button>(R.id.btnSendText)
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

            val shown =
                TextView(this).apply {
                    text = code
                    textSize = 22f
                    setPadding(0, 30, 0, 30)
                    setTextIsSelectable(true)
                    gravity = android.view.Gravity.CENTER
                }

            AlertDialog
                .Builder(this)
                .setTitle("Pairing code")
                .setMessage("Type this code on the other device.")
                .setView(shown)
                .setPositiveButton("Close", null)
                .show()
        }

        // This device types the code the other one shows.
        btnPairCode.setOnClickListener {
            val input =
                EditText(this).apply {
                    hint = "abcd-efgh-ijkl-mnop"
                    inputType = android.text.InputType.TYPE_CLASS_TEXT
                }

            AlertDialog
                .Builder(this)
                .setTitle("Pair with code")
                .setMessage(
                    "Type the code shown on the other device.\n\n" +
                        "The two devices do not have to be on the same network.",
                ).setView(input)
                .setPositiveButton("Start") { _, _ ->
                    val code = input.text.toString().trim()
                    if (code.isEmpty()) {
                        Toast.makeText(this, "Enter the code first", Toast.LENGTH_SHORT).show()
                    } else {
                        CoSyncService.startPairing(this, code)
                    }
                }.setNegativeButton("Cancel", null)
                .show()
        }

        // The touchpad sends pointer deltas, a tap becomes a click and two
        // fingers scroll, the way a laptop touchpad behaves.
        touchpad.setOnTouchListener { _, event ->
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    touchX = event.x
                    touchY = event.y
                    touchDownAt = event.eventTime
                    touchMoved = 0f
                    true
                }

                MotionEvent.ACTION_MOVE -> {
                    if (event.pointerCount >= 2) {
                        val average = averageY(event)
                        val dy = average - touchY
                        if (abs(dy) > 2f) {
                            CoSyncNative.nativeSendInputScroll(0.0, (-dy / 30.0).toDouble())
                            touchY = average
                        }
                    } else {
                        val dx = event.x - touchX
                        val dy = event.y - touchY
                        touchMoved += abs(dx) + abs(dy)
                        if (dx != 0f || dy != 0f) {
                            CoSyncNative.nativeSendInputMove(dx.toDouble(), dy.toDouble())
                            touchX = event.x
                            touchY = event.y
                        }
                    }
                    true
                }

                MotionEvent.ACTION_UP -> {
                    if (touchMoved < 12f && event.eventTime - touchDownAt < 300) {
                        CoSyncNative.nativeSendInputClick(0)
                    }
                    true
                }

                else -> {
                    false
                }
            }
        }

        // The media buttons drive the Mac's player.
        fun sendMedia(command: String) {
            val device = CoSyncStatus.state.devices.firstOrNull { it.connected } ?: return
            CoSyncNative.nativeSendMediaCommand(device.deviceId, command)
        }
        findViewById<Button>(R.id.btnMediaPrevious).setOnClickListener { sendMedia("previous") }
        findViewById<Button>(R.id.btnMediaPlayPause).setOnClickListener { sendMedia("play") }
        findViewById<Button>(R.id.btnMediaNext).setOnClickListener { sendMedia("next") }

        btnRightClick.setOnClickListener {
            CoSyncNative.nativeSendInputClick(1)
        }

        findViewById<Button>(R.id.btnLeftClick).setOnClickListener {
            CoSyncNative.nativeSendInputClick(0)
        }

        btnSendText.setOnClickListener {
            val text = inputText.text.toString()
            if (text.isNotEmpty()) {
                CoSyncNative.nativeSendInputText(text)
                inputText.setText("")
            }
        }

        btnSendClipboard.setOnClickListener { sendClipboard() }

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

                result
                    .onSuccess { info ->
                        if (isFinishing || isDestroyed) return@onSuccess
                        if (info.isNewer) {
                            txtUpdateStatus.text = "Update available: v${info.version}"
                            AlertDialog
                                .Builder(this@MainActivity)
                                .setTitle("Update Available: v${info.version}")
                                .setMessage(
                                    "A new version of CoSync is available.\n\n" +
                                        (info.releaseNotes ?: "Bug fixes and improvements.") +
                                        "\n\nWould you like to download and install it now?",
                                ).setPositiveButton("Download & Install") { _, _ ->
                                    startUpdateDownload(info, btnCheckUpdates, progressUpdate, txtUpdateStatus)
                                }.setNegativeButton("Later", null)
                                .show()
                        } else {
                            txtUpdateStatus.text = "CoSync is up to date (v$currentVer)"
                            Toast.makeText(this@MainActivity, "You have the latest version", Toast.LENGTH_SHORT).show()
                        }
                    }.onFailure { err ->
                        if (isFinishing || isDestroyed) return@onFailure
                        val errorMsg = err.message ?: "Unknown error"
                        txtUpdateStatus.text = "Update check failed"
                        AlertDialog
                            .Builder(this@MainActivity)
                            .setTitle("Update check failed")
                            .setMessage(
                                "$errorMsg\n\n" +
                                    "A private repository needs a GitHub token: long-press the version " +
                                    "number below to add one.\n\n" +
                                    "You can also download the APK from the release page.",
                            ).setPositiveButton("Open release page") { _, _ ->
                                startActivity(
                                    Intent(Intent.ACTION_VIEW, Uri.parse(UpdateManager.RELEASES_PAGE)),
                                )
                            }.setNegativeButton("Close", null)
                            .show()
                    }
            }
        }

        connStatusView = findViewById(R.id.txtConnStatus)
        heroNameView = findViewById(R.id.heroName)
        heroMetaView = findViewById(R.id.heroMeta)
        shareTargetView = findViewById(R.id.txtShareTarget)
        remoteTargetView = findViewById(R.id.txtRemoteTarget)
        macStateView = findViewById(R.id.txtMacState)
        phoneBatteryView = findViewById(R.id.txtPhoneBattery)
        clipboardWellView = findViewById(R.id.txtClipboardWell)
        clipboardShareView = findViewById(R.id.txtClipboardShare)
        notifListView = findViewById(R.id.notifList)
        notifEmptyView = findViewById(R.id.notifEmpty)
        shareHistoryView = findViewById(R.id.shareHistory)
        shareHistoryEmptyView = findViewById(R.id.shareHistoryEmpty)
        devicesScreen = findViewById(R.id.screenDevices)

        // Tabs: one screen is visible at a time.
        screens =
            listOf(
                Screen(
                    findViewById(R.id.screenHome),
                    findViewById(R.id.navHome),
                    findViewById(R.id.navBarHome),
                    findViewById(R.id.navLabelHome),
                ),
                Screen(
                    findViewById(R.id.screenShare),
                    findViewById(R.id.navShare),
                    findViewById(R.id.navBarShare),
                    findViewById(R.id.navLabelShare),
                ),
                Screen(
                    findViewById(R.id.screenRemote),
                    findViewById(R.id.navRemote),
                    findViewById(R.id.navBarRemote),
                    findViewById(R.id.navLabelRemote),
                ),
                Screen(
                    findViewById(R.id.screenNotif),
                    findViewById(R.id.navNotif),
                    findViewById(R.id.navBarNotif),
                    findViewById(R.id.navLabelNotif),
                ),
            )
        screens.forEachIndexed { index, screen ->
            screen.nav.setOnClickListener { showScreen(index) }
        }

        // The Perangkat screen is a detail screen, not a tab.
        findViewById<View>(R.id.rowPerangkat).setOnClickListener { showScreen(4) }
        findViewById<View>(R.id.rowBack).setOnClickListener { showScreen(0) }
        findViewById<View>(R.id.rowKirim).setOnClickListener { showScreen(1) }
        findViewById<View>(R.id.rowRemote).setOnClickListener { showScreen(2) }
        findViewById<View>(R.id.rowNotif).setOnClickListener { showScreen(3) }
        findViewById<View>(R.id.btnOpenShare).setOnClickListener { showScreen(1) }

        showScreen(0)

        findViewById<Button>(R.id.btnPingQuick).setOnClickListener {
            val device = CoSyncStatus.state.devices.firstOrNull { it.connected }
            if (device == null) {
                Toast.makeText(this, "No connected device", Toast.LENGTH_SHORT).show()
            } else {
                CoSyncService.sendPing(this, device.deviceId)
            }
        }

        findViewById<Button>(R.id.btnPickFile).setOnClickListener {
            val device = CoSyncStatus.state.devices.firstOrNull { it.connected }
            if (device == null) {
                Toast.makeText(this, "No connected device", Toast.LENGTH_SHORT).show()
            } else {
                pendingFileDevice = device.deviceId
                openFileForDevice.launch(arrayOf("*/*"))
            }
        }

        val shareInput = findViewById<EditText>(R.id.shareInput)
        findViewById<Button>(R.id.shareSend).setOnClickListener {
            val text = shareInput.text.toString().trim()
            if (text.isEmpty()) {
                return@setOnClickListener
            }
            val isUrl = text.startsWith("http://") || text.startsWith("https://")
            CoSyncService.sendText(this, text, isUrl)
            shareInput.setText("")
        }

        findViewById<Button>(R.id.btnSendClipboardShare).setOnClickListener { sendClipboard() }

        // The mode tabs of the Kirim screen.
        val modeFile = findViewById<TextView>(R.id.modeFile)
        val modeText = findViewById<TextView>(R.id.modeText)
        val modeLink = findViewById<TextView>(R.id.modeLink)
        val groupText = findViewById<View>(R.id.groupText)
        val btnPickFile = findViewById<View>(R.id.btnPickFile)

        fun selectMode(mode: Int) {
            val file = mode == 0
            groupText.visibility = if (file) View.GONE else View.VISIBLE
            btnPickFile.visibility = if (file) View.VISIBLE else View.GONE
            for ((index, view) in listOf(modeFile, modeText, modeLink).withIndex()) {
                view.setTextColor(getColor(if (index == mode) R.color.on_surface else R.color.muted))
            }
            shareInput.hint = if (mode == 2) "https://..." else "Tulis teks atau tautan..."
        }
        modeFile.setOnClickListener { selectMode(0) }
        modeText.setOnClickListener { selectMode(1) }
        modeLink.setOnClickListener { selectMode(2) }
    }

    /** Sends the phone clipboard to every connected device. */
    private fun sendClipboard() {
        val clipboard = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        val text =
            clipboard.primaryClip
                ?.getItemAt(0)
                ?.coerceToText(this)
                ?.toString()
        if (!text.isNullOrEmpty()) {
            CoSyncService.sendClipboard(this, text)
            Toast.makeText(this, "Clipboard sent!", Toast.LENGTH_SHORT).show()
        } else {
            Toast.makeText(this, "Clipboard is empty", Toast.LENGTH_SHORT).show()
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        maybeEnableAdmin(intent)
    }

    /**
     * Opens the device administrator activation screen, once.
     *
     * It has to happen here: the screen refuses to be started as a new task,
     * which is the only way a service can start an activity.
     */
    private fun maybeEnableAdmin(intent: Intent?) {
        if (intent?.getBooleanExtra(EXTRA_ENABLE_ADMIN, false) != true) {
            return
        }
        intent.removeExtra(EXTRA_ENABLE_ADMIN)

        val admin = android.content.ComponentName(this, CoSyncDeviceAdmin::class.java)
        val request =
            Intent(android.app.admin.DevicePolicyManager.ACTION_ADD_DEVICE_ADMIN).apply {
                putExtra(android.app.admin.DevicePolicyManager.EXTRA_DEVICE_ADMIN, admin)
                putExtra(
                    android.app.admin.DevicePolicyManager.EXTRA_ADD_EXPLANATION,
                    "This lets a paired Mac lock this phone's screen.",
                )
            }
        startActivity(request)
    }

    override fun onResume() {
        super.onResume()
        // If returning from "Install unknown apps" settings screen, resume installation immediately
        UpdateManager.resumePendingInstall(this)
        maybeSendClipboardOnce()
        uiHandler.post(refreshStatus)
    }

    /**
     * Sends the clipboard when the Quick Settings tile asked for it.
     *
     * The tile cannot read the clipboard on Android 10+ (only a focused app
     * may), so it opens this activity and the clipboard is read here.
     */
    private fun maybeSendClipboardOnce() {
        if (intent?.getBooleanExtra(EXTRA_SEND_CLIPBOARD_ONCE, false) != true) {
            return
        }
        intent.removeExtra(EXTRA_SEND_CLIPBOARD_ONCE)

        val clipboard = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        val text =
            clipboard.primaryClip
                ?.getItemAt(0)
                ?.coerceToText(this)
                ?.toString()
        if (text.isNullOrEmpty()) {
            Toast.makeText(this, "Clipboard is empty", Toast.LENGTH_SHORT).show()
        } else {
            CoSyncService.sendClipboard(this, text)
            Toast.makeText(this, "Clipboard sent!", Toast.LENGTH_SHORT).show()
        }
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
        mediaView?.text = state.media ?: "Nothing playing"

        val connected = state.devices.filter { it.connected }
        val primary = connected.firstOrNull() ?: state.devices.firstOrNull()

        connStatusView?.text =
            if (connected.isEmpty()) "Tidak terhubung" else "Terhubung · ${connected.size}"
        heroNameView?.text = primary?.name ?: "Belum ada perangkat"
        heroMetaView?.text =
            when {
                primary == null -> "Pairing lewat layar Perangkat"
                primary.connected -> "Terhubung · ${primary.type}"
                else -> "Tidak terhubung · ${primary.type}"
            }
        shareTargetView?.text = "Tujuan: ${primary?.name ?: "-"}"
        remoteTargetView?.text = primary?.name ?: "-"
        macStateView?.text =
            if (connected.isEmpty()) "Tidak terhubung" else "${connected.size} terhubung"

        val battery =
            (getSystemService(Context.BATTERY_SERVICE) as BatteryManager)
                .getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY)
        phoneBatteryView?.text = "$battery%"

        // The clipboard of the phone, shown in both wells. Reading it is
        // allowed while the activity is focused.
        val clipboardText =
            try {
                val clipboard = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                clipboard.primaryClip
                    ?.getItemAt(0)
                    ?.coerceToText(this)
                    ?.toString()
            } catch (e: Exception) {
                null
            }
        val clipLabel = if (clipboardText.isNullOrEmpty()) "(clipboard kosong)" else clipboardText
        if (clipboardWellView?.text != clipLabel) clipboardWellView?.text = clipLabel
        if (clipboardShareView?.text != clipLabel) clipboardShareView?.text = clipLabel

        renderNotifications(state.notifications)
        renderHistory(state.history)

        // The node starts in the background, so the identifier is often not
        // ready when the screen opens. It is read from disk once and then
        // cached: this method runs every second.
        if (cachedDeviceId.isNullOrEmpty()) {
            cachedDeviceId = CoSyncNative.nativeGetDeviceId()
        }
        val deviceId = cachedDeviceId ?: ""
        if (deviceId.isNotEmpty() && deviceIdView?.text != deviceId) {
            deviceIdView?.text = deviceId
        }
        statusView?.text =
            buildString {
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

        renderDevices(state.devices)

        val device = state.pairingDevice
        val code = state.pairingCode

        // The request may have been answered from the notification.
        if (device == null || code == null) {
            pairingDialog?.dismiss()
            return
        }

        // A different request arrived while the dialog shows the old one:
        // close it, so its buttons can never answer the wrong device.
        val signature = "$device|$code|${state.codePairing}"
        if (pairingDialog != null && pairingDialogSignature != signature) {
            pairingDialog?.dismiss()
        }

        if (pairingDialog == null) {
            val codePairing = state.codePairing
            pairingDialogSignature = signature

            pairingDialog =
                AlertDialog
                    .Builder(this)
                    .setTitle("Pairing request")
                    .setMessage(
                        if (codePairing) {
                            "Pair with $device?\n\nCode: $code\n\n" +
                                "Check that the same code is shown on the other device."
                        } else {
                            "A device wants to pair:\n\n$device\n\n" +
                                "Code: $code\n\n" +
                                "Check that the same code is shown on the other device."
                        },
                    ).setPositiveButton("Accept") { _, _ ->
                        if (codePairing) {
                            CoSyncService.confirmCodePairing(this, true)
                        } else {
                            CoSyncService.confirmPairing(this, device)
                        }
                        CoSyncStatus.pairingResolved()
                    }.setNegativeButton("Reject") { _, _ ->
                        if (codePairing) {
                            CoSyncService.confirmCodePairing(this, false)
                        } else {
                            CoSyncService.rejectPairing(this, device)
                        }
                        CoSyncStatus.pairingResolved()
                    }.setOnDismissListener {
                        pairingDialog = null
                        pairingDialogSignature = null
                    }.show()
        }
    }

    /** The average y of all the fingers on the touchpad. */
    private fun averageY(event: MotionEvent): Float {
        var sum = 0f
        for (index in 0 until event.pointerCount) {
            sum += event.getY(index)
        }
        return sum / event.pointerCount
    }

    /**
     * Draws the device list.
     *
     * The rows are only rebuilt when the list actually changed, because
     * [showStatus] runs once a second.
     */
    private fun renderDevices(devices: List<DeviceRow>) {
        val container = deviceList ?: return

        val signature =
            devices.joinToString(";") {
                "${it.deviceId}:${it.name}:${it.connected}:${it.paired}"
            }
        if (signature == lastDeviceSignature) {
            return
        }
        lastDeviceSignature = signature

        container.removeAllViews()

        if (devices.isEmpty()) {
            val empty =
                TextView(this).apply {
                    text = "No devices yet. Pair one below."
                    setTextColor(android.graphics.Color.parseColor("#667069"))
                    textSize = 13f
                    setPadding(0, 8, 0, 8)
                }
            container.addView(empty)
            return
        }

        for (device in devices) {
            val row = layoutInflater.inflate(R.layout.item_device, container, false)

            row.findViewById<TextView>(R.id.deviceName).text = device.name
            row.findViewById<TextView>(R.id.deviceState).text =
                when {
                    device.connected -> "connected"
                    device.paired -> "offline"
                    else -> "unpaired"
                }

            val send = row.findViewById<Button>(R.id.btnSendFile)
            send.isEnabled = device.connected
            send.visibility = if (device.connected) View.VISIBLE else View.GONE
            send.setOnClickListener {
                pendingFileDevice = device.deviceId
                openFileForDevice.launch(arrayOf("*/*"))
            }

            val ping = row.findViewById<Button>(R.id.btnPing)
            ping.isEnabled = device.connected
            ping.visibility = if (device.connected) View.VISIBLE else View.GONE
            ping.setOnClickListener {
                CoSyncService.sendPing(this, device.deviceId)
            }

            row.findViewById<Button>(R.id.btnForget).setOnClickListener {
                AlertDialog
                    .Builder(this)
                    .setTitle("Forget ${device.name}?")
                    .setMessage(
                        "The device is removed and disconnected.\n\n" +
                            "It has to be paired again before it can reconnect.",
                    ).setPositiveButton("Forget") { _, _ ->
                        CoSyncService.forgetDevice(this, device.deviceId)
                    }.setNegativeButton("Cancel", null)
                    .show()
            }

            container.addView(row)
        }
    }

    /**
     * Copies a picked document into the cache, so the native side can read it
     * as a plain file.
     */
    private fun copyToCache(uri: Uri): String? {
        return try {
            // The name comes from the document provider, so it may contain
            // path separators or `..`: only its last component is kept.
            val name = File(displayName(uri)).name
            val safeName =
                if (name.isEmpty() || name == "." || name == "..") {
                    "shared_file"
                } else {
                    name
                }
            val destination = File(cacheDir, safeName)

            contentResolver.openInputStream(uri)?.use { input ->
                destination.outputStream().use { output -> input.copyTo(output) }
            } ?: return null

            destination.absolutePath
        } catch (e: Exception) {
            null
        }
    }

    /** The name the picker shows for a document. */
    private fun displayName(uri: Uri): String {
        contentResolver.query(uri, null, null, null, null)?.use { cursor ->
            if (cursor.moveToFirst()) {
                val index = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (index >= 0) {
                    val name = cursor.getString(index)
                    if (!name.isNullOrEmpty()) {
                        return name
                    }
                }
            }
        }
        return uri.lastPathSegment ?: "shared_file"
    }

    private fun startUpdateDownload(
        info: UpdateInfo,
        btnCheckUpdates: Button,
        progressUpdate: ProgressBar,
        txtUpdateStatus: TextView,
    ) {
        btnCheckUpdates.isEnabled = false
        progressUpdate.visibility = View.VISIBLE
        progressUpdate.isIndeterminate = false
        progressUpdate.progress = 0
        txtUpdateStatus.visibility = View.VISIBLE
        txtUpdateStatus.text = "Downloading v${info.version} (0%)..."

        activityScope.launch {
            val downloadResult =
                UpdateManager.downloadApk(
                    context = this@MainActivity,
                    downloadUrl = info.downloadUrl,
                    checksumUrl = info.checksumUrl,
                ) { percent ->
                    activityScope.launch(Dispatchers.Main) {
                        progressUpdate.progress = percent
                        txtUpdateStatus.text = "Downloading v${info.version} ($percent%)..."
                    }
                }

            btnCheckUpdates.isEnabled = true
            progressUpdate.visibility = View.GONE
            if (isFinishing || isDestroyed) return@launch

            downloadResult
                .onSuccess { apkFile ->
                    if (isFinishing || isDestroyed) return@onSuccess
                    txtUpdateStatus.text = "Download complete. Starting installer..."
                    UpdateManager.installApk(this@MainActivity, apkFile)
                }.onFailure { err ->
                    if (isFinishing || isDestroyed) return@onFailure
                    txtUpdateStatus.text = "Download failed"
                    Toast
                        .makeText(
                            this@MainActivity,
                            "Failed to download update: ${err.message}",
                            Toast.LENGTH_LONG,
                        ).show()
                }
        }
    }

    private fun showUpdateSettingsDialog() {
        val currentToken = UpdateManager.getSavedToken(this) ?: ""
        val currentUrl = UpdateManager.getCustomUpdateUrl(this) ?: ""

        val layout =
            android.widget.LinearLayout(this).apply {
                orientation = android.widget.LinearLayout.VERTICAL
                setPadding(50, 20, 50, 10)
            }

        val tokenInput =
            EditText(this).apply {
                hint = "GitHub Token (optional, for private repo)"
                inputType = android.text.InputType.TYPE_CLASS_TEXT or android.text.InputType.TYPE_TEXT_VARIATION_PASSWORD
                setText(currentToken)
            }
        val urlInput =
            EditText(this).apply {
                hint = "Custom Update API URL (optional)"
                setText(currentUrl)
            }

        layout.addView(tokenInput)
        layout.addView(urlInput)

        AlertDialog
            .Builder(this)
            .setTitle("Update Settings")
            .setView(layout)
            .setPositiveButton("Save") { _, _ ->
                UpdateManager.saveToken(this, tokenInput.text.toString())
                UpdateManager.saveCustomUpdateUrl(this, urlInput.text.toString())
                Toast.makeText(this, "Update settings saved", Toast.LENGTH_SHORT).show()
            }.setNegativeButton("Cancel", null)
            .show()
    }

    /** Shows one screen of the tab bar and marks its tab. */
    private fun showScreen(index: Int) {
        // The Perangkat screen is a detail screen: it has no tab, and it
        // belongs to the Beranda tab while it is open.
        devicesScreen?.visibility = if (index == 4) View.VISIBLE else View.GONE

        screens.forEachIndexed { position, screen ->
            screen.view.visibility = if (position == index) View.VISIBLE else View.GONE

            val active = position == index || (index == 4 && position == 0)
            screen.bar.setBackgroundColor(
                getColor(if (active) R.color.primary else R.color.surface),
            )
            screen.label.setTextColor(
                getColor(if (active) R.color.on_surface else R.color.muted),
            )
        }
    }

    /** Draws the notifications received from other devices. */
    private fun renderNotifications(list: List<NotificationRow>) {
        val container = notifListView ?: return
        notifEmptyView?.visibility = if (list.isEmpty()) View.VISIBLE else View.GONE

        val signature = list.joinToString(";") { "${it.deviceId}:${it.id}" }
        if (signature == lastNotifSignature) {
            return
        }
        lastNotifSignature = signature

        container.removeAllViews()
        for (row in list) {
            val view = layoutInflater.inflate(R.layout.item_notification, container, false)
            view.findViewById<TextView>(R.id.notifApp).text = row.app
            view.findViewById<TextView>(R.id.notifTitle).text = row.title
            view.findViewById<TextView>(R.id.notifText).text = row.text
            view.findViewById<TextView>(R.id.notifTime).text =
                java.text
                    .SimpleDateFormat("HH:mm", java.util.Locale.getDefault())
                    .format(java.util.Date(row.time))

            val reply = view.findViewById<TextView>(R.id.btnNotifReply)
            reply.visibility = if (row.canReply) View.VISIBLE else View.GONE
            reply.setOnClickListener { askReply(row) }

            container.addView(view)
        }
    }

    /** Asks for a reply and sends it back to the device that posted it. */
    private fun askReply(row: NotificationRow) {
        val input = EditText(this)
        AlertDialog
            .Builder(this)
            .setTitle("Balas ${row.app}")
            .setView(input)
            .setPositiveButton("Kirim") { _, _ ->
                val text = input.text.toString().trim()
                if (text.isNotEmpty()) {
                    CoSyncNative.nativeSendNotificationReply(row.deviceId, row.id, text)
                }
            }.setNegativeButton("Batal", null)
            .show()
    }

    /** Draws the short transfer history of the Kirim screen. */
    private fun renderHistory(entries: List<String>) {
        val container = shareHistoryView ?: return
        shareHistoryEmptyView?.visibility = if (entries.isEmpty()) View.VISIBLE else View.GONE

        val signature = entries.joinToString(";")
        if (signature == lastHistorySignature) {
            return
        }
        lastHistorySignature = signature

        container.removeAllViews()
        for (entry in entries) {
            val text =
                TextView(this).apply {
                    this.text = entry
                    setTextColor(getColor(R.color.on_surface_variant))
                    textSize = 12f
                    setPadding(0, 6, 0, 6)
                }
            container.addView(text)
        }
    }
}

/** One screen of the tab bar with its navigation item. */
private data class Screen(
    val view: View,
    val nav: View,
    val bar: View,
    val label: TextView,
)
