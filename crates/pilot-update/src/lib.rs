//! Pilot updater: checks GitHub Releases, downloads and verifies the installer
//! (`SHA-256` against `SHA256SUMS`) and launches it silently on Windows.
//!
//! The crate is async ([`UpdateClient`]) and deliberately small:
//!
//! ```no_run
//! # async fn demo() -> Result<(), pilot_update::UpdateError> {
//! use pilot_update::{check_for_update, UpdateStatus};
//! match check_for_update("0.1.0").await? {
//!     UpdateStatus::Available { latest, .. } => println!("nová verze {latest}"),
//!     UpdateStatus::UpToDate { latest, .. } => println!("aktuální {latest}"),
//!     UpdateStatus::NoReleases => println!("žádná vydání"),
//! }
//! # Ok(())
//! # }
//! ```
//!
//! Environment overrides (useful for local testing against a mock server):
//! - `PILOT_GITHUB_REPO` — repository in `owner/name` form (default
//!   [`DEFAULT_REPO`]), read by [`check_for_update`].
//! - `PILOT_UPDATE_API_BASE` — API base URL (default [`DEFAULT_API_BASE`]),
//!   read by [`UpdateClient::new`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::header::{ACCEPT, USER_AGENT};
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// Default GitHub repository that publishes Pilot releases.
pub const DEFAULT_REPO: &str = "erikibolya/pilot";
/// Default GitHub API base URL.
pub const DEFAULT_API_BASE: &str = "https://api.github.com";

const USER_AGENT_VALUE: &str = concat!("pilot-updater/", env!("CARGO_PKG_VERSION"));
const GITHUB_ACCEPT: &str = "application/vnd.github+json";
const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);

/// Everything that can go wrong while checking, downloading or installing an
/// update. All `Display` messages are in Czech so they can be shown directly
/// in the UI.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("HTTP chyba: {0}")]
    Http(String),
    #[error("Požadovaný zdroj nebyl nalezen.")]
    NotFound,
    #[error("Neplatná data vydání: {0}")]
    InvalidRelease(String),
    #[error("Vydání neobsahuje instalátor Pilot-Setup-*.exe.")]
    NoInstallerAsset,
    #[error("Vydání neobsahuje kontrolní součet SHA-256 pro instalátor.")]
    MissingChecksum,
    #[error("Kontrolní součet nesouhlasí (očekáváno {expected}, získáno {actual}).")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("Chyba souboru: {0}")]
    Io(String),
    #[error("Instalátor selhal: {0}")]
    InstallerFailed(String),
    #[error("Chyba konfigurace: {0}")]
    Config(String),
}

/// One downloadable release asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

/// Parsed GitHub release with the installer and checksum assets pre-selected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    /// Original tag, e.g. `v0.2.0`.
    pub tag: String,
    /// Tag without a leading `v`/`V`, e.g. `0.2.0`.
    pub version: String,
    /// Release title; falls back to the tag when GitHub has no name.
    pub name: String,
    /// Release body (markdown notes); empty when absent.
    pub notes: String,
    /// Link to the release page on GitHub.
    pub html_url: String,
    /// Selected installer asset (`Pilot-Setup-*.exe`).
    pub installer: Option<ReleaseAsset>,
    /// Selected checksum asset (`SHA256SUMS` and similar).
    pub checksum: Option<ReleaseAsset>,
    /// All assets attached to the release.
    pub assets: Vec<ReleaseAsset>,
}

/// Result of comparing the running version with the latest GitHub release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    UpToDate {
        current: String,
        latest: String,
    },
    Available {
        current: String,
        latest: String,
        release: ReleaseInfo,
    },
    NoReleases,
}

/// Result of a verified installer download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadResult {
    pub path: PathBuf,
    pub sha256: String,
    pub verified: bool,
}

/// True when `latest` is a newer version than `current`.
///
/// Handles a leading `v`/`V`, numeric dot-separated segments and missing
/// segments (treated as `0`). Anything from the first `-`, `+` or whitespace
/// on is ignored, and a non-numeric suffix inside a segment is ignored as well
/// (`0.2.0-rc1` compares equal to `0.2.0`). Inputs without any numeric version
/// are never considered newer.
pub fn is_newer(current: &str, latest: &str) -> bool {
    let Some(cur) = parse_version(current) else {
        return false;
    };
    let Some(lat) = parse_version(latest) else {
        return false;
    };
    let len = cur.len().max(lat.len());
    for i in 0..len {
        let a = cur.get(i).copied().unwrap_or(0);
        let b = lat.get(i).copied().unwrap_or(0);
        if a != b {
            return b > a;
        }
    }
    false
}

fn parse_version(input: &str) -> Option<Vec<u64>> {
    let trimmed = input.trim();
    let trimmed = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let core = trimmed
        .split(|c: char| c == '-' || c == '+' || c.is_whitespace())
        .next()
        .unwrap_or("");
    if core.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    let mut saw_numeric = false;
    for segment in core.split('.') {
        let digits: String = segment.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            if !saw_numeric {
                return None;
            }
            parts.push(0);
        } else {
            let value = digits.parse::<u64>().ok()?;
            saw_numeric = true;
            parts.push(value);
        }
    }
    if !saw_numeric {
        return None;
    }
    while parts.len() > 1 && parts.last() == Some(&0) {
        parts.pop();
    }
    Some(parts)
}

/// Parse `SHA256SUMS` text into a map of file name -> lowercase hex digest.
///
/// Accepts the usual `sha256sum` formats (`<hex>  <file>` and `<hex> *<file>`)
/// and tolerates tabs, CRLF and extra spaces after the digest. Blank lines and
/// lines starting with `#` are ignored, as are malformed lines.
pub fn parse_sha256sums(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(split_at) = line.find(char::is_whitespace) else {
            continue;
        };
        let hex = &line[..split_at];
        if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let rest = line[split_at..].trim_start();
        let filename = rest.strip_prefix('*').unwrap_or(rest).trim();
        if filename.is_empty() {
            continue;
        }
        out.insert(filename.to_string(), hex.to_ascii_lowercase());
    }
    out
}

/// Pick the installer asset and the checksum asset from a release.
///
/// Installer: prefers assets whose name starts with `Pilot-Setup` (any case)
/// and ends with `.exe`; falls back to any `.exe` containing `setup`.
/// Checksum: prefers an asset named exactly `SHA256SUMS` (any case), then one
/// ending in `.sha256` / `.sha256sum`, then a `.txt` asset containing
/// `sha256`.
pub fn select_assets(assets: &[ReleaseAsset]) -> (Option<ReleaseAsset>, Option<ReleaseAsset>) {
    let mut installer = assets
        .iter()
        .find(|asset| {
            let lower = asset.name.to_ascii_lowercase();
            lower.starts_with("pilot-setup") && lower.ends_with(".exe")
        })
        .cloned();
    if installer.is_none() {
        installer = assets
            .iter()
            .find(|asset| {
                let lower = asset.name.to_ascii_lowercase();
                lower.contains("setup") && lower.ends_with(".exe")
            })
            .cloned();
    }

    let checksum = select_checksum_asset(assets);
    (installer, checksum)
}

fn select_checksum_asset(assets: &[ReleaseAsset]) -> Option<ReleaseAsset> {
    let name = |asset: &ReleaseAsset| asset.name.trim().to_ascii_lowercase();
    if let Some(asset) = assets.iter().find(|asset| name(asset) == "sha256sums") {
        return Some(asset.clone());
    }
    if let Some(asset) = assets.iter().find(|asset| {
        let lower = name(asset);
        lower.ends_with(".sha256") || lower.ends_with(".sha256sum")
    }) {
        return Some(asset.clone());
    }
    assets
        .iter()
        .find(|asset| {
            let lower = name(asset);
            lower.ends_with(".txt") && lower.contains("sha256")
        })
        .cloned()
}

/// GitHub release JSON as returned by `/repos/{repo}/releases/latest`.
#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: Option<String>,
    name: Option<String>,
    body: Option<String>,
    html_url: Option<String>,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

fn parse_release(body: &str) -> Result<ReleaseInfo, UpdateError> {
    let raw: GhRelease =
        serde_json::from_str(body).map_err(|err| UpdateError::InvalidRelease(err.to_string()))?;
    let tag = raw.tag_name.unwrap_or_default().trim().to_string();
    if tag.is_empty() {
        return Err(UpdateError::InvalidRelease("chybí tag_name".to_string()));
    }
    let version = tag_version(&tag).to_string();
    if version.is_empty() {
        return Err(UpdateError::InvalidRelease(format!(
            "z tagu {tag:?} nelze odvodit verzi"
        )));
    }
    let name = raw
        .name
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| tag.clone());
    let notes = raw.body.unwrap_or_default();
    let html_url = raw.html_url.unwrap_or_default();
    let assets: Vec<ReleaseAsset> = raw
        .assets
        .into_iter()
        .map(|asset| ReleaseAsset {
            name: asset.name,
            url: asset.browser_download_url,
            size: asset.size,
        })
        .collect();
    let (installer, checksum) = select_assets(&assets);
    Ok(ReleaseInfo {
        tag,
        version,
        name,
        notes,
        html_url,
        installer,
        checksum,
        assets,
    })
}

fn tag_version(tag: &str) -> &str {
    let trimmed = tag.trim();
    trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed)
}

fn find_checksum(sums: &HashMap<String, String>, filename: &str) -> Option<String> {
    if let Some(value) = sums.get(filename) {
        return Some(value.clone());
    }
    let lower = filename.to_ascii_lowercase();
    if let Some((_, value)) = sums
        .iter()
        .find(|(name, _)| name.to_ascii_lowercase() == lower)
    {
        return Some(value.clone());
    }
    let base = file_basename(filename).to_ascii_lowercase();
    sums.iter()
        .find(|(name, _)| file_basename(name).to_ascii_lowercase() == base)
        .map(|(_, value)| value.clone())
}

fn file_basename(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

fn is_safe_file_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains(':')
        && !name.contains('\0')
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn normalize_api_base(api_base: &str) -> String {
    let trimmed = api_base.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        DEFAULT_API_BASE.to_string()
    } else {
        trimmed.to_string()
    }
}

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Async GitHub release client.
pub struct UpdateClient {
    http: reqwest::Client,
    api_base: String,
    repo: String,
    timeout: Duration,
}

impl UpdateClient {
    /// Create a client for `repo` (`owner/name`). The API base defaults to
    /// `PILOT_UPDATE_API_BASE` or [`DEFAULT_API_BASE`].
    pub fn new(repo: impl Into<String>) -> Self {
        let api_base =
            non_empty_env("PILOT_UPDATE_API_BASE").unwrap_or_else(|| DEFAULT_API_BASE.to_string());
        Self::with_api_base(repo, api_base)
    }

    /// Create a client with an explicit API base (useful for tests/mirrors).
    pub fn with_api_base(repo: impl Into<String>, api_base: impl Into<String>) -> Self {
        let repo = repo.into().trim().trim_matches('/').to_string();
        let api_base = normalize_api_base(&api_base.into());
        let http = reqwest::Client::builder()
            .connect_timeout(CHECK_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            http,
            api_base,
            repo,
            timeout: CHECK_TIMEOUT,
        }
    }

    /// Configured repository (`owner/name`).
    pub fn repo(&self) -> &str {
        &self.repo
    }

    /// Configured API base without a trailing slash.
    pub fn api_base(&self) -> &str {
        &self.api_base
    }

    fn request(&self, url: &str) -> reqwest::RequestBuilder {
        self.http
            .get(url)
            .header(USER_AGENT, USER_AGENT_VALUE)
            .header(ACCEPT, GITHUB_ACCEPT)
    }

    /// Fetch the latest release and compare it with `current_version`.
    ///
    /// A `404` from the API means the repository has no published release yet
    /// and yields [`UpdateStatus::NoReleases`].
    pub async fn check(&self, current_version: &str) -> Result<UpdateStatus, UpdateError> {
        let url = format!("{}/repos/{}/releases/latest", self.api_base, self.repo);
        let response = self
            .request(&url)
            .timeout(self.timeout)
            .send()
            .await
            .map_err(|err| UpdateError::Http(err.to_string()))?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(UpdateStatus::NoReleases);
        }
        if !status.is_success() {
            return Err(UpdateError::Http(format!("HTTP {status}")));
        }
        let body = response
            .text()
            .await
            .map_err(|err| UpdateError::Http(err.to_string()))?;
        let release = parse_release(&body)?;
        let latest = release.version.clone();
        if is_newer(current_version, &latest) {
            Ok(UpdateStatus::Available {
                current: current_version.to_string(),
                latest,
                release,
            })
        } else {
            Ok(UpdateStatus::UpToDate {
                current: current_version.to_string(),
                latest,
            })
        }
    }

    /// Download the installer asset into `dest_dir`, verify its SHA-256
    /// against the release checksum asset and only then write
    /// `<dest_dir>/<installer.name>`.
    ///
    /// The file is never created when verification fails.
    pub async fn download(
        &self,
        release: &ReleaseInfo,
        dest_dir: &Path,
    ) -> Result<DownloadResult, UpdateError> {
        let installer = release
            .installer
            .as_ref()
            .ok_or(UpdateError::NoInstallerAsset)?;
        let checksum_asset = release
            .checksum
            .as_ref()
            .ok_or(UpdateError::MissingChecksum)?;
        if !is_safe_file_name(&installer.name) {
            return Err(UpdateError::InvalidRelease(format!(
                "neplatný název instalátoru {:?}",
                installer.name
            )));
        }

        let sums_text = self.fetch_text(&checksum_asset.url).await?;
        let sums = parse_sha256sums(&sums_text);
        let expected = find_checksum(&sums, &installer.name).ok_or(UpdateError::MissingChecksum)?;

        let bytes = self.fetch_bytes(&installer.url).await?;
        let actual = sha256_hex(&bytes);
        if actual != expected {
            return Err(UpdateError::ChecksumMismatch { expected, actual });
        }

        std::fs::create_dir_all(dest_dir).map_err(|err| {
            UpdateError::Io(format!(
                "nelze vytvořit složku {}: {err}",
                dest_dir.display()
            ))
        })?;
        let path = dest_dir.join(&installer.name);
        std::fs::write(&path, &bytes)
            .map_err(|err| UpdateError::Io(format!("nelze uložit {}: {err}", path.display())))?;
        Ok(DownloadResult {
            path,
            sha256: actual,
            verified: true,
        })
    }

    async fn fetch_text(&self, url: &str) -> Result<String, UpdateError> {
        let response = self
            .request(url)
            .timeout(DOWNLOAD_TIMEOUT)
            .send()
            .await
            .map_err(|err| UpdateError::Http(err.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            return Err(UpdateError::Http(format!("HTTP {status}")));
        }
        response
            .text()
            .await
            .map_err(|err| UpdateError::Http(err.to_string()))
    }

    async fn fetch_bytes(&self, url: &str) -> Result<Vec<u8>, UpdateError> {
        let response = self
            .request(url)
            .timeout(DOWNLOAD_TIMEOUT)
            .send()
            .await
            .map_err(|err| UpdateError::Http(err.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            return Err(UpdateError::Http(format!("HTTP {status}")));
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|err| UpdateError::Http(err.to_string()))?;
        Ok(bytes.to_vec())
    }
}

/// Convenience helper: check the latest release for `PILOT_GITHUB_REPO` (or
/// [`DEFAULT_REPO`]) using `PILOT_UPDATE_API_BASE` (or [`DEFAULT_API_BASE`]).
pub async fn check_for_update(current_version: &str) -> Result<UpdateStatus, UpdateError> {
    let repo = non_empty_env("PILOT_GITHUB_REPO").unwrap_or_else(|| DEFAULT_REPO.to_string());
    UpdateClient::new(repo).check(current_version).await
}

/// Run a downloaded installer silently (Inno Setup flags). Blocking.
///
/// Returns [`UpdateError::Config`] on non-Windows targets.
pub fn run_installer(path: &Path) -> Result<(), UpdateError> {
    #[cfg(windows)]
    {
        let status = std::process::Command::new(path)
            .args([
                "/VERYSILENT",
                "/SUPPRESSMSGBOXES",
                "/NORESTART",
                "/CLOSEAPPLICATIONS",
            ])
            .status()
            .map_err(|err| {
                UpdateError::InstallerFailed(format!("nelze spustit {}: {err}", path.display()))
            })?;
        if status.success() {
            Ok(())
        } else {
            match status.code() {
                Some(code) => Err(UpdateError::InstallerFailed(format!(
                    "instalátor skončil s kódem {code}"
                ))),
                None => Err(UpdateError::InstallerFailed(
                    "instalátor byl ukončen bez návratového kódu".to_string(),
                )),
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(UpdateError::Config(
            "Instalátor lze spustit jen na Windows.".to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    const TEST_TIMEOUT: Duration = Duration::from_secs(5);
    const ZERO_SHA: &str = "0000000000000000000000000000000000000000000000000000000000000000";
    const ABC_SHA: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    type Responder = Box<dyn Fn(&str) -> (u16, String, Vec<u8>) + Send + Sync>;

    struct MockServer {
        base: String,
        requests: Arc<Mutex<Vec<String>>>,
    }

    impl MockServer {
        async fn start(expected_requests: usize, responder: Responder) -> Self {
            let listener = TcpListener::bind(("127.0.0.1", 0))
                .await
                .expect("bind mock server");
            let addr = listener.local_addr().expect("mock server address");
            let requests = Arc::new(Mutex::new(Vec::new()));
            let recorded = Arc::clone(&requests);
            tokio::spawn(async move {
                for _ in 0..expected_requests {
                    let accepted = tokio::time::timeout(TEST_TIMEOUT, listener.accept()).await;
                    let Ok(Ok((mut stream, _))) = accepted else {
                        break;
                    };
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 2048];
                    loop {
                        let read =
                            tokio::time::timeout(TEST_TIMEOUT, stream.read(&mut chunk)).await;
                        match read {
                            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
                            Ok(Ok(n)) => {
                                buf.extend_from_slice(&chunk[..n]);
                                if buf.windows(4).any(|window| window == b"\r\n\r\n") {
                                    break;
                                }
                            }
                        }
                    }
                    let text = String::from_utf8_lossy(&buf).into_owned();
                    let path = text
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/")
                        .to_string();
                    recorded.lock().expect("requests lock").push(text);
                    let (status, content_type, body) = responder(&path);
                    let reason = match status {
                        200 => "OK",
                        404 => "Not Found",
                        500 => "Internal Server Error",
                        _ => "Status",
                    };
                    let head = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&body).await;
                    let _ = stream.shutdown().await;
                }
            });
            Self {
                base: format!("http://{addr}"),
                requests,
            }
        }

        fn requests(&self) -> Vec<String> {
            self.requests.lock().expect("requests lock").clone()
        }
    }

    fn release_json(
        tag: &str,
        name: Option<&str>,
        body: Option<&str>,
        assets: &[(&str, &str, u64)],
    ) -> Vec<u8> {
        let mut json = serde_json::json!({
            "tag_name": tag,
            "html_url": format!("https://github.com/erikibolya/pilot/releases/tag/{tag}"),
            "assets": assets
                .iter()
                .map(|(asset_name, url, size)| {
                    serde_json::json!({
                        "name": asset_name,
                        "browser_download_url": url,
                        "size": size,
                    })
                })
                .collect::<Vec<_>>(),
        });
        if let Some(name) = name {
            json["name"] = serde_json::Value::String(name.to_string());
        }
        if let Some(body) = body {
            json["body"] = serde_json::Value::String(body.to_string());
        }
        serde_json::to_vec(&json).expect("serialize release json")
    }

    fn fixture_release(
        base: &str,
        installer_name: &str,
        with_checksum: bool,
        with_installer: bool,
    ) -> ReleaseInfo {
        ReleaseInfo {
            tag: "v0.2.0".to_string(),
            version: "0.2.0".to_string(),
            name: "Pilot 0.2.0".to_string(),
            notes: String::new(),
            html_url: "https://github.com/erikibolya/pilot/releases/tag/v0.2.0".to_string(),
            installer: with_installer.then(|| ReleaseAsset {
                name: installer_name.to_string(),
                url: format!("{base}/download/{installer_name}"),
                size: 0,
            }),
            checksum: with_checksum.then(|| ReleaseAsset {
                name: "SHA256SUMS".to_string(),
                url: format!("{base}/download/SHA256SUMS"),
                size: 0,
            }),
            assets: Vec::new(),
        }
    }

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let n = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir().join(format!(
                "pilot-update-test-{}-{label}-{n}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    // -----------------------------------------------------------------------
    // Pure helpers
    // -----------------------------------------------------------------------

    #[test]
    fn sha256_matches_known_vector() {
        assert_eq!(sha256_hex(b"abc"), ABC_SHA);
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn is_newer_orders_versions() {
        assert!(is_newer("0.1.0", "0.2.0"));
        assert!(is_newer("0.9.0", "0.10.0"));
        assert!(is_newer("0.1.9", "0.2.0"));
        assert!(is_newer("0.1.0", "v0.2.0"));
        assert!(is_newer("v0.1.0", "V0.2.0"));
        assert!(is_newer("0.1.0", "0.2"));
        assert!(is_newer("1.0", "1.0.1"));
        assert!(is_newer("0.1", "0.1.0.1"));
        assert!(is_newer("0.1.0", "0.1.1-beta"));
        assert!(is_newer(" 0.1.0 ", " 0.2.0 "));
    }

    #[test]
    fn is_newer_rejects_equal_or_older() {
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("v0.2.0", "0.2.0"));
        assert!(!is_newer("0.2.0", "v0.2"));
        assert!(!is_newer("1.0.0", "1.0"));
        assert!(!is_newer("0.2.0", "0.1.9"));
        assert!(!is_newer("0.10.0", "0.9.0"));
        assert!(!is_newer("1.0.1", "1.0"));
        assert!(!is_newer("0.2.0", "0.2.0-rc1"));
    }

    #[test]
    fn is_newer_handles_non_numeric_input() {
        assert!(!is_newer("dev", "0.2.0"));
        assert!(!is_newer("0.1.0", "dev"));
        assert!(!is_newer("", "0.1.0"));
        assert!(!is_newer("0.1.0", ""));
        assert!(!is_newer("abc", "def"));
        assert!(!is_newer("1.2.beta", "1.2.0"));
    }

    #[test]
    fn parse_sha256sums_variants() {
        let text = "\
# komentář

aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  Pilot-Setup-0.2.0.exe
bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb *pilot.exe\r
CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC\tSoubor s mezerou.zip
not-a-hash  x.exe
deadbeef  short.exe
dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd
eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee  *hvezdicka.bin
";
        let sums = parse_sha256sums(text);
        assert_eq!(sums.len(), 4);
        assert_eq!(
            sums.get("Pilot-Setup-0.2.0.exe").map(String::as_str),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
        assert_eq!(
            sums.get("pilot.exe").map(String::as_str),
            Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
        );
        assert_eq!(
            sums.get("Soubor s mezerou.zip").map(String::as_str),
            Some("cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc")
        );
        assert_eq!(
            sums.get("hvezdicka.bin").map(String::as_str),
            Some("eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee")
        );
        assert!(!sums.contains_key("x.exe"));
        assert!(!sums.contains_key("short.exe"));
    }

    #[test]
    fn parse_sha256sums_empty_text() {
        assert!(parse_sha256sums("").is_empty());
        assert!(parse_sha256sums("# jen komentář\n\n   \n").is_empty());
    }

    fn asset(name: &str) -> ReleaseAsset {
        ReleaseAsset {
            name: name.to_string(),
            url: format!("https://example.invalid/{name}"),
            size: 1,
        }
    }

    #[test]
    fn select_assets_prefers_pilot_setup_and_sha256sums() {
        let assets = vec![
            asset("pilot.exe"),
            asset("Pilot-Setup-0.2.0.exe"),
            asset("SHA256SUMS"),
            asset("README.txt"),
        ];
        let (installer, checksum) = select_assets(&assets);
        assert_eq!(
            installer.map(|a| a.name),
            Some("Pilot-Setup-0.2.0.exe".to_string())
        );
        assert_eq!(checksum.map(|a| a.name), Some("SHA256SUMS".to_string()));
    }

    #[test]
    fn select_assets_is_case_insensitive() {
        let assets = vec![
            asset("PILOT-SETUP-0.3.0.EXE"),
            asset("pilot-setup-0.3.0.exe.sha256"),
        ];
        let (installer, checksum) = select_assets(&assets);
        assert_eq!(
            installer.map(|a| a.name),
            Some("PILOT-SETUP-0.3.0.EXE".to_string())
        );
        assert_eq!(
            checksum.map(|a| a.name),
            Some("pilot-setup-0.3.0.exe.sha256".to_string())
        );
    }

    #[test]
    fn select_assets_falls_back_to_any_setup_exe() {
        let assets = vec![
            asset("pilot.exe"),
            asset("MyApp-Setup-1.0.exe"),
            asset("MyApp-Setup-1.0.exe.sha256sum"),
        ];
        let (installer, checksum) = select_assets(&assets);
        assert_eq!(
            installer.map(|a| a.name),
            Some("MyApp-Setup-1.0.exe".to_string())
        );
        assert_eq!(
            checksum.map(|a| a.name),
            Some("MyApp-Setup-1.0.exe.sha256sum".to_string())
        );
    }

    #[test]
    fn select_assets_checksum_variants() {
        let cases = [
            (vec![asset("SHA256SUMS.txt")], Some("SHA256SUMS.txt")),
            (vec![asset("checksums.txt")], None),
            (vec![asset("release.sha256")], Some("release.sha256")),
            (
                vec![asset("checksums.sha256sum")],
                Some("checksums.sha256sum"),
            ),
            (vec![asset("sha256sums")], Some("sha256sums")),
            (
                vec![asset("SHA256SUMS"), asset("other.sha256")],
                Some("SHA256SUMS"),
            ),
        ];
        for (assets, expected) in cases {
            let (_, checksum) = select_assets(&assets);
            assert_eq!(checksum.map(|a| a.name).as_deref(), expected);
        }
    }

    #[test]
    fn select_assets_returns_none_when_missing() {
        let assets = vec![asset("pilot.exe"), asset("README.md"), asset("notes.txt")];
        let (installer, checksum) = select_assets(&assets);
        assert!(installer.is_none());
        assert!(checksum.is_none());
        assert!(select_assets(&[]).0.is_none());
        assert!(select_assets(&[]).1.is_none());
    }

    #[test]
    fn new_honours_api_base_env_and_normalizes() {
        let key = "PILOT_UPDATE_API_BASE";
        let previous = std::env::var(key).ok();
        std::env::set_var(key, "http://127.0.0.1:9999/api/");
        let client = UpdateClient::new("erikibolya/pilot");
        assert_eq!(client.api_base(), "http://127.0.0.1:9999/api");
        assert_eq!(client.repo(), "erikibolya/pilot");
        std::env::remove_var(key);
        let default_client = UpdateClient::new("erikibolya/pilot");
        assert_eq!(default_client.api_base(), DEFAULT_API_BASE);
        if let Some(previous) = previous {
            std::env::set_var(key, previous);
        }
    }

    #[test]
    fn with_api_base_trims_slashes_and_empty_falls_back() {
        let client = UpdateClient::with_api_base("/owner/repo/", "https://example.invalid/api///");
        assert_eq!(client.repo(), "owner/repo");
        assert_eq!(client.api_base(), "https://example.invalid/api");
        let fallback = UpdateClient::with_api_base("owner/repo", "   ");
        assert_eq!(fallback.api_base(), DEFAULT_API_BASE);
    }

    // -----------------------------------------------------------------------
    // check()
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn check_404_means_no_releases() {
        let server = MockServer::start(
            1,
            Box::new(|_| {
                (
                    404,
                    "application/json".to_string(),
                    br#"{"message":"Not Found"}"#.to_vec(),
                )
            }),
        )
        .await;
        let client = UpdateClient::with_api_base("erikibolya/pilot", &server.base);
        let status = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
            .await
            .expect("check timed out")
            .expect("check failed");
        assert_eq!(status, UpdateStatus::NoReleases);
        assert_eq!(server.requests().len(), 1);
    }

    #[tokio::test]
    async fn check_available_release_selects_assets_and_headers() {
        let body = release_json(
            "v0.2.0",
            Some("Pilot 0.2.0"),
            Some("## Novinky\n- oprava"),
            &[
                (
                    "Pilot-Setup-0.2.0.exe",
                    "https://example.invalid/Pilot-Setup-0.2.0.exe",
                    1234,
                ),
                ("pilot.exe", "https://example.invalid/pilot.exe", 500),
                ("SHA256SUMS", "https://example.invalid/SHA256SUMS", 130),
            ],
        );
        let server = MockServer::start(
            1,
            Box::new(move |_| (200, "application/json".to_string(), body.clone())),
        )
        .await;
        // Trailing slash on the base must not produce a double slash.
        let client = UpdateClient::with_api_base("erikibolya/pilot", format!("{}/", server.base));
        let status = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
            .await
            .expect("check timed out")
            .expect("check failed");
        match status {
            UpdateStatus::Available {
                current,
                latest,
                release,
            } => {
                assert_eq!(current, "0.1.0");
                assert_eq!(latest, "0.2.0");
                assert_eq!(release.tag, "v0.2.0");
                assert_eq!(release.version, "0.2.0");
                assert_eq!(release.name, "Pilot 0.2.0");
                assert_eq!(release.notes, "## Novinky\n- oprava");
                assert_eq!(
                    release.html_url,
                    "https://github.com/erikibolya/pilot/releases/tag/v0.2.0"
                );
                assert_eq!(
                    release.installer.as_ref().map(|a| a.name.as_str()),
                    Some("Pilot-Setup-0.2.0.exe")
                );
                assert_eq!(release.installer.as_ref().map(|a| a.size), Some(1234));
                assert_eq!(
                    release.checksum.as_ref().map(|a| a.name.as_str()),
                    Some("SHA256SUMS")
                );
                assert_eq!(release.assets.len(), 3);
            }
            other => panic!("expected Available, got {other:?}"),
        }
        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        let request = requests[0].to_ascii_lowercase();
        assert!(
            request.starts_with("get /repos/erikibolya/pilot/releases/latest http/1.1"),
            "unexpected request line: {}",
            requests[0]
        );
        assert!(
            request.contains(&format!("user-agent: pilot-updater/{}", env!("CARGO_PKG_VERSION"))),
            "missing user agent: {}",
            requests[0]
        );
        assert!(
            request.contains("accept: application/vnd.github+json"),
            "missing accept header: {}",
            requests[0]
        );
    }

    #[tokio::test]
    async fn check_same_version_is_up_to_date() {
        let body = release_json(
            "v0.2.0",
            Some("Pilot 0.2.0"),
            None,
            &[(
                "Pilot-Setup-0.2.0.exe",
                "https://example.invalid/Pilot-Setup-0.2.0.exe",
                1234,
            )],
        );
        let server = MockServer::start(
            1,
            Box::new(move |_| (200, "application/json".to_string(), body.clone())),
        )
        .await;
        let client = UpdateClient::with_api_base("erikibolya/pilot", &server.base);
        let status = tokio::time::timeout(TEST_TIMEOUT, client.check("0.2.0"))
            .await
            .expect("check timed out")
            .expect("check failed");
        assert_eq!(
            status,
            UpdateStatus::UpToDate {
                current: "0.2.0".to_string(),
                latest: "0.2.0".to_string(),
            }
        );
    }

    #[tokio::test]
    async fn check_newer_current_is_up_to_date() {
        let body = release_json("v0.2.0", None, None, &[]);
        let server = MockServer::start(
            1,
            Box::new(move |_| (200, "application/json".to_string(), body.clone())),
        )
        .await;
        let client = UpdateClient::with_api_base("erikibolya/pilot", &server.base);
        let status = tokio::time::timeout(TEST_TIMEOUT, client.check("0.3.0"))
            .await
            .expect("check timed out")
            .expect("check failed");
        assert_eq!(
            status,
            UpdateStatus::UpToDate {
                current: "0.3.0".to_string(),
                latest: "0.2.0".to_string(),
            }
        );
    }

    #[tokio::test]
    async fn check_falls_back_to_tag_for_missing_name_and_body() {
        let json = serde_json::json!({
            "tag_name": "v0.5.0",
            "html_url": "https://github.com/erikibolya/pilot/releases/tag/v0.5.0",
            "assets": [],
        });
        let body = serde_json::to_vec(&json).expect("json");
        let server = MockServer::start(
            1,
            Box::new(move |_| (200, "application/json".to_string(), body.clone())),
        )
        .await;
        let client = UpdateClient::with_api_base("erikibolya/pilot", &server.base);
        let status = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
            .await
            .expect("check timed out")
            .expect("check failed");
        match status {
            UpdateStatus::Available { release, .. } => {
                assert_eq!(release.tag, "v0.5.0");
                assert_eq!(release.version, "0.5.0");
                assert_eq!(release.name, "v0.5.0");
                assert_eq!(release.notes, "");
                assert!(release.installer.is_none());
                assert!(release.checksum.is_none());
            }
            other => panic!("expected Available, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn check_malformed_json_is_invalid_release() {
        let server = MockServer::start(
            1,
            Box::new(|_| (200, "application/json".to_string(), b"{not json".to_vec())),
        )
        .await;
        let client = UpdateClient::with_api_base("erikibolya/pilot", &server.base);
        let result = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
            .await
            .expect("check timed out");
        assert!(matches!(result, Err(UpdateError::InvalidRelease(_))));
    }

    #[tokio::test]
    async fn check_missing_tag_is_invalid_release() {
        let server = MockServer::start(
            1,
            Box::new(|_| {
                (
                    200,
                    "application/json".to_string(),
                    br#"{"name":"bez tagu","assets":[]}"#.to_vec(),
                )
            }),
        )
        .await;
        let client = UpdateClient::with_api_base("erikibolya/pilot", &server.base);
        let result = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
            .await
            .expect("check timed out");
        assert!(matches!(result, Err(UpdateError::InvalidRelease(_))));
    }

    #[tokio::test]
    async fn check_500_is_http_error() {
        let server = MockServer::start(
            1,
            Box::new(|_| {
                (
                    500,
                    "application/json".to_string(),
                    br#"{"message":"boom"}"#.to_vec(),
                )
            }),
        )
        .await;
        let client = UpdateClient::with_api_base("erikibolya/pilot", &server.base);
        let result = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
            .await
            .expect("check timed out");
        match result {
            Err(UpdateError::Http(message)) => assert!(message.contains("500")),
            other => panic!("expected Http error, got {other:?}"),
        }
    }

    // -----------------------------------------------------------------------
    // download()
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn download_verifies_checksum_and_writes_file() {
        let installer_bytes = b"MZ falesny instalator \x00\x01\x02".to_vec();
        let installer_sha = sha256_hex(&installer_bytes);
        let sums = format!(
            "{}  Pilot-Setup-0.2.0.exe\n{} *pilot.exe\n",
            installer_sha.to_ascii_uppercase(),
            ZERO_SHA
        );
        let served_bytes = installer_bytes.clone();
        let server = MockServer::start(
            2,
            Box::new(move |path| match path {
                "/download/SHA256SUMS" => {
                    (200, "text/plain".to_string(), sums.clone().into_bytes())
                }
                "/download/Pilot-Setup-0.2.0.exe" => (
                    200,
                    "application/octet-stream".to_string(),
                    served_bytes.clone(),
                ),
                _ => (404, "text/plain".to_string(), b"not found".to_vec()),
            }),
        )
        .await;
        let client = UpdateClient::with_api_base("erikibolya/pilot", &server.base);
        let release = fixture_release(&server.base, "Pilot-Setup-0.2.0.exe", true, true);
        let tmp = TempDir::new("download-ok");
        let dest = tmp.path.join("nested").join("PilotUpdates");
        let result = tokio::time::timeout(TEST_TIMEOUT, client.download(&release, &dest))
            .await
            .expect("download timed out")
            .expect("download failed");
        assert_eq!(result.path, dest.join("Pilot-Setup-0.2.0.exe"));
        assert_eq!(result.sha256, installer_sha);
        assert!(result.verified);
        assert_eq!(
            std::fs::read(&result.path).expect("read file"),
            installer_bytes
        );
        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].starts_with("GET /download/SHA256SUMS HTTP/1.1"));
        assert!(requests[1].starts_with("GET /download/Pilot-Setup-0.2.0.exe HTTP/1.1"));
    }

    #[tokio::test]
    async fn download_checksum_mismatch_leaves_no_file() {
        let tampered = b"tohle neni to, co je v SHA256SUMS".to_vec();
        let actual = sha256_hex(&tampered);
        let sums = format!("{ZERO_SHA}  Pilot-Setup-0.2.0.exe\n");
        let served_bytes = tampered.clone();
        let server = MockServer::start(
            2,
            Box::new(move |path| match path {
                "/download/SHA256SUMS" => {
                    (200, "text/plain".to_string(), sums.clone().into_bytes())
                }
                "/download/Pilot-Setup-0.2.0.exe" => (
                    200,
                    "application/octet-stream".to_string(),
                    served_bytes.clone(),
                ),
                _ => (404, "text/plain".to_string(), b"not found".to_vec()),
            }),
        )
        .await;
        let client = UpdateClient::with_api_base("erikibolya/pilot", &server.base);
        let release = fixture_release(&server.base, "Pilot-Setup-0.2.0.exe", true, true);
        let tmp = TempDir::new("download-mismatch");
        let dest = tmp.path.join("out");
        let result = tokio::time::timeout(TEST_TIMEOUT, client.download(&release, &dest))
            .await
            .expect("download timed out");
        match result {
            Err(UpdateError::ChecksumMismatch {
                expected,
                actual: got,
            }) => {
                assert_eq!(expected, ZERO_SHA);
                assert_eq!(got, actual);
            }
            other => panic!("expected ChecksumMismatch, got {other:?}"),
        }
        assert!(!dest.join("Pilot-Setup-0.2.0.exe").exists());
        assert!(!dest.exists());
    }

    #[tokio::test]
    async fn download_missing_checksum_asset_is_error() {
        let client = UpdateClient::with_api_base("erikibolya/pilot", "http://127.0.0.1:1");
        let release = fixture_release("http://127.0.0.1:1", "Pilot-Setup-0.2.0.exe", false, true);
        let tmp = TempDir::new("download-no-checksum");
        let result = tokio::time::timeout(
            TEST_TIMEOUT,
            client.download(&release, &tmp.path.join("out")),
        )
        .await
        .expect("download timed out");
        assert!(matches!(result, Err(UpdateError::MissingChecksum)));
    }

    #[tokio::test]
    async fn download_checksum_without_installer_entry_is_missing_checksum() {
        let sums = format!("{ZERO_SHA}  jiny-soubor.exe\n");
        let server = MockServer::start(
            1,
            Box::new(move |path| match path {
                "/download/SHA256SUMS" => {
                    (200, "text/plain".to_string(), sums.clone().into_bytes())
                }
                _ => (404, "text/plain".to_string(), b"not found".to_vec()),
            }),
        )
        .await;
        let client = UpdateClient::with_api_base("erikibolya/pilot", &server.base);
        let release = fixture_release(&server.base, "Pilot-Setup-0.2.0.exe", true, true);
        let tmp = TempDir::new("download-no-entry");
        let result = tokio::time::timeout(
            TEST_TIMEOUT,
            client.download(&release, &tmp.path.join("out")),
        )
        .await
        .expect("download timed out");
        assert!(matches!(result, Err(UpdateError::MissingChecksum)));
        assert!(!tmp.path.join("out").exists());
    }

    #[tokio::test]
    async fn download_missing_installer_asset_is_error() {
        let client = UpdateClient::with_api_base("erikibolya/pilot", "http://127.0.0.1:1");
        let release = fixture_release("http://127.0.0.1:1", "Pilot-Setup-0.2.0.exe", true, false);
        let tmp = TempDir::new("download-no-installer");
        let result = tokio::time::timeout(
            TEST_TIMEOUT,
            client.download(&release, &tmp.path.join("out")),
        )
        .await
        .expect("download timed out");
        assert!(matches!(result, Err(UpdateError::NoInstallerAsset)));
    }

    #[tokio::test]
    async fn download_rejects_path_traversal_name() {
        let client = UpdateClient::with_api_base("erikibolya/pilot", "http://127.0.0.1:1");
        let release = fixture_release("http://127.0.0.1:1", "..\\evil.exe", true, true);
        let tmp = TempDir::new("download-traversal");
        let result = tokio::time::timeout(
            TEST_TIMEOUT,
            client.download(&release, &tmp.path.join("out")),
        )
        .await
        .expect("download timed out");
        assert!(matches!(result, Err(UpdateError::InvalidRelease(_))));
    }

    #[tokio::test]
    async fn download_checksum_http_error_is_http_error() {
        let server = MockServer::start(
            1,
            Box::new(|_| (404, "text/plain".to_string(), b"missing".to_vec())),
        )
        .await;
        let client = UpdateClient::with_api_base("erikibolya/pilot", &server.base);
        let release = fixture_release(&server.base, "Pilot-Setup-0.2.0.exe", true, true);
        let tmp = TempDir::new("download-checksum-http");
        let result = tokio::time::timeout(
            TEST_TIMEOUT,
            client.download(&release, &tmp.path.join("out")),
        )
        .await
        .expect("download timed out");
        assert!(matches!(result, Err(UpdateError::Http(_))));
    }

    #[tokio::test]
    async fn download_installer_http_error_is_http_error() {
        let installer_sha = sha256_hex(b"data");
        let sums = format!("{installer_sha}  Pilot-Setup-0.2.0.exe\n");
        let server = MockServer::start(
            2,
            Box::new(move |path| match path {
                "/download/SHA256SUMS" => {
                    (200, "text/plain".to_string(), sums.clone().into_bytes())
                }
                _ => (500, "text/plain".to_string(), b"boom".to_vec()),
            }),
        )
        .await;
        let client = UpdateClient::with_api_base("erikibolya/pilot", &server.base);
        let release = fixture_release(&server.base, "Pilot-Setup-0.2.0.exe", true, true);
        let tmp = TempDir::new("download-installer-http");
        let result = tokio::time::timeout(
            TEST_TIMEOUT,
            client.download(&release, &tmp.path.join("out")),
        )
        .await
        .expect("download timed out");
        match result {
            Err(UpdateError::Http(message)) => assert!(message.contains("500")),
            other => panic!("expected Http error, got {other:?}"),
        }
        assert!(!tmp.path.join("out").exists());
    }

    // -----------------------------------------------------------------------
    // run_installer()
    // -----------------------------------------------------------------------

    #[cfg(windows)]
    #[test]
    fn run_installer_missing_file_is_installer_failed() {
        let missing = std::env::temp_dir().join("pilot-update-neexistuje-12345.exe");
        let err = run_installer(&missing).expect_err("chybějící instalátor musí selhat");
        assert!(matches!(err, UpdateError::InstallerFailed(_)));
    }

    #[cfg(windows)]
    #[test]
    fn run_installer_nonzero_exit_is_installer_failed() {
        let exe = Path::new(r"C:\Windows\System32\where.exe");
        if !exe.exists() {
            return;
        }
        let err = run_installer(exe).expect_err("where.exe musí skončit nenulovým kódem");
        assert!(matches!(err, UpdateError::InstallerFailed(_)));
    }

    #[cfg(not(windows))]
    #[test]
    fn run_installer_non_windows_is_config_error() {
        let err = run_installer(Path::new("pilot-setup.exe")).expect_err("non-windows");
        assert!(matches!(err, UpdateError::Config(_)));
    }
}
