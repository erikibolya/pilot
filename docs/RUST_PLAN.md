# Pilot — plán přepisu do Rustu a převzetí architektury Freefallu

Stav: **rozpracováno** (night build). Cíl: ráno testovatelný Rust produkt „Pilot“ —
český hlasový/obrazovkový asistent pro Windows, bez mluvení (jen velký textový
CHIP na obrazovce), s architekturou podle Freefallu.

## 1. Rozhodnutí

- **Název:** Pilot. Repozitář `erikibolya/pilot` (přejmenováno z `voice-pilot`).
- **Žádné TTS.** Odpovědi a `say` řádky jdou do velkého chipu na obrazovce.
- **Rust workspace** v tomto repu vedle původní Python verze (ta zůstává jako
  referenční implementace, dokud Rust nedosáhne parity; nemazat).
- **Architektura podle Freefallu:** mozek (brain) jako lokální WebSocket server,
  tenký nativní klient, jeden příkaz na řádek, bezpečnostní gate, režimy
  dry-run / background / guide / drive, element table, streamování řádků.
- **Lokální-first:** vše se vyvíjí a commituje lokálně na `feat/rust-pilot-rewrite`;
  push na GitHub až po výslovném schválení.

## 2. Mapa crate

| Crate | Stav | Zodpovědnost |
|---|---|---|
| `pilot-protocol` | hotovo | JSON zprávy přes WebSocket (`session_create`, `user_text`, `speech`, `commands`, `confirmation_request`, `task_update`, `elements`, `stop`), `Mode`, `Platform`, `ElementInfo` |
| `pilot-lines` | hotovo | gramatika příkazů po řádcích (move/click/double/drag/scroll/type/press #N/focus #N/hold/release/wait/open/say/done/task/note/point/circle/arrow/highlight/clear) + Display round-trip |
| `pilot-gate` | hotovo | bezpečnostní gate: dry-run nikdy nepostuje, guide nikdy nekliká, prvky jen z aktuální tabulky, hesla se neovládají, rizikové labely/klávesy/mailto -> potvrzení, dlouhé psaní v drive zakázáno |
| `pilot-core` | hotovo | `StreamAssembler` (řádky jak přicházejí), `TurnProcessor`, `TaskStore`, `Planner`/`Decider` traity, `HeuristicDecider` |
| `pilot-brain` | hotovo (F1) | axum WS server `/v1/session`, `/health`, handshake, turn orchestrace, confirmace, Stop; providery `fake:demo`, `opencode:<provider>/<model>` (lokální OpenCode služba, Basic auth ze `service.json`), OpenAI-compatible streaming (`ollama:`, `openrouter:`, `deepseek:`, `openai:`, `openai-compatible:`), `auto` (OpenCode → fallback fake:demo); český system prompt; instant commands bez modelu |
| `pilot-client` | hotovo (F1) | WS klient `run_text`, `Executor`/`Presenter`/`Confirmer` traity, `FakeExecutor`, `DenyConfirmer`/`ApproveConfirmer`, logování, timeouty |
| `pilot-windows` | hotovo (F1) | nativní Win32 overlay CHIP (layered, topmost, click-through, bez fokusu, automatické mizení), `WindowsExecutor` (dry-run, guide, drive přes SendInput: pohyb/klik/drag/scroll/unicode psaní/klávesové kombinace/hold/release/open přes ShellExecute); UI Automation snapshot aktivního okna (max 70 prvků, depth 7, 1.4s budget) + akce `#N` (Invoke/Toggle/Select/Expand/SetFocus/ValuePattern) s kontrolou identity a odmítnutím hesel |
| `pilot-cli` | hotovo (F1) | binárka `pilot`: `serve`, `run`, `ask`, `chip`, `doctor` |

## 3. Tok dat

```
uživatel (text / později hlas)
        │
        ▼
    pilot-cli (klient) ──WS /v1/session──▶ pilot-brain (axum)
        │  session_create / elements / user_text / confirmation_reply / stop
        │                                      │
        │                                      ├─ Planner provider (fake, OpenCode, OpenAI-compatible…)
        │                                      ├─ TurnProcessor + pilot-lines (po řádcích)
        │                                      └─ pilot-gate (Allow / DryRun / Confirm / Deny)
        │◀── speech / commands / confirmation_request / task_update / log ──┘
        ▼
  Executor (Fake / Windows)  +  Presenter (CLI logy + Chip overlay)
```

## 4. Fáze

### Fáze 0 — základ (hotovo)
- Workspace, protokol, gramatika, gate, core + unit testy.
- Přejmenování GitHub repozitáře na `erikibolya/pilot`.

### Fáze 1 — vertikální řez (tento noční build)
- Brain: WS server, session state, turn pipeline, confirmace, Stop, providery
  `fake:demo` / `opencode:` / OpenAI-compatible / `auto`, český prompt.
- Klient: `run_text`, `FakeExecutor`, presenter, confirmer, timeouty.
- Windows: CHIP overlay, Drive executor přes SendInput, open přes ShellExecute.
- CLI: `pilot serve`, `pilot run`, `pilot ask` (vestavěný mozek), `pilot chip`,
  `pilot doctor`.
- E2E test přes skutečný loopback WebSocket, `cargo test --workspace`,
  `cargo build --release`, dokumentace a návod na ranní test.

**Akceptace fáze 1:**
- `cargo test --workspace` zelené.
- `pilot chip "Ahoj, jsem Pilot"` ukáže velký chip na obrazovce a zmizí.
- `pilot ask "ahoj" --provider fake:demo` (dry-run) vypíše `PILOT: Ahoj! Jsem Pilot.`
- `pilot ask "..." --provider opencode:deepseek/deepseek-flash --mode dry-run`
  s běžící OpenCode službou vrátí plán (jen dry-run, nic neklikne).
- `pilot serve` + `pilot run --text "..." --mode dry-run` funguje přes WS.

### Fáze 2 — parity s Freefallem (další sessions)
- **Oči:** screenshoty (multi-monitor) + vision prompt; UIA element table
  v `Background` režimu už je základně hotová (aktivní okno); change-gated kontinuální snímání.
- **Hlas:** push-to-talk (F9/⌃Space), lokální STT (whisper.cpp / ONNX Parakeet),
  volitelně cloud STT; hlas vstupuje do stejného brain protokolu.
- **Instant commands** bez modelu (scroll, next tab, click, type, open…).
- **Decision model** (OpenAI Decisions / structured / lokální heuristiky).
- **Režimy:** Guide kreslení na overlay, Background přes UIA (základ hotový, jen aktivní okno), Drive consent flow,
  Esc twice / takeover / uvolnění držených kláves.
- **MCP server** (`pilot mcp`: observe/run_task/task_status/act/stop/set_mode).
- **Per-app poznámky**, task list v UI, tray/okno nastavení, updater.
- **Live mode** (Gemini Live full-duplex), browser CDP/extension most.
- **CI** (fmt, clippy, test Windows/Linux), release build, instalátor.

### Fáze 3 — produkt
- Instalátor/MSI, automatické aktualizace, onboarding, consent obrazovka,
  ikonka v tray, česká dokumentace, benchmarky latencí.

## 5. Bezpečnostní zásady

- Dry-run je výchozí; `drive` jen s explicitním `--allow-drive` v CLI.
- Model nikdy nesmí ovládat prvky mimo aktuální element table.
- Nevratné věci (odeslat, smazat, zaplatit, zavřít, odinstalovat, hesla) →
  potvrzení uživatelem; timeout = ne.
- Do pole s heslem Pilot nezasahuje (element-based); fokus v hesle + psaní =
  potvrzení.
- Žádné klíče v repu; OpenCode se volá přes lokální službu a `service.json`.
- Žádná telemetrie; logy jen lokálně.

## 6. Ranní testovací checklist

```bash
cd /d/dev/voice-pilot
export PATH="$HOME/.cargo/bin:$PATH"
cargo test --workspace
cargo build --release -p pilot-cli
target/release/pilot.exe doctor
target/release/pilot.exe chip "Ahoj, jsem Pilot" --seconds 4
target/release/pilot.exe ask "ahoj" --provider fake:demo
target/release/pilot.exe ask "ahoj" --provider fake:demo --mode drive --allow-drive --fake
# s běžícím OpenCode (nebo nech default auto):
target/release/pilot.exe ask "Co je na obrazovce?" --mode dry-run
# server + klient zvlášť:
target/release/pilot.exe serve --provider fake:demo
target/release/pilot.exe run --brain ws://127.0.0.1:8765/v1/session --text "scroll down" --mode dry-run --fake
```

## 7. Stav po nočním buildu (18. 12. 2026)

- **Fáze 0 i Fáze 1 hotové**; navíc UIA (Background elementy) a instant commands.
- `cargo test --workspace`: **117 testů zelených** (protocol 4, lines 9, gate 10, core 13,
  client 15, brain 20+13 WS, cli e2e 5, windows 28).
- `cargo build --release -p pilot-cli` i `scripts/build-release.ps1` → `dist/pilot.exe` (6,3 MB).
- Ověřeno ručně: `doctor`, `chip`, `ask` s `fake:demo` (dry-run/instant/plan), `ask` s
  reálným `opencode:deepseek/deepseek-flash` (dry-run), `serve` + `run` přes WebSocket,
  `scripts/demo.ps1`; UIA snapshot + element akce agent ověřil na řídicím okně (tlačítko,
  běžný edit, password edit).
- GitHub repo přejmenováno na `erikibolya/pilot`; lokální remote přepnut. Commity jsou
  lokálně na branchi `feat/rust-pilot-rewrite`, **nepushnuté** (čeká na schválení).
- `cargo check --workspace --target x86_64-unknown-linux-gnu` lokálně nejde kvůli chybějícímu
  `x86_64-linux-gnu-gcc` pro `ring`; CI na `ubuntu-latest` ho má.

## 8. Známá omezení fáze 1

- Žádný mikrofon/STT ani hotkey v Rust verzi zatím (vstup je `--text` / `ask`).
- Žádné screenshoty/vision v promptu (model dostane jen text + element table).
- CHIP je jen textový overlay; Guide kreslení, tray a nastavení jsou fáze 2.
- `Background` režim: UIA jen aktivní okno, bez `--private-app` filtru; `Guide` kreslení na overlay zatím není.
- Původní Python aplikace (diktování, Gemini Live, TTS) zůstává v repu funkční
  jako referentní implementace.
