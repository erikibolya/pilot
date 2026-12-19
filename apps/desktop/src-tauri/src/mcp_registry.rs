//! One-click MCP app-integration registry.
//!
//! Curated catalog of external MCP servers that let Pilot/OpenCode control
//! desktop applications natively (Blender, GIMP, DaVinci Resolve, OBS, Godot,
//! Ableton, …). Installing an entry registers it with the local OpenCode
//! service via `PUT /api/experimental/mcp/<id>` and records it in Pilot's
//! config so it is re-registered after OpenCode or Pilot restarts.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::state::{self, AppState};

#[derive(Debug, Clone)]
pub struct CatalogEntry {
    pub id: &'static str,
    pub name: &'static str,
    pub target: &'static str,
    pub description: &'static str,
    pub kind: &'static str,
    pub command: &'static [&'static str],
    pub url: Option<&'static str>,
    pub requires: &'static str,
    pub warning: &'static str,
    pub docs_url: &'static str,
    pub category: &'static str,
}

/// Catalog entries are deliberately limited to servers that can be started
/// without a global install (`uvx` / `npx`) or as a remote URL.
pub fn catalog() -> &'static [CatalogEntry] {
    &[
        CatalogEntry {
            id: "blender",
            name: "MCP for Blender",
            target: "Blender",
            category: "3D / grafika",
            description: "Nativní ovládání Blenderu (scéna, objekty, materiály, skripty) přes oficiální MCP add-on.",
            kind: "local",
            command: &["uvx", "mcp-for-blender"],
            url: None,
            requires: "Blender + add-on (uvx mcp-for-blender setup), Python uv",
            warning: "Server umí spouštět Python v Blenderu – používej rozumně a ukládej scény.",
            docs_url: "https://github.com/ahujasid/mcp-for-blender",
        },
        CatalogEntry {
            id: "gimp",
            name: "GIMP MCP",
            target: "GIMP 3.2+",
            category: "3D / grafika",
            description: "Ovládání GIMPu: vrstvy, filtry, export a úpravy obrázků přes lokální plugin.",
            kind: "local",
            command: &["uvx", "gimp-mcp-plugin@latest"],
            url: None,
            requires: "GIMP 3.2+, plugin z `uvx gimp-mcp-plugin@latest install-plugin`, spuštěný MCP server v GIMPu (port 9877)",
            warning: "Destruktivní operace a lokální HTTP port bez dokumentované autentizace – nevystavuj na LAN.",
            docs_url: "https://github.com/gimp-mcp/gimp-mcp",
        },
        CatalogEntry {
            id: "davinci-resolve",
            name: "DaVinci Resolve MCP",
            target: "DaVinci Resolve",
            category: "Video / střih",
            description: "Střih, časová osa, projekty a renderování v DaVinci Resolve přes nativní API.",
            kind: "local",
            command: &["npx", "-y", "davinci-resolve-mcp"],
            url: None,
            requires: "DaVinci Resolve (free verze potřebuje in-app bridge; Studio 21.1+ preferuje oficiální ResolveMCP.exe)",
            warning: "Může spouštět skripty v Resolve; projekt měň pouze vědomě.",
            docs_url: "https://github.com/samuelgursky/davinci-resolve-mcp",
        },
        CatalogEntry {
            id: "obs",
            name: "OBS MCP",
            target: "OBS Studio",
            category: "Video / střih",
            description: "Scény, zdroje, přepínání a streamování v OBS Studiu přes WebSocket v5.",
            kind: "local",
            command: &["npx", "-y", "obs-mcp@latest"],
            url: None,
            requires: "OBS Studio 31+ se zapnutým WebSocket serverem (port 4455) a nastaveným heslem v env OBS_WEBSOCKET_PASSWORD",
            warning: "Komunitní server je méně udržovaný; WebSocket port chraň heslem.",
            docs_url: "https://github.com/royshil/obs-mcp",
        },
        CatalogEntry {
            id: "godot",
            name: "Godot MCP",
            target: "Godot 4",
            category: "Vývoj / hry",
            description: "Spouštění a správa Godot projektu, scén a ladění přes npx server.",
            kind: "local",
            command: &["npx", "-y", "@coding-solo/godot-mcp"],
            url: None,
            requires: "Nainstalovaný Godot 4 (volitelně env GODOT_PATH)",
            warning: "Spouští editor a projekty; server je méně často aktualizovaný.",
            docs_url: "https://github.com/Coding-Solo/godot-mcp",
        },
        CatalogEntry {
            id: "ableton",
            name: "Ableton MCP",
            target: "Ableton Live",
            category: "Audio / hudba",
            description: "Práce s tracky, klipy a browsem v Ableton Live přes Remote Script.",
            kind: "local",
            command: &["uvx", "ableton-mcp"],
            url: None,
            requires: "Ableton Live + Remote Script (`uvx --from ableton-mcp ableton-mcp-install-script`), Python uv",
            warning: "Mění projekt; Remote Script se instaluje do user library.",
            docs_url: "https://github.com/ahujasid/ableton-mcp",
        },
        CatalogEntry {
            id: "windows",
            name: "Windows-MCP",
            target: "Windows 10/11",
            category: "Systém / plocha",
            description: "Nativní Windows computer-use: UI Automation, myš, klávesnice, PowerShell a soubory.",
            kind: "local",
            command: &["uvx", "windows-mcp", "serve"],
            url: None,
            requires: "Python uv (Windows-MCP vyžaduje novější Python)",
            warning: "Plná kontrola desktopu – překrývá executor Pilota; riziko prompt injection. Používej jen vědomě.",
            docs_url: "https://github.com/CursorTouch/Windows-MCP",
        },
        CatalogEntry {
            id: "excel",
            name: "Excel MCP Server",
            target: "Excel / .xlsx",
            category: "Office",
            description: "Čtení a úprava sešitů .xlsx bez potřeby nainstalovaného Excelu.",
            kind: "local",
            command: &["uvx", "excel-mcp-server", "stdio"],
            url: None,
            requires: "Python uv; soubory se otevírají v pracovním adresáři",
            warning: "Přímá úprava souborů – zálohuj důležité sešity; nepovoluj makra.",
            docs_url: "https://github.com/haris-musa/excel-mcp-server",
        },
        CatalogEntry {
            id: "chrome-devtools",
            name: "Chrome DevTools MCP",
            target: "Chrome",
            category: "Prohlížeč",
            description: "Oficiální Chrome DevTools MCP pro ladění, výkon, sítě a práci s kartami.",
            kind: "local",
            command: &["npx", "-y", "chrome-devtools-mcp@latest", "--isolated=true"],
            url: None,
            requires: "Chrome / Chrome for Testing, Node.js",
            warning: "Spouští se v izolovaném profilu (bez tvých přihlášení). Pro práci s tvým reálným oknem používej existující browse/rea MCP.",
            docs_url: "https://github.com/ChromeDevTools/chrome-devtools-mcp",
        },
        CatalogEntry {
            id: "playwright",
            name: "Playwright MCP",
            target: "Chromium / Chrome / Edge / Firefox",
            category: "Prohlížeč",
            description: "Automatizace prohlížeče přes přístupnostní strom (Microsoft Playwright MCP).",
            kind: "local",
            command: &["npx", "-y", "@playwright/mcp@latest"],
            url: None,
            requires: "Node.js (první spuštění může stáhnout prohlížeč)",
            warning: "Ve výchozím stavu používá vlastní prohlížeč; pro reálné okno s přihlášením použij rozšíření nebo browse/rea.",
            docs_url: "https://github.com/microsoft/playwright-mcp",
        },
        CatalogEntry {
            id: "figma",
            name: "Figma MCP (remote)",
            target: "Figma",
            category: "Design",
            description: "Oficiální vzdálený Figma MCP server pro práci s designy a kontextem souborů.",
            kind: "remote",
            command: &[],
            url: Some("https://mcp.figma.com/mcp"),
            requires: "Figma účet / plán; OAuth přihlášení v OpenCode (auth přes /mcps nebo opencode mcp auth figma)",
            warning: "Cloudová služba – data designu se posílají Figmě; zápis do canvasu je beta/placený.",
            docs_url: "https://github.com/figma/mcp",
        },
    ]
}

pub fn find(id: &str) -> Option<&'static CatalogEntry> {
    let id = id.trim().to_ascii_lowercase();
    catalog().iter().find(|entry| entry.id == id)
}

#[derive(Debug, Clone, Serialize)]
pub struct McpServerView {
    pub id: String,
    pub name: String,
    pub target: String,
    pub description: String,
    pub kind: String,
    pub command: Vec<String>,
    pub url: Option<String>,
    pub requires: String,
    pub warning: String,
    pub docs_url: String,
    pub category: String,
    pub installed: bool,
    pub status: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct McpCatalogView {
    pub entries: Vec<McpServerView>,
    pub opencode_error: Option<String>,
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(10))
        .no_proxy()
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

fn opencode_base(config: &pilot_settings::PilotConfig) -> String {
    let trimmed = config.brain.opencode_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        "http://127.0.0.1:28894".to_string()
    } else {
        trimmed.to_string()
    }
}

fn opencode_password(config: &pilot_settings::PilotConfig) -> Result<String, String> {
    let defaults = pilot_brain::BrainConfig::default();
    let path = crate::commands::resolve_opencode_password_file(
        &config.brain.opencode_password_file,
        &defaults.opencode_password_file,
    );
    pilot_brain::read_opencode_password(&path).map_err(|error| error.message)
}

async fn server_statuses(
    config: &pilot_settings::PilotConfig,
) -> Result<HashMap<String, (String, Option<String>)>, String> {
    let password = opencode_password(config)?;
    let url = format!("{}/api/mcp", opencode_base(config));
    let response = client()
        .get(&url)
        .basic_auth("opencode", Some(password))
        .send()
        .await
        .map_err(|error| format!("OpenCode neodpovídá na {url}: {error}"))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| format!("OpenCode přerušil spojení: {error}"))?;
    if !status.is_success() {
        return Err(format!(
            "OpenCode odmítl seznam MCP serverů (HTTP {}): {}",
            status.as_u16(),
            text.chars().take(240).collect::<String>()
        ));
    }
    let payload: serde_json::Value = serde_json::from_str(&text)
        .map_err(|error| format!("OpenCode vrátil neplatný JSON: {error}"))?;
    let mut map = HashMap::new();
    if let Some(items) = payload.get("data").and_then(serde_json::Value::as_array) {
        for item in items {
            let Some(name) = item.get("name").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let status_obj = item.get("status");
            let state = status_obj
                .and_then(|value| value.get("status"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown")
                .to_string();
            let error = status_obj
                .and_then(|value| value.get("error"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
            map.insert(name.to_string(), (state, error));
        }
    }
    Ok(map)
}

fn entry_config_json(entry: &CatalogEntry) -> serde_json::Value {
    if entry.kind == "remote" {
        serde_json::json!({
            "type": "remote",
            "url": entry.url.unwrap_or_default(),
        })
    } else {
        serde_json::json!({
            "type": "local",
            "command": entry.command,
        })
    }
}

async fn register_server(
    config: &pilot_settings::PilotConfig,
    entry: &CatalogEntry,
) -> Result<(), String> {
    let password = opencode_password(config)?;
    let url = format!("{}/api/experimental/mcp/{}", opencode_base(config), entry.id);
    let response = client()
        .put(&url)
        .basic_auth("opencode", Some(password))
        .json(&serde_json::json!({ "config": entry_config_json(entry) }))
        .send()
        .await
        .map_err(|error| format!("OpenCode neodpovídá: {error}"))?;
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let text = response.text().await.unwrap_or_default();
    Err(format!(
        "OpenCode odmítl přidat MCP server {} (HTTP {}): {}",
        entry.id,
        status.as_u16(),
        text.chars().take(240).collect::<String>()
    ))
}

async fn unregister_server(
    config: &pilot_settings::PilotConfig,
    id: &str,
) -> Result<(), String> {
    let password = opencode_password(config)?;
    let url = format!("{}/api/experimental/mcp/{id}", opencode_base(config));
    let response = client()
        .delete(&url)
        .basic_auth("opencode", Some(password))
        .send()
        .await
        .map_err(|error| format!("OpenCode neodpovídá: {error}"))?;
    let status = response.status();
    if status.is_success() || status.as_u16() == 404 {
        return Ok(());
    }
    let text = response.text().await.unwrap_or_default();
    Err(format!(
        "OpenCode odmítl odebrat MCP server {id} (HTTP {}): {}",
        status.as_u16(),
        text.chars().take(240).collect::<String>()
    ))
}

pub async fn list_integrations(
    app: &AppHandle,
    config: &pilot_settings::PilotConfig,
) -> McpCatalogView {
    let (statuses, opencode_error) = match server_statuses(config).await {
        Ok(map) => (map, None),
        Err(error) => (HashMap::new(), Some(error)),
    };
    let installed_set: HashSet<String> = config
        .mcp
        .installed
        .iter()
        .map(|id| id.to_ascii_lowercase())
        .collect();
    let entries = catalog()
        .iter()
        .map(|entry| {
            let live = statuses.get(entry.id);
            let installed = installed_set.contains(entry.id) || live.is_some();
            let (status, error) = match live {
                Some((status, error)) => (status.clone(), error.clone()),
                None if installed => (
                    "not_registered".to_string(),
                    Some("Není zaregistrovaný v běžícím OpenCode – restartuj OpenCode nebo Pilota.".to_string()),
                ),
                None => ("not_installed".to_string(), None),
            };
            McpServerView {
                id: entry.id.to_string(),
                name: entry.name.to_string(),
                target: entry.target.to_string(),
                description: entry.description.to_string(),
                kind: entry.kind.to_string(),
                command: entry.command.iter().map(|s| (*s).to_string()).collect(),
                url: entry.url.map(str::to_string),
                requires: entry.requires.to_string(),
                warning: entry.warning.to_string(),
                docs_url: entry.docs_url.to_string(),
                category: entry.category.to_string(),
                installed,
                status,
                error,
            }
        })
        .collect();
    let _ = app;
    McpCatalogView {
        entries,
        opencode_error,
    }
}

pub async fn install_integration(app: &AppHandle, id: &str) -> Result<McpCatalogView, String> {
    let entry = find(id).ok_or_else(|| format!("Neznámá MCP integrace {id:?}."))?;
    let state = app.state::<AppState>();
    let mut config = state.config();
    register_server(&config, entry).await?;
    if !config.mcp.installed.iter().any(|item| item == entry.id) {
        config.mcp.installed.push(entry.id.to_string());
    }
    config.validate();
    if let Err(error) = config.save() {
        state::append_audit(&format!("[mcp] could not save installed list: {error}"));
    }
    let stored = state.set_config(config);
    state::append_audit(&format!("[mcp] installed integration {}", entry.id));
    tokio::time::sleep(Duration::from_millis(350)).await;
    Ok(list_integrations(app, &stored).await)
}

pub async fn remove_integration(app: &AppHandle, id: &str) -> Result<McpCatalogView, String> {
    let id = id.trim().to_ascii_lowercase();
    let state = app.state::<AppState>();
    let mut config = state.config();
    unregister_server(&config, &id).await?;
    config.mcp.installed.retain(|item| item != &id);
    config.validate();
    if let Err(error) = config.save() {
        state::append_audit(&format!("[mcp] could not save installed list: {error}"));
    }
    let stored = state.set_config(config);
    state::append_audit(&format!("[mcp] removed integration {id}"));
    Ok(list_integrations(app, &stored).await)
}

/// Re-register installed integrations with OpenCode (called periodically and
/// at startup so a restart of OpenCode does not silently lose them).
pub async fn sync_installed(app: &AppHandle, config: &pilot_settings::PilotConfig) -> usize {
    if config.mcp.installed.is_empty() {
        return 0;
    }
    let Ok(statuses) = server_statuses(config).await else {
        return 0;
    };
    let mut restored = 0;
    for id in &config.mcp.installed {
        if statuses.contains_key(id.as_str()) {
            continue;
        }
        let Some(entry) = find(id) else {
            continue;
        };
        match register_server(config, entry).await {
            Ok(()) => {
                restored += 1;
                state::append_audit(&format!(
                    "[mcp] re-registered integration {} with OpenCode",
                    entry.id
                ));
            }
            Err(error) => {
                state::append_audit(&format!("[mcp] sync failed for {id}: {error}"));
            }
        }
    }
    let _ = app;
    restored
}

/// Human-readable summary for `mcp list` and planner command outcomes.
pub fn catalog_summary(view: &McpCatalogView) -> String {
    let mut out = String::new();
    for entry in &view.entries {
        let state = if entry.installed {
            format!("nainstalováno, stav: {}", entry.status)
        } else {
            "nenainstalováno".to_string()
        };
        out.push_str(&format!(
            "- {} ({}): {} [{}]\n",
            entry.id, entry.name, entry.target, state
        ));
    }
    if let Some(error) = &view.opencode_error {
        out.push_str(&format!("OpenCode chyba: {error}\n"));
    }
    out
}

/// Blocking bridge for the planner's `mcp` command inside the sync Presenter
/// trait (runs a tiny current-thread runtime on a scoped thread).
pub fn list_integrations_blocking(app: &AppHandle) -> Result<McpCatalogView, String> {
    let config = app.state::<AppState>().config();
    let app = app.clone();
    std::thread::scope(|scope| {
        scope
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|error| error.to_string())?;
                Ok::<McpCatalogView, String>(runtime.block_on(list_integrations(&app, &config)))
            })
            .join()
            .map_err(|_| "vlákno MCP požadavku spadlo".to_string())?
    })
}

pub fn install_blocking(app: &AppHandle, id: &str) -> Result<McpCatalogView, String> {
    let app = app.clone();
    let id = id.to_string();
    std::thread::scope(|scope| {
        scope
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|error| error.to_string())?;
                runtime.block_on(install_integration(&app, &id))
            })
            .join()
            .map_err(|_| "vlákno MCP požadavku spadlo".to_string())?
    })
}

pub fn remove_blocking(app: &AppHandle, id: &str) -> Result<McpCatalogView, String> {
    let app = app.clone();
    let id = id.to_string();
    std::thread::scope(|scope| {
        scope
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|error| error.to_string())?;
                runtime.block_on(remove_integration(&app, &id))
            })
            .join()
            .map_err(|_| "vlákno MCP požadavku spadlo".to_string())?
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_ids_are_unique_and_entries_have_launch_config() {
        let entries = catalog();
        assert!(entries.len() >= 8);
        let mut ids = HashSet::new();
        for entry in entries {
            assert!(
                ids.insert(entry.id),
                "duplicate MCP catalog id {}",
                entry.id
            );
            assert!(entry.id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'));
            assert!(!entry.name.is_empty());
            assert!(!entry.description.is_empty());
            assert!(!entry.requires.is_empty());
            assert!(entry.docs_url.starts_with("https://"));
            if entry.kind == "remote" {
                assert!(entry.url.is_some_and(|url| url.starts_with("https://")));
                assert!(entry.command.is_empty());
            } else {
                assert_eq!(entry.kind, "local");
                assert!(!entry.command.is_empty());
            }
            let json = entry_config_json(entry);
            match entry.kind {
                "local" => {
                    assert_eq!(json["type"], "local");
                    assert!(json["command"].is_array());
                }
                "remote" => {
                    assert_eq!(json["type"], "remote");
                    assert!(json["url"].is_string());
                }
                other => panic!("unexpected kind {other}"),
            }
            assert!(find(entry.id).is_some());
        }
        assert!(find("blender").is_some());
        assert!(find("missing").is_none());
    }
}

pub fn sync_blocking(app: &AppHandle) -> usize {
    let config = app.state::<AppState>().config();
    let app = app.clone();
    std::thread::scope(|scope| {
        scope
            .spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return 0;
                };
                runtime.block_on(sync_installed(&app, &config))
            })
            .join()
            .unwrap_or(0)
    })
}
