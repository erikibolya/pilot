//! Pilot desktop shell: a small native Win32 window (Czech UI) with app info,
//! a GitHub Releases update check and a verified one-click installer launch.
//!
//! The window uses raw Win32 through `windows-sys` (no UI toolkit). Everything
//! except the window itself — status texts, version label, repository
//! selection — is pure and unit-tested on every platform; tests never open a
//! real window.
//!
//! Environment overrides:
//! - `PILOT_GITHUB_REPO` — repository (`owner/name`) for update checks
//!   (default [`pilot_update::DEFAULT_REPO`]).
//! - `PILOT_UPDATE_API_BASE` — API base URL, honoured by
//!   [`pilot_update::UpdateClient::new`].

use pilot_update::{UpdateError, UpdateStatus};

/// Window title and app name.
pub const APP_TITLE: &str = "Pilot";
/// Subtitle shown under the heading.
pub const SUBTITLE: &str = "Český hlasový a obrazovkový asistent · bez mluvení, odpovědi na chipu";
/// Target of the "Otevřít README" button.
pub const README_URL: &str = "https://github.com/erikibolya/pilot#readme";

/// Initial status text before any check ran.
pub const STATUS_INITIAL: &str = "Zatím nezkontrolováno.";
/// Status text while the GitHub release check is running.
pub const STATUS_CHECKING: &str = "Kontroluji aktualizace…";
/// Status text while the installer is downloading.
pub const STATUS_DOWNLOADING: &str = "Stahuji aktualizaci…";
/// Status text right before the downloaded installer is launched.
pub const STATUS_LAUNCHING_INSTALLER: &str = "Spouštím installer…";
/// Status text after the installer finished successfully.
pub const STATUS_INSTALLED: &str = "Aktualizace nainstalována. Spusť Pilot znovu.";

/// Heading text: `Pilot <version>`.
pub fn version_label() -> String {
    format!("Pilot {}", env!("CARGO_PKG_VERSION"))
}

/// Repository used for update checks: `PILOT_GITHUB_REPO` when set and
/// non-empty, otherwise [`pilot_update::DEFAULT_REPO`].
pub fn configured_repo() -> String {
    repo_from_value(std::env::var("PILOT_GITHUB_REPO").ok())
}

fn repo_from_value(value: Option<String>) -> String {
    value
        .map(|repo| repo.trim().to_string())
        .filter(|repo| !repo.is_empty())
        .unwrap_or_else(|| pilot_update::DEFAULT_REPO.to_string())
}

/// First non-empty line of the release notes, trimmed and shortened to at
/// most 120 characters (with an ellipsis when shortened).
pub fn first_notes_line(notes: &str) -> Option<String> {
    let line = notes.lines().map(str::trim).find(|line| !line.is_empty())?;
    const MAX_CHARS: usize = 120;
    let mut chars = line.chars();
    let prefix: String = chars.by_ref().take(MAX_CHARS).collect();
    if chars.next().is_some() {
        Some(format!("{prefix}…"))
    } else {
        Some(prefix)
    }
}

/// Maps a finished update check to the status text and whether the
/// "Stáhnout a nainstalovat" button should be enabled.
pub fn status_for_check(result: &Result<UpdateStatus, UpdateError>) -> (String, bool) {
    match result {
        Ok(UpdateStatus::UpToDate { latest, .. }) => {
            (format!("Máš nejnovější verzi {latest}."), false)
        }
        Ok(UpdateStatus::Available {
            current,
            latest,
            release,
        }) => {
            let mut text = format!("Je dostupná nová verze {latest} (máš {current}).");
            if let Some(line) = first_notes_line(&release.notes) {
                text.push('\n');
                text.push_str(&line);
            }
            (text, true)
        }
        Ok(UpdateStatus::NoReleases) => (
            "Zatím nejsou žádné vydané buildy (žádné GitHub Releases).".to_string(),
            false,
        ),
        Err(err) => (format!("Kontrola se nezdařila: {err}"), false),
    }
}

/// Maps a finished install attempt to the status text and whether the
/// "Stáhnout a nainstalovat" button should be enabled again (retry after a
/// failure while the release info is still known).
pub fn status_for_install(result: &Result<(), UpdateError>) -> (String, bool) {
    match result {
        Ok(()) => (STATUS_INSTALLED.to_string(), false),
        Err(err) => (format!("Aktualizace se nezdařila: {err}"), true),
    }
}

#[cfg(windows)]
mod voice;
#[cfg(windows)]
mod win;

/// Opens the Pilot window and runs the Win32 message loop until closed.
/// Blocking. On non-Windows targets this returns a Czech error message.
#[cfg(windows)]
pub fn run() -> Result<(), String> {
    win::run()
}

/// Opens the Pilot window and runs the Win32 message loop until closed.
/// Blocking. On non-Windows targets this returns a Czech error message.
#[cfg(not(windows))]
pub fn run() -> Result<(), String> {
    Err("Pilot app je dostupný jen na Windows".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pilot_update::{ReleaseAsset, ReleaseInfo};

    fn release_with_notes(notes: &str) -> ReleaseInfo {
        ReleaseInfo {
            tag: "v0.2.0".to_string(),
            version: "0.2.0".to_string(),
            name: "Pilot 0.2.0".to_string(),
            notes: notes.to_string(),
            html_url: "https://github.com/erikibolya/pilot/releases/tag/v0.2.0".to_string(),
            installer: Some(ReleaseAsset {
                name: "Pilot-Setup-0.2.0.exe".to_string(),
                url: "https://example.invalid/Pilot-Setup-0.2.0.exe".to_string(),
                size: 1234,
            }),
            checksum: Some(ReleaseAsset {
                name: "SHA256SUMS".to_string(),
                url: "https://example.invalid/SHA256SUMS".to_string(),
                size: 100,
            }),
            assets: Vec::new(),
        }
    }

    #[test]
    fn version_label_is_pilot_and_crate_version() {
        assert_eq!(
            version_label(),
            format!("Pilot {}", env!("CARGO_PKG_VERSION"))
        );
        assert!(version_label().starts_with("Pilot "));
        assert_eq!(APP_TITLE, "Pilot");
    }

    #[test]
    fn ui_texts_are_czech_and_match_spec() {
        assert_eq!(STATUS_INITIAL, "Zatím nezkontrolováno.");
        assert_eq!(STATUS_CHECKING, "Kontroluji aktualizace…");
        assert_eq!(STATUS_DOWNLOADING, "Stahuji aktualizaci…");
        assert_eq!(STATUS_LAUNCHING_INSTALLER, "Spouštím installer…");
        assert_eq!(
            STATUS_INSTALLED,
            "Aktualizace nainstalována. Spusť Pilot znovu."
        );
        assert_eq!(
            SUBTITLE,
            "Český hlasový a obrazovkový asistent · bez mluvení, odpovědi na chipu"
        );
        assert_eq!(README_URL, "https://github.com/erikibolya/pilot#readme");
    }

    #[test]
    fn configured_repo_prefers_env_value() {
        assert_eq!(repo_from_value(Some("muj/repo".to_string())), "muj/repo");
        assert_eq!(
            repo_from_value(Some("  muj/repo  ".to_string())),
            "muj/repo"
        );
        assert_eq!(
            repo_from_value(Some("   ".to_string())),
            pilot_update::DEFAULT_REPO
        );
        assert_eq!(repo_from_value(None), pilot_update::DEFAULT_REPO);
    }

    #[test]
    fn first_notes_line_skips_blank_lines() {
        assert_eq!(first_notes_line(""), None);
        assert_eq!(first_notes_line("  \n\t\n"), None);
        assert_eq!(
            first_notes_line("\n  ## Novinky  \n- první změna\n- druhá"),
            Some("## Novinky".to_string())
        );
        assert_eq!(
            first_notes_line("první řádek\r\ndruhý řádek"),
            Some("první řádek".to_string())
        );
    }

    #[test]
    fn first_notes_line_truncates_long_lines() {
        let long = "ž".repeat(130);
        let line = first_notes_line(&long).expect("line");
        assert_eq!(line.chars().count(), 121);
        assert!(line.ends_with('…'));
        assert_eq!(line.chars().filter(|c| *c == 'ž').count(), 120);

        let exact = "a".repeat(120);
        assert_eq!(first_notes_line(&exact), Some(exact));
    }

    #[test]
    fn status_up_to_date() {
        let result = Ok(UpdateStatus::UpToDate {
            current: "0.2.0".to_string(),
            latest: "0.2.0".to_string(),
        });
        let (text, install_enabled) = status_for_check(&result);
        assert_eq!(text, "Máš nejnovější verzi 0.2.0.");
        assert!(!install_enabled);
    }

    #[test]
    fn status_available_with_notes_first_line() {
        let result = Ok(UpdateStatus::Available {
            current: "0.1.0".to_string(),
            latest: "0.2.0".to_string(),
            release: release_with_notes("\n## Novinky\n- oprava pádu"),
        });
        let (text, install_enabled) = status_for_check(&result);
        assert_eq!(
            text,
            "Je dostupná nová verze 0.2.0 (máš 0.1.0).\n## Novinky"
        );
        assert!(install_enabled);
    }

    #[test]
    fn status_available_without_notes() {
        let result = Ok(UpdateStatus::Available {
            current: "0.1.0".to_string(),
            latest: "0.2.0".to_string(),
            release: release_with_notes("   "),
        });
        let (text, install_enabled) = status_for_check(&result);
        assert_eq!(text, "Je dostupná nová verze 0.2.0 (máš 0.1.0).");
        assert!(install_enabled);
    }

    #[test]
    fn status_no_releases() {
        let (text, install_enabled) = status_for_check(&Ok(UpdateStatus::NoReleases));
        assert_eq!(
            text,
            "Zatím nejsou žádné vydané buildy (žádné GitHub Releases)."
        );
        assert!(!install_enabled);
    }

    #[test]
    fn status_check_error() {
        let result: Result<UpdateStatus, UpdateError> =
            Err(UpdateError::Http("HTTP 500".to_string()));
        let (text, install_enabled) = status_for_check(&result);
        assert_eq!(text, "Kontrola se nezdařila: HTTP chyba: HTTP 500");
        assert!(!install_enabled);

        let result: Result<UpdateStatus, UpdateError> = Err(UpdateError::ChecksumMismatch {
            expected: "aaa".to_string(),
            actual: "bbb".to_string(),
        });
        let (text, install_enabled) = status_for_check(&result);
        assert!(text.starts_with("Kontrola se nezdařila: "));
        assert!(text.contains("aaa"));
        assert!(text.contains("bbb"));
        assert!(!install_enabled);
    }

    #[test]
    fn install_status_success_and_failure() {
        let (text, install_enabled) = status_for_install(&Ok(()));
        assert_eq!(text, "Aktualizace nainstalována. Spusť Pilot znovu.");
        assert!(!install_enabled);

        let failed: Result<(), UpdateError> =
            Err(UpdateError::InstallerFailed("kód 3".to_string()));
        let (text, install_enabled) = status_for_install(&failed);
        assert_eq!(text, "Aktualizace se nezdařila: Instalátor selhal: kód 3");
        assert!(install_enabled);
    }

    #[test]
    fn update_types_are_send() {
        fn assert_send<T: Send>() {}
        assert_send::<UpdateStatus>();
        assert_send::<UpdateError>();
        assert_send::<ReleaseInfo>();
    }

    #[cfg(not(windows))]
    #[test]
    fn run_on_non_windows_is_czech_error() {
        let err = run().expect_err("non-windows run must fail");
        assert_eq!(err, "Pilot app je dostupný jen na Windows");
    }
}
