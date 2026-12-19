//! Persistent local speech-to-text worker (`stt_worker.py` + `faster-whisper`).
//!
//! Unlike [`crate::transcribe_wav_local`], which spawns a fresh Python process for every
//! utterance, [`LocalWorker`] keeps one long-lived process with the model already loaded.
//! Communication is newline-delimited JSON over stdin/stdout.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::{encode_wav_pcm16_mono, LocalSttConfig, Transcript, VoiceError, SAMPLE_RATE};

const WORKER_SCRIPT: &str = include_str!("../stt_worker.py");
/// First warmup may download the model, so it gets a generous timeout.
pub const WORKER_WARMUP_TIMEOUT: Duration = Duration::from_secs(300);
/// Timeout for one transcription request once the model is loaded.
pub const WORKER_REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

const MAX_STDERR_TAIL_BYTES: usize = 8 * 1024;
const STDERR_TAIL_LINES: usize = 5;
static WORKER_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Build the `warmup` request line.
fn warmup_request_line(id: u64) -> String {
    serde_json::json!({ "id": id, "cmd": "warmup" }).to_string()
}

/// Build a transcription request line.
fn transcribe_request_line(id: u64, wav_path: &Path, language: &str) -> String {
    serde_json::json!({
        "id": id,
        "wav": wav_path.to_string_lossy(),
        "language": language,
    })
    .to_string()
}

/// Parsed reply from the Python worker (`stt_worker.py`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct WorkerReply {
    id: Option<u64>,
    ok: bool,
    text: Option<String>,
    error: Option<String>,
    device: Option<String>,
}

/// Parse one protocol line from the worker's stdout.
fn parse_worker_reply(line: &str) -> Result<WorkerReply, VoiceError> {
    let value: Value = serde_json::from_str(line).map_err(|error| {
        VoiceError::SttModel(format!(
            "lokální STT worker poslal neplatný JSON: {error}"
        ))
    })?;
    let object = value.as_object().ok_or_else(|| {
        VoiceError::SttModel("odpověď lokálního STT workeru není JSON objekt".to_string())
    })?;
    let ok = object
        .get("ok")
        .and_then(Value::as_bool)
        .ok_or_else(|| {
            VoiceError::SttModel("odpověď lokálního STT workeru nemá pole `ok`".to_string())
        })?;
    Ok(WorkerReply {
        id: object.get("id").and_then(Value::as_u64),
        ok,
        text: object
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_string),
        error: object
            .get("error")
            .and_then(Value::as_str)
            .map(str::to_string),
        device: object
            .get("device")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

struct WorkerProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    replies: Receiver<String>,
    reader_thread: Option<JoinHandle<()>>,
    stderr_tail: Arc<Mutex<String>>,
    stderr_thread: Option<JoinHandle<()>>,
    next_id: u64,
    alive: bool,
    script_path: PathBuf,
}

impl WorkerProcess {
    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    fn send_line(&mut self, line: &str) -> Result<(), String> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| "stdin lokálního STT workeru není otevřený".to_string())?;
        stdin
            .write_all(line.as_bytes())
            .and_then(|()| stdin.write_all(b"\n"))
            .and_then(|()| stdin.flush())
            .map_err(|error| {
                format!("nepodařilo se odeslat požadavek lokálnímu STT workeru: {error}")
            })
    }

    /// Wait until a reply with `expected_id` arrives or `timeout` expires.
    fn wait_reply(&mut self, expected_id: u64, timeout: Duration) -> Result<WorkerReply, String> {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!(
                    "lokální STT worker neodpověděl do {} s",
                    timeout.as_secs()
                ));
            }
            match self.replies.recv_timeout(remaining) {
                Ok(line) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let reply = match parse_worker_reply(trimmed) {
                        Ok(reply) => reply,
                        // Ignore stray non-JSON noise on stdout; diagnostics normally go to
                        // stderr, and a broken protocol will eventually time out or disconnect.
                        Err(_) => continue,
                    };
                    if reply.id == Some(expected_id) {
                        return Ok(reply);
                    }
                    if reply.id.is_none() && !reply.ok {
                        return Err(format!(
                            "lokální STT worker vrátil chybu: {}",
                            reply.error.unwrap_or_else(|| "bez podrobností".to_string())
                        ));
                    }
                    // Stale reply for another id: keep waiting for ours.
                }
                Err(RecvTimeoutError::Timeout) => {
                    return Err(format!(
                        "lokální STT worker neodpověděl do {} s",
                        timeout.as_secs()
                    ));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("lokální STT worker skončil před odpovědí".to_string());
                }
            }
        }
    }

    fn send_and_wait(
        &mut self,
        line: &str,
        id: u64,
        timeout: Duration,
    ) -> Result<WorkerReply, String> {
        self.send_line(line)?;
        self.wait_reply(id, timeout)
    }

    /// Kill the child, join the pipe threads and return the last stderr lines.
    fn shutdown_detail(&mut self) -> String {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(handle) = self.reader_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.stderr_thread.take() {
            let _ = handle.join();
        }
        let tail = self
            .stderr_tail
            .lock()
            .map(|buffer| buffer.clone())
            .unwrap_or_default();
        let lines: Vec<&str> = tail.lines().filter(|line| !line.trim().is_empty()).collect();
        let start = lines.len().saturating_sub(STDERR_TAIL_LINES);
        lines[start..].join(" | ")
    }

    /// Mark the worker dead and turn `base` into a [`VoiceError`] with stderr detail.
    fn fail(&mut self, base: String) -> VoiceError {
        self.alive = false;
        let detail = self.shutdown_detail();
        if detail.is_empty() {
            VoiceError::SttModel(base)
        } else {
            VoiceError::SttModel(format!("{base} (stderr: {detail})"))
        }
    }
}

impl Drop for WorkerProcess {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(handle) = self.reader_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.stderr_thread.take() {
            let _ = handle.join();
        }
        let _ = std::fs::remove_file(&self.script_path);
    }
}

/// Long-lived local `faster-whisper` worker. Cheap to keep alive across utterances.
///
/// The synchronous methods serialize requests behind a mutex; in async code call them from
/// `tokio::task::spawn_blocking` or use [`LocalWorker::transcribe_wav_async`].
pub struct LocalWorker {
    process: Mutex<WorkerProcess>,
    model: String,
    language: String,
    requested_device: String,
    actual_device: String,
}

impl LocalWorker {
    /// Start the Python worker and wait until the model is loaded (`warmup`).
    ///
    /// Waits up to [`WORKER_WARMUP_TIMEOUT`] (the first run may download the model).
    /// On failure the error contains the last stderr lines from the helper.
    ///
    /// `cfg.device`: `"cpu"`, `"cuda"` (tries CUDA, falls back to CPU) or `"auto"` (tries
    /// CUDA, falls back to CPU). The device actually used is available via [`Self::device`].
    pub fn spawn(cfg: &LocalSttConfig) -> Result<Self, VoiceError> {
        if !cfg.python.is_file() {
            return Err(VoiceError::SttConfig(format!(
                "lokální Python pro přepis neexistuje: {}",
                cfg.python.display()
            )));
        }
        let model = cfg.model.trim().to_string();
        if model.is_empty() {
            return Err(VoiceError::SttConfig(
                "model pro lokální přepis nesmí být prázdný".to_string(),
            ));
        }
        let language = normalize_language(&cfg.language);
        let requested_device = cfg.device.trim().to_ascii_lowercase();
        let requested_device = if requested_device.is_empty() {
            "cpu".to_string()
        } else {
            requested_device
        };

        let serial = WORKER_COUNTER.fetch_add(1, Ordering::Relaxed);
        let script_path = std::env::temp_dir().join(format!(
            "pilot-stt-worker-{}-{serial}.py",
            std::process::id()
        ));
        std::fs::write(&script_path, WORKER_SCRIPT).map_err(|error| {
            VoiceError::SttConfig(format!(
                "nepodařilo se zapsat pomocný STT worker skript: {error}"
            ))
        })?;

        let mut command = Command::new(&cfg.python);
        command
            .arg("-u")
            .arg(&script_path)
            .arg(&model)
            .arg(&language)
            .arg(&requested_device)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("PYTHONIOENCODING", "utf-8")
            .env("PYTHONUTF8", "1");
        // Never flash a console window when the GUI app spawns the helper.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let _ = std::fs::remove_file(&script_path);
                return Err(VoiceError::SttModel(format!(
                    "nepodařilo se spustit lokální Python {}: {error}",
                    cfg.python.display()
                )));
            }
        };
        let stdin = match child.stdin.take() {
            Some(stdin) => stdin,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(&script_path);
                return Err(VoiceError::SttModel(
                    "nepodařilo se otevřít stdin lokálního STT workeru".to_string(),
                ));
            }
        };
        let stdout = match child.stdout.take() {
            Some(stdout) => stdout,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(&script_path);
                return Err(VoiceError::SttModel(
                    "nepodařilo se otevřít stdout lokálního STT workeru".to_string(),
                ));
            }
        };
        let stderr = match child.stderr.take() {
            Some(stderr) => stderr,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(&script_path);
                return Err(VoiceError::SttModel(
                    "nepodařilo se otevřít stderr lokálního STT workeru".to_string(),
                ));
            }
        };

        let (reply_tx, reply_rx) = mpsc::channel::<String>();
        let reader_thread = match thread::Builder::new()
            .name("pilot-stt-worker-stdout".to_string())
            .spawn(move || {
                let reader = BufReader::new(stdout);
                for line in reader.lines() {
                    match line {
                        Ok(line) => {
                            if reply_tx.send(line).is_err() {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
            }) {
            Ok(handle) => handle,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(&script_path);
                return Err(VoiceError::SttModel(format!(
                    "nepodařilo se spustit vlákno pro čtení odpovědí lokálního STT workeru: {error}"
                )));
            }
        };

        let stderr_tail = Arc::new(Mutex::new(String::new()));
        let tail_writer = Arc::clone(&stderr_tail);
        let stderr_thread = thread::Builder::new()
            .name("pilot-stt-worker-stderr".to_string())
            .spawn(move || {
                let reader = BufReader::new(stderr);
                for line in reader.lines() {
                    let Ok(line) = line else { break };
                    if let Ok(mut buffer) = tail_writer.lock() {
                        if !buffer.is_empty() {
                            buffer.push('\n');
                        }
                        buffer.push_str(&line);
                        if buffer.len() > MAX_STDERR_TAIL_BYTES {
                            let mut cut = buffer.len() - MAX_STDERR_TAIL_BYTES;
                            while cut < buffer.len() && !buffer.is_char_boundary(cut) {
                                cut += 1;
                            }
                            buffer.drain(..cut);
                        }
                    }
                }
            })
            .ok();

        let mut worker = LocalWorker {
            process: Mutex::new(WorkerProcess {
                child,
                stdin: Some(stdin),
                replies: reply_rx,
                reader_thread: Some(reader_thread),
                stderr_tail,
                stderr_thread,
                next_id: 1,
                alive: true,
                script_path,
            }),
            model,
            language,
            requested_device,
            actual_device: String::new(),
        };

        let process = worker
            .process
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let id = process.alloc_id();
        let warmup = warmup_request_line(id);
        let reply = match process.send_and_wait(&warmup, id, WORKER_WARMUP_TIMEOUT) {
            Ok(reply) => reply,
            Err(message) => return Err(process.fail(message)),
        };
        if !reply.ok {
            let detail = reply
                .error
                .unwrap_or_else(|| "bez podrobností".to_string());
            return Err(process.fail(format!(
                "lokální STT worker selhal při načítání modelu: {detail}"
            )));
        }
        worker.actual_device = reply
            .device
            .map(|device| device.trim().to_ascii_lowercase())
            .filter(|device| !device.is_empty())
            .unwrap_or_else(|| {
                if worker.requested_device == "cpu" {
                    "cpu".to_string()
                } else {
                    "unknown".to_string()
                }
            });
        Ok(worker)
    }

    /// Requested model name.
    pub fn model(&self) -> &str {
        &self.model
    }

    /// Language sent with requests (`"cs"` or `"auto"`).
    pub fn language(&self) -> &str {
        &self.language
    }

    /// Device requested at spawn (`"cpu"`, `"cuda"` or `"auto"`).
    pub fn requested_device(&self) -> &str {
        &self.requested_device
    }

    /// Device actually used by faster-whisper (`"cuda"` or `"cpu"`).
    pub fn device(&self) -> &str {
        &self.actual_device
    }

    /// Transcribe a WAV file (mono 16-bit PCM, 16 kHz) through the persistent worker.
    pub fn transcribe_wav(&self, wav: &[u8]) -> Result<Transcript, VoiceError> {
        let mut process = self.process.lock().map_err(|_| {
            VoiceError::SttModel("lokální STT worker je poškozený (zámek)".to_string())
        })?;
        if !process.alive {
            return Err(VoiceError::SttModel(
                "lokální STT worker již není dostupný (skončil při předchozí chybě); vytvoř nový"
                    .to_string(),
            ));
        }

        let serial = WORKER_COUNTER.fetch_add(1, Ordering::Relaxed);
        let wav_path = std::env::temp_dir().join(format!(
            "pilot-stt-worker-wav-{}-{serial}.wav",
            std::process::id()
        ));
        if let Err(error) = std::fs::write(&wav_path, wav) {
            return Err(VoiceError::SttModel(format!(
                "nepodařilo se zapsat WAV pro přepis: {error}"
            )));
        }

        let id = process.alloc_id();
        let request = transcribe_request_line(id, &wav_path, &self.language);
        let outcome = (|| -> Result<Transcript, VoiceError> {
            let reply = match process.send_and_wait(&request, id, WORKER_REQUEST_TIMEOUT) {
                Ok(reply) => reply,
                Err(message) => return Err(process.fail(message)),
            };
            if reply.ok {
                Ok(Transcript {
                    text: reply.text.unwrap_or_default().trim().to_string(),
                })
            } else {
                Err(VoiceError::SttModel(format!(
                    "lokální STT worker vrátil chybu: {}",
                    reply.error.unwrap_or_else(|| "bez podrobností".to_string())
                )))
            }
        })();
        let _ = std::fs::remove_file(&wav_path);
        outcome
    }

    /// Encode PCM16 samples as 16 kHz mono WAV and transcribe them.
    pub fn transcribe_samples(&self, samples: &[i16]) -> Result<Transcript, VoiceError> {
        let wav = encode_wav_pcm16_mono(samples, SAMPLE_RATE);
        self.transcribe_wav(&wav)
    }

    /// Async wrapper running [`Self::transcribe_wav`] on `tokio`'s blocking pool.
    pub async fn transcribe_wav_async(
        self: &Arc<Self>,
        wav: Vec<u8>,
    ) -> Result<Transcript, VoiceError> {
        let worker = Arc::clone(self);
        tokio::task::spawn_blocking(move || worker.transcribe_wav(&wav))
            .await
            .map_err(|error| {
                VoiceError::SttModel(format!("vlákno lokálního přepisu selhalo: {error}"))
            })?
    }
}

impl Drop for LocalWorker {
    fn drop(&mut self) {
        // Dropping the Mutex drops WorkerProcess, which kills the child and removes the script.
        // Take the inner value explicitly so the cleanup also happens if the mutex is poisoned.
        if let Ok(mut process) = self.process.lock() {
            process.alive = false;
        }
    }
}

fn normalize_language(language: &str) -> String {
    let trimmed = language.trim();
    if trimmed.is_empty() {
        "auto".to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warmup_request_is_json_with_id_and_cmd() {
        let line = warmup_request_line(7);
        let value: Value = serde_json::from_str(&line).expect("valid json");
        assert_eq!(value["id"], 7);
        assert_eq!(value["cmd"], "warmup");
        assert!(value.get("wav").is_none());
    }

    #[test]
    fn transcribe_request_is_json_with_wav_and_language() {
        let line = transcribe_request_line(12, Path::new(r"C:\tmp\a b.wav"), "cs");
        let value: Value = serde_json::from_str(&line).expect("valid json");
        assert_eq!(value["id"], 12);
        assert_eq!(value["wav"], r"C:\tmp\a b.wav");
        assert_eq!(value["language"], "cs");
        assert!(value.get("cmd").is_none());
    }

    #[test]
    fn parse_worker_reply_reads_success_error_and_device() {
        let ok = parse_worker_reply(r#"{"id":3,"ok":true,"text":" Ahoj "}"#).unwrap();
        assert_eq!(
            ok,
            WorkerReply {
                id: Some(3),
                ok: true,
                text: Some(" Ahoj ".to_string()),
                error: None,
                device: None,
            }
        );

        let warmup =
            parse_worker_reply(r#"{"id":0,"ok":true,"device":"cuda"}"#).unwrap();
        assert!(warmup.ok);
        assert_eq!(warmup.id, Some(0));
        assert_eq!(warmup.device.as_deref(), Some("cuda"));
        assert_eq!(warmup.text, None);

        let failure = parse_worker_reply(
            r#"{"id":4,"ok":false,"error":"RuntimeError: vadné WAV"}"#,
        )
        .unwrap();
        assert!(!failure.ok);
        assert_eq!(failure.id, Some(4));
        assert_eq!(failure.error.as_deref(), Some("RuntimeError: vadné WAV"));
    }

    #[test]
    fn parse_worker_reply_rejects_invalid_or_incomplete_lines() {
        assert!(matches!(
            parse_worker_reply("not json"),
            Err(VoiceError::SttModel(_))
        ));
        assert!(matches!(
            parse_worker_reply("[1,2,3]"),
            Err(VoiceError::SttModel(_))
        ));
        assert!(matches!(
            parse_worker_reply(r#"{"id":1,"text":"chybí ok"}"#),
            Err(VoiceError::SttModel(_))
        ));
    }

    #[test]
    fn spawn_with_missing_python_is_config_error() {
        let cfg = LocalSttConfig {
            python: PathBuf::from(r"Z:\neexistujici\python.exe"),
            model: "small".into(),
            language: "cs".into(),
            device: "cpu".into(),
        };
        let error = LocalWorker::spawn(&cfg).err().expect("must fail");
        assert!(
            matches!(error, VoiceError::SttConfig(_)),
            "unexpected error: {error:?}"
        );
    }

    #[test]
    fn spawn_with_empty_model_is_config_error() {
        let cfg = LocalSttConfig {
            python: PathBuf::from(r"Z:\neexistujici\python.exe"),
            model: "   ".into(),
            language: "cs".into(),
            device: "cpu".into(),
        };
        let error = LocalWorker::spawn(&cfg).err().expect("must fail");
        assert!(
            matches!(error, VoiceError::SttConfig(_)),
            "unexpected error: {error:?}"
        );
    }

    #[test]
    fn worker_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<LocalWorker>();
    }

    #[test]
    #[ignore = "vyžaduje lokální Python s faster-whisper a stažený model"]
    fn live_worker_transcribes_and_reuses_process() {
        let explicit = std::env::var("PILOT_STT_PYTHON").ok();
        let python = crate::find_local_python(explicit.as_deref())
            .expect("local python with faster-whisper");
        let model = std::env::var("PILOT_STT_MODEL").unwrap_or_else(|_| "tiny".to_string());
        let cfg = LocalSttConfig {
            python,
            model,
            language: "auto".into(),
            device: std::env::var("PILOT_STT_DEVICE").unwrap_or_else(|_| "cpu".to_string()),
        };
        let worker = LocalWorker::spawn(&cfg).expect("spawn worker");
        assert!(matches!(worker.device(), "cuda" | "cpu"));
        let silence = vec![0i16; SAMPLE_RATE as usize / 2];
        let first = worker.transcribe_samples(&silence).expect("first request");
        let second = worker.transcribe_samples(&silence).expect("second request");
        assert_eq!(first.text, second.text);
    }
}
