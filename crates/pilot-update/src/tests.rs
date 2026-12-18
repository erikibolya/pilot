use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ed25519_dalek::{Signer, SigningKey};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const TEST_TIMEOUT: Duration = Duration::from_secs(5);
const ZERO_SHA: &str = "0000000000000000000000000000000000000000000000000000000000000000";
const ABC_SHA: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
const TEST_SEED: [u8; 32] = [7u8; 32];

type Responder = Box<dyn Fn(&str, &str) -> (u16, String, Vec<u8>) + Send + Sync>;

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
        let base = format!("http://{addr}");
        let base_for_task = base.clone();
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
                let (status, content_type, body) = responder(&path, &base_for_task);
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
        Self { base, requests }
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().expect("requests lock").clone()
    }
}

fn test_signing_key() -> SigningKey {
    SigningKey::from_bytes(&TEST_SEED)
}

fn test_public_key_b64() -> String {
    BASE64.encode(test_signing_key().verifying_key().to_bytes())
}

fn test_client(base: &str) -> UpdateClient {
    UpdateClient::with_public_key("erikibolya/pilot", base, test_public_key_b64())
        .expect("test update client")
}

fn sign_manifest(manifest: &[u8]) -> String {
    BASE64.encode(test_signing_key().sign(manifest).to_bytes())
}

fn manifest_json(
    version: &str,
    installer_name: &str,
    installer_sha: &str,
    installer_size: u64,
    notes: &str,
) -> Vec<u8> {
    let json = serde_json::json!({
        "version": version,
        "tag": format!("v{version}"),
        "name": format!("Pilot {version}"),
        "notes": notes,
        "html_url": format!("https://github.com/erikibolya/pilot/releases/tag/v{version}"),
        "installer": {
            "name": installer_name,
            "sha256": installer_sha,
            "size": installer_size,
        },
        "published_at": "2026-12-18T00:00:00Z",
    });
    serde_json::to_vec(&json).expect("serialize manifest")
}

fn signed_manifest(
    version: &str,
    installer_name: &str,
    installer_sha: &str,
    installer_size: u64,
    notes: &str,
) -> (Vec<u8>, String) {
    let manifest = manifest_json(
        version,
        installer_name,
        installer_sha,
        installer_size,
        notes,
    );
    let signature = sign_manifest(&manifest);
    (manifest, signature)
}

#[derive(Clone)]
struct SignedRelease {
    version: String,
    installer_name: String,
    installer_bytes: Vec<u8>,
    installer_sha: String,
    manifest: Vec<u8>,
    signature: String,
}

fn signed_release(version: &str, installer_bytes: &[u8], notes: &str) -> SignedRelease {
    let installer_name = format!("Pilot-Setup-{version}.exe");
    let installer_sha = sha256_hex(installer_bytes);
    let (manifest, signature) = signed_manifest(
        version,
        &installer_name,
        &installer_sha,
        installer_bytes.len() as u64,
        notes,
    );
    SignedRelease {
        version: version.to_string(),
        installer_name,
        installer_bytes: installer_bytes.to_vec(),
        installer_sha,
        manifest,
        signature,
    }
}

fn release_json(
    tag: &str,
    name: Option<&str>,
    body: Option<&str>,
    assets: &[(String, String, u64)],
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

fn standard_assets(base: &str, release: &SignedRelease) -> Vec<(String, String, u64)> {
    vec![
        (
            release.installer_name.clone(),
            format!("{base}/download/{}", release.installer_name),
            release.installer_bytes.len() as u64,
        ),
        (
            MANIFEST_ASSET_NAME.to_string(),
            format!("{base}/download/{MANIFEST_ASSET_NAME}"),
            release.manifest.len() as u64,
        ),
        (
            MANIFEST_SIGNATURE_ASSET_NAME.to_string(),
            format!("{base}/download/{MANIFEST_SIGNATURE_ASSET_NAME}"),
            release.signature.len() as u64,
        ),
    ]
}

fn standard_release_responder(
    release: SignedRelease,
    tag: String,
    name: Option<String>,
    body: Option<String>,
    extra_assets: Vec<(String, Vec<u8>)>,
) -> Responder {
    Box::new(move |path, base| match path {
        "/repos/erikibolya/pilot/releases/latest" => {
            let mut assets = standard_assets(base, &release);
            for (asset_name, bytes) in &extra_assets {
                assets.push((
                    asset_name.clone(),
                    format!("{base}/download/{asset_name}"),
                    bytes.len() as u64,
                ));
            }
            let release_body = release_json(&tag, name.as_deref(), body.as_deref(), &assets);
            (200, "application/json".to_string(), release_body)
        }
        "/download/Pilot-Update.json" => (
            200,
            "application/json".to_string(),
            release.manifest.clone(),
        ),
        "/download/Pilot-Update.json.sig" => (
            200,
            "text/plain".to_string(),
            release.signature.clone().into_bytes(),
        ),
        p if p == format!("/download/{}", release.installer_name) => (
            200,
            "application/octet-stream".to_string(),
            release.installer_bytes.clone(),
        ),
        p => {
            let found = extra_assets
                .iter()
                .find(|(asset_name, _)| p == format!("/download/{asset_name}"));
            match found {
                Some((_, bytes)) => (200, "application/octet-stream".to_string(), bytes.clone()),
                None => (404, "text/plain".to_string(), b"not found".to_vec()),
            }
        }
    })
}

fn release_info_for(base: &str, release: &SignedRelease) -> ReleaseInfo {
    let installer = ReleaseAsset {
        name: release.installer_name.clone(),
        url: format!("{base}/download/{}", release.installer_name),
        size: release.installer_bytes.len() as u64,
    };
    let assets = vec![
        installer.clone(),
        ReleaseAsset {
            name: MANIFEST_ASSET_NAME.to_string(),
            url: format!("{base}/download/{MANIFEST_ASSET_NAME}"),
            size: release.manifest.len() as u64,
        },
        ReleaseAsset {
            name: MANIFEST_SIGNATURE_ASSET_NAME.to_string(),
            url: format!("{base}/download/{MANIFEST_SIGNATURE_ASSET_NAME}"),
            size: release.signature.len() as u64,
        },
    ];
    ReleaseInfo {
        tag: format!("v{}", release.version),
        version: release.version.clone(),
        name: format!("Pilot {}", release.version),
        notes: String::new(),
        html_url: format!(
            "https://github.com/erikibolya/pilot/releases/tag/v{}",
            release.version
        ),
        installer: Some(installer),
        checksum: None,
        assets,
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

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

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

#[test]
fn embedded_public_key_is_valid_and_used_by_default() {
    let key = decode_public_key(UPDATE_PUBLIC_KEY_B64).expect("embedded public key");
    assert_eq!(key.len(), 32);
    let client = UpdateClient::with_api_base("erikibolya/pilot", "https://example.invalid");
    assert_eq!(client.public_key(), key);
    let via_new = UpdateClient::new("erikibolya/pilot");
    assert_eq!(via_new.public_key(), key);
}

#[test]
fn with_public_key_accepts_valid_and_rejects_invalid_keys() {
    let client = UpdateClient::with_public_key(
        "/owner/repo/",
        " https://example.invalid/api/// ",
        test_public_key_b64(),
    )
    .expect("valid test key");
    assert_eq!(client.repo(), "owner/repo");
    assert_eq!(client.api_base(), "https://example.invalid/api");
    assert_eq!(
        client.public_key(),
        test_signing_key().verifying_key().to_bytes()
    );

    let invalid = [
        String::new(),
        "not base64!".to_string(),
        "AAAA".to_string(),
        BASE64.encode([0u8; 31]),
    ];
    for bad in invalid {
        let result = UpdateClient::with_public_key("owner/repo", "http://127.0.0.1:1", &bad);
        assert!(
            matches!(result, Err(UpdateError::Config(_))),
            "key {bad:?} should be rejected"
        );
    }
}

#[test]
fn verify_manifest_accepts_valid_signature_and_rejects_tampering() {
    let manifest = manifest_json(
        "0.2.0",
        "Pilot-Setup-0.2.0.exe",
        ABC_SHA,
        1234,
        "poznámky",
    );
    let signature = sign_manifest(&manifest);
    let key = test_signing_key().verifying_key().to_bytes();
    assert!(verify_manifest_bytes(&key, &manifest, signature.as_bytes()).is_ok());
    assert!(
        verify_manifest_bytes(&key, &manifest, format!("{signature}\r\n").as_bytes()).is_ok()
    );

    let mut tampered = manifest.clone();
    tampered[0] = b' ';
    assert!(matches!(
        verify_manifest_bytes(&key, &tampered, signature.as_bytes()),
        Err(UpdateError::BadSignature)
    ));

    let production_key = decode_public_key(UPDATE_PUBLIC_KEY_B64).expect("production key");
    assert!(matches!(
        verify_manifest_bytes(&production_key, &manifest, signature.as_bytes()),
        Err(UpdateError::BadSignature)
    ));
    assert!(matches!(
        verify_manifest_bytes(&key, &manifest, b"%%%"),
        Err(UpdateError::BadSignature)
    ));
    assert!(matches!(
        verify_manifest_bytes(&key, &manifest, b"AAAA"),
        Err(UpdateError::BadSignature)
    ));
    assert!(matches!(
        verify_manifest_bytes(&key, &manifest, &[0xff, 0xfe]),
        Err(UpdateError::BadSignature)
    ));
}

#[test]
fn parse_manifest_reads_fields_and_normalizes() {
    let manifest = manifest_json(
        "0.2.0",
        "Pilot-Setup-0.2.0.exe",
        &ABC_SHA.to_ascii_uppercase(),
        1234,
        "poznámky\n- oprava",
    );
    let parsed = parse_manifest(&manifest).expect("valid manifest");
    assert_eq!(parsed.version, "0.2.0");
    assert_eq!(parsed.tag, "v0.2.0");
    assert_eq!(parsed.name, "Pilot 0.2.0");
    assert_eq!(parsed.notes, "poznámky\n- oprava");
    assert_eq!(
        parsed.html_url,
        "https://github.com/erikibolya/pilot/releases/tag/v0.2.0"
    );
    assert_eq!(parsed.installer.name, "Pilot-Setup-0.2.0.exe");
    assert_eq!(parsed.installer.sha256, ABC_SHA);
    assert_eq!(parsed.installer.size, 1234);

    let minimal: UpdateManifest = serde_json::from_value(serde_json::json!({
        "version": "0.3.0",
        "tag": "v0.3.0",
        "installer": {
            "name": "Pilot-Setup-0.3.0.exe",
            "sha256": ABC_SHA,
        }
    }))
    .expect("minimal manifest json");
    let parsed = validate_manifest(minimal).expect("minimal manifest");
    assert_eq!(parsed.name, "v0.3.0");
    assert_eq!(parsed.notes, "");
    assert_eq!(parsed.html_url, "");
    assert_eq!(parsed.installer.size, 0);
}

#[test]
fn parse_manifest_rejects_invalid_fields() {
    let valid_installer = serde_json::json!({
        "name": "Pilot-Setup-0.2.0.exe",
        "sha256": ABC_SHA,
        "size": 10,
    });
    let cases = vec![
        br#"{not json"#.to_vec(),
        serde_json::to_vec(&serde_json::json!({
            "tag": "v0.2.0",
            "installer": valid_installer,
        }))
        .expect("json"),
        serde_json::to_vec(&serde_json::json!({
            "version": "0.2.0",
            "installer": valid_installer,
        }))
        .expect("json"),
        serde_json::to_vec(&serde_json::json!({
            "version": "0.2.0",
            "tag": "v0.2.0",
        }))
        .expect("json"),
        manifest_json("0.2.0", "Pilot-Setup-0.2.0.exe", "not-a-sha", 10, ""),
        manifest_json("0.2.0", "..\\evil.exe", ABC_SHA, 10, ""),
        manifest_json("0.2.0", "../evil.exe", ABC_SHA, 10, ""),
        manifest_json("0.2.0", "", ABC_SHA, 10, ""),
    ];
    for case in cases {
        let result = parse_manifest(&case);
        assert!(
            matches!(result, Err(UpdateError::InvalidRelease(_))),
            "case should be rejected: {}",
            String::from_utf8_lossy(&case)
        );
    }
}

// ---------------------------------------------------------------------------
// check()
// ---------------------------------------------------------------------------

#[tokio::test]
async fn check_404_means_no_releases() {
    let server = MockServer::start(
        1,
        Box::new(|_, _| {
            (
                404,
                "application/json".to_string(),
                br#"{"message":"Not Found"}"#.to_vec(),
            )
        }),
    )
    .await;
    let client = test_client(&server.base);
    let status = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
        .await
        .expect("check timed out")
        .expect("check failed");
    assert_eq!(status, UpdateStatus::NoReleases);
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn check_available_release_selects_assets_and_headers() {
    let installer_bytes = b"MZ falesny instalator 0.2.0".to_vec();
    let release = signed_release("0.2.0", &installer_bytes, "## Novinky\n- oprava");
    let server = MockServer::start(
        3,
        standard_release_responder(
            release.clone(),
            "v0.2.0".to_string(),
            Some("Pilot 0.2.0".to_string()),
            Some("GitHub body se ignoruje".to_string()),
            vec![
                ("pilot.exe".to_string(), b"cli".to_vec()),
                ("SHA256SUMS".to_string(), b"checksums".to_vec()),
            ],
        ),
    )
    .await;
    // Trailing slash on the base must not produce a double slash.
    let client = test_client(&format!("{}/", server.base));
    let status = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
        .await
        .expect("check timed out")
        .expect("check failed");
    match status {
        UpdateStatus::Available {
            current,
            latest,
            release: info,
        } => {
            assert_eq!(current, "0.1.0");
            assert_eq!(latest, "0.2.0");
            assert_eq!(info.tag, "v0.2.0");
            assert_eq!(info.version, "0.2.0");
            assert_eq!(info.name, "Pilot 0.2.0");
            assert_eq!(info.notes, "## Novinky\n- oprava");
            assert_eq!(
                info.html_url,
                "https://github.com/erikibolya/pilot/releases/tag/v0.2.0"
            );
            assert_eq!(
                info.installer.as_ref().map(|a| a.name.as_str()),
                Some("Pilot-Setup-0.2.0.exe")
            );
            assert_eq!(
                info.installer.as_ref().map(|a| a.size),
                Some(installer_bytes.len() as u64)
            );
            assert_eq!(
                info.checksum.as_ref().map(|a| a.name.as_str()),
                Some("SHA256SUMS")
            );
            assert_eq!(info.assets.len(), 5);
        }
        other => panic!("expected Available, got {other:?}"),
    }
    let requests = server.requests();
    assert_eq!(requests.len(), 3);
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
    assert!(
        requests[1].starts_with("GET /download/Pilot-Update.json HTTP/1.1"),
        "unexpected manifest request: {}",
        requests[1]
    );
    assert!(
        requests[2].starts_with("GET /download/Pilot-Update.json.sig HTTP/1.1"),
        "unexpected signature request: {}",
        requests[2]
    );
}

#[tokio::test]
async fn check_same_version_is_up_to_date() {
    let release = signed_release("0.2.0", b"instalator", "");
    let server = MockServer::start(
        3,
        standard_release_responder(
            release,
            "v0.2.0".to_string(),
            Some("Pilot 0.2.0".to_string()),
            None,
            Vec::new(),
        ),
    )
    .await;
    let client = test_client(&server.base);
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
    assert_eq!(server.requests().len(), 3);
}

#[tokio::test]
async fn check_newer_current_is_up_to_date() {
    let release = signed_release("0.2.0", b"instalator", "");
    let server = MockServer::start(
        3,
        standard_release_responder(release, "v0.2.0".to_string(), None, None, Vec::new()),
    )
    .await;
    let client = test_client(&server.base);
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
    assert_eq!(server.requests().len(), 3);
}

#[tokio::test]
async fn check_manifest_is_authoritative_for_metadata() {
    let release = signed_release("0.5.0", b"instalator 0.5.0", "poznámky z manifestu");
    let server = MockServer::start(
        3,
        standard_release_responder(
            release,
            "v0.4.0".to_string(),
            Some("Jiné jméno".to_string()),
            Some("jiné poznámky".to_string()),
            Vec::new(),
        ),
    )
    .await;
    let client = test_client(&server.base);
    let status = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
        .await
        .expect("check timed out")
        .expect("check failed");
    match status {
        UpdateStatus::Available { latest, release, .. } => {
            assert_eq!(latest, "0.5.0");
            assert_eq!(release.tag, "v0.5.0");
            assert_eq!(release.version, "0.5.0");
            assert_eq!(release.name, "Pilot 0.5.0");
            assert_eq!(release.notes, "poznámky z manifestu");
            assert_eq!(
                release.html_url,
                "https://github.com/erikibolya/pilot/releases/tag/v0.5.0"
            );
        }
        other => panic!("expected Available, got {other:?}"),
    }
}

#[tokio::test]
async fn check_malformed_release_json_is_invalid_release() {
    let server = MockServer::start(
        1,
        Box::new(|_, _| (200, "application/json".to_string(), b"{not json".to_vec())),
    )
    .await;
    let client = test_client(&server.base);
    let result = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
        .await
        .expect("check timed out");
    assert!(matches!(result, Err(UpdateError::InvalidRelease(_))));
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn check_missing_manifest_is_missing_manifest_error() {
    let server = MockServer::start(
        1,
        Box::new(|_, base| {
            let assets = vec![(
                "Pilot-Setup-0.2.0.exe".to_string(),
                format!("{base}/download/Pilot-Setup-0.2.0.exe"),
                10,
            )];
            (
                200,
                "application/json".to_string(),
                release_json("v0.2.0", Some("Pilot 0.2.0"), Some("body"), &assets),
            )
        }),
    )
    .await;
    let client = test_client(&server.base);
    let result = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
        .await
        .expect("check timed out");
    assert!(matches!(result, Err(UpdateError::MissingManifest)));
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn check_missing_signature_is_missing_manifest_error() {
    let manifest = manifest_json("0.2.0", "Pilot-Setup-0.2.0.exe", ZERO_SHA, 10, "");
    let server = MockServer::start(
        1,
        Box::new(move |_, base| {
            let assets = vec![
                (
                    "Pilot-Setup-0.2.0.exe".to_string(),
                    format!("{base}/download/Pilot-Setup-0.2.0.exe"),
                    10,
                ),
                (
                    MANIFEST_ASSET_NAME.to_string(),
                    format!("{base}/download/{MANIFEST_ASSET_NAME}"),
                    manifest.len() as u64,
                ),
            ];
            (
                200,
                "application/json".to_string(),
                release_json("v0.2.0", None, None, &assets),
            )
        }),
    )
    .await;
    let client = test_client(&server.base);
    let result = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
        .await
        .expect("check timed out");
    assert!(matches!(result, Err(UpdateError::MissingManifest)));
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn check_signature_without_manifest_is_missing_manifest_error() {
    let release = signed_release("0.2.0", b"instalator", "");
    let signature = release.signature;
    let server = MockServer::start(
        1,
        Box::new(move |_, base| {
            let assets = vec![
                (
                    "Pilot-Setup-0.2.0.exe".to_string(),
                    format!("{base}/download/Pilot-Setup-0.2.0.exe"),
                    10,
                ),
                (
                    MANIFEST_SIGNATURE_ASSET_NAME.to_string(),
                    format!("{base}/download/{MANIFEST_SIGNATURE_ASSET_NAME}"),
                    signature.len() as u64,
                ),
            ];
            (
                200,
                "application/json".to_string(),
                release_json("v0.2.0", None, None, &assets),
            )
        }),
    )
    .await;
    let client = test_client(&server.base);
    let result = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
        .await
        .expect("check timed out");
    assert!(matches!(result, Err(UpdateError::MissingManifest)));
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn check_tampered_manifest_is_bad_signature() {
    let release = signed_release("0.2.0", b"instalator", "");
    let mut tampered = release.manifest.clone();
    tampered.extend_from_slice(b" ");
    let server = MockServer::start(
        3,
        Box::new(move |path, base| match path {
            "/repos/erikibolya/pilot/releases/latest" => {
                let assets = standard_assets(base, &release);
                (
                    200,
                    "application/json".to_string(),
                    release_json("v0.2.0", None, None, &assets),
                )
            }
            "/download/Pilot-Update.json" => (
                200,
                "application/json".to_string(),
                tampered.clone(),
            ),
            "/download/Pilot-Update.json.sig" => (
                200,
                "text/plain".to_string(),
                release.signature.clone().into_bytes(),
            ),
            _ => (404, "text/plain".to_string(), b"not found".to_vec()),
        }),
    )
    .await;
    let client = test_client(&server.base);
    let result = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
        .await
        .expect("check timed out");
    assert!(matches!(result, Err(UpdateError::BadSignature)));
    assert_eq!(server.requests().len(), 3);
}

#[tokio::test]
async fn check_invalid_signature_encoding_is_bad_signature() {
    let mut release = signed_release("0.2.0", b"instalator", "");
    release.signature = "%%% neni base64".to_string();
    let server = MockServer::start(
        3,
        standard_release_responder(release, "v0.2.0".to_string(), None, None, Vec::new()),
    )
    .await;
    let client = test_client(&server.base);
    let result = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
        .await
        .expect("check timed out");
    assert!(matches!(result, Err(UpdateError::BadSignature)));
    assert_eq!(server.requests().len(), 3);
}

#[tokio::test]
async fn check_rejects_signature_not_matching_embedded_key() {
    let release = signed_release("0.2.0", b"instalator", "");
    let server = MockServer::start(
        3,
        standard_release_responder(release, "v0.2.0".to_string(), None, None, Vec::new()),
    )
    .await;
    // with_api_base uses the embedded production public key, so a manifest
    // signed with the test key must be rejected.
    let client = UpdateClient::with_api_base("erikibolya/pilot", &server.base);
    let result = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
        .await
        .expect("check timed out");
    assert!(matches!(result, Err(UpdateError::BadSignature)));
    assert_eq!(server.requests().len(), 3);
}

#[tokio::test]
async fn check_signed_malformed_manifest_is_invalid_release() {
    let manifest = b"{not json".to_vec();
    let signature = sign_manifest(&manifest);
    let served_manifest = manifest.clone();
    let served_signature = signature.clone();
    let server = MockServer::start(
        3,
        Box::new(move |path, base| match path {
            "/repos/erikibolya/pilot/releases/latest" => {
                let assets = vec![
                    (
                        "Pilot-Setup-0.2.0.exe".to_string(),
                        format!("{base}/download/Pilot-Setup-0.2.0.exe"),
                        10,
                    ),
                    (
                        MANIFEST_ASSET_NAME.to_string(),
                        format!("{base}/download/{MANIFEST_ASSET_NAME}"),
                        served_manifest.len() as u64,
                    ),
                    (
                        MANIFEST_SIGNATURE_ASSET_NAME.to_string(),
                        format!("{base}/download/{MANIFEST_SIGNATURE_ASSET_NAME}"),
                        served_signature.len() as u64,
                    ),
                ];
                (
                    200,
                    "application/json".to_string(),
                    release_json("v0.2.0", None, None, &assets),
                )
            }
            "/download/Pilot-Update.json" => (
                200,
                "application/json".to_string(),
                served_manifest.clone(),
            ),
            "/download/Pilot-Update.json.sig" => (
                200,
                "text/plain".to_string(),
                served_signature.clone().into_bytes(),
            ),
            _ => (404, "text/plain".to_string(), b"not found".to_vec()),
        }),
    )
    .await;
    let client = test_client(&server.base);
    let result = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
        .await
        .expect("check timed out");
    assert!(matches!(result, Err(UpdateError::InvalidRelease(_))));
    assert_eq!(server.requests().len(), 3);
}

#[tokio::test]
async fn check_signed_manifest_with_invalid_hash_is_invalid_release() {
    let installer_bytes = b"instalator".to_vec();
    let installer_sha = sha256_hex(&installer_bytes);
    let (manifest, signature) = signed_manifest(
        "0.2.0",
        "Pilot-Setup-0.2.0.exe",
        "not-a-sha",
        installer_bytes.len() as u64,
        "",
    );
    let release = SignedRelease {
        version: "0.2.0".to_string(),
        installer_name: "Pilot-Setup-0.2.0.exe".to_string(),
        installer_bytes,
        installer_sha,
        manifest,
        signature,
    };
    let server = MockServer::start(
        3,
        standard_release_responder(release, "v0.2.0".to_string(), None, None, Vec::new()),
    )
    .await;
    let client = test_client(&server.base);
    let result = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
        .await
        .expect("check timed out");
    assert!(matches!(result, Err(UpdateError::InvalidRelease(_))));
    assert_eq!(server.requests().len(), 3);
}

#[tokio::test]
async fn check_manifest_installer_missing_from_assets_is_no_installer_asset() {
    let release = signed_release("0.2.0", b"instalator", "");
    let served = release.clone();
    let server = MockServer::start(
        3,
        Box::new(move |path, base| match path {
            "/repos/erikibolya/pilot/releases/latest" => {
                let assets = vec![
                    (
                        MANIFEST_ASSET_NAME.to_string(),
                        format!("{base}/download/{MANIFEST_ASSET_NAME}"),
                        served.manifest.len() as u64,
                    ),
                    (
                        MANIFEST_SIGNATURE_ASSET_NAME.to_string(),
                        format!("{base}/download/{MANIFEST_SIGNATURE_ASSET_NAME}"),
                        served.signature.len() as u64,
                    ),
                ];
                (
                    200,
                    "application/json".to_string(),
                    release_json("v0.2.0", None, None, &assets),
                )
            }
            "/download/Pilot-Update.json" => (
                200,
                "application/json".to_string(),
                served.manifest.clone(),
            ),
            "/download/Pilot-Update.json.sig" => (
                200,
                "text/plain".to_string(),
                served.signature.clone().into_bytes(),
            ),
            _ => (404, "text/plain".to_string(), b"not found".to_vec()),
        }),
    )
    .await;
    let client = test_client(&server.base);
    let result = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
        .await
        .expect("check timed out");
    assert!(matches!(result, Err(UpdateError::NoInstallerAsset)));
    assert_eq!(server.requests().len(), 3);
}

#[tokio::test]
async fn check_manifest_installer_size_mismatch_is_invalid_release() {
    let release = signed_release("0.2.0", b"instalator", "");
    let served = release.clone();
    let server = MockServer::start(
        3,
        Box::new(move |path, base| match path {
            "/repos/erikibolya/pilot/releases/latest" => {
                let assets = vec![
                    (
                        served.installer_name.clone(),
                        format!("{base}/download/{}", served.installer_name),
                        served.installer_bytes.len() as u64 + 1,
                    ),
                    (
                        MANIFEST_ASSET_NAME.to_string(),
                        format!("{base}/download/{MANIFEST_ASSET_NAME}"),
                        served.manifest.len() as u64,
                    ),
                    (
                        MANIFEST_SIGNATURE_ASSET_NAME.to_string(),
                        format!("{base}/download/{MANIFEST_SIGNATURE_ASSET_NAME}"),
                        served.signature.len() as u64,
                    ),
                ];
                (
                    200,
                    "application/json".to_string(),
                    release_json("v0.2.0", None, None, &assets),
                )
            }
            "/download/Pilot-Update.json" => (
                200,
                "application/json".to_string(),
                served.manifest.clone(),
            ),
            "/download/Pilot-Update.json.sig" => (
                200,
                "text/plain".to_string(),
                served.signature.clone().into_bytes(),
            ),
            _ => (404, "text/plain".to_string(), b"not found".to_vec()),
        }),
    )
    .await;
    let client = test_client(&server.base);
    let result = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
        .await
        .expect("check timed out");
    assert!(matches!(result, Err(UpdateError::InvalidRelease(_))));
    assert_eq!(server.requests().len(), 3);
}

#[tokio::test]
async fn check_manifest_download_http_error_is_http_error() {
    let release = signed_release("0.2.0", b"instalator", "");
    let server = MockServer::start(
        2,
        Box::new(move |path, base| match path {
            "/repos/erikibolya/pilot/releases/latest" => {
                let assets = standard_assets(base, &release);
                (
                    200,
                    "application/json".to_string(),
                    release_json("v0.2.0", None, None, &assets),
                )
            }
            "/download/Pilot-Update.json" => (
                500,
                "text/plain".to_string(),
                b"boom".to_vec(),
            ),
            _ => (404, "text/plain".to_string(), b"not found".to_vec()),
        }),
    )
    .await;
    let client = test_client(&server.base);
    let result = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
        .await
        .expect("check timed out");
    match result {
        Err(UpdateError::Http(message)) => assert!(message.contains("500")),
        other => panic!("expected Http error, got {other:?}"),
    }
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn check_500_is_http_error() {
    let server = MockServer::start(
        1,
        Box::new(|_, _| {
            (
                500,
                "application/json".to_string(),
                br#"{"message":"boom"}"#.to_vec(),
            )
        }),
    )
    .await;
    let client = test_client(&server.base);
    let result = tokio::time::timeout(TEST_TIMEOUT, client.check("0.1.0"))
        .await
        .expect("check timed out");
    match result {
        Err(UpdateError::Http(message)) => assert!(message.contains("500")),
        other => panic!("expected Http error, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// download()
// ---------------------------------------------------------------------------

#[tokio::test]
async fn download_verifies_manifest_hash_and_ignores_checksum_asset() {
    let installer_bytes = b"MZ falesny instalator \x00\x01\x02".to_vec();
    let release = signed_release("0.2.0", &installer_bytes, "");
    let served = release.clone();
    let server = MockServer::start(
        3,
        Box::new(move |path, _base| match path {
            "/download/Pilot-Update.json" => (
                200,
                "application/json".to_string(),
                served.manifest.clone(),
            ),
            "/download/Pilot-Update.json.sig" => (
                200,
                "text/plain".to_string(),
                served.signature.clone().into_bytes(),
            ),
            p if p == format!("/download/{}", served.installer_name) => (
                200,
                "application/octet-stream".to_string(),
                served.installer_bytes.clone(),
            ),
            "/download/SHA256SUMS" => (
                200,
                "text/plain".to_string(),
                format!("{ZERO_SHA}  Pilot-Setup-0.2.0.exe\n").into_bytes(),
            ),
            _ => (404, "text/plain".to_string(), b"not found".to_vec()),
        }),
    )
    .await;
    let client = test_client(&server.base);
    let checksum = ReleaseAsset {
        name: "SHA256SUMS".to_string(),
        url: format!("{}/download/SHA256SUMS", server.base),
        size: 90,
    };
    let mut info = release_info_for(&server.base, &release);
    info.checksum = Some(checksum.clone());
    info.assets.push(checksum);
    let tmp = TempDir::new("download-ok");
    let dest = tmp.path.join("nested").join("PilotUpdates");
    let result = tokio::time::timeout(TEST_TIMEOUT, client.download(&info, &dest))
        .await
        .expect("download timed out")
        .expect("download failed");
    assert_eq!(result.path, dest.join("Pilot-Setup-0.2.0.exe"));
    assert_eq!(result.sha256, release.installer_sha);
    assert!(result.verified);
    assert_eq!(
        std::fs::read(&result.path).expect("read file"),
        installer_bytes
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 3);
    assert!(requests[0].starts_with("GET /download/Pilot-Update.json HTTP/1.1"));
    assert!(requests[1].starts_with("GET /download/Pilot-Update.json.sig HTTP/1.1"));
    assert!(requests[2].starts_with("GET /download/Pilot-Setup-0.2.0.exe HTTP/1.1"));
}

#[tokio::test]
async fn download_hash_mismatch_leaves_no_file() {
    let good = b"spravny instalator".to_vec();
    let tampered = b"podvrzeny instalator".to_vec();
    let release = signed_release("0.2.0", &good, "");
    let expected = release.installer_sha.clone();
    let actual = sha256_hex(&tampered);
    let served = release.clone();
    let server = MockServer::start(
        3,
        Box::new(move |path, _base| match path {
            "/download/Pilot-Update.json" => (
                200,
                "application/json".to_string(),
                served.manifest.clone(),
            ),
            "/download/Pilot-Update.json.sig" => (
                200,
                "text/plain".to_string(),
                served.signature.clone().into_bytes(),
            ),
            p if p == format!("/download/{}", served.installer_name) => (
                200,
                "application/octet-stream".to_string(),
                tampered.clone(),
            ),
            _ => (404, "text/plain".to_string(), b"not found".to_vec()),
        }),
    )
    .await;
    let client = test_client(&server.base);
    let info = release_info_for(&server.base, &release);
    let tmp = TempDir::new("download-mismatch");
    let dest = tmp.path.join("out");
    let result = tokio::time::timeout(TEST_TIMEOUT, client.download(&info, &dest))
        .await
        .expect("download timed out");
    match result {
        Err(UpdateError::ChecksumMismatch {
            expected: got_expected,
            actual: got_actual,
        }) => {
            assert_eq!(got_expected, expected);
            assert_eq!(got_actual, actual);
        }
        other => panic!("expected ChecksumMismatch, got {other:?}"),
    }
    assert!(!dest.join("Pilot-Setup-0.2.0.exe").exists());
    assert!(!dest.exists());
    assert_eq!(server.requests().len(), 3);
}

#[tokio::test]
async fn download_missing_manifest_asset_is_error() {
    let base = "http://127.0.0.1:1";
    let client = test_client(base);
    let installer = ReleaseAsset {
        name: "Pilot-Setup-0.2.0.exe".to_string(),
        url: format!("{base}/download/Pilot-Setup-0.2.0.exe"),
        size: 10,
    };
    let info = ReleaseInfo {
        tag: "v0.2.0".to_string(),
        version: "0.2.0".to_string(),
        name: "Pilot 0.2.0".to_string(),
        notes: String::new(),
        html_url: "https://github.com/erikibolya/pilot/releases/tag/v0.2.0".to_string(),
        installer: Some(installer.clone()),
        checksum: None,
        assets: vec![installer],
    };
    let tmp = TempDir::new("download-no-manifest");
    let result = tokio::time::timeout(
        TEST_TIMEOUT,
        client.download(&info, &tmp.path.join("out")),
    )
    .await
    .expect("download timed out");
    assert!(matches!(result, Err(UpdateError::MissingManifest)));
    assert!(!tmp.path.join("out").exists());
}

#[tokio::test]
async fn download_missing_signature_asset_is_error() {
    let base = "http://127.0.0.1:1";
    let client = test_client(base);
    let info = ReleaseInfo {
        tag: "v0.2.0".to_string(),
        version: "0.2.0".to_string(),
        name: "Pilot 0.2.0".to_string(),
        notes: String::new(),
        html_url: "https://github.com/erikibolya/pilot/releases/tag/v0.2.0".to_string(),
        installer: None,
        checksum: None,
        assets: vec![ReleaseAsset {
            name: MANIFEST_ASSET_NAME.to_string(),
            url: format!("{base}/download/{MANIFEST_ASSET_NAME}"),
            size: 10,
        }],
    };
    let tmp = TempDir::new("download-no-sig");
    let result = tokio::time::timeout(
        TEST_TIMEOUT,
        client.download(&info, &tmp.path.join("out")),
    )
    .await
    .expect("download timed out");
    assert!(matches!(result, Err(UpdateError::MissingManifest)));
    assert!(!tmp.path.join("out").exists());
}

#[tokio::test]
async fn download_tampered_signature_is_bad_signature() {
    let release = signed_release("0.2.0", b"instalator", "");
    let other = signed_release("0.2.0", b"jiny instalator", "");
    let served = release.clone();
    let wrong_signature = other.signature;
    let server = MockServer::start(
        2,
        Box::new(move |path, _base| match path {
            "/download/Pilot-Update.json" => (
                200,
                "application/json".to_string(),
                served.manifest.clone(),
            ),
            "/download/Pilot-Update.json.sig" => (
                200,
                "text/plain".to_string(),
                wrong_signature.clone().into_bytes(),
            ),
            _ => (404, "text/plain".to_string(), b"not found".to_vec()),
        }),
    )
    .await;
    let client = test_client(&server.base);
    let info = release_info_for(&server.base, &release);
    let tmp = TempDir::new("download-bad-sig");
    let result = tokio::time::timeout(
        TEST_TIMEOUT,
        client.download(&info, &tmp.path.join("out")),
    )
    .await
    .expect("download timed out");
    assert!(matches!(result, Err(UpdateError::BadSignature)));
    assert!(!tmp.path.join("out").exists());
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn download_missing_installer_asset_is_error() {
    let release = signed_release("0.2.0", b"instalator", "");
    let served = release.clone();
    let server = MockServer::start(
        2,
        Box::new(move |path, _base| match path {
            "/download/Pilot-Update.json" => (
                200,
                "application/json".to_string(),
                served.manifest.clone(),
            ),
            "/download/Pilot-Update.json.sig" => (
                200,
                "text/plain".to_string(),
                served.signature.clone().into_bytes(),
            ),
            _ => (404, "text/plain".to_string(), b"not found".to_vec()),
        }),
    )
    .await;
    let client = test_client(&server.base);
    let mut info = release_info_for(&server.base, &release);
    info.installer = None;
    info.assets.retain(|asset| {
        asset.name == MANIFEST_ASSET_NAME || asset.name == MANIFEST_SIGNATURE_ASSET_NAME
    });
    let tmp = TempDir::new("download-no-installer");
    let result = tokio::time::timeout(
        TEST_TIMEOUT,
        client.download(&info, &tmp.path.join("out")),
    )
    .await
    .expect("download timed out");
    assert!(matches!(result, Err(UpdateError::NoInstallerAsset)));
    assert!(!tmp.path.join("out").exists());
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn download_does_not_use_release_installer_with_different_name() {
    let release = signed_release("0.2.0", b"instalator", "");
    let served = release.clone();
    let server = MockServer::start(
        2,
        Box::new(move |path, _base| match path {
            "/download/Pilot-Update.json" => (
                200,
                "application/json".to_string(),
                served.manifest.clone(),
            ),
            "/download/Pilot-Update.json.sig" => (
                200,
                "text/plain".to_string(),
                served.signature.clone().into_bytes(),
            ),
            _ => (404, "text/plain".to_string(), b"not found".to_vec()),
        }),
    )
    .await;
    let client = test_client(&server.base);
    let mut info = release_info_for(&server.base, &release);
    info.installer = Some(ReleaseAsset {
        name: "Pilot-Setup-9.9.9.exe".to_string(),
        url: format!("{}/download/Pilot-Setup-9.9.9.exe", server.base),
        size: 10,
    });
    info.assets.retain(|asset| {
        asset.name == MANIFEST_ASSET_NAME || asset.name == MANIFEST_SIGNATURE_ASSET_NAME
    });
    let tmp = TempDir::new("download-wrong-name");
    let result = tokio::time::timeout(
        TEST_TIMEOUT,
        client.download(&info, &tmp.path.join("out")),
    )
    .await
    .expect("download timed out");
    assert!(matches!(result, Err(UpdateError::NoInstallerAsset)));
    assert!(!tmp.path.join("out").exists());
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn download_falls_back_to_release_installer_with_matching_name() {
    let release = signed_release("0.2.0", b"instalator", "");
    let served = release.clone();
    let server = MockServer::start(
        3,
        Box::new(move |path, _base| match path {
            "/download/Pilot-Update.json" => (
                200,
                "application/json".to_string(),
                served.manifest.clone(),
            ),
            "/download/Pilot-Update.json.sig" => (
                200,
                "text/plain".to_string(),
                served.signature.clone().into_bytes(),
            ),
            p if p == format!("/download/{}", served.installer_name) => (
                200,
                "application/octet-stream".to_string(),
                served.installer_bytes.clone(),
            ),
            _ => (404, "text/plain".to_string(), b"not found".to_vec()),
        }),
    )
    .await;
    let client = test_client(&server.base);
    let mut info = release_info_for(&server.base, &release);
    info.assets.retain(|asset| {
        asset.name == MANIFEST_ASSET_NAME || asset.name == MANIFEST_SIGNATURE_ASSET_NAME
    });
    let tmp = TempDir::new("download-fallback");
    let dest = tmp.path.join("out");
    let result = tokio::time::timeout(TEST_TIMEOUT, client.download(&info, &dest))
        .await
        .expect("download timed out")
        .expect("download failed");
    assert_eq!(result.path, dest.join("Pilot-Setup-0.2.0.exe"));
    assert_eq!(result.sha256, release.installer_sha);
    assert!(result.verified);
    assert_eq!(server.requests().len(), 3);
}

#[tokio::test]
async fn download_rejects_path_traversal_name_in_manifest() {
    let (manifest, signature) =
        signed_manifest("0.2.0", "..\\evil.exe", ABC_SHA, 10, "");
    let served_manifest = manifest.clone();
    let served_signature = signature.clone();
    let server = MockServer::start(
        2,
        Box::new(move |path, _base| match path {
            "/download/Pilot-Update.json" => (
                200,
                "application/json".to_string(),
                served_manifest.clone(),
            ),
            "/download/Pilot-Update.json.sig" => (
                200,
                "text/plain".to_string(),
                served_signature.clone().into_bytes(),
            ),
            _ => (404, "text/plain".to_string(), b"not found".to_vec()),
        }),
    )
    .await;
    let client = test_client(&server.base);
    let base = &server.base;
    let info = ReleaseInfo {
        tag: "v0.2.0".to_string(),
        version: "0.2.0".to_string(),
        name: "Pilot 0.2.0".to_string(),
        notes: String::new(),
        html_url: "https://github.com/erikibolya/pilot/releases/tag/v0.2.0".to_string(),
        installer: Some(ReleaseAsset {
            name: "..\\evil.exe".to_string(),
            url: format!("{base}/download/evil.exe"),
            size: 10,
        }),
        checksum: None,
        assets: vec![
            ReleaseAsset {
                name: MANIFEST_ASSET_NAME.to_string(),
                url: format!("{base}/download/{MANIFEST_ASSET_NAME}"),
                size: manifest.len() as u64,
            },
            ReleaseAsset {
                name: MANIFEST_SIGNATURE_ASSET_NAME.to_string(),
                url: format!("{base}/download/{MANIFEST_SIGNATURE_ASSET_NAME}"),
                size: signature.len() as u64,
            },
        ],
    };
    let tmp = TempDir::new("download-traversal");
    let result = tokio::time::timeout(
        TEST_TIMEOUT,
        client.download(&info, &tmp.path.join("out")),
    )
    .await
    .expect("download timed out");
    assert!(matches!(result, Err(UpdateError::InvalidRelease(_))));
    assert!(!tmp.path.join("out").exists());
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn download_manifest_http_error_is_http_error() {
    let server = MockServer::start(
        1,
        Box::new(|_, _| (500, "text/plain".to_string(), b"boom".to_vec())),
    )
    .await;
    let client = test_client(&server.base);
    let base = &server.base;
    let info = ReleaseInfo {
        tag: "v0.2.0".to_string(),
        version: "0.2.0".to_string(),
        name: "Pilot 0.2.0".to_string(),
        notes: String::new(),
        html_url: "https://github.com/erikibolya/pilot/releases/tag/v0.2.0".to_string(),
        installer: None,
        checksum: None,
        assets: vec![
            ReleaseAsset {
                name: MANIFEST_ASSET_NAME.to_string(),
                url: format!("{base}/download/{MANIFEST_ASSET_NAME}"),
                size: 10,
            },
            ReleaseAsset {
                name: MANIFEST_SIGNATURE_ASSET_NAME.to_string(),
                url: format!("{base}/download/{MANIFEST_SIGNATURE_ASSET_NAME}"),
                size: 10,
            },
        ],
    };
    let tmp = TempDir::new("download-manifest-http");
    let result = tokio::time::timeout(
        TEST_TIMEOUT,
        client.download(&info, &tmp.path.join("out")),
    )
    .await
    .expect("download timed out");
    match result {
        Err(UpdateError::Http(message)) => assert!(message.contains("500")),
        other => panic!("expected Http error, got {other:?}"),
    }
    assert!(!tmp.path.join("out").exists());
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn download_signature_http_error_is_http_error() {
    let server = MockServer::start(
        2,
        Box::new(|path, _| match path {
            "/download/Pilot-Update.json" => {
                (200, "application/json".to_string(), b"{}".to_vec())
            }
            "/download/Pilot-Update.json.sig" => {
                (500, "text/plain".to_string(), b"boom".to_vec())
            }
            _ => (404, "text/plain".to_string(), b"not found".to_vec()),
        }),
    )
    .await;
    let client = test_client(&server.base);
    let base = &server.base;
    let info = ReleaseInfo {
        tag: "v0.2.0".to_string(),
        version: "0.2.0".to_string(),
        name: "Pilot 0.2.0".to_string(),
        notes: String::new(),
        html_url: "https://github.com/erikibolya/pilot/releases/tag/v0.2.0".to_string(),
        installer: None,
        checksum: None,
        assets: vec![
            ReleaseAsset {
                name: MANIFEST_ASSET_NAME.to_string(),
                url: format!("{base}/download/{MANIFEST_ASSET_NAME}"),
                size: 2,
            },
            ReleaseAsset {
                name: MANIFEST_SIGNATURE_ASSET_NAME.to_string(),
                url: format!("{base}/download/{MANIFEST_SIGNATURE_ASSET_NAME}"),
                size: 10,
            },
        ],
    };
    let tmp = TempDir::new("download-sig-http");
    let result = tokio::time::timeout(
        TEST_TIMEOUT,
        client.download(&info, &tmp.path.join("out")),
    )
    .await
    .expect("download timed out");
    match result {
        Err(UpdateError::Http(message)) => assert!(message.contains("500")),
        other => panic!("expected Http error, got {other:?}"),
    }
    assert!(!tmp.path.join("out").exists());
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn download_installer_http_error_is_http_error() {
    let release = signed_release("0.2.0", b"instalator", "");
    let served = release.clone();
    let server = MockServer::start(
        3,
        Box::new(move |path, _| match path {
            "/download/Pilot-Update.json" => (
                200,
                "application/json".to_string(),
                served.manifest.clone(),
            ),
            "/download/Pilot-Update.json.sig" => (
                200,
                "text/plain".to_string(),
                served.signature.clone().into_bytes(),
            ),
            "/download/Pilot-Setup-0.2.0.exe" => {
                (500, "text/plain".to_string(), b"boom".to_vec())
            }
            _ => (404, "text/plain".to_string(), b"not found".to_vec()),
        }),
    )
    .await;
    let client = test_client(&server.base);
    let info = release_info_for(&server.base, &release);
    let tmp = TempDir::new("download-installer-http");
    let result = tokio::time::timeout(
        TEST_TIMEOUT,
        client.download(&info, &tmp.path.join("out")),
    )
    .await
    .expect("download timed out");
    match result {
        Err(UpdateError::Http(message)) => assert!(message.contains("500")),
        other => panic!("expected Http error, got {other:?}"),
    }
    assert!(!tmp.path.join("out").exists());
    assert_eq!(server.requests().len(), 3);
}

#[tokio::test]
async fn download_manifest_size_mismatch_is_invalid_release() {
    let installer_bytes = b"instalator".to_vec();
    let installer_sha = sha256_hex(&installer_bytes);
    let (manifest, signature) = signed_manifest(
        "0.2.0",
        "Pilot-Setup-0.2.0.exe",
        &installer_sha,
        installer_bytes.len() as u64 + 1,
        "",
    );
    let served_manifest = manifest.clone();
    let served_signature = signature.clone();
    let served_installer = installer_bytes.clone();
    let server = MockServer::start(
        3,
        Box::new(move |path, _| match path {
            "/download/Pilot-Update.json" => (
                200,
                "application/json".to_string(),
                served_manifest.clone(),
            ),
            "/download/Pilot-Update.json.sig" => (
                200,
                "text/plain".to_string(),
                served_signature.clone().into_bytes(),
            ),
            "/download/Pilot-Setup-0.2.0.exe" => (
                200,
                "application/octet-stream".to_string(),
                served_installer.clone(),
            ),
            _ => (404, "text/plain".to_string(), b"not found".to_vec()),
        }),
    )
    .await;
    let client = test_client(&server.base);
    let base = &server.base;
    let installer = ReleaseAsset {
        name: "Pilot-Setup-0.2.0.exe".to_string(),
        url: format!("{base}/download/Pilot-Setup-0.2.0.exe"),
        size: installer_bytes.len() as u64,
    };
    let info = ReleaseInfo {
        tag: "v0.2.0".to_string(),
        version: "0.2.0".to_string(),
        name: "Pilot 0.2.0".to_string(),
        notes: String::new(),
        html_url: "https://github.com/erikibolya/pilot/releases/tag/v0.2.0".to_string(),
        installer: Some(installer.clone()),
        checksum: None,
        assets: vec![
            installer,
            ReleaseAsset {
                name: MANIFEST_ASSET_NAME.to_string(),
                url: format!("{base}/download/{MANIFEST_ASSET_NAME}"),
                size: manifest.len() as u64,
            },
            ReleaseAsset {
                name: MANIFEST_SIGNATURE_ASSET_NAME.to_string(),
                url: format!("{base}/download/{MANIFEST_SIGNATURE_ASSET_NAME}"),
                size: signature.len() as u64,
            },
        ],
    };
    let tmp = TempDir::new("download-size-mismatch");
    let result = tokio::time::timeout(
        TEST_TIMEOUT,
        client.download(&info, &tmp.path.join("out")),
    )
    .await
    .expect("download timed out");
    assert!(matches!(result, Err(UpdateError::InvalidRelease(_))));
    assert!(!tmp.path.join("out").exists());
    assert_eq!(server.requests().len(), 3);
}

// ---------------------------------------------------------------------------
// run_installer()
// ---------------------------------------------------------------------------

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
