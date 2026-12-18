//! Durable structured knowledge stored in a local SQLite database with FTS5
//! full-text search (`%APPDATA%\Pilot\knowledge.db`).
//!
//! Entries have a category (e.g. `user`, `computer`, `apps/messenger`,
//! `workflow`), an optional title, content and searchable tags. The planner
//! receives the most relevant entries automatically, the Settings UI can
//! search/filter/manage them, and Pilot's MCP server exposes knowledge tools
//! (`pilot_knowledge_search`, `pilot_knowledge_add`, …).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;

pub use pilot_core::{KnowledgeCategory, KnowledgeEntry};

/// Keep the database bounded.
pub const MAX_KNOWLEDGE_ENTRIES: usize = 1000;
const MAX_CATEGORY_CHARS: usize = 60;
const MAX_TITLE_CHARS: usize = 120;
const MAX_TEXT_CHARS: usize = 1200;
const MAX_TAG_CHARS: usize = 40;
const MAX_TAGS: usize = 12;
const MAX_SEARCH_LIMIT: usize = 200;
const DEFAULT_CATEGORY: &str = "general";

/// Relevant knowledge context injected into a planner turn.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KnowledgeContext {
    pub total: usize,
    pub categories: Vec<KnowledgeCategory>,
    pub entries: Vec<KnowledgeEntry>,
}

/// Resolve the default knowledge database path (`PILOT_KNOWLEDGE_DB` wins,
/// then a sibling of `PILOT_CONFIG_PATH`, then `%APPDATA%\Pilot\knowledge.db`).
pub fn default_knowledge_path() -> PathBuf {
    if let Some(override_path) = std::env::var_os("PILOT_KNOWLEDGE_DB") {
        if !override_path.is_empty() {
            return PathBuf::from(override_path);
        }
    }
    if let Some(config_path) = std::env::var_os("PILOT_CONFIG_PATH") {
        if !config_path.is_empty() {
            let mut path = PathBuf::from(config_path);
            path.set_file_name("knowledge.db");
            return path;
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        if !appdata.is_empty() {
            return PathBuf::from(appdata).join("Pilot").join("knowledge.db");
        }
    }
    let home = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()));
    if let Some(home) = home {
        return PathBuf::from(home)
            .join(".config")
            .join("pilot")
            .join("knowledge.db");
    }
    PathBuf::from(".config").join("pilot").join("knowledge.db")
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

fn normalize_category(raw: &str) -> String {
    let lower = normalize_one_line(raw).to_lowercase();
    let slug = lower.split_whitespace().collect::<Vec<_>>().join("-");
    let slug = slug.trim_matches('/').to_string();
    if slug.is_empty() {
        DEFAULT_CATEGORY.to_string()
    } else {
        truncate_chars(&slug, MAX_CATEGORY_CHARS)
    }
}

fn normalize_tags(raw: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tag in raw {
        // Allow comma-separated tags inside one UI/MCP string too.
        for part in tag.split(',') {
            let value = truncate_chars(&normalize_one_line(part).to_lowercase(), MAX_TAG_CHARS);
            if !value.is_empty() && !out.contains(&value) {
                out.push(value);
            }
            if out.len() >= MAX_TAGS {
                return out;
            }
        }
    }
    out
}

fn tags_to_db(tags: &[String]) -> String {
    tags.join(",")
}

fn tags_from_db(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .map(str::to_string)
        .collect()
}

fn row_to_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<KnowledgeEntry> {
    let tags: String = row.get(4)?;
    Ok(KnowledgeEntry {
        id: row.get(0)?,
        category: row.get(1)?,
        title: row.get(2)?,
        text: row.get(3)?,
        tags: tags_from_db(&tags),
    })
}

/// Local SQLite-backed structured knowledge store with FTS5 search.
pub struct KnowledgeStore {
    path: Option<PathBuf>,
    conn: Connection,
}

impl std::fmt::Debug for KnowledgeStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KnowledgeStore")
            .field("path", &self.path)
            .finish()
    }
}

fn init_schema(conn: &Connection) -> Result<(), String> {
    // WAL + busy timeout let the brain, MCP server and Settings UI share the
    // database concurrently. In-memory DBs simply ignore/accept these pragmas.
    let _ = conn.busy_timeout(std::time::Duration::from_millis(4000));
    let _ = conn.pragma_update(None, "journal_mode", "WAL");
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS knowledge (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            category TEXT NOT NULL DEFAULT 'general',
            title TEXT NOT NULL DEFAULT '',
            content TEXT NOT NULL,
            tags TEXT NOT NULL DEFAULT ''
        );
        CREATE VIRTUAL TABLE IF NOT EXISTS knowledge_fts USING fts5(
            category,
            title,
            content,
            tags,
            content='knowledge',
            content_rowid='id',
            tokenize='unicode61 remove_diacritics 2'
        );
        CREATE TRIGGER IF NOT EXISTS knowledge_ai AFTER INSERT ON knowledge BEGIN
            INSERT INTO knowledge_fts(rowid, category, title, content, tags)
            VALUES (new.id, new.category, new.title, new.content, new.tags);
        END;
        CREATE TRIGGER IF NOT EXISTS knowledge_ad AFTER DELETE ON knowledge BEGIN
            INSERT INTO knowledge_fts(knowledge_fts, rowid, category, title, content, tags)
            VALUES ('delete', old.id, old.category, old.title, old.content, old.tags);
        END;
        CREATE TRIGGER IF NOT EXISTS knowledge_au AFTER UPDATE ON knowledge BEGIN
            INSERT INTO knowledge_fts(knowledge_fts, rowid, category, title, content, tags)
            VALUES ('delete', old.id, old.category, old.title, old.content, old.tags);
            INSERT INTO knowledge_fts(rowid, category, title, content, tags)
            VALUES (new.id, new.category, new.title, new.content, new.tags);
        END;
        CREATE TABLE IF NOT EXISTS knowledge_meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );",
    )
    .map_err(|error| format!("nelze inicializovat databázi znalostí: {error}"))
}

fn get_entry(conn: &Connection, id: u32) -> Result<KnowledgeEntry, String> {
    conn.query_row(
        "SELECT id, category, title, content, tags FROM knowledge WHERE id = ?1",
        params![id],
        row_to_entry,
    )
    .map_err(|error| format!("znalost #{id} nelze načíst: {error}"))
}

fn insert_entry(
    conn: &Connection,
    category: &str,
    title: &str,
    text: &str,
    tags: &[String],
) -> Result<KnowledgeEntry, String> {
    let tags_db = tags_to_db(tags);
    conn.execute(
        "INSERT INTO knowledge (category, title, content, tags) VALUES (?1, ?2, ?3, ?4)",
        params![category, title, text, tags_db],
    )
    .map_err(|error| format!("znalost nelze uložit: {error}"))?;
    let id = conn.last_insert_rowid() as u32;
    get_entry(conn, id)
}

fn add_entry(
    conn: &Connection,
    category: &str,
    title: &str,
    text: &str,
    tags: &[String],
) -> Result<KnowledgeEntry, String> {
    let category = normalize_category(category);
    let title = truncate_chars(&normalize_one_line(title), MAX_TITLE_CHARS);
    let text = truncate_chars(&normalize_one_line(text), MAX_TEXT_CHARS);
    let tags = normalize_tags(tags);
    if text.is_empty() {
        return Err("znalost nesmí být prázdná".to_string());
    }
    // Same non-empty category+title updates the existing entry (keeps its ID).
    if !title.is_empty() {
        let existing_id: Option<u32> = conn
            .query_row(
                "SELECT id FROM knowledge WHERE lower(category) = lower(?1) AND lower(title) = lower(?2) ORDER BY id LIMIT 1",
                params![category, title],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| format!("znalost nelze vyhledat: {error}"))?;
        if let Some(id) = existing_id {
            // Keep the original category/title spelling; update content+tags.
            conn.execute(
                "UPDATE knowledge SET content = ?1, tags = ?2 WHERE id = ?3",
                params![text, tags_to_db(&tags), id],
            )
            .map_err(|error| format!("znalost nelze aktualizovat: {error}"))?;
            return get_entry(conn, id);
        }
    } else {
        // Without a title, deduplicate identical category+content.
        let existing_id: Option<u32> = conn
            .query_row(
                "SELECT id FROM knowledge WHERE lower(category) = lower(?1) AND lower(content) = lower(?2) ORDER BY id LIMIT 1",
                params![category, text],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| format!("znalost nelze vyhledat: {error}"))?;
        if let Some(id) = existing_id {
            return get_entry(conn, id);
        }
    }
    let entry = insert_entry(conn, &category, &title, &text, &tags)?;
    // Prune the oldest entries when the database grows beyond the cap.
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM knowledge", [], |row| row.get(0))
        .unwrap_or(0);
    if count > MAX_KNOWLEDGE_ENTRIES as i64 {
        let excess = count - MAX_KNOWLEDGE_ENTRIES as i64;
        let _ = conn.execute(
            "DELETE FROM knowledge WHERE id IN (SELECT id FROM knowledge ORDER BY id ASC LIMIT ?1)",
            params![excess],
        );
    }
    Ok(entry)
}

/// Search query for FTS5: tokenize into Unicode alphanumeric words, require
/// length >= 2, prefix-match each and OR them (natural-language friendly).
fn fts_query(raw: &str) -> Option<String> {
    let mut terms: Vec<String> = Vec::new();
    for token in raw.split(|c: char| !c.is_alphanumeric()) {
        let token = token.trim().to_lowercase();
        if token.chars().count() < 2 {
            continue;
        }
        if !terms.contains(&token) {
            terms.push(token);
        }
        if terms.len() >= 12 {
            break;
        }
    }
    if terms.is_empty() {
        None
    } else {
        Some(
            terms
                .into_iter()
                .map(|term| format!("\"{term}\"*"))
                .collect::<Vec<_>>()
                .join(" OR "),
        )
    }
}

fn escape_like(raw: &str) -> String {
    raw.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

#[derive(Debug, Deserialize)]
struct LegacyFile {
    #[serde(default)]
    entries: Vec<LegacyEntry>,
}

#[derive(Debug, Deserialize)]
struct LegacyEntry {
    #[serde(default)]
    topic: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    tags: LegacyTags,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum LegacyTags {
    List(Vec<String>),
    Text(String),
}

impl Default for LegacyTags {
    fn default() -> Self {
        LegacyTags::List(Vec::new())
    }
}

/// Import v0.2.11's `knowledge.json` (topic + text) once, next to the DB.
fn migrate_legacy_json(conn: &Connection, db_path: &Path) -> Result<(), String> {
    let imported: Option<String> = conn
        .query_row(
            "SELECT value FROM knowledge_meta WHERE key = 'legacy_json_imported'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| format!("nelze načíst metadata znalostí: {error}"))?;
    if imported.is_some() {
        return Ok(());
    }
    let legacy_path = db_path.with_file_name("knowledge.json");
    if let Ok(raw) = fs::read_to_string(&legacy_path) {
        let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
        if let Ok(parsed) = serde_json::from_str::<LegacyFile>(raw) {
            for legacy in parsed.entries {
                let category = if !legacy.category.trim().is_empty() {
                    legacy.category.as_str()
                } else if !legacy.topic.trim().is_empty() {
                    legacy.topic.as_str()
                } else {
                    DEFAULT_CATEGORY
                };
                let text = if !legacy.text.trim().is_empty() {
                    legacy.text
                } else {
                    legacy.content
                };
                let tags: Vec<String> = match legacy.tags {
                    LegacyTags::List(list) => list,
                    LegacyTags::Text(text) => vec![text],
                };
                let _ = add_entry(conn, category, &legacy.title, &text, &tags);
            }
        }
    }
    let _ = conn.execute(
        "INSERT OR REPLACE INTO knowledge_meta (key, value) VALUES ('legacy_json_imported', '1')",
        [],
    );
    Ok(())
}

impl KnowledgeStore {
    /// In-memory empty store (used by tests and when no persistence path is set).
    pub fn in_memory() -> Self {
        let conn = Connection::open_in_memory().expect("open in-memory SQLite");
        init_schema(&conn).expect("init in-memory knowledge schema");
        Self { path: None, conn }
    }

    /// Open a store at `path`. A broken database falls back to an in-memory
    /// store so Pilot always starts; UI commands use [`Self::load_strict`].
    pub fn open(path: Option<PathBuf>) -> Self {
        match path {
            Some(path) => Self::load_strict(&path).unwrap_or_else(|_| Self::in_memory()),
            None => Self::in_memory(),
        }
    }

    /// Open a database file, creating the parent directory/schema if needed
    /// and importing the legacy `knowledge.json` once.
    pub fn load_strict(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|error| {
                    format!("nelze vytvořit složku {}: {error}", parent.display())
                })?;
            }
        }
        let conn = Connection::open(path)
            .map_err(|error| format!("nelze otevřít databázi {}: {error}", path.display()))?;
        init_schema(&conn)?;
        migrate_legacy_json(&conn, path)?;
        Ok(Self {
            path: Some(path.to_path_buf()),
            conn,
        })
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// All entries ordered by ID.
    pub fn entries(&self) -> Result<Vec<KnowledgeEntry>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, category, title, content, tags FROM knowledge ORDER BY id ASC")
            .map_err(|error| format!("znalosti nelze načíst: {error}"))?;
        let rows = stmt
            .query_map([], row_to_entry)
            .map_err(|error| format!("znalosti nelze načíst: {error}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|error| format!("znalosti nelze načíst: {error}"))?);
        }
        Ok(out)
    }

    pub fn count(&self) -> Result<usize, String> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM knowledge", [], |row| row.get(0))
            .map_err(|error| format!("znalosti nelze spočítat: {error}"))?;
        Ok(count.max(0) as usize)
    }

    /// Category names with entry counts, alphabetically.
    pub fn categories(&self) -> Result<Vec<KnowledgeCategory>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT category, COUNT(*) FROM knowledge GROUP BY category ORDER BY category COLLATE NOCASE ASC",
            )
            .map_err(|error| format!("kategorie nelze načíst: {error}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(KnowledgeCategory {
                    name: row.get(0)?,
                    count: row.get(1)?,
                })
            })
            .map_err(|error| format!("kategorie nelze načíst: {error}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|error| format!("kategorie nelze načíst: {error}"))?);
        }
        Ok(out)
    }

    /// Full-text search (FTS5 BM25, prefix matching, diacritics-insensitive)
    /// with optional category filter. Empty query lists newest entries first.
    pub fn search(
        &self,
        query: &str,
        category: Option<&str>,
        limit: usize,
    ) -> Result<Vec<KnowledgeEntry>, String> {
        let limit = limit.clamp(1, MAX_SEARCH_LIMIT) as i64;
        let category = match category.map(str::trim).filter(|value| !value.is_empty()) {
            Some(value) => normalize_category(value),
            None => String::new(),
        };
        let query = query.trim();
        if let Some(match_query) = fts_query(query) {
            let attempt: Result<Vec<KnowledgeEntry>, rusqlite::Error> = (|| {
                let mut stmt = self.conn.prepare(
                    "SELECT k.id, k.category, k.title, k.content, k.tags
                     FROM knowledge_fts
                     JOIN knowledge k ON k.id = knowledge_fts.rowid
                     WHERE knowledge_fts MATCH ?1
                       AND (?2 = '' OR lower(k.category) = lower(?2))
                     ORDER BY bm25(knowledge_fts, 4.0, 3.0, 1.0, 2.0), k.id DESC
                     LIMIT ?3",
                )?;
                let rows = stmt.query_map(params![match_query, category, limit], row_to_entry)?;
                rows.collect()
            })();
            if let Ok(entries) = attempt {
                return Ok(entries);
            }
            // Fall through to LIKE if FTS rejected the query for any reason.
            let like = format!("%{}%", escape_like(query));
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, category, title, content, tags FROM knowledge
                     WHERE (category LIKE ?1 ESCAPE '\\' OR title LIKE ?1 ESCAPE '\\'
                            OR content LIKE ?1 ESCAPE '\\' OR tags LIKE ?1 ESCAPE '\\')
                       AND (?2 = '' OR lower(category) = lower(?2))
                     ORDER BY id DESC LIMIT ?3",
                )
                .map_err(|error| format!("znalosti nelze hledat: {error}"))?;
            let rows = stmt
                .query_map(params![like, category, limit], row_to_entry)
                .map_err(|error| format!("znalosti nelze hledat: {error}"))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row.map_err(|error| format!("znalosti nelze hledat: {error}"))?);
            }
            return Ok(out);
        }
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, category, title, content, tags FROM knowledge
                 WHERE (?1 = '' OR lower(category) = lower(?1))
                 ORDER BY id DESC LIMIT ?2",
            )
            .map_err(|error| format!("znalosti nelze načíst: {error}"))?;
        let rows = stmt
            .query_map(params![category, limit], row_to_entry)
            .map_err(|error| format!("znalosti nelze načíst: {error}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|error| format!("znalosti nelze načíst: {error}"))?);
        }
        Ok(out)
    }

    /// Relevant knowledge for a planner turn: top search hits for `query`
    /// (falling back to recent entries when nothing matches) plus the total
    /// count and category summary.
    pub fn relevant(&self, query: &str, limit: usize) -> Result<KnowledgeContext, String> {
        let total = self.count()?;
        let categories = self.categories()?;
        let mut entries = self.search(query, None, limit.max(1))?;
        if entries.is_empty() && total > 0 {
            entries = self.search("", None, limit.clamp(1, 3))?;
        }
        Ok(KnowledgeContext {
            total,
            categories,
            entries,
        })
    }

    /// Add or update a structured knowledge entry. A non-empty title updates
    /// an existing entry with the same category+title instead of duplicating;
    /// otherwise identical category+content is deduplicated.
    pub fn add(
        &mut self,
        category: &str,
        title: &str,
        text: &str,
        tags: &[String],
    ) -> Result<KnowledgeEntry, String> {
        add_entry(&self.conn, category, title, text, tags)
    }

    /// Convenience wrapper for the legacy two-argument `remember` form.
    pub fn remember(&mut self, category: &str, text: &str) -> Result<KnowledgeEntry, String> {
        self.add(category, "", text, &[])
    }

    /// Remove one knowledge entry by ID.
    pub fn forget(&mut self, id: u32) -> Result<KnowledgeEntry, String> {
        let entry = self
            .conn
            .query_row(
                "SELECT id, category, title, content, tags FROM knowledge WHERE id = ?1",
                params![id],
                row_to_entry,
            )
            .optional()
            .map_err(|error| format!("znalost #{id} nelze načíst: {error}"))?
            .ok_or_else(|| format!("znalost #{id} neexistuje"))?;
        self.conn
            .execute("DELETE FROM knowledge WHERE id = ?1", params![id])
            .map_err(|error| format!("znalost #{id} nelze smazat: {error}"))?;
        Ok(entry)
    }

    /// Remove all knowledge entries.
    pub fn clear(&mut self) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM knowledge", [])
            .map_err(|error| format!("znalosti nelze vymazat: {error}"))?;
        Ok(())
    }

    /// Aggregate counts used in the MCP health/status output.
    pub fn summary(&self) -> Result<BTreeMap<String, u32>, String> {
        let mut map = BTreeMap::new();
        for category in self.categories()? {
            map.insert(category.name, category.count);
        }
        Ok(map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(1);

    fn temp_path(tag: &str) -> PathBuf {
        let n = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir()
            .join(format!(
                "pilot-knowledge-test-{}-{}-{}",
                std::process::id(),
                tag,
                n
            ))
            .join("knowledge.db")
    }

    fn remove_db(path: &Path) {
        let _ = fs::remove_file(path);
        if let Some(parent) = path.parent() {
            if parent
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("pilot-knowledge-test-"))
            {
                let _ = fs::remove_dir_all(parent);
            }
        }
    }

    #[test]
    fn add_update_dedupe_and_forget_structured_entries() {
        let mut store = KnowledgeStore::in_memory();
        let first = store
            .add(
                "Apps/Messenger",
                "Existující tab",
                "Používej facebook.com/messages, messenger.com chce PIN.",
                &["messenger".into(), "browser, chat".into()],
            )
            .unwrap();
        assert_eq!(first.id, 1);
        assert_eq!(first.category, "apps/messenger");
        assert_eq!(first.title, "Existující tab");
        assert_eq!(first.tags, vec!["messenger", "browser", "chat"]);

        // Same category+title updates in place (keeps ID).
        let updated = store
            .add(
                "apps/messenger",
                "existující tab",
                "Vždy použij otevřený tab facebook.com/messages.",
                &["messenger".into()],
            )
            .unwrap();
        assert_eq!(updated.id, 1);
        assert!(updated.text.contains("facebook.com/messages"));
        assert_eq!(store.count().unwrap(), 1);

        // Without a title identical content deduplicates.
        let a = store.remember("user", "Jmenuji se Erik.").unwrap();
        let b = store.remember("USER", "  Jmenuji se Erik. ").unwrap();
        assert_eq!(a.id, b.id);
        assert_eq!(store.count().unwrap(), 2);
        assert!(store.add("user", "", "   ", &[]).is_err());

        let removed = store.forget(1).unwrap();
        assert_eq!(removed.title, "Existující tab");
        assert!(store.forget(999).is_err());
        assert_eq!(store.entries().unwrap().len(), 1);
    }

    #[test]
    fn fts_search_matches_prefix_diacritics_content_category_and_tags() {
        let mut store = KnowledgeStore::in_memory();
        store
            .add(
                "apps/messenger",
                "Jakub chat",
                "Messenger: používej existující tab facebook.com/messages.",
                &["chat".into(), "social".into()],
            )
            .unwrap();
        store
            .add(
                "computer",
                "",
                "Počítač má tři monitory, primární je 1920x1080.",
                &["monitor".into()],
            )
            .unwrap();
        store
            .add(
                "user",
                "Jméno",
                "Uživatel se jmenuje Erik Ibolya.",
                &["osobní".into()],
            )
            .unwrap();

        // Prefix + diacritics-insensitive search.
        let hits = store.search("pocitac", None, 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].category, "computer");
        let hits = store.search("mess", None, 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "Jakub chat");
        // TAG search.
        let hits = store.search("social", None, 10).unwrap();
        assert_eq!(hits.len(), 1);
        // Category filtering.
        let hits = store.search("", Some("user"), 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "Jméno");
        // Category + query that does not match returns nothing.
        assert!(store.search("monitor", Some("user"), 10).unwrap().is_empty());
        // Natural query with multiple words ranks and ORs terms.
        let hits = store.search("messenger facebook", None, 10).unwrap();
        assert_eq!(hits.len(), 1);
        // Empty query lists newest first.
        assert_eq!(store.search("", None, 10).unwrap().len(), 3);
    }

    #[test]
    fn categories_and_relevant_context_include_summary_and_fallback() {
        let mut store = KnowledgeStore::in_memory();
        assert!(store.relevant("cokoliv", 5).unwrap().entries.is_empty());
        store.remember("user", "Jmenuji se Erik.").unwrap();
        store
            .add("apps/messenger", "Tab", "Používej facebook.com/messages.", &[])
            .unwrap();
        let cats = store.categories().unwrap();
        assert_eq!(
            cats,
            vec![
                KnowledgeCategory {
                    name: "apps/messenger".into(),
                    count: 1
                },
                KnowledgeCategory {
                    name: "user".into(),
                    count: 1
                }
            ]
        );
        let ctx = store.relevant("messenger tab", 5).unwrap();
        assert_eq!(ctx.total, 2);
        assert_eq!(ctx.entries.len(), 1);
        assert_eq!(ctx.entries[0].category, "apps/messenger");
        // Non-matching query still shows recent entries so the planner has context.
        let ctx = store.relevant("úplně nesouvisející dotaz", 5).unwrap();
        assert_eq!(ctx.total, 2);
        assert!(!ctx.entries.is_empty());
    }

    #[test]
    fn database_persists_across_reopen_and_clear_saves_empty_state() {
        let path = temp_path("persist");
        let mut store = KnowledgeStore::load_strict(&path).unwrap();
        store
            .add("computer", "Monitory", "Primární monitor 1920x1080.", &[])
            .unwrap();
        store.remember("user", "Jméno: Erik Ibolya").unwrap();

        let reopened = KnowledgeStore::load_strict(&path).unwrap();
        assert_eq!(reopened.entries().unwrap().len(), 2);
        let hits = reopened.search("monitor", None, 5).unwrap();
        assert_eq!(hits.len(), 1);

        let mut reopened = reopened;
        reopened.forget(1).unwrap();
        assert_eq!(reopened.count().unwrap(), 1);
        reopened.clear().unwrap();
        assert_eq!(KnowledgeStore::load_strict(&path).unwrap().count().unwrap(), 0);
        remove_db(&path);
    }

    #[test]
    fn legacy_json_is_migrated_once_without_duplicates() {
        let db_path = temp_path("legacy");
        remove_db(&db_path);
        fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        let legacy_path = db_path.with_file_name("knowledge.json");
        fs::write(
            &legacy_path,
            r#"{"version":1,"next_id":3,"entries":[
                {"id":1,"topic":"Messenger","text":"Používej existující tab facebook.com/messages."},
                {"id":2,"topic":"","text":"Uživatel se jmenuje Erik."}
            ]}"#,
        )
        .unwrap();
        let store = KnowledgeStore::load_strict(&db_path).unwrap();
        let entries = store.entries().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].category, "messenger");
        assert!(entries[0].text.contains("facebook.com/messages"));
        assert_eq!(entries[1].category, "general");
        assert_eq!(
            store.search("facebook", None, 5).unwrap().len(),
            1
        );
        drop(store);
        // Clearing and reopening must not re-import the old JSON file.
        let mut store = KnowledgeStore::load_strict(&db_path).unwrap();
        store.clear().unwrap();
        drop(store);
        let reopened = KnowledgeStore::load_strict(&db_path).unwrap();
        assert_eq!(reopened.count().unwrap(), 0);
        drop(reopened);
        let _ = fs::remove_file(&legacy_path);
        remove_db(&db_path);
    }

    #[test]
    fn malformed_database_errors_strictly_and_opens_in_memory_for_server() {
        let path = temp_path("malformed");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "not a sqlite database").unwrap();
        assert!(KnowledgeStore::load_strict(&path).is_err());
        let opened = KnowledgeStore::open(Some(path.clone()));
        assert!(opened.entries().unwrap().is_empty());
        remove_db(&path);
    }

    #[test]
    fn knowledge_is_bounded_and_truncated() {
        let mut store = KnowledgeStore::in_memory();
        let long = "x".repeat(MAX_TEXT_CHARS + 50);
        let entry = store.add("téma", "", &long, &[]).unwrap();
        assert!(entry.text.chars().count() <= MAX_TEXT_CHARS);
        assert!(entry.text.ends_with('…'));
        assert_eq!(store.remember("", "x").unwrap().category, "general");
    }
}
