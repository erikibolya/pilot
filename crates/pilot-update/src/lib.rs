//! Pilot updater: checks GitHub Releases, verifies the Ed25519-signed update
//! manifest (`Pilot-Update.json` + `Pilot-Update.json.sig`), downloads and
//! verifies the installer (`SHA-256` from the signed manifest) and launches it
//! silently on Windows.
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

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use ed25519_dalek::{Signature, VerifyingKey};
use reqwest::header::{ACCEPT, USER_AGENT};
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// Default GitHub repository that publishes Pilot releases.
pub const DEFAULT_REPO: &str = "erikibolya/pilot";
/// Default GitHub API base URL.
pub const DEFAULT_API_BASE: &str = "https://api.github.com";
/// Base64-encoded raw 32-byte Ed25519 public key used to verify signed update
/// manifests. The matching private seed is kept outside the repository.
pub const UPDATE_PUBLIC_KEY_B64: &str = "w0q5f8yDgAy7KvandfTuRfgZPeM1HMk1mjQjT9gOMvY=";
/// Release asset name of the signed update manifest.
pub const MANIFEST_ASSET_NAME: &str = "Pilot-Update.json";
/// Release asset name of the detached Ed25519 signature over the exact
/// manifest bytes.
pub const MANIFEST_SIGNATURE_ASSET_NAME: &str = "Pilot-Update.json.sig";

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
    #[error("Vydání neobsahuje podepsaný manifest aktualizace (Pilot-Update.json a Pilot-Update.json.sig).")]
    MissingManifest,
    #[error("Podpis aktualizačního manifestu je neplatný.")]
    BadSignature,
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
///
/// Metadata and the installer name come from the verified signed manifest;
/// `assets` keeps every asset attached to the release (including
/// `Pilot-Update.json` and `Pilot-Update.json.sig`, which [`UpdateClient::download`]
/// re-verifies before saving the installer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    /// Original tag, e.g. `v0.2.0`.
    pub tag: String,
    /// Tag without a leading `v`/`V`, e.g. `0.2.0`.
    pub version: String,
    /// Release title; falls back to the tag when the manifest has no name.
    pub name: String,
    /// Release notes; empty when absent.
    pub notes: String,
    /// Link to the release page on GitHub.
    pub html_url: String,
    /// Selected installer asset (matched by the signed manifest).
    pub installer: Option<ReleaseAsset>,
    /// Selected checksum asset (`SHA256SUMS` and similar), kept for
    /// compatibility. The signed manifest hash is authoritative.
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
///
/// Kept for compatibility with older releases; the updater verifies the
/// installer hash from the signed manifest.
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

/// Signed update manifest stored as release asset `Pilot-Update.json`.
#[derive(Debug, Deserialize)]
struct UpdateManifest {
    version: String,
    tag: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    html_url: String,
    installer: ManifestInstaller,
}

#[derive(Debug, Deserialize)]
struct ManifestInstaller {
    name: String,
    sha256: String,
    #[serde(default)]
    size: u64,
}

/// Decode a base64-encoded raw 32-byte Ed25519 public key and validate it.
fn decode_public_key(public_key_b64: &str) -> Result<[u8; 32], UpdateError> {
    let compact: String = public_key_b64
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let bytes = BASE64.decode(compact.as_bytes()).map_err(|err| {
        UpdateError::Config(format!("neplatný veřejný klíč aktualizací: {err}"))
    })?;
    let key: [u8; 32] = bytes.try_into().map_err(|bytes: Vec<u8>| {
        UpdateError::Config(format!(
            "veřejný klíč aktualizací musí mít 32 bajtů, má {}",
            bytes.len()
        ))
    })?;
    VerifyingKey::from_bytes(&key).map_err(|err| {
        UpdateError::Config(format!("neplatný veřejný klíč aktualizací: {err}"))
    })?;
    Ok(key)
}

fn find_manifest_assets(
    assets: &[ReleaseAsset],
) -> Result<(&ReleaseAsset, &ReleaseAsset), UpdateError> {
    let manifest = assets
        .iter()
        .find(|asset| asset.name == MANIFEST_ASSET_NAME)
        .ok_or(UpdateError::MissingManifest)?;
    let signature = assets
        .iter()
        .find(|asset| asset.name == MANIFEST_SIGNATURE_ASSET_NAME)
        .ok_or(UpdateError::MissingManifest)?;
    Ok((manifest, signature))
}

fn parse_release_assets(body: &str) -> Result<Vec<ReleaseAsset>, UpdateError> {
    let raw: GhRelease =
        serde_json::from_str(body).map_err(|err| UpdateError::InvalidRelease(err.to_string()))?;
    let mut assets = Vec::with_capacity(raw.assets.len());
    for asset in raw.assets {
        if asset.browser_download_url.trim().is_empty() {
            return Err(UpdateError::InvalidRelease(format!(
                "asset {:?} nemá URL ke stažení",
                asset.name
            )));
        }
        assets.push(ReleaseAsset {
            name: asset.name,
            url: asset.browser_download_url,
            size: asset.size,
        });
    }
    Ok(assets)
}

/// Verify the detached Ed25519 signature over the exact manifest bytes.
fn verify_manifest_bytes(
    public_key: &[u8; 32],
    manifest_bytes: &[u8],
    signature_bytes: &[u8],
) -> Result<(), UpdateError> {
    let verifying_key = VerifyingKey::from_bytes(public_key)
        .map_err(|_| UpdateError::Config("neplatný veřejný klíč aktualizací".to_string()))?;
    let signature_text = std::str::from_utf8(signature_bytes).map_err(|_| UpdateError::BadSignature)?;
    let compact: String = signature_text
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let raw = BASE64
        .decode(compact.as_bytes())
        .map_err(|_| UpdateError::BadSignature)?;
    let signature_array: [u8; 64] = raw.try_into().map_err(|_| UpdateError::BadSignature)?;
    let signature = Signature::from_bytes(&signature_array);
    verifying_key
        .verify_strict(manifest_bytes, &signature)
        .map_err(|_| UpdateError::BadSignature)
}

fn parse_manifest(bytes: &[u8]) -> Result<UpdateManifest, UpdateError> {
    let manifest: UpdateManifest = serde_json::from_slice(bytes).map_err(|err| {
        UpdateError::InvalidRelease(format!("neplatný manifest aktualizace: {err}"))
    })?;
    validate_manifest(manifest)
}

fn validate_manifest(mut manifest: UpdateManifest) -> Result<UpdateManifest, UpdateError> {
    manifest.version = manifest.version.trim().to_string();
    manifest.tag = manifest.tag.trim().to_string();
    manifest.name = manifest.name.trim().to_string();
    manifest.html_url = manifest.html_url.trim().to_string();
    manifest.installer.sha256 = manifest.installer.sha256.trim().to_ascii_lowercase();

    if manifest.version.is_empty() {
        return Err(UpdateError::InvalidRelease(
            "manifest aktualizace neobsahuje verzi".to_string(),
        ));
    }
    if manifest.tag.is_empty() {
        return Err(UpdateError::InvalidRelease(
            "manifest aktualizace neobsahuje tag".to_string(),
        ));
    }
    if manifest.name.is_empty() {
        manifest.name = manifest.tag.clone();
    }
    if !is_safe_file_name(&manifest.installer.name) {
        return Err(UpdateError::InvalidRelease(format!(
            "neplatný název instalátoru v manifestu {:?}",
            manifest.installer.name
        )));
    }
    let sha = &manifest.installer.sha256;
    if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(UpdateError::InvalidRelease(
            "manifest aktualizace neobsahuje platný SHA-256 instalátoru".to_string(),
        ));
    }
    Ok(manifest)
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
    public_key: [u8; 32],
}

impl UpdateClient {
    /// Create a client for `repo` (`owner/name`) using the embedded production
    /// public key. The API base defaults to `PILOT_UPDATE_API_BASE` or
    /// [`DEFAULT_API_BASE`].
    pub fn new(repo: impl Into<String>) -> Self {
        let api_base =
            non_empty_env("PILOT_UPDATE_API_BASE").unwrap_or_else(|| DEFAULT_API_BASE.to_string());
        Self::with_api_base(repo, api_base)
    }

    /// Create a client with an explicit API base and the embedded production
    /// public key (useful for tests/mirrors).
    pub fn with_api_base(repo: impl Into<String>, api_base: impl Into<String>) -> Self {
        let public_key = decode_public_key(UPDATE_PUBLIC_KEY_B64)
            .expect("embedded update public key must be a valid Ed25519 key");
        Self::build(repo.into(), api_base.into(), public_key)
    }

    /// Create a client with an explicit API base and base64-encoded raw
    /// 32-byte Ed25519 public key. Useful for tests with a throwaway key.
    pub fn with_public_key(
        repo: impl Into<String>,
        api_base: impl Into<String>,
        public_key_b64: impl AsRef<str>,
    ) -> Result<Self, UpdateError> {
        let public_key = decode_public_key(public_key_b64.as_ref())?;
        Ok(Self::build(repo.into(), api_base.into(), public_key))
    }

    fn build(repo: String, api_base: String, public_key: [u8; 32]) -> Self {
        let repo = repo.trim().trim_matches('/').to_string();
        let api_base = normalize_api_base(&api_base);
        let http = reqwest::Client::builder()
            .connect_timeout(CHECK_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            http,
            api_base,
            repo,
            timeout: CHECK_TIMEOUT,
            public_key,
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

    /// Raw 32-byte Ed25519 public key used to verify update manifests.
    pub fn public_key(&self) -> [u8; 32] {
        self.public_key
    }

    fn request(&self, url: &str) -> reqwest::RequestBuilder {
        self.http
            .get(url)
            .header(USER_AGENT, USER_AGENT_VALUE)
            .header(ACCEPT, GITHUB_ACCEPT)
    }

    /// Fetch the latest release, verify its signed manifest and compare it
    /// with `current_version`.
    ///
    /// A `404` from the API means the repository has no published release yet
    /// and yields [`UpdateStatus::NoReleases`]. A release without both
    /// `Pilot-Update.json` and `Pilot-Update.json.sig`, or with an invalid
    /// signature, is rejected; the updater never falls back to unsigned
    /// release metadata.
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
        let assets = parse_release_assets(&body)?;
        let manifest = self.fetch_signed_manifest(&assets).await?;

        let installer = assets
            .iter()
            .find(|asset| asset.name == manifest.installer.name)
            .cloned()
            .ok_or(UpdateError::NoInstallerAsset)?;
        if installer.size > 0
            && manifest.installer.size > 0
            && installer.size != manifest.installer.size
        {
            return Err(UpdateError::InvalidRelease(format!(
                "velikost instalátoru v manifestu ({}) neodpovídá velikosti assetu ({})",
                manifest.installer.size, installer.size
            )));
        }
        let checksum = select_checksum_asset(&assets);
        let release = ReleaseInfo {
            tag: manifest.tag,
            version: manifest.version,
            name: manifest.name,
            notes: manifest.notes,
            html_url: manifest.html_url,
            installer: Some(installer),
            checksum,
            assets,
        };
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
    /// against the signed manifest (re-fetched and re-verified from
    /// `release.assets`) and only then write `<dest_dir>/<installer.name>`.
    ///
    /// The file is never created when verification fails.
    pub async fn download(
        &self,
        release: &ReleaseInfo,
        dest_dir: &Path,
    ) -> Result<DownloadResult, UpdateError> {
        let manifest = self.fetch_signed_manifest(&release.assets).await?;
        let installer = release
            .assets
            .iter()
            .find(|asset| asset.name == manifest.installer.name)
            .cloned()
            .or_else(|| {
                release
                    .installer
                    .clone()
                    .filter(|asset| asset.name == manifest.installer.name)
            })
            .ok_or(UpdateError::NoInstallerAsset)?;

        let bytes = self.fetch_bytes(&installer.url).await?;
        let actual = sha256_hex(&bytes);
        if actual != manifest.installer.sha256 {
            return Err(UpdateError::ChecksumMismatch {
                expected: manifest.installer.sha256,
                actual,
            });
        }
        if manifest.installer.size > 0 && bytes.len() as u64 != manifest.installer.size {
            return Err(UpdateError::InvalidRelease(format!(
                "velikost instalátoru neodpovídá manifestu (očekáváno {}, získáno {})",
                manifest.installer.size,
                bytes.len()
            )));
        }

        std::fs::create_dir_all(dest_dir).map_err(|err| {
            UpdateError::Io(format!(
                "nelze vytvořit složku {}: {err}",
                dest_dir.display()
            ))
        })?;
        let path = dest_dir.join(&manifest.installer.name);
        std::fs::write(&path, &bytes)
            .map_err(|err| UpdateError::Io(format!("nelze uložit {}: {err}", path.display())))?;
        Ok(DownloadResult {
            path,
            sha256: actual,
            verified: true,
        })
    }

    async fn fetch_signed_manifest(
        &self,
        assets: &[ReleaseAsset],
    ) -> Result<UpdateManifest, UpdateError> {
        let (manifest_asset, signature_asset) = find_manifest_assets(assets)?;
        let manifest_bytes = self.fetch_bytes(&manifest_asset.url).await?;
        let signature_bytes = self.fetch_bytes(&signature_asset.url).await?;
        verify_manifest_bytes(&self.public_key, &manifest_bytes, &signature_bytes)?;
        parse_manifest(&manifest_bytes)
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
mod tests;
