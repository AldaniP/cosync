package com.cosync.android

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.content.FileProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.net.HttpURLConnection
import java.net.URL

/**
 * Metadata for an available application update.
 */
data class UpdateInfo(
    val version: String,
    val downloadUrl: String,
    val checksumUrl: String?,
    val releaseNotes: String?,
    val isNewer: Boolean,
)

/**
 * Manages checking for GitHub releases, downloading APK updates, and initiating in-place updates.
 */
object UpdateManager {
    private const val GITHUB_REPO = "AldaniP/cosync"
    private const val DEFAULT_RELEASE_API = "https://api.github.com/repos/$GITHUB_REPO/releases/latest"

    /** Where a user can always download the latest APK by hand. */
    val RELEASES_PAGE: String = "https://github.com/$GITHUB_REPO/releases/latest"
    private const val PREFS_NAME = "cosync_update_prefs"
    private const val KEY_GITHUB_TOKEN = "github_token"
    private const val KEY_CUSTOM_UPDATE_URL = "custom_update_url"

    /** The APK waiting for the "install unknown apps" permission. */
    private const val KEY_PENDING_APK = "pending_apk"

    var pendingApkToInstall: File? = null

    fun getSavedToken(context: Context): String? {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        return prefs.getString(KEY_GITHUB_TOKEN, null)?.takeIf { it.isNotBlank() }
    }

    fun saveToken(
        context: Context,
        token: String?,
    ) {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        prefs.edit().putString(KEY_GITHUB_TOKEN, token?.trim()).apply()
    }

    fun getCustomUpdateUrl(context: Context): String? {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        return prefs.getString(KEY_CUSTOM_UPDATE_URL, null)?.takeIf { it.isNotBlank() }
    }

    fun saveCustomUpdateUrl(
        context: Context,
        url: String?,
    ) {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        prefs.edit().putString(KEY_CUSTOM_UPDATE_URL, url?.trim()).apply()
    }

    /**
     * Checks for a newer release on GitHub.
     */
    suspend fun checkForUpdate(
        context: Context,
        token: String? = getSavedToken(context),
        customUrl: String? = getCustomUpdateUrl(context),
    ): Result<UpdateInfo> =
        withContext(Dispatchers.IO) {
            try {
                val apiUrl = customUrl ?: DEFAULT_RELEASE_API
                val jsonStr =
                    fetchUrlString(apiUrl, token)
                        ?: return@withContext Result.failure(
                            Exception(
                                "The release feed could not be read. A private repository needs a GitHub token.",
                            ),
                        )

                val root = JSONObject(jsonStr)
                val tagName =
                    root.optString("tag_name", "").ifEmpty {
                        root.optString("name", "")
                    }
                if (tagName.isEmpty()) {
                    return@withContext Result.failure(Exception("No version tag found in release response"))
                }

                val remoteVersion = tagName.removePrefix("v").trim()
                val currentVersion = getCurrentVersion(context)
                val releaseNotes = root.optString("body", "").takeIf { it.isNotBlank() }

                // Find APK asset
                var apkUrl: String? = null
                var apkName: String? = null
                val assets = root.optJSONArray("assets")
                if (assets != null) {
                    for (i in 0 until assets.length()) {
                        val asset = assets.getJSONObject(i)
                        val name = asset.optString("name", "")
                        if (name.endsWith(".apk", ignoreCase = true)) {
                            apkUrl = asset.optString("browser_download_url", "")
                            apkName = name
                            break
                        }
                    }
                }

                // The checksum published next to the APK, e.g. "cosync-release.apk.sha256".
                var checksumUrl: String? = null
                if (apkName != null && assets != null) {
                    for (i in 0 until assets.length()) {
                        val asset = assets.getJSONObject(i)
                        if (asset.optString("name", "") == "$apkName.sha256") {
                            checksumUrl = asset.optString("browser_download_url", "")
                            break
                        }
                    }
                }

                if (apkUrl.isNullOrEmpty()) {
                    return@withContext Result.failure(
                        Exception("Version $remoteVersion found, but no .apk asset was attached to the release."),
                    )
                }

                val isNewer = isVersionNewer(remoteVersion, currentVersion)
                Result.success(
                    UpdateInfo(
                        version = remoteVersion,
                        downloadUrl = apkUrl,
                        checksumUrl = checksumUrl,
                        releaseNotes = releaseNotes,
                        isNewer = isNewer,
                    ),
                )
            } catch (e: Exception) {
                Result.failure(e)
            }
        }

    /**
     * Downloads the APK file to cache directory with progress reporting.
     */
    suspend fun downloadApk(
        context: Context,
        downloadUrl: String,
        checksumUrl: String? = null,
        token: String? = getSavedToken(context),
        onProgress: (Int) -> Unit,
    ): Result<File> =
        withContext(Dispatchers.IO) {
            try {
                val destination = File(context.cacheDir, "cosync-update.apk")
                if (destination.exists()) {
                    destination.delete()
                }

                var currentUrl = downloadUrl
                var connection: HttpURLConnection? = null
                var redirects = 0
                val maxRedirects = 5

                // The loop only exits on a final 2xx response: after the last
                // allowed redirect the connection must not be treated as if it
                // held the file.
                while (true) {
                    val urlObj = URL(currentUrl)
                    connection = urlObj.openConnection() as HttpURLConnection
                    connection.instanceFollowRedirects = false
                    connection.connectTimeout = 15000
                    connection.readTimeout = 60000
                    connection.setRequestProperty("User-Agent", "CoSync-Android/${getCurrentVersion(context)}")

                    // Only send Authorization header if downloading from github.com or api.github.com
                    // S3/Azure storage links fail with 400 InvalidArgument if GitHub auth headers are included.
                    if (!token.isNullOrBlank() && urlObj.host.contains("github.com", ignoreCase = true)) {
                        connection.setRequestProperty("Authorization", "Bearer $token")
                    }

                    val status = connection.responseCode
                    if (status == HttpURLConnection.HTTP_MOVED_PERM ||
                        status == HttpURLConnection.HTTP_MOVED_TEMP ||
                        status == HttpURLConnection.HTTP_SEE_OTHER ||
                        status == 307 || status == 308
                    ) {
                        if (redirects >= maxRedirects) {
                            connection.disconnect()
                            return@withContext Result.failure(
                                Exception("Too many redirects while downloading the update"),
                            )
                        }
                        val newUrl =
                            connection.getHeaderField("Location")
                                ?: return@withContext Result.failure(Exception("Redirect with missing Location header"))
                        connection.disconnect()
                        currentUrl = newUrl
                        redirects++
                    } else if (status in 200..299) {
                        break
                    } else {
                        val errMsg = "HTTP download failed with status $status: ${connection.responseMessage}"
                        connection.disconnect()
                        return@withContext Result.failure(Exception(errMsg))
                    }
                }

                val conn = connection ?: return@withContext Result.failure(Exception("Failed to open connection"))
                val totalLength = conn.contentLength.toLong()

                conn.inputStream.use { input ->
                    FileOutputStream(destination).use { output ->
                        val buffer = ByteArray(16384)
                        var bytesRead: Int
                        var totalRead = 0L

                        while (input.read(buffer).also { bytesRead = it } != -1) {
                            output.write(buffer, 0, bytesRead)
                            totalRead += bytesRead
                            if (totalLength > 0) {
                                val percent = ((totalRead * 100) / totalLength).toInt().coerceIn(0, 100)
                                onProgress(percent)
                            }
                        }
                        output.flush()
                    }
                }
                conn.disconnect()

                if (!destination.exists() || destination.length() == 0L) {
                    return@withContext Result.failure(Exception("Downloaded APK file is empty"))
                }

                // An APK from a release is executed by the installer, so it is
                // never handed over without a verified checksum. The checksum
                // file is published next to the APK by the release workflow.
                if (checksumUrl.isNullOrBlank()) {
                    destination.delete()
                    return@withContext Result.failure(
                        Exception("The release has no checksum, so the update is refused."),
                    )
                }

                val checksumText = fetchUrlString(checksumUrl, token)
                if (checksumText.isNullOrBlank()) {
                    destination.delete()
                    return@withContext Result.failure(Exception("Could not read the checksum"))
                }

                val expected =
                    checksumText
                        .trim()
                        .split(Regex("\\s+"))
                        .firstOrNull()
                        ?.lowercase()
                if (expected.isNullOrBlank()) {
                    destination.delete()
                    return@withContext Result.failure(Exception("The checksum file is empty"))
                }

                val actual = sha256(destination)
                if (actual != expected) {
                    destination.delete()
                    return@withContext Result.failure(
                        Exception("Checksum mismatch: the update may be corrupted or tampered with"),
                    )
                }

                Result.success(destination)
            } catch (e: Exception) {
                Result.failure(e)
            }
        }

    /**
     * Prompts the Android OS to install the downloaded APK.
     * Handles unknown sources permission on Android 8.0+ (Oreo, API 26+).
     */
    fun installApk(
        activity: Activity,
        apkFile: File,
    ) {
        if (!apkFile.exists()) {
            return
        }

        // On Android 8.0+ check if app has permission to install unknown apps
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            if (!activity.packageManager.canRequestPackageInstalls()) {
                pendingApkToInstall = apkFile
                // Kept across a process death: the settings screen often kills us.
                savePendingApk(activity, apkFile)
                val intent =
                    Intent(
                        Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                        Uri.parse("package:${activity.packageName}"),
                    )
                activity.startActivity(intent)
                return
            }
        }

        pendingApkToInstall = null
        savePendingApk(activity, null)
        val authority = "${activity.packageName}.fileprovider"
        val apkUri = FileProvider.getUriForFile(activity, authority, apkFile)

        val installIntent =
            Intent(Intent.ACTION_VIEW).apply {
                setDataAndType(apkUri, "application/vnd.android.package-archive")
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }

        activity.startActivity(installIntent)
    }

    /**
     * Resumes pending install after user returns from system settings.
     */
    fun resumePendingInstall(activity: Activity) {
        val pending = pendingApkToInstall ?: loadPendingApk(activity) ?: return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            if (activity.packageManager.canRequestPackageInstalls()) {
                installApk(activity, pending)
            }
        } else {
            installApk(activity, pending)
        }
    }

    /** Remembers the APK path on disk, so it survives the settings screen. */
    private fun savePendingApk(
        context: Context,
        file: File?,
    ) {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        prefs
            .edit()
            .apply {
                if (file == null) {
                    remove(KEY_PENDING_APK)
                } else {
                    putString(KEY_PENDING_APK, file.absolutePath)
                }
            }.apply()
    }

    /** The remembered APK, if it still exists. */
    private fun loadPendingApk(context: Context): File? {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val path = prefs.getString(KEY_PENDING_APK, null) ?: return null
        val file = File(path)
        if (!file.exists()) {
            prefs.edit().remove(KEY_PENDING_APK).apply()
            return null
        }
        return file
    }

    fun getCurrentVersion(context: Context): String =
        try {
            val pInfo = context.packageManager.getPackageInfo(context.packageName, 0)
            pInfo.versionName ?: "0.1.0"
        } catch (_: Exception) {
            "0.1.0"
        }

    /**
     * SHA-256 of a file, lowercase hexadecimal.
     */
    fun sha256(file: File): String {
        val digest = java.security.MessageDigest.getInstance("SHA-256")
        file.inputStream().use { input ->
            val buffer = ByteArray(16384)
            while (true) {
                val read = input.read(buffer)
                if (read <= 0) break
                digest.update(buffer, 0, read)
            }
        }
        return digest.digest().joinToString("") { "%02x".format(it) }
    }

    /**
     * Compares semantic versions (e.g., "0.1.1" > "0.1.0").
     *
     * Follows SemVer precedence: a prerelease ("1.0.0-rc1") is older than the
     * release it leads to ("1.0.0"). Without that a prerelease would look
     * newer than the final release and users would be offered a downgrade.
     */
    fun isVersionNewer(
        remote: String,
        current: String,
    ): Boolean {
        fun parse(v: String): Pair<List<Int>, List<String>?> {
            // Build metadata ("+build5") does not take part in precedence.
            val clean = v.trim().removePrefix("v").substringBefore('+')
            val (nums, pre) = clean.splitOnce('-')
            return nums.split('.').mapNotNull { it.toIntOrNull() } to pre?.split('.')
        }

        val (rParts, rPre) = parse(remote)
        val (cParts, cPre) = parse(current)

        val maxLen = maxOf(rParts.size, cParts.size)
        for (i in 0 until maxLen) {
            val r = rParts.getOrElse(i) { 0 }
            val c = cParts.getOrElse(i) { 0 }
            if (r > c) return true
            if (r < c) return false
        }

        return when {
            rPre == null && cPre == null -> false
            rPre == null -> true // release beats prerelease
            cPre == null -> false // prerelease loses to release
            else -> comparePrerelease(rPre, cPre) > 0
        }
    }

    /** SemVer ordering of two prerelease identifier lists. */
    private fun comparePrerelease(
        a: List<String>,
        b: List<String>,
    ): Int {
        for (i in 0 until minOf(a.size, b.size)) {
            val leftNum = a[i].toIntOrNull()
            val rightNum = b[i].toIntOrNull()
            val cmp =
                when {
                    leftNum != null && rightNum != null -> leftNum.compareTo(rightNum)
                    leftNum != null -> -1 // numeric identifiers sort below alphanumeric
                    rightNum != null -> 1
                    else -> a[i].compareTo(b[i])
                }
            if (cmp != 0) return cmp
        }
        return a.size.compareTo(b.size)
    }

    private fun String.splitOnce(separator: Char): Pair<String, String?> {
        val index = indexOf(separator)
        return if (index < 0) {
            this to null
        } else {
            substring(0, index) to substring(index + 1)
        }
    }

    private fun fetchUrlString(
        urlString: String,
        token: String?,
    ): String? {
        val url = URL(urlString)
        val conn = url.openConnection() as HttpURLConnection
        conn.connectTimeout = 10000
        conn.readTimeout = 15000
        conn.setRequestProperty("Accept", "application/vnd.github.v3+json")
        conn.setRequestProperty("User-Agent", "CoSync-Android")
        // Only GitHub gets the token: the asset links redirect to storage
        // hosts (S3, Azure) that reject an Authorization header, and it must
        // not leak there anyway.
        if (!token.isNullOrBlank() && url.host.contains("github.com", ignoreCase = true)) {
            conn.setRequestProperty("Authorization", "Bearer $token")
        }

        return try {
            if (conn.responseCode in 200..299) {
                conn.inputStream.bufferedReader().use { it.readText() }
            } else {
                null
            }
        } finally {
            conn.disconnect()
        }
    }
}
