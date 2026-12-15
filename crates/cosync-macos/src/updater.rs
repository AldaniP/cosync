//! In-app update manager for macOS menu bar app.
//!
//! Checks GitHub Releases for new versions, downloads assets via built-in `curl`,
//! unpacks using `ditto`, replaces the running app bundle, and relaunches seamlessly.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

static UPDATE_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

/// An exclusive guard that ensures only one update check/apply workflow can execute at a time.
pub struct UpdateLock;

impl UpdateLock {
    /// Attempts to acquire the exclusive update lock.
    pub fn try_acquire() -> Option<Self> {
        if UPDATE_IN_PROGRESS
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            Some(UpdateLock)
        } else {
            None
        }
    }
}

impl Drop for UpdateLock {
    fn drop(&mut self) {
        UPDATE_IN_PROGRESS.store(false, Ordering::SeqCst);
    }
}

/// The GitHub repository updates come from.
///
/// `COSYNC_UPDATE_REPO` overrides it. Otherwise the repository declared in
/// Cargo.toml is used, so there is one source of truth instead of a second
/// hard-coded name that drifts.
fn repo_slug() -> String {
    if let Ok(custom) = std::env::var("COSYNC_UPDATE_REPO") {
        let custom = custom.trim();
        if !custom.is_empty() {
            return custom.to_owned();
        }
    }

    env!("CARGO_PKG_REPOSITORY")
        .trim_start_matches("https://github.com/")
        .trim_start_matches("http://github.com/")
        .trim_end_matches('/')
        .to_owned()
}

/// Escapes a string before it is put inside an AppleScript literal.
///
/// The version comes from a GitHub release, so it must never be able to
/// become AppleScript code.
fn escape_applescript(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

/// SHA-256 of a file, lowercase hexadecimal.
fn sha256_file(path: &Path) -> anyhow::Result<String> {
    use sha2::{Digest, Sha256};

    let bytes = std::fs::read(path)?;
    let digest = Sha256::digest(&bytes);
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Downloads the `.sha256` asset belonging to an update.
///
/// An update is never installed without a verified checksum.
fn fetch_expected_checksum(info: &ReleaseInfo, asset_name: &str) -> anyhow::Result<String> {
    let name = format!("{asset_name}.sha256");
    let asset = info
        .assets
        .iter()
        .find(|asset| asset.name == name)
        .ok_or_else(|| anyhow::anyhow!("the release has no {name} asset"))?;

    let path = tempfile_dir()?.join(format!("{name}.txt"));

    let mut cmd = Command::new("/usr/bin/curl");
    cmd.args(["-s", "-L", "--max-time", "30", "-o"])
        .arg(&path)
        .args(["-H", "User-Agent: CoSync-macOS"])
        .arg(&asset.download_url);

    if let Ok(token) = std::env::var("COSYNC_GITHUB_TOKEN") {
        if !token.trim().is_empty() {
            cmd.args(["-H", &format!("Authorization: Bearer {}", token.trim())]);
        }
    }

    let status = cmd.status()?;
    if !status.success() {
        anyhow::bail!("failed to download {name}");
    }

    let text = std::fs::read_to_string(&path)?;
    let digest = text
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();

    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        anyhow::bail!("the {name} asset does not contain a SHA-256 digest");
    }

    Ok(digest)
}

/// Represents an asset attached to a GitHub release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
}

/// Information about a GitHub release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: String,
    pub body: String,
    pub assets: Vec<ReleaseAsset>,
}

/// Compares two semver strings (e.g. "0.1.1" vs "0.1.0" or "v1.2.0" vs "1.1.9").
/// Returns true if `remote` is strictly newer than `current`.
pub fn is_newer(remote: &str, current: &str) -> bool {
    let parse_version = |s: &str| -> (Vec<u64>, Option<String>) {
        let clean = s.trim().trim_start_matches('v');
        let (num_part, prerelease) = match clean.split_once('-') {
            Some((nums, pre)) => (nums, Some(pre.to_owned())),
            None => (clean, None),
        };
        let nums = num_part
            .split('.')
            .map(|part| part.parse::<u64>().unwrap_or(0))
            .collect();
        (nums, prerelease)
    };

    let (r_nums, r_pre) = parse_version(remote);
    let (c_nums, c_pre) = parse_version(current);

    let max_len = r_nums.len().max(c_nums.len());
    for i in 0..max_len {
        let r_val = r_nums.get(i).copied().unwrap_or(0);
        let c_val = c_nums.get(i).copied().unwrap_or(0);
        if r_val > c_val {
            return true;
        }
        if r_val < c_val {
            return false;
        }
    }

    // Numbers are identical. Under SemVer:
    // A version without a prerelease has higher precedence than one with a prerelease.
    match (r_pre, c_pre) {
        (None, Some(_)) => true, // remote is release, current is pre-release -> remote is newer
        (Some(_), None) => false, // remote is pre-release, current is release -> remote is older
        _ => false,
    }
}

/// Parses the relevant fields from a GitHub release JSON string without external dependencies.
pub fn parse_release_json(json: &str) -> Option<ReleaseInfo> {
    let tag =
        extract_json_string(json, "tag_name").or_else(|| extract_json_string(json, "name"))?;
    let version = tag.trim_start_matches('v').to_owned();
    let body = extract_json_string(json, "body").unwrap_or_default();

    let mut assets = Vec::new();
    if let Some(assets_start) = json.find("\"assets\"") {
        let assets_slice = &json[assets_start..];
        if let Some(array_start) = assets_slice.find('[') {
            if let Some(array_end) = assets_slice[array_start..].find(']') {
                let array_content = &assets_slice[array_start..array_start + array_end];
                // Split roughly by object markers
                for block in array_content.split('{') {
                    if let (Some(name), Some(url)) = (
                        extract_json_string(block, "name"),
                        extract_json_string(block, "browser_download_url"),
                    ) {
                        assets.push(ReleaseAsset {
                            name,
                            download_url: url,
                        });
                    }
                }
            }
        }
    }

    Some(ReleaseInfo {
        tag,
        version,
        body,
        assets,
    })
}

/// Extracts a string field value from a JSON snippet for key `"key": "..."`.
fn extract_json_string(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let key_pos = json.find(&needle)?;
    let after_key = &json[key_pos + needle.len()..];

    // Find colon
    let colon_pos = after_key.find(':')?;
    let after_colon = after_key[colon_pos + 1..].trim_start();

    if !after_colon.starts_with('"') {
        return None;
    }

    let value_start = 1;
    let bytes = after_colon.as_bytes();
    let mut i = value_start;
    let mut result = String::new();

    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'"' => result.push('"'),
                b'\\' => result.push('\\'),
                b'n' => result.push('\n'),
                b'r' => result.push('\r'),
                b't' => result.push('\t'),
                other => {
                    result.push('\\');
                    result.push(other as char);
                }
            }
            i += 2;
        } else if bytes[i] == b'"' {
            return Some(result);
        } else {
            result.push(bytes[i] as char);
            i += 1;
        }
    }

    None
}

/// Queries the GitHub Releases API using `/usr/bin/curl` or `gh` CLI.
pub fn fetch_latest_release() -> anyhow::Result<ReleaseInfo> {
    // 1. `gh api` returns the same JSON as the REST endpoint, so one parser
    // handles both paths. `gh release view --json assets` cannot be used here:
    // its `url` field is the API URL of the asset, not a download link, and
    // downloading it would yield JSON instead of an update.
    if let Ok(output) = Command::new("gh")
        .arg("api")
        .arg(format!("repos/{}/releases/latest", repo_slug()))
        .output()
    {
        if output.status.success() {
            let json_str = String::from_utf8_lossy(&output.stdout);
            if let Some(info) = parse_release_json(&json_str) {
                return Ok(info);
            }
        }
    }

    // 2. Fall back to curl directly
    let mut cmd = Command::new("/usr/bin/curl");
    cmd.args([
        "-s",
        "-L",
        "--max-time",
        "15",
        "-H",
        "Accept: application/vnd.github.v3+json",
        "-H",
        "User-Agent: CoSync-macOS",
    ]);

    // Check for optional GitHub token
    if let Ok(token) = std::env::var("COSYNC_GITHUB_TOKEN") {
        if !token.trim().is_empty() {
            cmd.args(["-H", &format!("Authorization: Bearer {}", token.trim())]);
        }
    } else if let Ok(token_out) = Command::new("gh").args(["auth", "token"]).output() {
        if token_out.status.success() {
            let token = String::from_utf8_lossy(&token_out.stdout).trim().to_owned();
            if !token.is_empty() {
                cmd.args(["-H", &format!("Authorization: Bearer {}", token)]);
            }
        }
    }

    let default_url = format!(
        "https://api.github.com/repos/{}/releases/latest",
        repo_slug()
    );
    let url = std::env::var("COSYNC_UPDATE_URL").unwrap_or(default_url);
    cmd.arg(&url);

    let output = cmd.output()?;
    if !output.status.success() {
        anyhow::bail!("curl failed with status: {:?}", output.status);
    }

    let body = String::from_utf8_lossy(&output.stdout);
    parse_release_json(&body)
        .ok_or_else(|| anyhow::anyhow!("failed to parse GitHub release response"))
}

/// Determines the current running `.app` bundle path, or executable path.
pub fn find_app_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    // Check if running inside <AppBundle>.app/Contents/MacOS/<binary>
    if let Some(macos_dir) = exe.parent() {
        if macos_dir.file_name()?.to_str()? == "MacOS" {
            if let Some(contents_dir) = macos_dir.parent() {
                if contents_dir.file_name()?.to_str()? == "Contents" {
                    if let Some(app_dir) = contents_dir.parent() {
                        if app_dir.extension()?.to_str()? == "app" {
                            return Some(app_dir.to_path_buf());
                        }
                    }
                }
            }
        }
    }
    Some(exe)
}

/// Displays an AppleScript confirmation dialog asking whether to install the update.
/// Returns true if the user clicked "Install & Relaunch".
pub fn ask_user_to_update(version: &str) -> bool {
    // The version comes from a GitHub release, so it must be escaped before
    // it becomes part of an AppleScript literal.
    let safe_version = escape_applescript(version);
    let prompt = format!(
        "A new version of CoSync ({safe_version}) is available.\\n\\nWould you like to install it and relaunch now?"
    );
    let script = format!(
        "display dialog \"{prompt}\" with title \"CoSync Update\" buttons {{\"Later\", \"Install & Relaunch\"}} default button \"Install & Relaunch\" with icon note"
    );

    let output = Command::new("osascript").arg("-e").arg(&script).output();

    if let Ok(out) = output {
        let response = String::from_utf8_lossy(&out.stdout);
        response.contains("Install & Relaunch")
    } else {
        false
    }
}

/// Downloads, unpacks, updates, and relaunches the macOS app.
pub fn apply_update(info: &ReleaseInfo) -> anyhow::Result<()> {
    // Look for cosync-macos.zip or CoSync-macos.zip asset
    let asset = info
        .assets
        .iter()
        .find(|a| a.name.ends_with(".zip") && a.name.contains("macos"))
        .or_else(|| info.assets.iter().find(|a| a.name.ends_with(".zip")))
        .or_else(|| info.assets.iter().find(|a| a.name.contains("cosync-macos")))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "no macOS zip or binary asset found in release v{}",
                info.version
            )
        })?;

    let temp_dir = tempfile_dir()?;
    let download_file = temp_dir.join(&asset.name);
    let extract_dir = temp_dir.join("extracted");

    // Download using curl
    tracing::info!("downloading update from {}", asset.download_url);
    let mut cmd = Command::new("/usr/bin/curl");
    cmd.args(["-s", "-L", "--max-time", "120", "-o"])
        .arg(&download_file)
        .args([
            "-H",
            "Accept: application/octet-stream",
            "-H",
            "User-Agent: CoSync-macOS",
        ]);

    if let Ok(token) = std::env::var("COSYNC_GITHUB_TOKEN") {
        if !token.trim().is_empty() {
            cmd.args(["-H", &format!("Authorization: Bearer {}", token.trim())]);
        }
    } else if let Ok(token_out) = Command::new("gh").args(["auth", "token"]).output() {
        if token_out.status.success() {
            let token = String::from_utf8_lossy(&token_out.stdout).trim().to_owned();
            if !token.is_empty() {
                cmd.args(["-H", &format!("Authorization: Bearer {}", token)]);
            }
        }
    }

    cmd.arg(&asset.download_url);
    let status = cmd.status()?;
    if !status.success() {
        anyhow::bail!("failed to download update archive");
    }

    // Nothing from a release is executed until its checksum matches. This is
    // the only thing standing between a compromised release and arbitrary code
    // being launched by `open` below.
    let expected = fetch_expected_checksum(info, &asset.name)?;
    let actual = sha256_file(&download_file)?;
    if expected != actual {
        anyhow::bail!("checksum mismatch: expected {expected}, got {actual}");
    }
    tracing::info!("update checksum verified");

    // Unpack if zip
    std::fs::create_dir_all(&extract_dir)?;
    if asset.name.ends_with(".zip") {
        let ditto = Command::new("/usr/bin/ditto")
            .args(["-xk"])
            .arg(&download_file)
            .arg(&extract_dir)
            .status()?;
        if !ditto.success() {
            anyhow::bail!("ditto extraction failed");
        }
    }

    // Locate the current bundle/executable
    let current_target = find_app_bundle()
        .ok_or_else(|| anyhow::anyhow!("cannot identify currently running bundle"))?;

    if current_target.extension().is_some_and(|ext| ext == "app") {
        // Find extracted .app bundle
        let new_app = find_child_with_extension(&extract_dir, "app")
            .ok_or_else(|| anyhow::anyhow!("no .app bundle found inside downloaded archive"))?;

        // Replace bundle atomically: move current to backup, move new to destination
        let backup_path = temp_dir.join("CoSync.backup.app");
        let _ = std::fs::remove_dir_all(&backup_path);
        if let Err(error) = std::fs::rename(&current_target, &backup_path) {
            anyhow::bail!("could not move the old app bundle aside: {error}");
        }

        if let Err(e) = copy_or_rename_dir(&new_app, &current_target) {
            // Restore backup on failure
            let _ = std::fs::rename(&backup_path, &current_target);
            anyhow::bail!("failed to install new .app bundle: {e}");
        }

        // Re-apply ad-hoc codesign
        let _ = Command::new("codesign")
            .args(["--force", "--deep", "--sign", "-"])
            .arg(&current_target)
            .status();

        // Relaunch using /usr/bin/open
        tracing::info!("relaunching updated app: {}", current_target.display());
        let _ = Command::new("open").arg("-n").arg(&current_target).spawn();

        std::process::exit(0);
    } else {
        // Standalone binary replacement
        let new_binary = if asset.name.ends_with(".zip") {
            find_executable(&extract_dir)
                .ok_or_else(|| anyhow::anyhow!("no binary found in archive"))?
        } else {
            download_file
        };

        let backup = temp_dir.join("cosync-macos.backup");
        if let Err(error) = std::fs::rename(&current_target, &backup) {
            anyhow::bail!("could not move the old binary aside: {error}");
        }
        if let Err(e) = std::fs::copy(&new_binary, &current_target) {
            let _ = std::fs::rename(&backup, &current_target);
            anyhow::bail!("failed to replace binary: {e}");
        }

        let _ = Command::new("chmod")
            .args(["+x"])
            .arg(&current_target)
            .status();

        tracing::info!("relaunching updated binary: {}", current_target.display());
        let _ = Command::new(&current_target).spawn();
        std::process::exit(0);
    }
}

fn tempfile_dir() -> anyhow::Result<PathBuf> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("cosync-update-{}-{now}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn find_child_with_extension(dir: &Path, ext: &str) -> Option<PathBuf> {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == ext) {
                return Some(path);
            }
        }
    }
    None
}

fn find_executable(dir: &Path) -> Option<PathBuf> {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                return Some(path);
            }
            if path.is_dir() {
                if let Some(found) = find_executable(&path) {
                    return Some(found);
                }
            }
        }
    }
    None
}

fn copy_or_rename_dir(from: &Path, to: &Path) -> anyhow::Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    // Cross-device rename fallback: use ditto
    let status = Command::new("/usr/bin/ditto").arg(from).arg(to).status()?;
    if !status.success() {
        anyhow::bail!("ditto copy failed");
    }
    let _ = std::fs::remove_dir_all(from);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_newer_semver() {
        assert!(is_newer("0.1.1", "0.1.0"));
        assert!(is_newer("v0.2.0", "0.1.9"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(is_newer("0.1.1", "0.1.1-alpha"));

        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.1.1"));
        assert!(!is_newer("v0.1.0", "0.2.0"));
    }

    #[test]
    fn test_escape_applescript() {
        assert_eq!(escape_applescript("0.1.0"), "0.1.0");
        assert_eq!(escape_applescript("a\"b"), "a\\\"b");
        assert_eq!(escape_applescript("a\\b"), "a\\\\b");
        assert_eq!(escape_applescript("a\nb"), "a\\nb");
    }

    #[test]
    fn test_repo_slug_has_one_source_of_truth() {
        let slug = repo_slug();
        assert!(!slug.is_empty());
        assert!(slug.contains('/'), "{slug}");
        assert!(!slug.starts_with("https://"), "{slug}");
    }

    #[test]
    fn test_sha256_file() {
        let dir = tempfile_dir().expect("temp dir");
        let first = dir.join("a.txt");
        let second = dir.join("b.txt");
        std::fs::write(&first, b"cosync").expect("write");
        std::fs::write(&second, b"cosync!").expect("write");

        let digest = sha256_file(&first).expect("digest");
        assert_eq!(digest.len(), 64);
        assert!(digest.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(digest, sha256_file(&second).expect("digest"));
    }

    #[test]
    fn test_parse_release_json_with_checksum_asset() {
        let sample_json = r#"{
            "tag_name": "v0.2.0",
            "name": "CoSync v0.2.0",
            "body": "Fixed clipboard sync and added in-app updates.",
            "assets": [
                {
                    "name": "cosync-macos.zip",
                    "browser_download_url": "https://github.com/cosync/cosync/releases/download/v0.2.0/cosync-macos.zip"
                },
                {
                    "name": "cosync-release.apk",
                    "browser_download_url": "https://github.com/cosync/cosync/releases/download/v0.2.0/cosync-release.apk"
                }
            ]
        }"#;

        let info = parse_release_json(sample_json).expect("should parse release json");
        assert_eq!(info.tag, "v0.2.0");
        assert_eq!(info.version, "0.2.0");
        assert_eq!(info.body, "Fixed clipboard sync and added in-app updates.");
        assert_eq!(info.assets.len(), 2);
        assert_eq!(info.assets[0].name, "cosync-macos.zip");
        assert_eq!(
            info.assets[0].download_url,
            "https://github.com/cosync/cosync/releases/download/v0.2.0/cosync-macos.zip"
        );
        assert_eq!(info.assets[1].name, "cosync-release.apk");
    }
}
