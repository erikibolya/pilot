//! Scheduled and recurring automations managed directly by Pilot.
//!
//! Stored in a local SQLite database (`%APPDATA%\Pilot\automations.db`). The
//! planner can create/pause/resume/remove automations with the `automation`
//! command, the Settings UI can manage them, and the tray runtime polls due
//! entries and runs their instruction as a normal Pilot task.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{Duration as ChronoDuration, Local, NaiveDateTime, TimeZone};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

pub const SCHEDULE_INTERVAL: &str = "interval";
pub const SCHEDULE_DAILY: &str = "daily";
pub const SCHEDULE_ONCE: &str = "once";
const MIN_INTERVAL_SECONDS: u32 = 5;
const MAX_INTERVAL_SECONDS: u32 = 31 * 24 * 3600;

/// One persisted automation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Automation {
    pub id: u32,
    #[serde(default)]
    pub name: String,
    pub instruction: String,
    /// `interval`, `daily` or `once`.
    pub schedule_kind: String,
    /// Repeat interval for `interval` automations.
    #[serde(default)]
    pub interval_seconds: u32,
    /// Local `HH:MM` time for `daily` automations.
    #[serde(default)]
    pub time_of_day: String,
    /// Unix timestamp (seconds) of the next run.
    pub next_run_at: i64,
    #[serde(default)]
    pub last_run_at: Option<i64>,
    #[serde(default)]
    pub last_status: String,
    #[serde(default)]
    pub last_summary: String,
    pub enabled: bool,
    pub created_at: i64,
}

/// Parameters for creating an automation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleSpec {
    Every { seconds: u32 },
    Daily { time_of_day: String },
    Once { at: String },
}

/// Current unix timestamp in seconds.
pub fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

/// Current local time formatted for prompts/UI (`YYYY-MM-DD HH:MM`).
pub fn format_local_time(epoch: i64) -> String {
    Local
        .timestamp_opt(epoch, 0)
        .single()
        .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| format!("unix {epoch}"))
}

/// Resolve the default automation database path (`PILOT_AUTOMATIONS_DB` wins,
/// then a sibling of `PILOT_CONFIG_PATH`, then `%APPDATA%\Pilot\automations.db`).
pub fn default_automations_path() -> PathBuf {
    if let Some(override_path) = std::env::var_os("PILOT_AUTOMATIONS_DB") {
        if !override_path.is_empty() {
            return PathBuf::from(override_path);
        }
    }
    if let Some(config_path) = std::env::var_os("PILOT_CONFIG_PATH") {
        if !config_path.is_empty() {
            let mut path = PathBuf::from(config_path);
            path.set_file_name("automations.db");
            return path;
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        if !appdata.is_empty() {
            return PathBuf::from(appdata).join("Pilot").join("automations.db");
        }
    }
    let home = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()));
    if let Some(home) = home {
        return PathBuf::from(home)
            .join(".config")
            .join("pilot")
            .join("automations.db");
    }
    PathBuf::from(".config").join("pilot").join("automations.db")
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

/// Parse `HH:MM` (24-hour clock).
pub fn parse_hhmm(raw: &str) -> Result<(u32, u32), String> {
    let trimmed = raw.trim();
    let Some((hour, minute)) = trimmed.split_once(':') else {
        return Err(format!("neplatný čas „{raw}“, čekám HH:MM"));
    };
    let hour: u32 = hour
        .parse()
        .map_err(|_| format!("neplatný čas „{raw}“, čekám HH:MM"))?;
    let minute: u32 = minute
        .parse()
        .map_err(|_| format!("neplatný čas „{raw}“, čekám HH:MM"))?;
    if hour > 23 || minute > 59 {
        return Err(format!("neplatný čas „{raw}“, čekám 00:00–23:59"));
    }
    Ok((hour, minute))
}

/// Next local occurrence of `HH:MM` strictly after `now_epoch`.
pub fn next_daily_epoch(now_epoch: i64, time_of_day: &str) -> Result<i64, String> {
    let (hour, minute) = parse_hhmm(time_of_day)?;
    let now = Local
        .timestamp_opt(now_epoch, 0)
        .single()
        .ok_or_else(|| "nelze převést aktuální čas".to_string())?;
    let today = now.date_naive();
    for offset in 0..=1 {
        let date = today + ChronoDuration::days(offset);
        let naive = date
            .and_hms_opt(hour, minute, 0)
            .ok_or_else(|| "neplatný čas".to_string())?;
        if let Some(dt) = Local.from_local_datetime(&naive).earliest() {
            let epoch = dt.timestamp();
            if epoch > now_epoch {
                return Ok(epoch);
            }
        }
    }
    // Fallback across unusual DST gaps: next day at the same wall time.
    Ok(now_epoch + 86_400)
}

/// Parse `YYYY-MM-DD HH:MM` as local time into unix seconds.
pub fn parse_local_datetime(raw: &str) -> Result<i64, String> {
    let trimmed = raw.trim().replace('T', " ");
    let naive = NaiveDateTime::parse_from_str(&trimmed, "%Y-%m-%d %H:%M")
        .map_err(|_| format!("neplatný čas „{raw}“, čekám \"YYYY-MM-DD HH:MM\""))?;
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|dt| dt.timestamp())
        .ok_or_else(|| format!("čas „{raw}“ je neplatný v místním časovém pásmu"))
}

/// Human-readable schedule label.
pub fn schedule_label(automation: &Automation) -> String {
    match automation.schedule_kind.as_str() {
        SCHEDULE_INTERVAL => {
            let seconds = automation.interval_seconds.max(1);
            if seconds % 3600 == 0 {
                format!("každých {} h", seconds / 3600)
            } else if seconds % 60 == 0 {
                format!("každých {} min", seconds / 60)
            } else {
                format!("každých {seconds} s")
            }
        }
        SCHEDULE_DAILY => format!("denně v {}", automation.time_of_day),
        SCHEDULE_ONCE => format!("jednou {}", format_local_time(automation.next_run_at)),
        other => other.to_string(),
    }
}

fn resolve_schedule(
    spec: &ScheduleSpec,
    now: i64,
) -> Result<(String, u32, String, i64), String> {
    match spec {
        ScheduleSpec::Every { seconds } => {
            let seconds = (*seconds).clamp(MIN_INTERVAL_SECONDS, MAX_INTERVAL_SECONDS);
            Ok((
                SCHEDULE_INTERVAL.to_string(),
                seconds,
                String::new(),
                now + seconds as i64,
            ))
        }
        ScheduleSpec::Daily { time_of_day } => {
            parse_hhmm(time_of_day)?;
            let normalized = time_of_day.trim().to_string();
            let next = next_daily_epoch(now, &normalized)?;
            Ok((SCHEDULE_DAILY.to_string(), 0, normalized, next))
        }
        ScheduleSpec::Once { at } => {
            let epoch = parse_local_datetime(at)?;
            if epoch <= now {
                return Err(format!(
                    "čas „{at}“ už je v minulosti (aktuální místní čas je {})",
                    format_local_time(now)
                ));
            }
            Ok((SCHEDULE_ONCE.to_string(), 0, String::new(), epoch))
        }
    }
}

fn row_to_automation(row: &rusqlite::Row<'_>) -> rusqlite::Result<Automation> {
    let enabled: i64 = row.get(10)?;
    Ok(Automation {
        id: row.get(0)?,
        name: row.get(1)?,
        instruction: row.get(2)?,
        schedule_kind: row.get(3)?,
        interval_seconds: row.get(4)?,
        time_of_day: row.get(5)?,
        next_run_at: row.get(6)?,
        last_run_at: row.get(7)?,
        last_status: row.get(8)?,
        last_summary: row.get(9)?,
        enabled: enabled != 0,
        created_at: row.get(11)?,
    })
}

fn init_schema(conn: &Connection) -> Result<(), String> {
    let _ = conn.busy_timeout(std::time::Duration::from_millis(4000));
    let _ = conn.pragma_update(None, "journal_mode", "WAL");
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS automations (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL DEFAULT '',
            instruction TEXT NOT NULL,
            schedule_kind TEXT NOT NULL,
            interval_seconds INTEGER NOT NULL DEFAULT 0,
            time_of_day TEXT NOT NULL DEFAULT '',
            next_run_at INTEGER NOT NULL,
            last_run_at INTEGER,
            last_status TEXT NOT NULL DEFAULT '',
            last_summary TEXT NOT NULL DEFAULT '',
            enabled INTEGER NOT NULL DEFAULT 1,
            created_at INTEGER NOT NULL
        );",
    )
    .map_err(|error| format!("nelze inicializovat databázi automatizací: {error}"))
}

/// SQLite-backed automation store.
pub struct AutomationStore {
    path: Option<PathBuf>,
    conn: Connection,
}

impl std::fmt::Debug for AutomationStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AutomationStore")
            .field("path", &self.path)
            .finish()
    }
}

impl AutomationStore {
    pub fn in_memory() -> Self {
        let conn = Connection::open_in_memory().expect("open in-memory SQLite");
        init_schema(&conn).expect("init in-memory automation schema");
        Self { path: None, conn }
    }

    pub fn open(path: Option<PathBuf>) -> Self {
        match path {
            Some(path) => Self::load_strict(&path).unwrap_or_else(|_| Self::in_memory()),
            None => Self::in_memory(),
        }
    }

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
        Ok(Self {
            path: Some(path.to_path_buf()),
            conn,
        })
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn entries(&self) -> Result<Vec<Automation>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, name, instruction, schedule_kind, interval_seconds, time_of_day,
                        next_run_at, last_run_at, last_status, last_summary, enabled, created_at
                 FROM automations ORDER BY id ASC",
            )
            .map_err(|error| format!("automatizace nelze načíst: {error}"))?;
        let rows = stmt
            .query_map([], row_to_automation)
            .map_err(|error| format!("automatizace nelze načíst: {error}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|error| format!("automatizace nelze načíst: {error}"))?);
        }
        Ok(out)
    }

    pub fn get(&self, id: u32) -> Result<Automation, String> {
        self.conn
            .query_row(
                "SELECT id, name, instruction, schedule_kind, interval_seconds, time_of_day,
                        next_run_at, last_run_at, last_status, last_summary, enabled, created_at
                 FROM automations WHERE id = ?1",
                params![id],
                row_to_automation,
            )
            .optional()
            .map_err(|error| format!("automatizaci #{id} nelze načíst: {error}"))?
            .ok_or_else(|| format!("automatizace #{id} neexistuje"))
    }

    /// Entries that are enabled and due at `now_epoch`, earliest first.
    pub fn due(&self, now_epoch: i64) -> Result<Vec<Automation>, String> {
        let entries = self.entries()?;
        Ok(entries
            .into_iter()
            .filter(|entry| entry.enabled && entry.next_run_at <= now_epoch)
            .collect())
    }

    /// Create a new automation and compute its first `next_run_at`.
    pub fn add(
        &mut self,
        name: &str,
        instruction: &str,
        spec: &ScheduleSpec,
        now: i64,
    ) -> Result<Automation, String> {
        let instruction = truncate_chars(&normalize_one_line(instruction), 1200);
        if instruction.is_empty() {
            return Err("zadání automatizace nesmí být prázdné".to_string());
        }
        let name = truncate_chars(&normalize_one_line(name), 80);
        let (schedule_kind, interval_seconds, time_of_day, next_run_at) =
            resolve_schedule(spec, now)?;
        self.conn
            .execute(
                "INSERT INTO automations
                    (name, instruction, schedule_kind, interval_seconds, time_of_day,
                     next_run_at, enabled, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7)",
                params![
                    name,
                    instruction,
                    schedule_kind,
                    interval_seconds,
                    time_of_day,
                    next_run_at,
                    now
                ],
            )
            .map_err(|error| format!("automatizaci nelze uložit: {error}"))?;
        let id = self.conn.last_insert_rowid() as u32;
        self.get(id)
    }

    pub fn remove(&mut self, id: u32) -> Result<Automation, String> {
        let entry = self.get(id)?;
        self.conn
            .execute("DELETE FROM automations WHERE id = ?1", params![id])
            .map_err(|error| format!("automatizaci #{id} nelze smazat: {error}"))?;
        Ok(entry)
    }

    pub fn set_enabled(&mut self, id: u32, enabled: bool) -> Result<Automation, String> {
        let existing = self.get(id)?;
        // Resuming a paused automation should not fire immediately for old
        // missed schedule ticks; move a past next_run_at forward.
        let now = now_epoch();
        let mut next_run_at = existing.next_run_at;
        if enabled && next_run_at <= now {
            next_run_at = match existing.schedule_kind.as_str() {
                SCHEDULE_DAILY => next_daily_epoch(now, &existing.time_of_day)?,
                SCHEDULE_INTERVAL => now + existing.interval_seconds.max(MIN_INTERVAL_SECONDS) as i64,
                _ => next_run_at,
            };
        }
        self.conn
            .execute(
                "UPDATE automations SET enabled = ?1, next_run_at = ?2 WHERE id = ?3",
                params![if enabled { 1 } else { 0 }, next_run_at, id],
            )
            .map_err(|error| format!("automatizaci #{id} nelze upravit: {error}"))?;
        self.get(id)
    }

    /// Trigger an automation as soon as possible (also resumes it).
    pub fn trigger_now(&mut self, id: u32) -> Result<Automation, String> {
        self.get(id)?;
        self.conn
            .execute(
                "UPDATE automations SET enabled = 1, next_run_at = 0 WHERE id = ?1",
                params![id],
            )
            .map_err(|error| format!("automatizaci #{id} nelze spustit: {error}"))?;
        self.get(id)
    }

    /// Record a finished run and compute the next run time.
    pub fn mark_run(
        &mut self,
        id: u32,
        finished_at: i64,
        status: &str,
        summary: &str,
    ) -> Result<Automation, String> {
        let entry = self.get(id)?;
        let summary = truncate_chars(&normalize_one_line(summary), 500);
        let (enabled, next_run_at) = match entry.schedule_kind.as_str() {
            SCHEDULE_INTERVAL => (
                entry.enabled,
                finished_at + entry.interval_seconds.max(MIN_INTERVAL_SECONDS) as i64,
            ),
            SCHEDULE_DAILY => (
                entry.enabled,
                next_daily_epoch(finished_at, &entry.time_of_day)?,
            ),
            SCHEDULE_ONCE => (false, entry.next_run_at),
            _ => (entry.enabled, entry.next_run_at),
        };
        self.conn
            .execute(
                "UPDATE automations
                 SET last_run_at = ?1, last_status = ?2, last_summary = ?3,
                     enabled = ?4, next_run_at = ?5
                 WHERE id = ?6",
                params![
                    finished_at,
                    status,
                    summary,
                    if enabled { 1 } else { 0 },
                    next_run_at,
                    id
                ],
            )
            .map_err(|error| format!("výsledek automatizace #{id} nelze uložit: {error}"))?;
        self.get(id)
    }

    /// Compact prompt section listing automations and their schedule/status.
    pub fn render_summary(&self) -> String {
        let entries = match self.entries() {
            Ok(entries) if !entries.is_empty() => entries,
            _ => return String::new(),
        };
        let now = now_epoch();
        let mut lines = Vec::new();
        for entry in entries {
            let state = if entry.enabled { "aktivní" } else { "pozastavená" };
            let next = if entry.enabled {
                format!(", další běh {}", format_local_time(entry.next_run_at))
            } else {
                String::new()
            };
            let last = if entry.last_status.is_empty() {
                String::new()
            } else {
                format!(
                    ", poslední běh: {} ({})",
                    entry.last_status,
                    if entry.last_summary.is_empty() {
                        "bez shrnutí"
                    } else {
                        entry.last_summary.as_str()
                    }
                )
            };
            let overdue = if entry.enabled && entry.next_run_at <= now {
                " [po termínu]"
            } else {
                ""
            };
            let name = if entry.name.is_empty() {
                String::new()
            } else {
                format!(" {}", entry.name)
            };
            lines.push(format!(
                "- #{} [{}] {}{}{}{}{}: {}",
                entry.id,
                state,
                schedule_label(&entry),
                next,
                last,
                overdue,
                name,
                entry.instruction
            ));
        }
        lines.join("\n")
    }
}

/// Look up the first due automation for the tray runtime. Returns `None` on
/// missing/empty DB or read errors.
pub fn next_due_automation(path: &Path, now: i64) -> Option<Automation> {
    let store = AutomationStore::open(Some(path.to_path_buf()));
    store.due(now).ok()?.into_iter().next()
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
                "pilot-automation-test-{}-{}-{}",
                std::process::id(),
                tag,
                n
            ))
            .join("automations.db")
    }

    fn remove_db(path: &Path) {
        let _ = fs::remove_file(path);
        if let Some(parent) = path.parent() {
            if parent
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("pilot-automation-test-"))
            {
                let _ = fs::remove_dir_all(parent);
            }
        }
    }

    fn epoch(y: i32, m: u32, d: u32, h: u32, min: u32) -> i64 {
        Local
            .from_local_datetime(
                &NaiveDateTime::parse_from_str(
                    &format!("{y:04}-{m:02}-{d:02} {h:02}:{min:02}"),
                    "%Y-%m-%d %H:%M",
                )
                .unwrap(),
            )
            .earliest()
            .unwrap()
            .timestamp()
    }

    #[test]
    fn interval_automation_repeats_and_marks_results() {
        let mut store = AutomationStore::in_memory();
        let now = epoch(2026, 12, 18, 14, 0);
        let created = store
            .add(
                "kontrola",
                "Každých 5 minut zkontroluj, jestli přišla nová zpráva, a odpověz.",
                &ScheduleSpec::Every { seconds: 300 },
                now,
            )
            .unwrap();
        assert_eq!(created.id, 1);
        assert_eq!(created.schedule_kind, SCHEDULE_INTERVAL);
        assert_eq!(created.interval_seconds, 300);
        assert_eq!(created.next_run_at, now + 300);
        assert!(created.enabled);
        assert!(store.due(now).unwrap().is_empty());
        let due = store.due(now + 300).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, 1);

        let after = store
            .mark_run(1, now + 305, "ok", "Zkontrolováno, žádná nová zpráva.")
            .unwrap();
        assert!(after.enabled);
        assert_eq!(after.next_run_at, now + 305 + 300);
        assert_eq!(after.last_status, "ok");
        assert!(after.last_summary.contains("žádná nová zpráva"));
        assert!(store.due(now + 400).unwrap().is_empty());
        assert_eq!(store.due(now + 605).unwrap().len(), 1);
    }

    #[test]
    fn daily_and_once_schedules_use_local_time() {
        let mut store = AutomationStore::in_memory();
        let now = epoch(2026, 12, 18, 14, 0);
        let daily = store
            .add("", "Ranní kontrol", &ScheduleSpec::Daily { time_of_day: "08:30".into() }, now)
            .unwrap();
        // 08:30 already passed today -> tomorrow 08:30.
        assert_eq!(daily.next_run_at, epoch(2026, 12, 19, 8, 30));
        assert_eq!(schedule_label(&daily), "denně v 08:30");

        let later_today = store
            .add("", "Odpolední kontrola", &ScheduleSpec::Daily { time_of_day: "16:00".into() }, now)
            .unwrap();
        assert_eq!(later_today.next_run_at, epoch(2026, 12, 18, 16, 0));

        let once = store
            .add("", "Jednorázově", &ScheduleSpec::Once { at: "2026-12-18 15:30".into() }, now)
            .unwrap();
        assert_eq!(once.next_run_at, epoch(2026, 12, 18, 15, 30));
        let past = store.add(
            "",
            "Minulost",
            &ScheduleSpec::Once { at: "2026-12-18 13:00".into() },
            now,
        );
        assert!(past.is_err());
        assert!(store
            .add("", "Špatný čas", &ScheduleSpec::Daily { time_of_day: "25:99".into() }, now)
            .is_err());

        let finished = store
            .mark_run(once.id, epoch(2026, 12, 18, 15, 30), "ok", "Hotovo")
            .unwrap();
        assert!(!finished.enabled, "one-shot automation disables itself");
    }

    #[test]
    fn pause_resume_trigger_and_remove_and_persistence() {
        let path = temp_path("persist");
        let mut store = AutomationStore::load_strict(&path).unwrap();
        let now = epoch(2026, 12, 18, 14, 0);
        let entry = store
            .add("", "Kontrola", &ScheduleSpec::Every { seconds: 600 }, now)
            .unwrap();
        let paused = store.set_enabled(entry.id, false).unwrap();
        assert!(!paused.enabled);
        let due_after_pause = store.due(now + 9999).unwrap();
        assert!(due_after_pause.is_empty());

        let resumed = store.set_enabled(entry.id, true).unwrap();
        assert!(resumed.enabled);
        assert!(resumed.next_run_at > epoch(2026, 12, 18, 14, 0));

        let triggered = store.trigger_now(entry.id).unwrap();
        assert!(triggered.enabled);
        assert_eq!(triggered.next_run_at, 0);
        assert_eq!(store.due(now).unwrap().len(), 1);
        assert_eq!(store.due(now).unwrap()[0].id, entry.id);

        let reopened = AutomationStore::load_strict(&path).unwrap();
        assert_eq!(reopened.entries().unwrap().len(), 1);
        assert_eq!(reopened.entries().unwrap()[0].instruction, "Kontrola");
        drop(reopened);
        let removed = store.remove(entry.id).unwrap();
        assert_eq!(removed.id, entry.id);
        assert!(store.entries().unwrap().is_empty());
        assert!(store.remove(entry.id).is_err());
        drop(store);
        remove_db(&path);
    }

    #[test]
    fn summary_lists_ids_schedules_status_and_instructions() {
        let mut store = AutomationStore::in_memory();
        let now = epoch(2026, 12, 18, 14, 0);
        assert!(store.render_summary().is_empty());
        let first = store
            .add("Zprávy", "Zkontroluj zprávy od Jakuba.", &ScheduleSpec::Every { seconds: 300 }, now)
            .unwrap();
        store.mark_run(first.id, now + 300, "ok", "Bez nových zpráv").unwrap();
        let summary = store.render_summary();
        assert!(summary.contains(&format!("#{}", first.id)), "{summary}");
        assert!(summary.contains("aktivní"), "{summary}");
        assert!(summary.contains("každých 5 min"), "{summary}");
        assert!(summary.contains("poslední běh: ok"), "{summary}");
        assert!(summary.contains("Zprávy"), "{summary}");
        assert!(summary.contains("Zkontroluj zprávy od Jakuba."), "{summary}");
    }

    #[test]
    fn next_due_automation_reads_existing_database() {
        let path = temp_path("due");
        let mut store = AutomationStore::load_strict(&path).unwrap();
        let now = epoch(2026, 12, 18, 14, 0);
        let entry = store
            .add("", "Úkol", &ScheduleSpec::Every { seconds: 300 }, now)
            .unwrap();
        assert!(next_due_automation(&path, now).is_none());
        let due = next_due_automation(&path, now + 300).unwrap();
        assert_eq!(due.id, entry.id);
        drop(store);
        remove_db(&path);
    }
}
