# Pilot Desktop (`apps/desktop`)

Modern tray shell + Settings UI for Pilot: **Tauri v2 + React 19 + TypeScript + Tailwind CSS 4 + Vite**.

```
apps/desktop/
├─ src/                    React Settings UI (pages, components, i18n, backend bridge)
├─ tests/                  Vitest + Testing Library tests (run against the mock backend)
└─ src-tauri/              Separate Cargo workspace: `pilot-desktop` (tray, commands, state)
```

## Frontend

```bash
export PATH="/d/dev/Atrium/.tools/win-x64/node:$PATH"   # Node 24 on this workstation
cd apps/desktop
npm install
npm run dev          # http://127.0.0.1:1420 (works without Tauri via the localStorage mock)
npm run typecheck
npm test             # vitest run
npm run build        # tsc --noEmit && vite build → dist/
```

- `src/lib/backend.ts` — typed bridge. Inside Tauri it calls `invoke(...)` / `listen(...)`;
  in a plain browser or vitest it uses `MockBackend` (localStorage key `pilot.desktop.mock.v1`).
- `src/lib/types.ts` / `src/lib/defaults.ts` — wire types and defaults mirroring
  `crates/pilot-settings` (`PilotConfig` JSON shape).
- `src/i18n/en.ts` + `src/i18n/cs.ts` — complete English / Czech dictionaries;
  `useI18n()` exposes `t(key, params)`; the Czech dictionary is type-checked against English.
- Design tokens live in `src/styles.css` (`--pilot-*` variables → Tailwind `@theme inline`
  utilities such as `bg-surface`, `text-primary`, `border-line`, `bg-accent`). Themes: dark
  (default), light, system; accents: amber, indigo, cyan, violet. No remote fonts or assets.
- Settings auto-save through `save_config` (200 ms debounce, optimistic state, "Saved" pill in
  the header, error + retry state). Secrets never enter `config.json`: they go through
  `set_secret` / `secret_exists` / `delete_secret`.

### Pages

| Section | Wired config / commands |
|---|---|
| General | `general.*`, `check_update`, `install_update`, `open_url` |
| Voice | `voice.*`, `test_stt`, `list_microphones`, secrets `stt_cloud_http_api_key`, `stt_cloud_stream_api_key` |
| Brain & Integrations | `brain.*`, `test_brain`, secrets `brain_openai_api_key`, `brain_openrouter_api_key`, `brain_deepseek_api_key`, `brain_openai_compatible_api_key` |
| MCP & Tools | `mcp.*`, secret `mcp_token`, copyable Claude Code / Codex / Cursor snippets |
| Autonomy & Safety | `autonomy.*` (levels 0–4, gated switches, `per_app_notes: [{app, note}]`), `get_audit_log` |
| Appearance | `appearance.*` + live overlay preview |
| About & Diagnostics | `get_app_info`, `diagnostics`, `open_config_folder`, `open_url`, update check |

## Tauri shell (`src-tauri/`)

Separate Cargo workspace so the root `cargo test --workspace` never needs WebView2/Tauri.
Path dependencies point at `../../../crates/pilot-settings`, `pilot-update`, `pilot-brain` and
`pilot-voice`.

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cd apps/desktop/src-tauri
cargo check
cargo test
cargo build --release        # binary: target/release/pilot-desktop.exe
npm run tauri -- dev         # from apps/desktop (runs Vite + Tauri)
```

### Commands

`get_config`, `save_config`, `set_secret`, `secret_exists`, `delete_secret`,
`check_update`, `install_update`, `get_status`, `set_listening`, `test_brain`, `test_stt`,
`list_microphones`, `get_app_info`, `open_config_folder`, `open_url`, `diagnostics`,
`get_audit_log`.

### Events

| Event | Direction | Payload |
|---|---|---|
| `pilot://status` | Rust → UI | `StatusSnapshot { status, detail, provider, last_transcript, last_reply, updated_at }` |
| `pilot://toggle-listening` | Rust → UI / future voice loop | `{ "enabled": bool }` |
| `pilot://check-updates` | Rust → UI | — (tray "Check for Updates" opens General and runs `check_update`) |
| `pilot://transcript`, `pilot://reply`, `pilot://update` | reserved | future voice / brain / updater runtime |

### Tray behaviour

- Tray-first: the `settings` window is created hidden. It opens on left-clicking the tray icon,
  via `--settings`, `PILOT_SHOW_SETTINGS=1`, or on first run (no config file yet).
- Menu: **Open Settings**, **Pause Listening / Resume Listening** (updates state, menu label and
  emits the events above), **Check for Updates**, separator, **Quit Pilot**.
- Closing the Settings window hides it to the tray while `general.close_to_tray` is on; turning
  that off makes closing quit Pilot. `RunEvent::ExitRequested` keeps the tray resident unless
  `AppState::request_exit()` (Quit) was called.
- Single instance: a second launch focuses the running instance's Settings window.

### Voice runtime hook (future work)

`AppState::is_listening()` / `AppState::apply_listening(bool)` and the
`pilot://toggle-listening` event are the contract for the upcoming microphone loop. The loop
should call `AppState::transition(status, detail)` + `state::emit_status(&app, &snapshot)` and
emit `pilot://transcript` / `pilot://reply`; `get_audit_log` is a placeholder returning `[]`.

### Notes

- `voice.language` is limited to `cs` / `en` in `pilot-settings::VoiceConfig::validate`
  (anything else is coerced to `cs`), so the UI offers Czech / English.
- `list_microphones` returns `["Default microphone"]` because `pilot-voice` currently captures
  `WAVE_MAPPER` and does not enumerate devices.
- `test_stt` validates the selected engine and reports honestly that live microphone testing
  starts with the voice runtime.
- `bundle.active` is `false` in `tauri.conf.json`; packaging is handled by the existing Inno
  Setup installer scripts, so `cargo build --release` produces the standalone binary.
