//! Durable knowledge/memory shared across sessions and app restarts.
//!
//! Stored as `%APPDATA%\Pilot\knowledge.json` (or next to an overridden config
//! path). The planner sees these entries in every task prompt and can add or
//! remove them with the `remember` / `forget` commands.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use pilot_core::KnowledgeEntry;

/// Current knowledge file schema version.
pub const KNOWLEDGE_VERSION: u32 = 1;
/// Keep memory bounded so the prompt stays reasonably small.
pub const MAX_KNOWLEDGE_ENTRIES: usize = 100;
const MAX_TOPIC_CHARS: usize = 60;
const MAX_TEXT_CHARS: usize = 400;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct KnowledgeFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    next_id: u32,
    #[serde(default)]
    entries: Vec<KnowledgeEntry>,
}

impl Default for KnowledgeFile {
    fn default() -> Self {
        Self {
            version: KNOWLEDGE_VERSION,
            next_id: 1,
            entries: Vec::new(),
        }
    }
}

/// Durable knowledge store, optionally backed by a JSON file.
#[derive(Debug, Clone)]
pub struct KnowledgeStore {
    path: Option<PathBuf>,
    data: KnowledgeFile,
}

/// Resolve the default knowledge file path using the same base directory as
/// `PilotConfig::config_path` (`PILOT_KNOWLEDGE_PATH` wins, then a sibling of
/// `PILOT_CONFIG_PATH`, then `%APPDATA%\Pilot\knowledge.json`).
pub fn default_knowledge_path() -> PathBuf {
    if let Some(override_path) = std::env::var_os("PILOT_KNOWLEDGE_PATH") {
        if !override_path.is_empty() {
            return PathBuf::from(override_path);
        }
    }
    if let Some(config_path) = std::env::var_os("PILOT_CONFIG_PATH") {
        if !config_path.is_empty() {
            let mut path = PathBuf::from(config_path);
            path.set_file_name("knowledge.json");
            return path;
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        if !appdata.is_empty() {
            return PathBuf::from(appdata).join("Pilot").join("knowledge.json");
        }
    }
    let home = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()));
    if let Some(home) = home {
        return PathBuf::from(home)
            .join(".config")
            .join("pilot")
            .join("knowledge.json");
    }
    PathBuf::from(".config").join("pilot").join("knowledge.json")
}

fn normalize_one_line(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

impl KnowledgeStore {
    /// In-memory empty store (used when no persistence path is configured,
    /// e.g. unit tests and embedded test brains).
    pub fn in_memory() -> Self {
        Self {
            path: None,
            data: KnowledgeFile::default(),
        }
    }

    /// Open a store at `path`. A missing file is empty; malformed JSON starts
    /// empty so a broken file never prevents Pilot from starting. Errors are
    /// only returned by [`KnowledgeStore::load_strict`] (used by UI commands).
    pub fn open(path: Option<PathBuf>) -> Self {
        match path {
            Some(path) => match Self::load_strict(&path) {
                Ok(store) => store,
                Err(_) => Self {
                    path: Some(path),
                    data: KnowledgeFile::default(),
                },
            },
            None => Self::in_memory(),
        }
    }

    /// Load from `path`, returning an error for malformed JSON.
    pub fn load_strict(path: &Path) -> Result<Self, String> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(format!("nelze přečíst {}: {error}", path.display())),
        };
        let mut data: KnowledgeFile = if text.trim().is_empty() {
            KnowledgeFile::default()
        } else {
            let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
            serde_json::from_str(text)
                .map_err(|error| format!("neplatný soubor {}: {error}", path.display()))?
        };
        data.version = KNOWLEDGE_VERSION;
        let max_id = data.entries.iter().map(|entry| entry.id).max().unwrap_or(0);
        if data.next_id <= max_id {
            data.next_id = max_id + 1;
        }
        if data.entries.len() > MAX_KNOWLEDGE_ENTRIES {
            let excess = data.entries.len() - MAX_KNOWLEDGE_ENTRIES;
            data.entries.drain(..excess);
        }
        Ok(Self {
            path: Some(path.to_path_buf()),
            data,
        })
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn entries(&self) -> &[KnowledgeEntry] {
        &self.data.entries
    }

    /// Reload from the backing file so changes made elsewhere (e.g. deleting
    /// or adding entries in Settings) are picked up before reading or writing.
    /// Missing files become empty; malformed files keep the current memory.
    pub fn refresh(&mut self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        if let Ok(loaded) = Self::load_strict(&path) {
            self.data = loaded.data;
        }
    }

    /// Save the store to disk (no-op for in-memory stores). Atomic write with
    /// UTF-8 pretty JSON and a trailing newline.
    pub fn save(&self) -> Result<(), String> {
        let Some(path) = self.path.as_deref() else {
            return Ok(());
        };
        let mut json = serde_json::to_string_pretty(&self.data)
            .map_err(|error| format!("znalosti nelze serializovat: {error}"))?;
        json.push('\n');
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|error| {
                    format!("nelze vytvořit složku {}: {error}", parent.display())
                })?;
            }
        }
        let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
        let write_result = (|| -> std::io::Result<()> {
            let mut file = fs::File::create(&tmp)?;
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, path)?;
            Ok(())
        })();
        if let Err(error) = write_result {
            let _ = fs::remove_file(&tmp);
            return Err(format!("nelze uložit {}: {error}", path.display()));
        }
        Ok(())
    }

    /// Add a durable knowledge item. Identical entries are deduplicated and
    /// return the existing item. Topics/texts are whitespace-normalized and
    /// length-capped.
    pub fn remember(&mut self, topic: &str, text: &str) -> Result<KnowledgeEntry, String> {
        let topic = truncate_chars(&normalize_one_line(topic), MAX_TOPIC_CHARS);
        let text = truncate_chars(&normalize_one_line(text), MAX_TEXT_CHARS);
        if text.is_empty() {
            return Err("znalost nesmí být prázdná".to_string());
        }
        if let Some(existing) = self
            .data
            .entries
            .iter()
            .find(|entry| entry.topic.eq_ignore_ascii_case(&topic) && entry.text.eq_ignore_ascii_case(&text))
        {
            return Ok(existing.clone());
        }
        let id = self.data.next_id.max(1);
        self.data.next_id = id.saturating_add(1);
        let entry = KnowledgeEntry {
            id,
            topic,
            text,
        };
        self.data.entries.push(entry.clone());
        if self.data.entries.len() > MAX_KNOWLEDGE_ENTRIES {
            let excess = self.data.entries.len() - MAX_KNOWLEDGE_ENTRIES;
            self.data.entries.drain(..excess);
        }
        self.save()?;
        Ok(entry)
    }

    /// Remove one knowledge item by ID.
    pub fn forget(&mut self, id: u32) -> Result<KnowledgeEntry, String> {
        let Some(pos) = self.data.entries.iter().position(|entry| entry.id == id) else {
            return Err(format!("znalost #{id} neexistuje"));
        };
        let removed = self.data.entries.remove(pos);
        self.save()?;
        Ok(removed)
    }

    /// Remove all knowledge items.
    pub fn clear(&mut self) -> Result<(), String> {
        self.data.entries.clear();
        self.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(1);

    fn temp_path(tag: &str) -> PathBuf {
        let n = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "pilot-knowledge-test-{}-{}-{}.json",
            std::process::id(),
            tag,
            n
        ))
    }

    #[test]
    fn remember_deduplicates_and_forget_removes_items() {
        let mut store = KnowledgeStore::in_memory();
        let first = store
            .remember("Uživatel", "Jmenuje se Erik Ibolya a používá Windows 11.")
            .unwrap();
        assert_eq!(first.id, 1);
        assert_eq!(first.topic, "Uživatel");
        // Whitespace normalized, case-insensitive duplicate returns existing.
        let duplicate = store
            .remember(" uživatel ", "Jmenuje se Erik Ibolya a používá Windows 11.")
            .unwrap();
        assert_eq!(duplicate.id, first.id);
        assert_eq!(store.entries().len(), 1);
        let second = store.remember("", "Messenger: používej existující tab").unwrap();
        assert_eq!(second.id, 2);
        assert!(store.remember("x", "   ").is_err());
        let removed = store.forget(1).unwrap();
        assert_eq!(removed.text, first.text);
        assert_eq!(store.entries().len(), 1);
        assert!(store.forget(99).is_err());
    }

    #[test]
    fn knowledge_persists_across_reloads_and_clear_saves_empty_state() {
        let path = temp_path("persist");
        let mut store = KnowledgeStore::open(Some(path.clone()));
        store.remember("Počítač", "Primární monitor 1920x1080.").unwrap();
        store.remember("Vývoj", "Repozitáře jsou na D:\\dev.").unwrap();
        let reloaded = KnowledgeStore::load_strict(&path).unwrap();
        assert_eq!(reloaded.entries().len(), 2);
        assert_eq!(reloaded.entries()[0].id, 1);
        assert_eq!(reloaded.entries()[1].topic, "Vývoj");

        let mut reopened = KnowledgeStore::open(Some(path.clone()));
        reopened.forget(1).unwrap();
        let reloaded = KnowledgeStore::load_strict(&path).unwrap();
        assert_eq!(reloaded.entries().len(), 1);
        assert_eq!(reloaded.entries()[0].id, 2);

        reopened.clear().unwrap();
        let empty = KnowledgeStore::load_strict(&path).unwrap();
        assert!(empty.entries().is_empty());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn refresh_picks_up_changes_made_by_another_store_or_the_settings_ui() {
        let path = temp_path("refresh");
        let mut brain = KnowledgeStore::open(Some(path.clone()));
        let mut ui = KnowledgeStore::open(Some(path.clone()));
        ui.remember("Menu", "Nastavení je vpravo nahoře.").unwrap();
        brain.refresh();
        assert_eq!(brain.entries().len(), 1);
        assert_eq!(brain.entries()[0].text, "Nastavení je vpravo nahoře.");
        // Deleting in the UI is picked up before the brain's next write.
        ui.forget(1).unwrap();
        brain.refresh();
        assert!(brain.entries().is_empty());
        brain.remember("Jiné", "Položka").unwrap();
        assert_eq!(KnowledgeStore::load_strict(&path).unwrap().entries().len(), 1);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn malformed_file_errors_strictly_and_opens_empty_for_server() {
        let path = temp_path("malformed");
        fs::write(&path, "{not json").unwrap();
        assert!(KnowledgeStore::load_strict(&path).is_err());
        let opened = KnowledgeStore::open(Some(path.clone()));
        assert!(opened.entries().is_empty());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn knowledge_is_bounded_and_truncated() {
        let mut store = KnowledgeStore::in_memory();
        let long = "x".repeat(MAX_TEXT_CHARS + 50);
        let entry = store.remember("téma", &long).unwrap();
        assert!(entry.text.chars().count() <= MAX_TEXT_CHARS);
        assert!(entry.text.ends_with('…'));
        for index in 0..(MAX_KNOWLEDGE_ENTRIES + 5) {
            store
                .remember("číslování", &format!("položka {index}"))
                .unwrap();
        }
        assert_eq!(store.entries().len(), MAX_KNOWLEDGE_ENTRIES);
        assert_ne!(store.entries()[0].text, format!("položka 0"));
    }
}
