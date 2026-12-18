//! Developer/debug task tracing (Settings → Debug & Logs).
//!
//! When `config.debug.enabled` is on, each voice task opens a trace folder
//! under `%APPDATA%\Pilot\traces\trace-<unix_ms>-<seq>\` with:
//! - `events.jsonl` — ordered structured events (task start, planner turns and
//!   raw responses, commands, results, UI element snapshots, confirmations,
//!   screenshots metadata, logs, task finish),
//! - `screenshots/` — the JPEG frames sent to the vision model (when
//!   `debug.save_screenshots` is on).
//!
//! The report builder turns one trace into an annotated Markdown timeline the
//! user can copy into a bug report along with a short note describing what
//! went wrong. Nothing is recorded while debugging is disabled.

use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

static TRACE_SEQ: AtomicU64 = AtomicU64::new(0);

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// Default trace root next to `config.json` / `audit.log`.
pub fn default_trace_root() -> PathBuf {
    let mut path = pilot_settings::PilotConfig::config_path();
    path.set_file_name("traces");
    path
}

/// Summary metadata shown in the Debug & Logs page.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DebugTraceInfo {
    pub id: String,
    pub created_at_ms: u64,
    pub instruction: String,
    pub outcome: String,
    pub summary: String,
    pub event_count: usize,
    pub screenshots: Vec<String>,
    pub dir: String,
}

struct ActiveTrace {
    dir: PathBuf,
    events_path: PathBuf,
    started: Instant,
    screenshot_seq: u32,
}

struct TraceState {
    enabled: bool,
    save_screenshots: bool,
    max_traces: u32,
    root: PathBuf,
    active: Option<ActiveTrace>,
}

/// Thread-safe trace recorder shared by the voice runtime and Tauri commands.
pub struct DebugTracer {
    state: Mutex<TraceState>,
}

impl DebugTracer {
    pub fn new(root: PathBuf, enabled: bool, save_screenshots: bool, max_traces: u32) -> Self {
        Self {
            state: Mutex::new(TraceState {
                enabled,
                save_screenshots,
                max_traces: max_traces.clamp(1, 100),
                root,
                active: None,
            }),
        }
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, TraceState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Applies the latest `config.debug` settings; disabling stops recording
    /// new traces immediately (any in-flight trace is closed).
    pub fn configure(&self, enabled: bool, save_screenshots: bool, max_traces: u32) {
        let mut state = self.lock_state();
        if state.enabled && !enabled {
            if let Some(active) = state.active.take() {
                let _ = append_line(
                    &active.events_path,
                    &json!({
                        "t_ms": active.started.elapsed().as_millis() as u64,
                        "category": "task_finish",
                        "data": {"status": "aborted", "summary": "debug logging disabled"},
                    }),
                );
            }
        }
        state.enabled = enabled;
        state.save_screenshots = save_screenshots;
        state.max_traces = max_traces.clamp(1, 100);
    }

    pub fn is_enabled(&self) -> bool {
        self.lock_state().enabled
    }

    pub fn trace_root(&self) -> PathBuf {
        self.lock_state().root.clone()
    }

    /// Opens a new trace session for a task. Returns the trace id when debug
    /// logging is enabled, otherwise `None`.
    pub fn begin_task(&self, instruction: &str, meta: Value) -> Option<String> {
        let mut state = self.lock_state();
        if !state.enabled {
            return None;
        }
        // Close any previous in-flight trace before starting a new one.
        if let Some(previous) = state.active.take() {
            let _ = append_line(
                &previous.events_path,
                &json!({
                    "t_ms": previous.started.elapsed().as_millis() as u64,
                    "category": "task_finish",
                    "data": {"status": "aborted", "summary": "new task started"},
                }),
            );
        }
        let ms = now_millis();
        let seq = TRACE_SEQ.fetch_add(1, Ordering::Relaxed);
        let id = format!("trace-{ms:013}-{seq:03}");
        let dir = state.root.join(&id);
        if let Err(error) = fs::create_dir_all(dir.join("screenshots")) {
            eprintln!("[pilot-desktop] debug trace folder could not be created: {error}");
            return None;
        }
        let events_path = dir.join("events.jsonl");
        if let Err(error) = fs::write(&events_path, b"") {
            eprintln!("[pilot-desktop] debug trace file could not be created: {error}");
            return None;
        }
        let started = Instant::now();
        state.active = Some(ActiveTrace {
            dir,
            events_path: events_path.clone(),
            started,
            screenshot_seq: 0,
        });
        let mut data = match meta {
            Value::Object(map) => Value::Object(map),
            other => json!({ "meta": other }),
        };
        if let Some(map) = data.as_object_mut() {
            map.insert("instruction".to_string(), json!(instruction));
        }
        let _ = append_line(
            &events_path,
            &json!({ "t_ms": 0u64, "category": "task_start", "data": data }),
        );
        prune_old_traces(&state.root, state.max_traces);
        Some(id)
    }

    /// Records one structured event in the active trace (no-op when disabled
    /// or when no task trace is active).
    pub fn event(&self, category: &str, data: Value) {
        let mut state = self.lock_state();
        let Some(active) = state.active.as_mut() else {
            return;
        };
        let _ = append_line(
            &active.events_path,
            &json!({
                "t_ms": active.started.elapsed().as_millis() as u64,
                "category": category,
                "data": data,
            }),
        );
    }

    /// Records a normal presenter log line inside the active trace.
    pub fn log(&self, level: &str, message: &str) {
        let mut state = self.lock_state();
        let Some(active) = state.active.as_mut() else {
            return;
        };
        let _ = append_line(
            &active.events_path,
            &json!({
                "t_ms": active.started.elapsed().as_millis() as u64,
                "category": "log",
                "data": { "level": level, "message": message },
            }),
        );
    }

    /// Saves a captured JPEG screenshot into the active trace folder and
    /// returns its path relative to the trace directory.
    pub fn save_screenshot(
        &self,
        label: &str,
        jpeg: &[u8],
        width: u32,
        height: u32,
        monitor: u32,
    ) -> Option<String> {
        let mut state = self.lock_state();
        if !state.enabled || !state.save_screenshots {
            return None;
        }
        let active = state.active.as_mut()?;
        active.screenshot_seq += 1;
        let sequence = active.screenshot_seq;
        let safe: String = label
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        let relative = format!("screenshots/{sequence:02}-{safe}.jpg");
        let path = active.dir.join(&relative);
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Err(error) = fs::write(&path, jpeg) {
            eprintln!("[pilot-desktop] debug screenshot could not be saved: {error}");
            return None;
        }
        let _ = append_line(
            &active.events_path,
            &json!({
                "t_ms": active.started.elapsed().as_millis() as u64,
                "category": "screenshot_saved",
                "data": {
                    "path": relative,
                    "width": width,
                    "height": height,
                    "monitor": monitor,
                    "bytes": jpeg.len(),
                },
            }),
        );
        Some(relative)
    }

    /// Closes the active trace with the final outcome/summary.
    pub fn end_task(&self, outcome: &str, summary: &str) -> Option<PathBuf> {
        let mut state = self.lock_state();
        let active = state.active.take()?;
        let _ = append_line(
            &active.events_path,
            &json!({
                "t_ms": active.started.elapsed().as_millis() as u64,
                "category": "task_finish",
                "data": { "status": outcome, "summary": summary },
            }),
        );
        Some(active.dir)
    }

    /// Lists recorded traces, newest first.
    pub fn list_traces(&self) -> Vec<DebugTraceInfo> {
        let root = self.trace_root();
        let Ok(entries) = fs::read_dir(&root) else {
            return Vec::new();
        };
        let mut traces: Vec<DebugTraceInfo> = entries
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false))
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().to_string();
                if !name.starts_with("trace-") || !is_safe_trace_id(&name) {
                    return None;
                }
                trace_info_from_dir(&name, &entry.path())
            })
            .collect();
        traces.sort_by(|a, b| b.id.cmp(&a.id));
        traces
    }

    /// Builds an annotated Markdown report for one trace (or the latest one)
    /// including an optional user note about what went wrong.
    pub fn build_report(
        &self,
        trace_id: Option<&str>,
        note: Option<&str>,
        app_version: &str,
    ) -> Result<String, String> {
        let root = self.trace_root();
        let (id, dir) = match trace_id.filter(|id| !id.trim().is_empty()) {
            Some(id) => {
                let id = id.trim();
                if !is_safe_trace_id(id) {
                    return Err("Neplatné ID trace.".to_string());
                }
                (id.to_string(), root.join(id))
            }
            None => {
                let latest = self
                    .list_traces()
                    .into_iter()
                    .next()
                    .ok_or_else(|| {
                        "Zatím nejsou žádné debug trace. Zapněte Debug & Logs a spusťte úkol."
                            .to_string()
                    })?;
                (latest.id, PathBuf::from(latest.dir))
            }
        };
        if !dir.is_dir() {
            return Err(format!("Trace {id} nebyl nalezen."));
        }
        let events_path = dir.join("events.jsonl");
        let raw = fs::read_to_string(&events_path)
            .map_err(|error| format!("Nelze přečíst {events_path:?}: {error}"))?;
        let events: Vec<Value> = raw
            .lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .collect();

        let mut out = String::new();
        out.push_str("# Pilot debug report\n\n");
        out.push_str(&format!("- **Pilot version:** {app_version}\n"));
        out.push_str(&format!("- **Generated:** {} ms since epoch\n", now_millis()));
        out.push_str(&format!("- **Trace:** `{id}`\n"));
        out.push_str(&format!("- **Trace folder:** `{}`\n", dir.display()));
        out.push_str(&format!("- **Screenshots folder:** `{}`\n", dir.join("screenshots").display()));
        if let Some(note) = note.map(str::trim).filter(|note| !note.is_empty()) {
            out.push_str(&format!("- **User note (what went wrong):** {note}\n"));
        }
        out.push_str(&format!("- **Events:** {}\n\n", events.len()));

        // Short command/result summary for quick scanning.
        let mut commands: Vec<String> = Vec::new();
        for event in &events {
            match event.get("category").and_then(Value::as_str) {
                Some("command_result") => {
                    if let Some(data) = event.get("data") {
                        let id = data.get("cmd_id").and_then(Value::as_str).unwrap_or("?");
                        let line = data.get("line").and_then(Value::as_str).unwrap_or("?");
                        let ok = data.get("ok").and_then(Value::as_bool).unwrap_or(false);
                        let outcome = data.get("outcome").and_then(Value::as_str).unwrap_or("");
                        commands.push(format!(
                            "- `{id}` `{line}` → {} {outcome}",
                            if ok { "ok" } else { "ERROR" }
                        ));
                    }
                }
                _ => {}
            }
        }
        if !commands.is_empty() {
            out.push_str("## Commands executed\n\n");
            for line in commands {
                out.push_str(&line);
                out.push('\n');
            }
            out.push('\n');
        }

        // Brain responses summary (the raw planner output for each turn).
        let mut responses: Vec<String> = Vec::new();
        for event in &events {
            if event.get("category").and_then(Value::as_str) == Some("brain.planner_response") {
                if let Some(data) = event.get("data").and_then(|v| v.get("data")) {
                    let turn = data.get("turn").and_then(Value::as_u64).unwrap_or(0);
                    let raw_output = data.get("raw_output").and_then(Value::as_str).unwrap_or("");
                    let outcome = data.get("outcome").and_then(Value::as_str).unwrap_or("");
                    responses.push(format!(
                        "### Turn {turn} planner output ({outcome})\n\n```text\n{}\n```\n",
                        raw_output.trim_end()
                    ));
                }
            }
        }
        if !responses.is_empty() {
            out.push_str("## Planner outputs\n\n");
            for block in responses {
                out.push_str(&block);
            }
            out.push('\n');
        }

        // Screenshot index.
        let mut screenshots = list_files(&dir.join("screenshots"));
        screenshots.sort();
        if !screenshots.is_empty() {
            out.push_str("## Screenshots\n\n");
            for name in &screenshots {
                out.push_str(&format!(
                    "- `{}`\n",
                    dir.join("screenshots").join(name).display()
                ));
            }
            out.push('\n');
        }

        out.push_str("## Full event timeline\n\n");
        for (index, event) in events.iter().enumerate() {
            let t_ms = event.get("t_ms").and_then(Value::as_u64).unwrap_or(0);
            let category = event
                .get("category")
                .and_then(Value::as_str)
                .unwrap_or("event");
            out.push_str(&format!(
                "### {}. `{category}` (+{:.3} s)\n\n",
                index + 1,
                t_ms as f64 / 1000.0
            ));
            let data = event.get("data").cloned().unwrap_or(Value::Null);
            let mut pretty = serde_json::to_string_pretty(&data).unwrap_or_else(|_| data.to_string());
            const MAX_EVENT_CHARS: usize = 60_000;
            if pretty.chars().count() > MAX_EVENT_CHARS {
                pretty = pretty.chars().take(MAX_EVENT_CHARS).collect();
                pretty.push_str("\n… (truncated)");
            }
            out.push_str("```json\n");
            out.push_str(&pretty);
            out.push_str("\n```\n\n");
        }
        Ok(out)
    }
}

fn is_safe_trace_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn append_line(path: &Path, value: &Value) -> std::io::Result<()> {
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    let mut line = serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string());
    line.push('\n');
    file.write_all(line.as_bytes())?;
    file.flush()
}

fn list_files(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().map(|kind| kind.is_file()).unwrap_or(false))
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect()
}

fn parse_created_at_ms(id: &str) -> u64 {
    id.strip_prefix("trace-")
        .and_then(|rest| rest.split('-').next())
        .and_then(|ms| ms.parse::<u64>().ok())
        .unwrap_or(0)
}

fn trace_info_from_dir(id: &str, dir: &Path) -> Option<DebugTraceInfo> {
    let events_path = dir.join("events.jsonl");
    let raw = fs::read_to_string(&events_path).ok()?;
    let mut event_count = 0usize;
    let mut instruction = String::new();
    let mut outcome = "incomplete".to_string();
    let mut summary = String::new();
    for line in raw.lines().filter(|line| !line.trim().is_empty()) {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        event_count += 1;
        match value.get("category").and_then(Value::as_str) {
            Some("task_start") => {
                if let Some(text) = value
                    .pointer("/data/instruction")
                    .and_then(Value::as_str)
                {
                    instruction = text.to_string();
                }
            }
            Some("task_finish") => {
                outcome = value
                    .pointer("/data/status")
                    .and_then(Value::as_str)
                    .unwrap_or("done")
                    .to_string();
                summary = value
                    .pointer("/data/summary")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
            }
            _ => {}
        }
    }
    let mut screenshots = list_files(&dir.join("screenshots"));
    screenshots.sort();
    Some(DebugTraceInfo {
        id: id.to_string(),
        created_at_ms: parse_created_at_ms(id),
        instruction,
        outcome,
        summary,
        event_count,
        screenshots,
        dir: dir.display().to_string(),
    })
}

/// Keeps only the newest `max_traces` trace folders under `root`.
fn prune_old_traces(root: &Path, max_traces: u32) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut names: VecDeque<String> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false))
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            (name.starts_with("trace-") && is_safe_trace_id(&name)).then_some(name)
        })
        .collect();
    // Names are lexicographically sortable by creation time.
    let mut sorted: Vec<String> = names.drain(..).collect();
    sorted.sort();
    let keep = max_traces.clamp(1, 100) as usize;
    if sorted.len() <= keep {
        return;
    }
    let remove_count = sorted.len() - keep;
    for name in sorted.into_iter().take(remove_count) {
        let target = root.join(&name);
        // Only remove directories we created directly under the trace root.
        if target.parent() == Some(root) {
            let _ = fs::remove_dir_all(target);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let seq = TRACE_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "pilot-trace-test-{tag}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn disabled_tracer_records_nothing() {
        let root = temp_root("disabled");
        let tracer = DebugTracer::new(root.clone(), false, true, 5);
        assert!(tracer.begin_task("test", json!({})).is_none());
        tracer.event("command_result", json!({"line": "click 1 1"}));
        assert!(tracer.save_screenshot("initial", &[1, 2, 3], 10, 10, 1).is_none());
        assert!(tracer.end_task("done", "ok").is_none());
        assert!(tracer.list_traces().is_empty());
        assert!(!root.exists());
    }

    #[test]
    fn records_events_screenshots_report_and_prunes_old_traces() {
        let root = temp_root("enabled");
        let tracer = DebugTracer::new(root.clone(), true, true, 2);

        let id1 = tracer.begin_task("první úkol", json!({"provider": "fake:demo"})).unwrap();
        tracer.event("command_result", json!({"cmd_id": "c1", "line": "open \"https://mail.google.com\"", "ok": true, "outcome": "[drive] open"}));
        let saved = tracer
            .save_screenshot("initial", &[0xFF, 0xD8, 0xFF, 0xD9], 1920, 1080, 1)
            .expect("screenshot saved");
        assert!(saved.starts_with("screenshots/"));
        let dir1 = tracer.end_task("done", "Hotovo").unwrap();
        assert!(dir1.join("events.jsonl").is_file());
        assert!(dir1.join(&saved).is_file());

        let id2 = tracer.begin_task("druhý", json!({})).unwrap();
        tracer.end_task("done", "ok").unwrap();
        let id3 = tracer.begin_task("třetí", json!({})).unwrap();
        tracer.end_task("cancelled", "Zastaveno").unwrap();
        // max_traces = 2: the oldest trace folder was pruned.
        assert!(!root.join(&id1).exists());
        assert!(root.join(&id2).exists());
        assert!(root.join(&id3).exists());

        // Give trace 3 some interesting events to report on.
        let report = tracer
            .build_report(Some(&id2), Some("Neotevřel první e-mail"), "0.2.4")
            .expect("report for id2");
        assert!(report.contains("Pilot debug report"));
        assert!(report.contains("Neotevřel první e-mail"));
        assert!(report.contains("Trace folder"));
        assert!(report.contains("Full event timeline"));
        assert!(report.contains("task_start"));
        assert!(report.contains("task_finish"));

        // Latest trace report resolves without an explicit id.
        let latest = tracer.list_traces();
        assert_eq!(latest.len(), 2);
        assert_eq!(latest[0].id, id3);
        assert_eq!(latest[0].outcome, "cancelled");
        let report_latest = tracer.build_report(None, None, "0.2.4").unwrap();
        assert!(report_latest.contains(&id3));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn trace_info_and_report_include_command_and_brain_output_summaries() {
        let root = temp_root("report");
        let tracer = DebugTracer::new(root.clone(), true, false, 5);
        let id = tracer
            .begin_task("otevři gmail a první email", json!({"provider": "opencode:test/model"}))
            .unwrap();
        tracer.event(
            "brain.planner_response",
            json!({
                "task_id": "t1",
                "data": {
                    "turn": 1,
                    "raw_output": "open \"https://mail.google.com\"\ndone \"Otevřeno\"\n",
                    "outcome": "done"
                }
            }),
        );
        tracer.event(
            "command_result",
            json!({
                "cmd_id": "c1",
                "line": "open \"https://mail.google.com\"",
                "ok": true,
                "outcome": "[drive] open \"https://mail.google.com\""
            }),
        );
        tracer.end_task("done", "Otevřeno");

        let info = tracer.list_traces();
        assert_eq!(info.len(), 1);
        assert_eq!(info[0].instruction, "otevři gmail a první email");
        assert_eq!(info[0].outcome, "done");
        assert_eq!(info[0].summary, "Otevřeno");
        assert!(info[0].event_count >= 4);

        let report = tracer.build_report(Some(&id), None, "0.2.4").unwrap();
        assert!(report.contains("## Commands executed"));
        assert!(report.contains("open \\\"https://mail.google.com\\\""));
        assert!(report.contains("## Planner outputs"));
        assert!(report.contains("Otevřeno"));
        // Path traversal ids are rejected.
        assert!(tracer.build_report(Some("../evil"), None, "0.2.4").is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn configure_toggles_recording() {
        let root = temp_root("configure");
        let tracer = DebugTracer::new(root.clone(), false, true, 5);
        tracer.configure(true, false, 5);
        assert!(tracer.is_enabled());
        assert!(tracer.begin_task("x", json!({})).is_some());
        // Disabling closes the active trace.
        tracer.configure(false, true, 5);
        assert!(!tracer.is_enabled());
        tracer.event("ignored", json!({}));
        assert!(tracer.end_task("done", "late").is_none());
        let _ = fs::remove_dir_all(&root);
    }
}
