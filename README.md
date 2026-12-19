# Pilot

**A local-first voice and screen assistant for Windows.** Talk, it understands, it acts — and answers appear on a sleek on-screen chip. No spoken replies, no telemetry, your choice of brain and speech engine.

![Pilot Settings](docs/screenshot-app.png)

Pilot runs quietly in the system tray, listens when you speak, shows a Siri-like listening animation with a live transcript, captures your screen for vision-capable models, and controls your Windows desktop with a safety gate you configure.

> **v0.2.19** — tray-first Tauri desktop app, modern Settings UI, streaming hands-free voice, overlays (Listening, Control Frame, Confirm Bar, CHIP), autonomy levels 0–4, MCP server, installer + in-app updates. The original Python prototype lives in [`pilot/`](pilot/) and [`docs/LEGACY_PYTHON.md`](docs/LEGACY_PYTHON.md).

## Highlights

- **Tray-first app** — no desktop or Start menu clutter. Left-click the tray icon to open Settings; the menu has *Pause/Resume Listening*, *Check for Updates* and *Quit*.
- **Modern Settings window** (Tauri v2 + React 19 + Tailwind CSS 4) — dark/light themes, accent colors, English and Czech, auto-save, inline help and diagnostics. Same desktop stack as [Atrium](https://github.com/erikibolya/atrium).
- **Hands-free voice** — the microphone is always ready; speak, pause briefly, and Pilot transcribes, understands and acts. Push-to-talk toggle is available in Settings.
- **Keep listening while working + mute** — Pilot keeps transcribing while a task runs so you can add missing information or interrupt with a new instruction. A new spoken instruction immediately aborts the in-flight planner turn (no waiting for a long model call to finish) and replans with the updated goal; it takes priority over finishing the old plan. The microphone button on the listening overlay mutes capture (muted audio is never transcribed or sent); it works before, during and after recording.
- **Fast streaming speech-to-text** — persistent local faster-whisper worker on GPU (CUDA) or CPU with live partial transcripts; cloud HTTP (Groq/OpenAI-compatible), Deepgram streaming, hybrid (local partials + cloud final) and a native ONNX slot. Choose the engine in **Settings → Voice** — the **Test speech recognition** button there records one utterance straight into the selected engine, shows live partials plus the final transcript with recording and finalize latency, and never sends anything to the brain or performs actions.
- **Vision + multi-monitor** — one screenshot of the active monitor is attached to the task automatically (OpenCode vision sessions or OpenAI-compatible `image_url`), and click coordinates are translated from that monitor to the virtual desktop. **Settings → General → Monitor & multi-monitor** chooses *Follow active window* (default: capture/control whichever monitor owns the foreground window) or *Always primary monitor* (bring the foreground window / newly opened apps to the primary monitor before acting). Vision toggle stays in **Settings → Brain & Integrations**.
- **Overlays** — animated listening pill + live caption, quick glass CHIP for short replies, a large rectangular **answer panel** for longer structured text (paragraphs, summaries, smaller font), colored control-frame glow around all monitors while Pilot is acting, and a clickable confirmation card with `Ctrl+Alt+Enter` / `Ctrl+Alt+Esc` (timeout = deny). The pill has three fixed control slots: **Mute** (ignore the microphone), **Pause/Play** and **Stop**. While idle only Mute + Stop are active (Stop turns Pilot off immediately); while Pilot is working (Transcribing/Thinking/Acting) Mute + Pause are active and Stop is disabled until you pause first; while paused Mute + Play + Stop are active. **Pause** interrupts the current task, turns listening off and shows a paused-task card (bottom-right, same card style as Allow/Deny) naming the last task; **Play** resumes that task (or plain listening when nothing was running). **Stop** turns Pilot fully off — from idle immediately, from the paused state together with discarding the paused task — including scheduled automations, until you restart it from the tray icon. Esc Esc still interrupts a running task. Only enabled control buttons accept the mouse; the pill body, caption, paused-task card and margins are genuinely click-through (`WS_EX_TRANSPARENT`), so they never block clicks on apps underneath. The last answer lingers on screen for a configurable time (default indefinitely until replaced or hidden). Pilot can also control the overlays live by voice/plan (`overlay answer scaleby 0.85`, `nudge`, `move`, `color`, `opacity`, `show`, `hide`, `reset`; instant Czech/English phrases like „zmenši to“, „posuň to doleva“, „změň barvu na modrou“). The quick CHIP, long answer panel, listening pill, confirmation card and control frame are configurable in **Settings → Appearance → Configure overlays on screen** (drag across monitors, position, size, opacity, colour and frame thickness); defaults keep the CHIP above the listening pill so they never overlap.
- **Structured questions** — Pilot can ask the user with `ask "Otázka?" "Možnost A" "Možnost B" [...]` (2–6 options, A–F). A clickable question card appears bottom-right; the user can click an option or answer by voice with a letter/option or dictate a completely custom answer, and the brain continues with that answer.
- **Faster OS control** — early partial-transcript instant commands (e.g. saying „otevři chrome a …“ opens Chrome before the sentence ends), instant scroll/zoom/open/type/overlay commands without a model call, `press win` Start-menu support, and prompt rules that require verified actions and bring the active Chrome tab to the foreground so the user can watch what Pilot does.
- **One-click MCP integrations** — **Settings → MCP & Tools** offers a curated catalog of native app-control MCP servers (Blender, GIMP, DaVinci Resolve, OBS, Godot, Ableton, Windows-MCP, Excel, Figma, Chrome DevTools, Playwright) that are registered in OpenCode with one click or by voice (`mcp install blender`), persisted in Pilot and re-registered automatically after restarts. See `docs/MCP_CATALOG.md` for the research catalog and `docs/OS_CONTROL_STUDY.md` for the Freefall/Skydive architecture study.
- **Autonomy 0–4** — from *Prepare only* (nothing executes, everything is just proposed) through *Confirm everything* and *Cautious* (default) to *Independent* and *Full autonomy* (opt-in). Password-field typing, payments and terminal/script launches (`cmd`, PowerShell, `.bat`/`.ps1`, …) are separate opt-in switches at Full autonomy; Pilot never reads or sends your passwords to any model.
- **Any brain + adaptive effort** — OpenCode locally (`opencode:deepseek/deepseek-flash`, including reasoning-effort variants such as `#none`, `#low`, `#high`, `#max`), OpenAI-compatible endpoints with SSE streaming (OpenRouter, DeepSeek, OpenAI, Ollama, LM Studio, vLLM), or the offline `fake:demo`. **Adaptive effort** (on by default) runs simple requests and their normal multi-step continuation on the fast, thinking-disabled variant (`#none`) for ~1–2 s responses; clearly complex requests, open tasks and follow-ups go to the main model at the strongest available variant (`#max`/`#high`), and the fast tier escalates only if it returns invalid output. An optional fast model/effort override is available in **Settings → Brain**.
- **Instant commands** — common requests (`scroll down`, `next tab`, `zoom in`, `open notepad`, `type …`) run without a model call through the same safety gate.
- **MCP server** — expose Pilot to Claude Code, Codex and Cursor over stdio (`pilot mcp`) or the tray app's authenticated local HTTP endpoint `http://127.0.0.1:<port>/mcp` (Bearer token from Settings → MCP & Tools): `pilot_run_task`, `pilot_task_status`, `pilot_tasks`, `pilot_stop`, `pilot_health`, and knowledge tools `pilot_knowledge_search`, `pilot_knowledge_add`, `pilot_knowledge_delete`, `pilot_knowledge_categories`.
- **Installer + signed updates** — GitHub Release installer (`Pilot-Setup-<version>.exe`) with an **Ed25519-signed update manifest** (`Pilot-Update.json` + `.sig`, public key compiled into the updater); one-click update check and silent install from Settings or `pilot update`. (The exe itself is not Authenticode-signed yet.)
- **Consent before the first frame** — a first-run onboarding screen explains what leaves the computer and blocks screen capture, voice and tasks until you agree (or choose *Keep paused*). No telemetry.
- **Persistent session + long multi-turn tasks** — the tray app keeps one brain session across utterances (conversation history, task list, per-app notes, autonomy), and a task can take up to 100 observe → replan turns with fresh screenshots/elements and command results. Pilot performs obvious substeps itself and stores unfinished work in the task list so it can resume once missing information arrives.
- **Tools & command line first, GUI fallback** — the planner prefers OpenCode MCP tools (browser extension/browse, rea, terminal, files, git) and command-line/API/script actions when available, works in your existing logged-in browser tab instead of a fresh profile, and falls back to mouse/keyboard GUI automation automatically when a tool fails or lacks your data (for example a Messenger PIN prompt).
- **Memory & Knowledge (SQLite + FTS5)** — structured, categorized knowledge (category, optional title, text, tags) lives in a local SQLite database `%APPDATA%\Pilot\knowledge.db` with full-text search (prefix matching, diacritics-insensitive, BM25 ranking). The planner receives the most relevant entries for each task and can save/update them with `remember "kategorie" "titulek" "text" "tagy"` or delete them with `forget ID`; the same database is exposed as MCP knowledge tools. **Settings → Memory & Knowledge** lets you search, filter by category and add/delete/clear entries (never store passwords/PINs/payment details).
- **Automations in Pilot** — scheduled and recurring tasks are managed directly by Pilot (`%APPDATA%\Pilot\automations.db`): every N minutes, daily at a set time, or once at a specific date/time. Create them by voice (“every 5 minutes check messages from Jakub”) via `automation add/pause/resume/remove` or in **Settings → Automations**; the tray runtime runs due tasks on its own, checks the result, records the last status/summary, and lets you stop a run with the overlay Stop button or Esc Esc. No OpenCode task or Windows Task Scheduler is involved.
- **Vision hygiene** — Pilot's own overlays (listening pill, CHIP, confirm bar, control frame) are excluded from its screen captures, so they never hide the app content it is reading. `inspect X Y W H` attaches an enlarged crop of the region as an extra frame, and a model reply containing only invalid/prose lines is returned to the planner for correction instead of silently ending the task.
- **Debug & Logs** — optional per-task tracing in **Settings → Debug & Logs**: transcript, planner prompt and raw output, commands and results, UI element snapshots, logs and captured screenshots with timing. Add a note about what went wrong, copy the annotated Markdown report and open the trace folder to attach screenshots to a bug report. Off by default; traces may contain sensitive screen/text content.

## Install

Build and run the installer (Inno Setup 6 and the Rust + Node toolchains are required for building):

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
powershell -ExecutionPolicy Bypass -File scripts\build-installer.ps1
dist\Pilot-Setup-0.2.19.exe
```

The installer is per-user (no administrator required), installs to `%LOCALAPPDATA%\Pilot`, adds `%LOCALAPPDATA%\Pilot\bin` to your user `PATH`, starts Pilot in the tray and creates no desktop or Start menu shortcuts. Uninstall via Windows *Apps & features* or the uninstaller in `%LOCALAPPDATA%\Pilot`.

### Check for updates

Open **Pilot Settings** from the tray and press **Check for updates** (or run `pilot update --check` / `pilot update`). Pilot reads the latest GitHub Release of `erikibolya/pilot`, compares versions, downloads `Pilot-Setup-<version>.exe`, verifies it against `SHA256SUMS` and runs the installer silently.

### Releasing a new build

1. Bump `version` in the root `Cargo.toml`, `apps/desktop/src-tauri/Cargo.toml` / `tauri.conf.json`, `apps/desktop/package.json` / `package-lock.json` and `apps/desktop/src/lib/types.ts` (plus the version assertion in `apps/desktop/tests/settings.test.tsx`).
2. Commit and push a tag: `git tag v0.2.1 && git push origin v0.2.1`.
3. [`.github/workflows/release.yml`](.github/workflows/release.yml) builds `pilot.exe`, `pilot-desktop.exe`, `Pilot-Setup-<version>.exe` and `SHA256SUMS`, then publishes the GitHub Release. Installed apps find it on the next check.

## Quick start

```bash
# CLI
pilot doctor
pilot ask "ahoj" --provider fake:demo
pilot ask "scroll down" --provider fake:demo --mode dry-run
pilot ask "What is on my screen? Answer in one sentence." --mode dry-run
pilot chip "Hello from Pilot"

# Tray app + Settings
pilot app                  # launches the tray app and opens Settings

# Voice (uses Settings; or env overrides)
PILOT_STT_BASE_URL=https://api.groq.com/openai/v1 \
  PILOT_STT_API_KEY=gsk_... pilot listen --mode dry-run

# MCP server (brain must be running)
pilot serve --provider fake:demo
pilot mcp

# Updates
pilot update --check
```

`--fake` swaps in a fake desktop executor so nothing touches your real screen, while the brain still plans normally. `--mode drive` (real mouse/keyboard) requires `--allow-drive` on the CLI; inside the tray app the autonomy level governs what runs.

## Voice engines

| Engine | How it works | Streaming | Notes |
|---|---|---|---|
| `local-gpu` | Persistent faster-whisper worker on CUDA (`small`/`medium`/`large-v3-turbo`) | live partials + final | Recommended. Needs `nvidia-cublas-cu12` and `nvidia-cudnn-cu12` in `.venv` (already installed on this machine). Private, free. |
| `local-cpu` | Same persistent worker on CPU | live partials + final | Fallback when CUDA is unavailable. |
| `native-onnx` | Planned native Rust ONNX/whisper.cpp engine | live partials planned | Exposed in Settings; currently returns a clear “not implemented yet” message. |
| `cloud-http` | OpenAI-compatible `/audio/transcriptions` (Groq, OpenAI, DeepInfra, local whisper.cpp server) | final | Fast and cheap (Groq `whisper-large-v3-turbo` ~$0.04/h). |
| `cloud-stream` | Deepgram WebSocket streaming (`nova-3`) during the utterance | live partials + final | Needs a Deepgram key in Settings. |
| `hybrid` | Local worker partials while speaking + cloud HTTP final | partials local, final cloud | Falls back to local final if cloud is missing/fails. |

DeepSeek ASR (`/v1/tools/asr`) is **not** used: it does not support Czech and has no streaming mode.

## Autonomy & safety

| Level | Name | Runs without asking | Always confirmed |
|---|---|---|---|
| 0 | Prepare | nothing — only a plan is prepared | every action |
| 1 | Confirm everything | reading/planning only | every action |
| 2 | Cautious *(default)* | ordinary clicks, scrolling, typing into normal fields | sending, deleting, paying, closing, uninstalling, credentials |
| 3 | Independent | + sending/submitting forms | deleting, closing, payments (unless enabled), password fields (unless enabled) |
| 4 | Full autonomy (opt-in) | + destructive actions | payments only if explicitly enabled |

- **Passwords:** Pilot never reads or sends password values to the model. Typing into a password field requires level ≥ 3 **and** the explicit *Allow typing into password fields* switch.
- **Payments:** always a separate opt-in, off by default.
- **Safety gate:** element targets must come from the current UI Automation table; password fields are refused; risky key combos (`alt+f4`, `ctrl+w`, `shift+delete`, `win+l`, `win+r`, `ctrl+alt+delete`), `mailto:` drafts and very long typing in Drive are gated.
- **Stop:** press `Esc` twice within one second to stop a running task and release held keys/buttons.
- **Secrets:** API keys and the MCP token are stored in **Windows Credential Manager**, never in `config.json`.
- **Configuration:** `%APPDATA%\Pilot\config.json` (atomic writes, validation, defaults). Secrets are read from Credential Manager on demand.

## Overlays

- **Listening** — bottom-center animated glass pill (amber orb + waveform) with live partial transcript while you speak, then *Transcribing* → *Thinking* → *Acting* states.
- **CHIP** — dark glass card with hairline border, amber accent and 30 px typography; answers fade in and auto-hide.
- **Control frame** — glow border around every monitor while Pilot controls the computer (amber acting, red-orange confirmation, violet guide) with a label and `Esc Esc` hint.
- **Confirm bar** — clickable bottom-right confirmation card with risk badge, countdown and global hotkeys `Ctrl+Alt+Enter` (allow) / `Ctrl+Alt+Esc` (deny). Never steals focus from your work.

## Brain providers

| Spec | Description |
|---|---|
| `auto` *(default)* | Uses local OpenCode when reachable, otherwise falls back to `fake:demo`. |
| `fake:demo` | Offline deterministic demo brain; `plan: …` returns scripted command lines. |
| `opencode:<provider>/<model>` | Local OpenCode service (`127.0.0.1:28894`, Basic auth from `~/.config/opencode/service.json`); text and vision sessions. |
| `openai-compatible:<model>` | Any OpenAI-compatible streaming endpoint. Base URL from Settings → Brain & Integrations (falls back to `PILOT_OPENAI_BASE_URL`), optional `PILOT_OPENAI_API_KEY`. |
| `ollama:<model>` | Local Ollama. Base URL from Settings (default `http://127.0.0.1:11434/v1`, falls back to `OLLAMA_BASE_URL`). |
| `openrouter:<model>` / `deepseek:<model>` / `openai:<model>` | Cloud providers using keys from the secret store or environment. |

## Architecture

```text
apps/desktop/                 Tauri v2 shell + React/TS/Tailwind Settings UI
  src-tauri/                  tray, single-instance, autostart, commands, voice runtime
crates/
  pilot-settings/             PilotConfig, validation, atomic persistence, autonomy policy, secrets
  pilot-voice/                persistent faster-whisper worker, SttEngine, cloud HTTP/Deepgram, VAD, hotkey
  pilot-brain/                axum WebSocket brain: sessions, turn pipeline, prompt, providers, vision
  pilot-client/               thin WS client (persistent ClientSession, confirmations, screenshots, elements, command results)
  pilot-gate/                 safety gate (autonomy levels, risk buckets, passwords, keys)
  pilot-core/                 stream assembler, TurnProcessor, TaskStore, instant commands, deciders
  pilot-lines/                one-command-per-line grammar
  pilot-protocol/             JSON wire protocol (AutonomySettings, frames, elements…)
  pilot-windows/              CHIP, Listening overlay, Control frame, Confirm bar, ink, UIA, SendInput, StopWatcher
  pilot-capture/              primary-monitor GDI → JPEG capture
  pilot-mcp/                  stdio + authenticated HTTP MCP server
  pilot-update/               GitHub Releases check, Ed25519 manifest verification, SHA-256 verification, silent installer
  pilot-app/                  legacy Win32 window (kept for tests; superseded by apps/desktop)
  pilot-cli/                  `pilot` CLI (serve, run, ask, listen, mcp, app, update, chip, doctor)
installer/                    Inno Setup script + app icon
scripts/                      build-release, build-installer, install/uninstall, demo, icon
pilot/                        legacy Python prototype (reference implementation)
```

The tray runtime runs the embedded brain and client in-process behind a first-run consent gate: microphone → streaming STT → persistent `ClientSession::run_text` → `WindowsExecutor` with overlays and GUI confirmation. A task can take up to 4 observe → replan turns with command results and fresh frames/elements; each utterance sends the current foreground app, per-app notes and autonomy. Settings changes rebuild the engines, brain and HTTP MCP server automatically.

## Development & tests

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo test --workspace                      # core Rust workspace (420+ tests)
cd apps/desktop/src-tauri && cargo test     # Tauri shell tests
cd apps/desktop && npm test && npm run build
```

Building the desktop frontend needs Node 24 (`apps/desktop` uses Vite 8 + React 19 + Tailwind 4). `scripts/build-release.ps1` finds npm in `.tools`, in `D:\dev\Atrium\.tools\win-x64\node`, or on `PATH`, builds the frontend, the Tauri release binary with `--features tauri/custom-protocol`, and the CLI.

CI: [`.github/workflows/rust.yml`](.github/workflows/rust.yml) runs workspace tests on Windows and a Linux check; [`.github/workflows/release.yml`](.github/workflows/release.yml) builds and publishes tagged releases.

## Known limitations / roadmap

- Vision captures one monitor per turn (the active window's monitor or the primary one; no stitched all-monitor image, private-window crop, password-field blackout or change-gated continuous frames yet).
- `native-onnx` STT engine is an interface slot (not yet implemented); local streaming uses the persistent Python faster-whisper worker from the repo `.venv` (Python + model are not bundled in the installer yet).
- Cloud engines (Deepgram/Groq/OpenAI-compatible) are implemented and mock-tested; live cloud verification needs your own API key, and the installer itself is not Authenticode-signed.
- UI Automation reads only the foreground window; `--private-app` binding and mouse-move takeover are not implemented yet.
- Browser CDP bridge and Gemini Live realtime mode remain on the roadmap.
- See [`docs/UI_PLAN.md`](docs/UI_PLAN.md) and [`docs/RUST_PLAN.md`](docs/RUST_PLAN.md) for the full backlog.

## Credits

Architecture inspired by [Freefall](https://github.com/walidboulanouar/freefall) (brain/client split, one-command-per-line plans, safety gate, modes, element table) and the desktop stack follows [Atrium](https://github.com/erikibolya/atrium) (Tauri v2 + React + Tailwind). Speech via [faster-whisper](https://github.com/SYSTRAN/faster-whisper), UI Automation and Win32.

## License

MIT — see [LICENSE](LICENSE).
