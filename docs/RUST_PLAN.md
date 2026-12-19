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

### Fáze 2A — oči, Guide ink, bezpečnostní stop, MCP (tento běh)
- **Vision pipe:** `pilot-capture` (GDI screenshot primárního monitoru → JPEG), protokol
  `ClientToBrain::Frames`, klient posílá snímek před úkolem (jen když `capture_screens`),
  brain ho drží v session a předává planneru; `opencode:` vision přes session files API
  (`/api/session` + `/api/session/{id}/prompt` + polling `message`), OpenAI-compatible
  vision přes `image_url` data URL; prompt popisuje monitor a souřadnice.
- **Guide kreslení:** `pilot-windows` overlay pro `point` / `circle` / `arrow` / `highlight` /
  `clear` (jen Guide/Drive, v Dry-run se nic nekreslí) + label; prvky `#N` využívají rect z UIA.
- **Esc twice + úklid drženého vstupu:** low-level hook na dvojitý Esc (do 1 s) → Stop úkolu;
  `WindowsExecutor` při Drop/stop uvolní držené klávesy a tlačítka myši.
- **MCP server:** nový crate `pilot-mcp` + `pilot mcp` (stdio JSON-RPC 2.0): `pilot_run_task`,
  `pilot_task_status`, `pilot_tasks`, `pilot_stop`, `pilot_health`; přes stejný brain/gate.

### Fáze 2B — co ještě chybí po 2A (backlog, seřazeno podle hodnoty)
1. **Hlasový vstup (největší chybějící kus původního voice-pilotu):**
   - push-to-talk klávesa (F9 / Ctrl+Space) přes `RegisterHotKey` nebo low-level hook,
   - sběr mikrofonu (WASAPI/winmm) do 16 kHz PCM + VAD (ticho = konec věty),
   - STT: cloud přes OpenAI-compatible `/audio/transcriptions` (OpenAI, Groq, DeepSeek ASR
     podle klíčů) a lokální přes whisper.cpp / ONNX Parakeet,
   - `pilot listen`: smyčka poslouchám → přepis → `run_text` (text jde do chipu, ne do TTS),
   - indikátor nahrávání (existující overlay styl z Python verze) a klávesa pro Stop.
2. **Vision dokončení:** multi-monitor snímky (offset + scale do souřadnic pro klik),
   Private mode (jen okno aplikace), change-gated kontinuální snímání, screenshot-aware
   UIA doplnění.
3. **Režimy a bezpečnost:** `--private-app` skutečně binduje PID + creation time a omezuje
   Background/UIA na jednu aplikaci; takeover (pohyb myši/klávesy přeruší Drive akci);
   Esc twice napojené v klientovi na `ClientToBrain::Stop`; Drive consent obrazovka;
   audit log akcí.
4. **Rozhodovací model:** `Decider` providery (OpenAI Decisions / structured JSON /
   lokální heuristiky) pro „je to pro mě?“, „je krok hotový?“, „je akce riskantní?“.
5. **Produkt/UI:** tray ikona, okno nastavení (provider, model, režim, hlas, klávesa),
   onboarding + consent (co vidí OpenCode/cloud), historie úkolů a odpovědí (chipy),
   per-app poznámky, `pilot.toml` config, updater, autostart.
6. **MCP rozšíření:** `pilot_observe`, `pilot_act`, `pilot_decide`, `pilot_set_mode`;
   HTTP MCP s bearer tokenem (jen 127.0.0.1).
7. **Live / browser:** realtime hlas (Gemini Live / OpenAI Realtime) s možností přerušení,
   browser CDP/extension most pro čtení a ovládání stránek.
8. **Kvalita a vydání:** clippy/fmt v CI, Windows E2E s fixture oknem, benchmarky latencí
   (capture → model → akce), release pipeline (tag → build `pilot.exe`/MSI),
   instalátor a onboarding.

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
cd /d/dev/pilot
export PATH="$HOME/.cargo/bin:$PATH"
cargo test --workspace
./dist/pilot.exe doctor
./dist/pilot.exe chip "Ahoj, jsem Pilot" --seconds 4
./dist/pilot.exe ask "ahoj" --provider fake:demo
./dist/pilot.exe ask 'plan: point 300 300 "Tady"\ncircle 500 400 80\ndone "Hotovo"' --provider fake:demo --mode guide --no-chip
./dist/pilot.exe ask "ahoj" --provider fake:demo --mode drive --allow-drive --fake
# s běžícím OpenCode (vidí i screenshot obrazovky):
./dist/pilot.exe ask "Co vidíš na obrazovce? Odpověz jednou větou." --provider opencode:deepseek/deepseek-flash --mode dry-run
# server + klient zvlášť:
./dist/pilot.exe serve --provider fake:demo
./dist/pilot.exe run --brain ws://127.0.0.1:8765/v1/session --text "scroll down" --mode dry-run --fake
# app okno s Check for updates a CLI updater:
./dist/pilot.exe app
./dist/pilot.exe update --check
# nainstalovaná verze (Start menu → Pilot / příkaz pilot):
pilot doctor
```

## 7. Stav (18. 12. 2026 — noční build + fáze 2A + instalátor/updater)

- **Hotové:** fáze 0, 1, 2A (vision pipeline, Guide ink overlay, Esc twice + úklid
  drženého vstupu, MCP server, hlasový vstup `pilot listen` s cloud STT), vlastní
  instalátor (Inno Setup) + okno `pilot app` s **Check for updates** + CLI `pilot update`
  + release workflow na tag `v*.*.*`.
- **Workspace 13 crate**, `cargo test --workspace`: **225 testů zelených**, 1 ignored
  (živý capture test) – protocol 5, lines 9, gate 10, core 13, client 16, brain 27+13 WS,
  cli e2e 5, windows 43, capture 6, voice 25, mcp 9, update 31+1 doctest, app 12.
- Ověřeno ručně: `doctor`, `chip`, `ask` s `fake:demo`, **vision s reálným OpenCode**
  (`Pilot: Na obrazovce je okno s chatem…`), Guide ink příkazy, MCP stdio handshake a
  `pilot_health`, `update --check` (zatím bez GitHub Releases), app okno, instalátor
  `dist/Pilot-Setup-0.1.0.exe`.
- GitHub repo `erikibolya/pilot`; složka přejmenována na `D:\dev\pilot`. Commity na
  branchi `feat/rust-pilot-rewrite` a `dev`, pushnuto na GitHub (`main` nedotčen – čeká
  na výslovné schválení vydání).
- `cargo check --workspace --target x86_64-unknown-linux-gnu` lokálně nejde kvůli chybějícímu
  `x86_64-linux-gnu-gcc` pro `ring`; CI na `ubuntu-latest` ho má.

## 8. Známá omezení (stav po fázi 2A)

- Vision: jen primární monitor, bez change-gatingu, screenshot celé obrazovky (bez Private mode).
- Hlas: cloud/OpenAI-compatible STT (funguje i s lokálním whisper.cpp serverem), ale
  whisper model není přibalený v instalátoru; hotkey je toggle (ne držení).
- `Background` režim: UIA jen aktivní okno, `--private-app` je zatím jen popisek; bez takeover.
- Guide/Dry-run: ink overlay je hotový, chybí tray/nastavení/onboarding, decision model
  providery, per-app poznámky, live režim, browser CDP, benchmarky.
- Původní Python aplikace (diktování, Gemini Live, TTS) zůstává v repu funkční
  jako referentní implementace.
