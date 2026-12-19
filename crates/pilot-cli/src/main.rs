//! `pilot` — command line for the Pilot voice/screen assistant.
//!
//! Subcommands:
//!   serve    run the brain WebSocket server
//!   run      connect to a running brain and execute one text task
//!   ask      start an embedded brain and run one text task (one command)
//!   listen   push-to-talk voice input: hotkey -> microphone -> STT -> task
//!   mcp      run the Pilot MCP server over stdio
//!   app      open the Pilot window (Check for updates)
//!   update   check GitHub Releases and install a newer build
//!   chip     show the big on-screen text chip
//!   doctor   check the local setup

use std::io::{IsTerminal, Write};
use std::time::Duration;

use anyhow::{bail, Result};
use clap::{Parser, Subcommand, ValueEnum};
use pilot_brain::{preflight_provider, start_brain, BrainConfig};
use pilot_client::{
    run_text, ApproveConfirmer, ClientConfig, Confirmer, DenyConfirmer, Executor, FakeExecutor,
    Presenter, CLIENT_NAME,
};
use pilot_protocol::{Mode, Platform, RiskLevel, SpeechKind, TaskStatus};
use pilot_voice::{
    encode_wav_pcm16_mono, has_speech, Hotkey, HotkeyEvent, MicRecorder, Stt, SAMPLE_RATE,
};
use pilot_windows::{Chip, WindowsExecutor};

#[derive(Debug, Parser)]
#[command(
    name = "pilot",
    version,
    about = "Pilot – český hlasový a obrazovkový asistent (Rust, bez mluvení: velký textový chip)"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ModeArg {
    DryRun,
    Background,
    Guide,
    Drive,
}

impl From<ModeArg> for Mode {
    fn from(value: ModeArg) -> Self {
        match value {
            ModeArg::DryRun => Mode::DryRun,
            ModeArg::Background => Mode::Background,
            ModeArg::Guide => Mode::Guide,
            ModeArg::Drive => Mode::Drive,
        }
    }
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Spustí mozek (WebSocket server) na 127.0.0.1.
    Serve {
        /// Port (výchozí 8765).
        #[arg(long, default_value_t = 8765)]
        port: u16,
        /// Provider: auto | fake:demo | opencode:deepseek/deepseek-flash | ollama:model | ...
        #[arg(long)]
        provider: Option<String>,
        /// Jazyk odpovědí (ISO 639-1).
        #[arg(long, default_value = "cs")]
        language: String,
    },
    /// Připojí se k běžícímu mozku a provede jeden textový úkol (posílá i snímek obrazovky pro vision).
    Run {
        /// Co má Pilot udělat.
        #[arg(long)]
        text: String,
        /// WebSocket URL mozku.
        #[arg(
            long,
            env = "PILOT_BRAIN",
            default_value = "ws://127.0.0.1:8765/v1/session"
        )]
        brain: String,
        #[arg(long, value_enum, default_value = "dry-run")]
        mode: ModeArg,
        /// Aplikace pro Background režim (např. notepad).
        #[arg(long)]
        private_app: Option<String>,
        /// Použít fake executor (nic se na ploše neprovede).
        #[arg(long)]
        fake: bool,
        /// Neposílat mozku snímek obrazovky (vypne vision).
        #[arg(long)]
        no_vision: bool,
        /// Nezobrazovat velký textový chip.
        #[arg(long)]
        no_chip: bool,
        /// Automaticky potvrdit všechny rizikové akce (bez dotazu).
        #[arg(long)]
        approve: bool,
        /// Drive režim ovládá skutečnou myš a klávesnici – nutné výslovně povolit.
        #[arg(long)]
        allow_drive: bool,
        /// Maximální doba úkolu v sekundách.
        #[arg(long, default_value_t = 120)]
        seconds: u64,
        #[arg(long, default_value = "cs")]
        language: String,
    },
    /// Spustí mozek uvnitř procesu a hned provede jeden textový úkol (posílá i snímek obrazovky pro vision).
    Ask {
        /// Co má Pilot udělat.
        text: String,
        /// Provider: auto | fake:demo | opencode:deepseek/deepseek-flash | ollama:model | ...
        #[arg(long)]
        provider: Option<String>,
        #[arg(long, value_enum, default_value = "dry-run")]
        mode: ModeArg,
        /// Použít fake executor (nic se na ploše neprovede).
        #[arg(long)]
        fake: bool,
        /// Neposílat mozku snímek obrazovky (vypne vision).
        #[arg(long)]
        no_vision: bool,
        /// Nezobrazovat velký textový chip.
        #[arg(long)]
        no_chip: bool,
        /// Automaticky potvrdit všechny rizikové akce (bez dotazu).
        #[arg(long)]
        approve: bool,
        #[arg(long)]
        allow_drive: bool,
        #[arg(long, default_value_t = 120)]
        seconds: u64,
        #[arg(long, default_value = "cs")]
        language: String,
    },
    /// Hlasový vstup: stiskni klávesu, mluv, další stisk přepis spustí.
    /// STT se bere z PILOT_STT_BASE_URL / PILOT_STT_API_KEY / PILOT_STT_MODEL / PILOT_STT_LANGUAGE.
    Listen {
        /// Provider: auto | fake:demo | opencode:deepseek/deepseek-flash | ...
        #[arg(long)]
        provider: Option<String>,
        #[arg(long, value_enum, default_value = "dry-run")]
        mode: ModeArg,
        /// Použít fake executor (nic se na ploše neprovede).
        #[arg(long)]
        fake: bool,
        /// Neposílat mozku snímek obrazovky.
        #[arg(long)]
        no_vision: bool,
        /// Nezobrazovat velký textový chip.
        #[arg(long)]
        no_chip: bool,
        /// Automaticky potvrdit rizikové akce.
        #[arg(long)]
        approve: bool,
        #[arg(long)]
        allow_drive: bool,
        /// Push-to-talk klávesa: f9, f10, ctrl+space, ...
        #[arg(long, default_value = "f9")]
        key: String,
        #[arg(long, default_value_t = 120)]
        seconds: u64,
        #[arg(long, default_value = "cs")]
        language: String,
    },
    /// Spustí MCP server (stdio JSON-RPC 2.0) pro Claude Code, Codex a další klienty.
    Mcp {
        /// WebSocket URL mozku (musí běžet `pilot serve`).
        #[arg(
            long,
            env = "PILOT_BRAIN",
            default_value = "ws://127.0.0.1:8765/v1/session"
        )]
        brain: String,
        #[arg(long, value_enum, default_value = "dry-run")]
        mode: ModeArg,
        /// Použít fake executor (nic se na ploše neprovede).
        #[arg(long)]
        fake: bool,
        /// Povolit nástroji pilot_run_task režim drive.
        #[arg(long)]
        allow_drive: bool,
        #[arg(long, default_value_t = 120)]
        seconds: u64,
        #[arg(long, default_value = "cs")]
        language: String,
    },
    /// Otevře okno Pilot s tlačítkem Zkontrolovat aktualizace.
    App,
    /// Zkontroluje GitHub Releases a případně stáhne a nainstaluje novou verzi.
    Update {
        /// Jen zkontrolovat a vypsat, nic nestahovat ani neinstalovat.
        #[arg(long)]
        check: bool,
        /// Nainstalovat bez ptaní (tichý installer).
        #[arg(long)]
        yes: bool,
    },
    /// Ukáže velký textový chip na obrazovce a po chvíli ho schová.
    Chip {
        text: String,
        #[arg(long, default_value_t = 4.0)]
        seconds: f32,
    },
    /// Ověří prostředí, provider a dostupnost mozku.
    Doctor {
        #[arg(long)]
        provider: Option<String>,
    },
}

/// Prints logs to stdout/stderr and puts speech text on the chip overlay.
struct CliPresenter {
    chip: Option<Chip>,
    spoke: bool,
}

impl CliPresenter {
    fn new(no_chip: bool) -> Self {
        let chip = if no_chip || !pilot_windows::windows_available() {
            None
        } else {
            match Chip::spawn() {
                Ok(chip) => Some(chip),
                Err(error) => {
                    eprintln!("[warn] chip se nepodařilo spustit: {error}");
                    None
                }
            }
        };
        Self { chip, spoke: false }
    }
}

impl Presenter for CliPresenter {
    fn speech(&mut self, text: &str, _kind: SpeechKind) {
        println!("PILOT: {text}");
        self.spoke = true;
        if let Some(chip) = &self.chip {
            chip.show_text(text);
        }
    }

    fn log(&mut self, level: &str, message: &str) {
        if level == "info" {
            println!("{message}");
        } else {
            eprintln!("[{level}] {message}");
        }
    }

    fn state(&mut self, state: &str) {
        eprintln!("[stav] {state}");
    }
}

/// Asks on the terminal before risky actions (unless `--approve` or not a TTY).
struct CliConfirmer {
    approve: bool,
}

impl Confirmer for CliConfirmer {
    fn confirm(&self, summary: &str, risk: RiskLevel) -> bool {
        if self.approve {
            println!("[confirm] automaticky potvrzeno (--approve): {summary}");
            return true;
        }
        if !std::io::stdin().is_terminal() {
            eprintln!("[confirm] {summary} – není terminál, beru jako NE (použij --approve)");
            return false;
        }
        let label = match risk {
            RiskLevel::Low => "nízké riziko",
            RiskLevel::Medium => "riziko",
            RiskLevel::High => "vysoké riziko",
        };
        eprint!("[confirm · {label}] {summary} Potvrdit? [a/N] ");
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        match std::io::stdin().read_line(&mut line) {
            Ok(n) if n > 0 => matches!(
                line.trim().to_lowercase().as_str(),
                "a" | "ano" | "y" | "yes" | "j" | "jo"
            ),
            _ => false,
        }
    }
}

fn env_provider(flag: Option<String>) -> String {
    flag.or_else(|| {
        std::env::var("PILOT_PROVIDER")
            .ok()
            .filter(|v| !v.trim().is_empty())
    })
    .unwrap_or_else(|| "auto".to_string())
}

fn check_drive(mode: Mode, allow_drive: bool) -> Result<()> {
    if mode == Mode::Drive && !allow_drive {
        bail!(
            "Drive režim ovládá skutečnou myš a klávesnici. Přidej --allow-drive, pokud to chceš doopravdy."
        );
    }
    Ok(())
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    if let Err(error) = run(cli).await {
        eprintln!("chyba: {error:#}");
        std::process::exit(1);
    }
}

async fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Commands::Serve {
            port,
            provider,
            language,
        } => cmd_serve(port, provider, language).await,
        Commands::Run {
            text,
            brain,
            mode,
            private_app,
            fake,
            no_vision,
            no_chip,
            approve,
            allow_drive,
            seconds,
            language,
        } => {
            cmd_run(ClientArgs {
                text,
                brain,
                mode: mode.into(),
                private_app,
                fake,
                no_vision,
                no_chip,
                approve,
                allow_drive,
                seconds,
                language,
            })
            .await
        }
        Commands::Ask {
            text,
            provider,
            mode,
            fake,
            no_vision,
            no_chip,
            approve,
            allow_drive,
            seconds,
            language,
        } => {
            let mode = mode.into();
            check_drive(mode, allow_drive)?;
            let provider = env_provider(provider);
            let brain_cfg = BrainConfig {
                port: 0,
                provider,
                language: language.clone(),
                ..Default::default()
            };
            let mut handle = start_brain(brain_cfg)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            eprintln!(
                "[info] mozek: {} (provider: {})",
                handle.url(),
                handle.provider
            );
            let result = cmd_run(ClientArgs {
                text,
                brain: handle.url(),
                mode,
                private_app: None,
                fake,
                no_vision,
                no_chip,
                approve,
                allow_drive,
                seconds,
                language,
            })
            .await;
            handle.shutdown();
            result
        }
        Commands::Listen {
            provider,
            mode,
            fake,
            no_vision,
            no_chip,
            approve,
            allow_drive,
            key,
            seconds,
            language,
        } => {
            let mode = mode.into();
            check_drive(mode, allow_drive)?;
            cmd_listen(
                ClientArgs {
                    text: String::new(),
                    brain: String::new(),
                    mode,
                    private_app: None,
                    fake,
                    no_vision,
                    no_chip,
                    approve,
                    allow_drive,
                    seconds,
                    language,
                },
                env_provider(provider),
                key,
            )
            .await
        }
        Commands::Mcp {
            brain,
            mode,
            fake,
            allow_drive,
            seconds,
            language,
        } => {
            let cfg = pilot_mcp::McpConfig {
                brain_url: brain,
                mode: mode.into(),
                fake,
                allow_drive,
                language,
                run_timeout: Duration::from_secs(seconds.clamp(5, 3600)),
                knowledge_db_path: Some(pilot_brain::knowledge::default_knowledge_path()),
            };
            pilot_mcp::serve_stdio(cfg)
                .await
                .map_err(|e| anyhow::anyhow!(e))
        }
        Commands::App => cmd_app(),
        Commands::Update { check, yes } => cmd_update(check, yes).await,
        Commands::Chip { text, seconds } => {
            let seconds = seconds.clamp(0.5, 60.0);
            pilot_windows::show_chip_blocking(&text, seconds).map_err(|e| anyhow::anyhow!(e))?;
            Ok(())
        }
        Commands::Doctor { provider } => cmd_doctor(provider),
    }
}

fn cmd_app() -> Result<()> {
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(explicit) = std::env::var("PILOT_DESKTOP_EXE") {
        candidates.push(std::path::PathBuf::from(explicit));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("pilot-desktop.exe"));
            candidates.push(dir.join("..").join("pilot-desktop.exe"));
        }
        for ancestor in exe.ancestors().skip(1).take(4) {
            candidates.push(
                ancestor
                    .join("apps")
                    .join("desktop")
                    .join("src-tauri")
                    .join("target")
                    .join("release")
                    .join("pilot-desktop.exe"),
            );
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(
            cwd.join("apps")
                .join("desktop")
                .join("src-tauri")
                .join("target")
                .join("release")
                .join("pilot-desktop.exe"),
        );
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(
            std::path::PathBuf::from(local)
                .join("Pilot")
                .join("bin")
                .join("pilot-desktop.exe"),
        );
    }
    let Some(exe) = candidates.into_iter().find(|path| path.is_file()) else {
        bail!(
            "Nenašel jsem pilot-desktop.exe (novou tray aplikaci). Sestav ji přes \
             scripts\\build-release.ps1 nebo přeinstaluj Pilot."
        );
    };
    std::process::Command::new(&exe)
        .arg("--settings")
        .spawn()
        .map_err(|e| anyhow::anyhow!("nepodařilo se spustit {}: {e}", exe.display()))?;
    println!("Pilot se spouští… (tray aplikace)");
    Ok(())
}

async fn cmd_serve(port: u16, provider: Option<String>, language: String) -> Result<()> {
    let cfg = BrainConfig {
        port,
        provider: env_provider(provider),
        language,
        ..Default::default()
    };
    let mut handle = start_brain(cfg).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    println!(
        "Pilot mozek běží na {} (provider: {})",
        handle.url(),
        handle.provider
    );
    println!("Ukončení: Ctrl+C");
    let _ = tokio::signal::ctrl_c().await;
    handle.shutdown();
    Ok(())
}

struct ClientArgs {
    text: String,
    brain: String,
    mode: Mode,
    private_app: Option<String>,
    fake: bool,
    no_vision: bool,
    no_chip: bool,
    approve: bool,
    allow_drive: bool,
    seconds: u64,
    language: String,
}

fn make_confirmer(approve: bool) -> Box<dyn Confirmer> {
    if approve {
        Box::new(ApproveConfirmer)
    } else if std::io::stdin().is_terminal() {
        Box::new(CliConfirmer { approve: false })
    } else {
        Box::new(DenyConfirmer)
    }
}

async fn execute_task(
    args: &ClientArgs,
    presenter: &mut CliPresenter,
    confirmer: &dyn Confirmer,
) -> Result<()> {
    check_drive(args.mode, args.allow_drive)?;

    let platform = if args.fake {
        Platform::Fake
    } else if cfg!(windows) {
        Platform::Windows
    } else {
        Platform::Linux
    };
    let mut cfg = ClientConfig::new(args.brain.clone(), platform, args.mode);
    cfg.client_name = CLIENT_NAME.to_string();
    cfg.language = Some(args.language.clone());
    cfg.run_timeout = Duration::from_secs(args.seconds.clamp(5, 3600));
    cfg.private_app = args.private_app.clone();
    // Vision is on for real executor runs; --fake and --no-vision skip the screen capture.
    cfg.capture_screens = !args.no_vision && !args.fake;

    let mut executor: Box<dyn Executor> = if args.fake {
        Box::new(FakeExecutor::new(args.mode))
    } else {
        Box::new(
            WindowsExecutor::new(args.mode, args.private_app.clone())
                .map_err(|e| anyhow::anyhow!(e))?,
        )
    };

    // Esc twice stops a running real task (WH_KEYBOARD_LL watcher, Windows only).
    let stop = if !args.fake && pilot_windows::windows_available() {
        match pilot_windows::StopWatcher::start() {
            Ok(watcher) => Some(watcher),
            Err(error) => {
                eprintln!("[warn] Esc twice není dostupné: {error}");
                None
            }
        }
    } else {
        None
    };
    enum TaskRun {
        Finished(std::result::Result<pilot_client::TaskOutcome, pilot_client::ClientError>),
        Stopped,
    }
    let run_result = {
        let mut task = Box::pin(run_text(
            &cfg,
            &args.text,
            executor.as_mut(),
            presenter,
            confirmer,
        ));
        match &stop {
            Some(watcher) => loop {
                tokio::select! {
                    result = &mut task => break TaskRun::Finished(result),
                    _ = tokio::time::sleep(Duration::from_millis(80)) => {
                        if watcher.stop_requested() {
                            break TaskRun::Stopped;
                        }
                    }
                }
            },
            None => TaskRun::Finished(task.await),
        }
    };
    let outcome = match run_result {
        TaskRun::Stopped => {
            drop(stop);
            executor.release_all();
            eprintln!("[info] Zastaveno dvojitým Esc.");
            println!("Zastaveno.");
            return Ok(());
        }
        TaskRun::Finished(result) => result.map_err(|e| anyhow::anyhow!(e))?,
    };

    match outcome.status {
        TaskStatus::Done => {
            if outcome.summary.trim().is_empty() {
                println!("Hotovo.");
            } else {
                println!("Hotovo: {}", outcome.summary);
            }
        }
        TaskStatus::Cancelled => println!("Zastaveno."),
        other => println!("Stav: {other:?}"),
    }
    Ok(())
}

async fn cmd_run(args: ClientArgs) -> Result<()> {
    let mut presenter = CliPresenter::new(args.no_chip);
    let confirmer = make_confirmer(args.approve);
    execute_task(&args, &mut presenter, confirmer.as_ref()).await?;

    // Keep the last chip text readable for a moment before the process exits.
    if presenter.spoke && presenter.chip.is_some() {
        let keep = std::env::var("PILOT_CHIP_LINGER_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(2500);
        tokio::time::sleep(Duration::from_millis(keep.min(15_000))).await;
    }
    Ok(())
}

async fn cmd_listen(args: ClientArgs, provider: String, key: String) -> Result<()> {
    let stt = Stt::from_env().map_err(|e| anyhow::anyhow!("{e}"))?;
    let brain_cfg = BrainConfig {
        port: 0,
        provider,
        language: args.language.clone(),
        ..Default::default()
    };
    let mut handle = start_brain(brain_cfg)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    eprintln!(
        "[info] mozek: {} (provider: {})",
        handle.url(),
        handle.provider
    );
    eprintln!("[info] STT: {}", stt.describe());
    let (hotkey, mut rx) = Hotkey::start(&key).map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut presenter = CliPresenter::new(args.no_chip);
    let confirmer = make_confirmer(args.approve);
    eprintln!(
        "[info] Stiskni {key} pro začátek nahrávání, další stisk ho ukončí a spustí úkol. Ctrl+C ukončí."
    );

    let mut recording: Option<MicRecorder> = None;
    let result: Result<()> = loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break Ok(()),
            event = rx.recv() => {
                if !matches!(event, Some(HotkeyEvent::Pressed)) {
                    break Ok(());
                }
                if recording.is_none() {
                    match MicRecorder::start() {
                        Ok(rec) => {
                            recording = Some(rec);
                            if let Some(chip) = &presenter.chip {
                                chip.show_text("Poslouchám…");
                            }
                            eprintln!("[info] Nahrávám… (stiskni {key} pro ukončení)");
                        }
                        Err(error) => eprintln!("[chyba] Mikrofon se nepodařilo otevřít: {error}"),
                    }
                } else if let Some(rec) = recording.take() {
                    let samples = match rec.stop() {
                        Ok(samples) => samples,
                        Err(error) => {
                            eprintln!("[chyba] Nahrávání selhalo: {error}");
                            continue;
                        }
                    };
                    if let Some(chip) = &presenter.chip {
                        chip.show_text("Přepisuji…");
                    }
                    if !has_speech(&samples, 0.004) {
                        eprintln!("[info] Nic jsem neslyšel.");
                        continue;
                    }
                    let wav = encode_wav_pcm16_mono(&samples, SAMPLE_RATE);
                    let transcript = match stt.transcribe(&wav).await {
                        Ok(transcript) => transcript,
                        Err(error) => {
                            eprintln!("[chyba] Přepis selhal: {error}");
                            continue;
                        }
                    };
                    let text = transcript.text.trim().to_string();
                    if text.is_empty() {
                        eprintln!("[info] Přepis je prázdný.");
                        continue;
                    }
                    println!("TY: {text}");
                    let run_args = ClientArgs {
                        text,
                        brain: handle.url(),
                        mode: args.mode,
                        private_app: None,
                        fake: args.fake,
                        no_vision: args.no_vision,
                        no_chip: args.no_chip,
                        approve: args.approve,
                        allow_drive: args.allow_drive,
                        seconds: args.seconds,
                        language: args.language.clone(),
                    };
                    if let Err(error) = execute_task(&run_args, &mut presenter, confirmer.as_ref()).await {
                        eprintln!("[chyba] {error:#}");
                    }
                }
            }
        }
    };
    drop(hotkey);
    handle.shutdown();
    result
}

async fn cmd_update(check: bool, yes: bool) -> Result<()> {
    let repo = std::env::var("PILOT_GITHUB_REPO")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| pilot_update::DEFAULT_REPO.to_string());
    let client = pilot_update::UpdateClient::new(repo);
    let status = client
        .check(env!("CARGO_PKG_VERSION"))
        .await
        .map_err(|e| anyhow::anyhow!(e))?;
    match status {
        pilot_update::UpdateStatus::UpToDate { latest, .. } => {
            println!("Máš nejnovější verzi ({latest}).");
            Ok(())
        }
        pilot_update::UpdateStatus::NoReleases => {
            println!("Zatím nejsou žádné vydané buildy (GitHub Releases).");
            Ok(())
        }
        pilot_update::UpdateStatus::Available {
            current,
            latest,
            release,
        } => {
            println!("Je dostupná nová verze {latest} (máš {current}).");
            if !release.notes.trim().is_empty() {
                println!("{}", release.notes.trim());
            }
            if check {
                return Ok(());
            }
            let Some(installer) = release.installer.as_ref() else {
                bail!("Release {latest} nemá installer asset (Pilot-Setup-*.exe).");
            };
            if !yes {
                if !std::io::stdin().is_terminal() {
                    bail!("Není terminál – pro tichou instalaci použij `pilot update --yes`.");
                }
                eprint!("Stáhnout a nainstalovat {latest}? [a/N] ");
                let _ = std::io::stderr().flush();
                let mut line = String::new();
                match std::io::stdin().read_line(&mut line) {
                    Ok(n) if n > 0 => {
                        if !matches!(
                            line.trim().to_lowercase().as_str(),
                            "a" | "ano" | "y" | "yes" | "j" | "jo"
                        ) {
                            println!("Zrušeno.");
                            return Ok(());
                        }
                    }
                    _ => {
                        println!("Zrušeno.");
                        return Ok(());
                    }
                }
            }
            let dir = std::env::temp_dir().join("PilotUpdates");
            println!("Stahuji {}…", installer.name);
            let downloaded = client
                .download(&release, &dir)
                .await
                .map_err(|e| anyhow::anyhow!(e))?;
            println!("Ověřeno SHA-256: {}", downloaded.sha256);
            println!("Spouštím installer (tichá instalace)…");
            pilot_update::run_installer(&downloaded.path).map_err(|e| anyhow::anyhow!(e))?;
            println!("Aktualizace nainstalována. Spusť `pilot` znovu.");
            Ok(())
        }
    }
}

fn cmd_doctor(provider: Option<String>) -> Result<()> {
    let spec = env_provider(provider);
    println!(
        "Pilot {} ({})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS
    );
    println!(
        "Windows backend: {}",
        if pilot_windows::windows_available() {
            "dostupný"
        } else {
            "nedostupný"
        }
    );

    let defaults = BrainConfig::default();
    let keyfile = &defaults.opencode_password_file;
    println!(
        "OpenCode service.json ({}): {}",
        keyfile.display(),
        if keyfile.exists() {
            "nalezen"
        } else {
            "chybí"
        }
    );

    let mut ok = true;
    match preflight_provider(&spec) {
        Ok(text) => println!("Provider {spec}: {text}"),
        Err(error) => {
            println!("Provider {spec}: CHYBA – {error}");
            ok = false;
        }
    }

    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], 8765));
    match std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(400)) {
        Ok(_) => println!("Mozek na 127.0.0.1:8765: běží"),
        Err(_) => println!(
            "Mozek na 127.0.0.1:8765: neběží (spusť `pilot serve`, nebo použij `pilot ask`)"
        ),
    }
    println!(
        "Chip overlay: {}",
        if pilot_windows::windows_available() {
            "Win32 layered okno"
        } else {
            "jen Windows"
        }
    );

    if !ok {
        bail!("doctor našel chybu v nastavení provideru");
    }
    Ok(())
}
