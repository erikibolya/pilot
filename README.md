# Pilot

**Český hlasový/obrazovkový asistent pro Windows v Rustu, bez mluvení – odpovědi a `say` texty ukazuje velký CHIP na obrazovce** (inspirováno Freefall/SkyDive).

Repozitář: [erikibolya/pilot](https://github.com/erikibolya/pilot)

## Stav

> **Rust verze — fáze 1 + 2A hotové.** Rust workspace je v `crates/`, binárka se jmenuje `pilot`.
> Přibyl vlastní instalátor (`Pilot-Setup-<verze>.exe`), okno s **Check for updates**,
> vision (screenshot → model), hlasový vstup (`pilot listen`), Guide ink overlay,
> Esc twice, MCP server a release workflow. Plán a backlog najdeš v
> [`docs/RUST_PLAN.md`](docs/RUST_PLAN.md).

- **Rust Pilot** je nová implementace: mozek jako lokální WebSocket server, tenký nativní
  klient, textový CHIP overlay (žádné TTS), vision, hlasový vstup a příkazy po řádcích
  se safety gate.
- **Původní Python verze** zůstává v [`pilot/`](pilot/) (diktování, Gemini Live, TTS);
  její dokumentace je v [`docs/LEGACY_PYTHON.md`](docs/LEGACY_PYTHON.md).
- **Hlas** v Rust verzi: `pilot listen` (push-to-talk klávesa) a okno **Pilot** (`pilot app`),
  které po otevření samo poslouchá (hands-free VAD: řeč + ~0,9 s ticha → přepis → úkol →
  odpověď v okně i na CHIPu). Přepis jde přes OpenAI-compatible STT endpoint
  (`PILOT_STT_BASE_URL`), nebo automaticky lokálně přes `faster-whisper` z `.venv`
  (model `small` na CPU, lze změnit `PILOT_STT_MODEL` / `PILOT_STT_DEVICE`).
- **Vision**: screenshot primárního monitoru se posílá modelu (OpenCode vision session /
  OpenAI-compatible `image_url`); multi-monitor a change-gating jsou v backlogu fáze 2B.

## Jak to funguje

```text
uživatel (text; hlas až ve fázi 2)
        │
        ▼
 pilot-cli (tenký klient) ── WS /v1/session ──▶ pilot-brain (axum, 127.0.0.1)
        │  session_create / elements / user_text / confirmation_reply / stop
        │                                             │
        │                                             ├─ Planner: fake:demo, opencode:…, OpenAI-compatible…
        │                                             ├─ TurnProcessor + pilot-lines (jeden příkaz na řádek)
        │                                             └─ pilot-gate (Allow / DryRun / Confirm / Deny)
        │◀── speech / commands / confirmation_request / task_update / log ──┘
        ▼
 Executor (Fake / Windows) + Presenter (CLI logy + CHIP overlay)
```

- **Mozek (`pilot-brain`)** je lokální WebSocket server (`/v1/session`, `/health`). Drží stav
  sezení, volá planner providera, streamuje plán po řádcích, pouští ho přes `pilot-lines` a
  `pilot-gate`, řeší potvrzení rizikových akcí a `stop`.
- **Klient (`pilot-client` + `pilot-cli`)** je tenký: připojí se k mozku, pošle text a element
  table, přijímá `speech` / `commands` / `confirmation_request`, potvrzuje a předává příkazy
  executoru. Prezentuje text v terminálu a na CHIP overlayi – **žádné TTS**.
- **Gramatika po řádcích (`pilot-lines`)** – model píše jeden příkaz na řádek (`click 10 20`,
  `type "text"`, `say "..."`, `done "..."`). Prázdné řádky a markdown fence se přeskakují.
- **Safety gate (`pilot-gate`)** – čistá funkce bez I/O; rozhoduje `Allow` / `DryRun` /
  `Confirm` / `Deny` podle režimu, aktuální element table a rizikovosti akce.
- **Režimy:** `dry-run` (výchozí), `background`, `guide`, `drive` – viz [Režimy](#režimy).
- **Provideři:** `fake:demo`, `opencode:…`, OpenAI-compatible (`ollama:`, `openrouter:`,
  `deepseek:`, `openai:`, `openai-compatible:`) a `auto` – viz [Provideři](#provideři).
  Klíče se nikam neukládají do repa; OpenCode se volá přes lokální službu.

### Mapa crate

| Crate | Zodpovědnost |
|---|---|
| [`pilot-protocol`](crates/pilot-protocol/) | JSON zprávy přes WebSocket (`session_create`, `user_text`, `speech`, `commands`, `confirmation_request`, `task_update`, `elements`, `stop`), `Mode`, `Platform`, `ElementInfo` |
| [`pilot-lines`](crates/pilot-lines/) | gramatika příkazů po řádcích + Display round-trip (move, click, type, press, open, say, done, point, circle, arrow, highlight, clear, …) |
| [`pilot-gate`](crates/pilot-gate/) | bezpečnostní gate: dry-run nikdy nepostuje, guide nikdy nekliká, prvky jen z aktuální tabulky, hesla, rizikové labely/klávesy, dlouhé psaní v drive |
| [`pilot-core`](crates/pilot-core/) | `StreamAssembler` (řádky za pochodu), `TurnProcessor`, `TaskStore`, `Planner`/`Decider` traity, `HeuristicDecider` |
| [`pilot-brain`](crates/pilot-brain/) | axum WS server `/v1/session`, `/health`, handshake, orchestrace tahu, potvrzení, Stop, providery, český system prompt |
| [`pilot-client`](crates/pilot-client/) | WS klient `run_text`, `Executor`/`Presenter`/`Confirmer` traity, `FakeExecutor`, `DenyConfirmer`/`ApproveConfirmer`, timeouty |
| [`pilot-windows`](crates/pilot-windows/) | nativní Win32 CHIP overlay (layered, topmost, click-through, bez fokusu, automatické mizení), **Guide ink overlay** (`point`/`circle`/`arrow`/`highlight`/`clear`, ARGB layered okno), `StopWatcher` (Esc twice), `WindowsExecutor` (dry-run, guide, drive přes SendInput, `open` přes ShellExecute, UI Automation snapshot + akce `#N` pro Background/Drive, úklid držených kláves/myši); na ne-Windows jsou stuby |
| [`pilot-capture`](crates/pilot-capture/) | screenshot primárního monitoru přes GDI (`BitBlt`) → JPEG pro vision |
| [`pilot-voice`](crates/pilot-voice/) | hlasový vstup: mikrofon přes winmm (16 kHz mono PCM16), WAV, globální hotkey (F9…), cloud STT přes OpenAI-compatible `/audio/transcriptions`, VAD helpery |
| [`pilot-mcp`](crates/pilot-mcp/) | MCP server nad stdio JSON-RPC 2.0 (`pilot_run_task`, `pilot_task_status`, `pilot_tasks`, `pilot_stop`, `pilot_health`) |
| [`pilot-update`](crates/pilot-update/) | kontrola GitHub Releases, výběr installeru, stažení, ověření SHA-256, tichá instalace |
| [`pilot-app`](crates/pilot-app/) | nativní Win32 okno **Pilot** s tlačítkem **Zkontrolovat aktualizace** a **Stáhnout a nainstalovat** |
| [`pilot-cli`](crates/pilot-cli/) | binárka `pilot`: `serve`, `run`, `ask`, `listen`, `mcp`, `app`, `update`, `chip`, `doctor` |

Podrobný plán, fáze a známá omezení: [`docs/RUST_PLAN.md`](docs/RUST_PLAN.md).

## Rychlý start

Předpoklady: Windows 10/11, Rust (stable, přes `rustup`) a Git Bash. `cargo` bývá v
`~/.cargo/bin`, tak ho přidej do `PATH`:

### Instalace (doporučeno)

```powershell
# 1) sestav binárku + instalátor (Inno Setup 6 musí být nainstalovaný)
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
powershell -ExecutionPolicy Bypass -File scripts\build-installer.ps1
#    → dist\Pilot-Setup-0.1.0.exe (+ dist\SHA256SUMS)

# 2) nainstaluj (dvojklikem nebo tiše); per-user, bez správce:
dist\Pilot-Setup-0.1.0.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART

# 3) hotovo: %LOCALAPPDATA%\Pilot\bin je v PATH, Start menu → Pilot
pilot doctor
```

Instalátor vytvoří `%LOCALAPPDATA%\Pilot\bin\pilot.exe`, přidá ho do uživatelské PATH,
zástupce v Start menu (`Pilot` → okno s **Zkontrolovat aktualizace**) a odinstalátor.
Pro vývoj bez instalace stačí `cargo build --release -p pilot-cli` a `target\release\pilot.exe`.
Alternativní „portable“ instalace bez Inno: `powershell -File scripts\install.ps1`
(odinstalace `scripts\uninstall.ps1`).

### Rychlý start ze zdrojů

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo build --release -p pilot-cli
./target/release/pilot.exe doctor
./target/release/pilot.exe chip "Ahoj, jsem Pilot"
./target/release/pilot.exe ask "ahoj" --provider fake:demo
./target/release/pilot.exe ask "ahoj" --provider fake:demo --no-chip     # bez overlay
./target/release/pilot.exe ask 'plan: point 300 300 "Tady"\ncircle 500 400 80\ndone "Hotovo"' --provider fake:demo --mode guide --no-chip
./target/release/pilot.exe ask "plan: say \"Ahoj\"\nclick 10 20\ndone \"Hotovo\"" --provider fake:demo --mode dry-run
# reálný mozek přes OpenCode (lokální služba 127.0.0.1:28894 + ~/.config/opencode/service.json):
./target/release/pilot.exe ask "Co vidíš na obrazovce? Odpověz jednou větou." --provider opencode:deepseek/deepseek-flash --mode dry-run
# server + klient zvlášť (serve nech běžet v jednom terminálu, run spusť v druhém):
./target/release/pilot.exe serve --provider fake:demo
./target/release/pilot.exe run --brain ws://127.0.0.1:8765/v1/session --text "scroll down" --mode dry-run --fake
# MCP server pro Claude Code / Codex (mozek musí běžet):
./target/release/pilot.exe mcp
# hlas: push-to-talk F9 (potřebuje STT endpoint, viz Hlas)
PILOT_STT_BASE_URL=https://api.openai.com/v1 PILOT_STT_API_KEY=sk-... ./target/release/pilot.exe listen --mode dry-run
# okno aplikace s Check for updates a CLI aktualizace:
./target/release/pilot.exe app
./target/release/pilot.exe update --check
```

Poznámky:

- `ask` i `run` na Windows ve výchozím stavu **ukazují CHIP**; `--no-chip` overlay vypne
  (logy a `PILOT:` text zůstávají v terminálu). Na ne-Windows overlay není dostupný.
- **Vision je zapnutá automaticky** pro reálné běhy (`run`/`ask` bez `--fake`): před úkolem
  se pošle screenshot primárního monitoru. `--no-vision` ji vypne, `--fake` ji také vynechá.
- `--fake` znamená **fake desktop executor** – na plochu se nic neprovede, ale mozek běží
  normálně (hodí se třeba na bezpečné vyzkoušení reálného planneru).
- `--mode drive` ovládá skutečnou myš a klávesnici, proto vyžaduje `--allow-drive`; bez něj
  CLI odmítne start. **Esc twice** (do 1 s) běžící skutečný úkol zastaví a uvolní držené klávesy.
- Rizikové akce se v terminálu ptají `[a/N]` (výchozí je ne); `--approve` je předem potvrdí.
- `PILOT_CHIP_LINGER_MS` řídí, jak dlouho proces po zobrazení posledního textu na chipu
  počká, než skončí (výchozí `2500` ms, maximum `15000` ms).

### Instalace, aktualizace a vydávání nových buildů

- **Vlastní instalátor:** `scripts\build-installer.ps1` sestaví `dist\Pilot-Setup-<verze>.exe`
  (Inno Setup 6, `installer\pilot.iss`, ikona `installer\pilot.ico`) a zapíše `dist\SHA256SUMS`.
  Instalace je per-user (`%LOCALAPPDATA%\Pilot`), bez administrátora; přidá `bin` do
  uživatelské PATH, vytvoří zástupce v Start menu a odinstalátor.
- **Check for updates v aplikaci:** `pilot app` (nebo zástupce **Pilot** ve Start menu) otevře
  okno s verzí a tlačítky **Zkontrolovat aktualizace** a **Stáhnout a nainstalovat**.
  Kontrola volá `GET https://api.github.com/repos/erikibolya/pilot/releases/latest`; pokud je
  novější tag (`v0.2.0` > `0.1.0`), povolí tlačítko instalace, stáhne asset
  `Pilot-Setup-<verze>.exe`, ověří ho proti assetu `SHA256SUMS` a spustí tichý installer
  (`/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS`).
- **Z CLI:** `pilot update --check` jen vypíše stav, `pilot update` se zeptá `[a/N]`,
  `pilot update --yes` nainstaluje bez dotazu. Repo lze přepsat přes `PILOT_GITHUB_REPO`,
  API base přes `PILOT_UPDATE_API_BASE` (testování).
- **Vydání nového buildu (jak na to):** zvedni `version` v kořenovém `Cargo.toml`, commitni,
  a pošli tag:
  ```bash
  git tag v0.2.0
  git push origin v0.2.0
  ```
  Workflow [`.github/workflows/release.yml`](.github/workflows/release.yml) na tagu `v*.*.*`
  sestaví binárku, `Pilot-Setup-0.2.0.exe` a `SHA256SUMS`, založí GitHub Release a nahraje
  assety. Nainstalovaný Pilot je pak najde přes Check for updates. (Bez tagu lze workflow
  spustit ručně přes `workflow_dispatch` – vezme verzi z `Cargo.toml`.)

### Vision (co model vidí)

- Před úkolem klient vyfotí **primární monitor** (`pilot-capture`, GDI `BitBlt` → JPEG q70,
  nativní rozlišení) a pošle ho v `frames` zprávě mozku. Brain ho přiloží k promptu:
  - **OpenCode** (`opencode:<provider>/<model>`): nová session přes `POST /api/session`,
    prompt s soubory (`file:///…/monitor-1.jpg`) přes `/api/session/{id}/prompt`, polling
    `/api/session/{id}/message` (počká na `time.completed`/`finish`, ignoruje `reasoning`
    casty).
  - **OpenAI-compatible** (`openrouter:`, `openai:`, `deepseek:`, `ollama:`, `openai-compatible:`):
    user message obsahuje `text` + `image_url` s `data:image/jpeg;base64,…`.
- Prompt říká: „Snímek obrazovky je přiložen: monitor 1 z N, WxH px; souřadnice kliknutí jsou
  v pixelech tohoto snímku (hlavní monitor).“
- Omezení: jen primární monitor, bez change-gatingu, bez Private mode (screenshot celé
  obrazovky); `--no-vision` vision vypne.

### Hlas (`pilot app` a `pilot listen`)

- **Okno `pilot app` (Start menu → Pilot) poslouchá samo:** po otevření se spustí hands-free
  smyčka — mikrofon se snímá průběžně, když začneš mluvit a pak ~0,9 s mlčíš, věta se přepíše,
  pošle se do vestavěného mozku (výchozí `auto`: OpenCode, se screenshotem) a úkol se provede
  v režimu **drive** (rizikové akce bez terminálu jsou zamítnuté, normální klik/psaní/scroll
  funguje; `Esc Esc` běžící úkol zastaví). Odpověď se ukáže v okně (`TY: … / Pilot: …`) i na
  velkém CHIPu. Režim lze změnit proměnnou `PILOT_MODE` (`dry-run`, `background`, `guide`, `drive`).
- **Lokální přepis bez klíče:** když není `PILOT_STT_BASE_URL`, `pilot-voice` najde lokální
  Python s `faster-whisper` (`D:\dev\pilot\.venv\Scripts\python.exe`, `PILOT_STT_PYTHON`, nebo
  `.venv` v rodičích exe), spustí vestavěný helper `stt_helper.py` (model `small` na CPU,
  ~3–4 s na větu včetně načtení modelu; `PILOT_STT_MODEL=medium|large-v3`,
  `PILOT_STT_DEVICE=cuda` pokud jsou v `.venv` cuBLAS/cuDNN). Model se stáhne při prvním
  použití (small ~460 MB, už je v cache).
- **`pilot listen`** (terminál, push-to-talk / toggle): stiskni `--key` (výchozí `f9`), mluv,
  další stisk nahrávání ukončí a přepis spustí úkol; používá stejný STT výběr jako okno.
- **Cloud / vlastní endpoint:** proměnné `PILOT_STT_BASE_URL` (např.
  `https://api.openai.com/v1`), `PILOT_STT_API_KEY`, `PILOT_STT_MODEL` (výchozí `whisper-1` pro
  HTTP), `PILOT_STT_LANGUAGE` (výchozí `cs`; `auto` = bez jazyka), `PILOT_STT_TIMEOUT_SECS`
  (výchozí 60). Funguje s OpenAI, Groq, DeepSeek… i s lokálním `whisper.cpp` serverem
  (`PILOT_STT_BASE_URL=http://127.0.0.1:8178/v1`).
- `--fake` + `listen` po přepisu nic na ploše neprovede (test řetězu bez rizika).

### MCP server (`pilot mcp`)

- Stdio JSON-RPC 2.0 (newline-delimited), vhodné pro Claude Code, Codex, Cursor:
  ```bash
  # mozek musí běžet (pilot serve), pak např.:
  claude mcp add pilot -- pilot mcp
  # nebo ručně: příkaz `pilot`, argument `mcp`
  ```
- Nástroje: `pilot_run_task` (`text`, volitelně `mode`, `fake`), `pilot_task_status`,
  `pilot_tasks`, `pilot_stop` (abort rozběhnutého úkolu), `pilot_health`.
  Riziková potvrzení jsou v MCP vždy zamítnutá (neinteraktivní režim); `drive` jen když
  `pilot mcp --allow-drive`; jeden úkol najednou.

### Guide kreslení a Esc twice

- V režimu `guide` (a `drive`) příkazy `point X Y "label"`, `point #N "label"`, `circle`,
  `arrow`, `highlight`, `clear` kreslí na průhledný ARGB overlay nad celou plochou
  (oranžová #FFB020 s tmavým obrysem, label; po 12 s nečinnosti nebo `clear` zmizí).
  `point #N` použije rect prvku z posledního UIA snapshotu. V `dry-run` se nic nekreslí.
- `StopWatcher` (WH_KEYBOARD_LL): dvojitý Esc do 1 s nastaví stop; `execute_task` ho
  kontroluje během běhu a při stopu uvolní držené klávesy/myš. Esc twice neprojde, když má
  fokus elevovaná aplikace (stejné omezení jako u Freefallu).

## Příkazová řádka (CLI)

`pilot --help`, `pilot <příkaz> --help`, `pilot --version`.

| Příkaz | Parametry a flagy | Co dělá |
|---|---|---|
| `serve` | `--port <PORT>` (výchozí `8765`), `--provider <SPEC>` (výchozí `PILOT_PROVIDER` → `auto`), `--language <KÓD>` (výchozí `cs`) | Spustí mozek (WebSocket server) na `127.0.0.1:<port>`. Ukončení `Ctrl+C`. |
| `run` | `--text <TEXT>` (povinné), `--brain <URL>` (env `PILOT_BRAIN`, výchozí `ws://127.0.0.1:8765/v1/session`), `--mode <dry-run\|background\|guide\|drive>` (výchozí `dry-run`), `--private-app <APP>` (aplikace pro Background), `--fake`, `--no-vision`, `--no-chip`, `--approve`, `--allow-drive`, `--seconds <S>` (výchozí `120`), `--language <KÓD>` (výchozí `cs`) | Připojí se k běžícímu mozku a provede jeden textový úkol (vision screenshot automaticky, pokud není `--fake`/`--no-vision`). |
| `ask` | `<TEXT>` (pozicionální, povinné), `--provider <SPEC>` (výchozí `PILOT_PROVIDER` → `auto`), `--mode …`, `--fake`, `--no-vision`, `--no-chip`, `--approve`, `--allow-drive`, `--seconds <S>`, `--language <KÓD>` | Spustí mozek uvnitř procesu na volném portu a hned provede jeden textový úkol – bez druhého terminálu. |
| `listen` | `--provider`, `--mode`, `--fake`, `--no-vision`, `--no-chip`, `--approve`, `--allow-drive`, `--key <F9…>` (výchozí `f9`), `--seconds`, `--language` | Hlasový vstup: stisk klávesy začne nahrávat, další stisk přepíše přes STT a spustí úkol. STT z env `PILOT_STT_*`. |
| `mcp` | `--brain <URL>`, `--mode`, `--fake`, `--allow-drive`, `--seconds`, `--language` | Stdio MCP server (JSON-RPC 2.0) pro Claude Code/Codex; vyžaduje běžící `pilot serve`. |
| `app` | – | Otevře nativní okno **Pilot**: automaticky poslouchá (hands-free hlas → přepis → úkol → odpověď v okně/CHIPu) a obsahuje verzi, **Zkontrolovat aktualizace**, **Stáhnout a nainstalovat** a odkaz na README. |
| `update` | `--check` (jen kontrola), `--yes` (bez ptaní) | Zkontroluje GitHub Releases; novější verzi stáhne, ověří SHA-256 a nainstaluje tichým installerem. |
| `chip` | `<TEXT>` (pozicionální), `--seconds <S>` (výchozí `4.0`, omezeno na `0.5–60`) | Ukáže velký textový CHIP na obrazovce a po chvíli ho schová (jen Windows). |
| `doctor` | `--provider <SPEC>` (výchozí `PILOT_PROVIDER` → `auto`) | Ověří prostředí: verzi a OS, Windows backend, existenci `~/.config/opencode/service.json`, preflight provideru, jestli mozek běží na `127.0.0.1:8765`, dostupnost chip overlay. Při chybě provideru skončí kódem 1. |

Logy jdou na `stderr`, odpovědi (`PILOT: …`) a výsledek na `stdout`. Filtr logů se řídí
`RUST_LOG` (výchozí `warn`).

## Provideři

Provider se zadává přes `--provider <SPEC>`; když flag chybí, použije se `PILOT_PROVIDER`,
a když ani ta není nastavená, `auto`.

| Spec | Co dělá / co potřebuje |
|---|---|
| `auto` (výchozí) | Když lokálně běží OpenCode služba, použije ji; jinak spadne na `fake:demo`. |
| `fake:demo` | Offline deterministický demo mozek. Prefix `plan: ...` vrátí řádky skriptu jako plán (např. `say`, `click`, `done` oddělené `\n`); na `"ahoj"` odpoví česky. |
| `opencode:<provider>/<model>` | Lokální OpenCode služba na `http://127.0.0.1:28894`, Basic auth (`opencode` + heslo z `~/.config/opencode/service.json`), `POST /api/experimental/generate/text`. Příklad: `opencode:deepseek/deepseek-flash`. |
| `openai-compatible:<model>` | OpenAI-compatible streaming endpoint; `PILOT_OPENAI_BASE_URL` (base URL) a volitelně `PILOT_OPENAI_API_KEY`. |
| `ollama:<model>` | Lokální Ollama, výchozí `http://127.0.0.1:11434/v1`. |
| `openrouter:<model>` | OpenRouter; potřebuje `OPENROUTER_API_KEY`. |
| `deepseek:<model>` | DeepSeek; potřebuje `DEEPSEEK_API_KEY`. |
| `openai:<model>` | OpenAI; potřebuje `OPENAI_API_KEY`. |

| Proměnná | Význam |
|---|---|
| `PILOT_PROVIDER` | výchozí provider spec, když nezadáš `--provider` (výchozí `auto`) |
| `PILOT_BRAIN` | URL mozku pro `run --brain` (výchozí `ws://127.0.0.1:8765/v1/session`) |
| `PILOT_OPENAI_BASE_URL`, `PILOT_OPENAI_API_KEY` | endpoint a volitelný klíč pro `openai-compatible:<model>` |
| `OPENROUTER_API_KEY`, `DEEPSEEK_API_KEY`, `OPENAI_API_KEY` | klíče pro stejnojmenné providery |
| `PILOT_CHIP_LINGER_MS` | prodleva před ukončením, když byl na chipu zobrazený text (výchozí `2500` ms, max `15000` ms) |
| `PILOT_STT_BASE_URL`, `PILOT_STT_API_KEY`, `PILOT_STT_MODEL`, `PILOT_STT_LANGUAGE`, `PILOT_STT_TIMEOUT_SECS` | konfigurace cloudového/lokálního STT pro `pilot listen` (OpenAI-compatible `/audio/transcriptions`) |
| `PILOT_GITHUB_REPO`, `PILOT_UPDATE_API_BASE` | repo a API base pro `pilot update` / okno aplikace (výchozí `erikibolya/pilot` a `https://api.github.com`) |
| `RUST_LOG` | filtr logů (výchozí `warn`) |

Žádné klíče se neukládají do repozitáře. OpenCode využívá existující lokální službu a
`service.json`; telemetrie žádná není, logy jsou jen lokální.

## Režimy

| Režim | Význam |
|---|---|
| `dry-run` (výchozí) | Jen plánuje a popisuje, co by se stalo; na plochu nic nepostuje. |
| `background` | Ovládá jen prvky `#N` aktivního okna přes UI Automation (`press #N`, `focus #N`, `type #N "…"`); souřadnicové příkazy odmítne (`--private-app` je zatím jen informativní popisek). |
| `guide` | Jen ukazuje, vysvětluje a kreslí (ink příkazy); nikdy nekliká ani nepíše. |
| `drive` | Skutečná myš a klávesnice přes Win32 `SendInput`; vyžaduje `--allow-drive`. |

Pozn.: příkazy pro kreslení v Guide režimu (`point`, `circle`, `arrow`, `highlight`, `clear`)
gramatika i gate znají, ale samotné vykreslování na overlay je až součástí fáze 2 – CHIP je
zatím textový.

## Bezpečnost

Každý řádek z plánu projde safety gate (`pilot-gate`) ještě předtím, než se dostane ke
klientovi. Gate je čistá funkce a rozhoduje `Allow`, `DryRun` (jen popis), `Confirm` (zeptá
se) nebo `Deny` (odmítne).

- **Dry-run nikdy nepostuje** – akční i kreslicí řádky se změní na `DryRun` s českým popisem.
- **Guide nikdy nekliká** – akční řádky jsou odmítnuté (`guide_never_acts`); projdou jen
  speech, ink a řídicí příkazy.
- **Prvky jen z aktuální tabulky** – `press #N`, `focus #N`, `type #N "…"`, `point #N` musí
  odkazovat na prvek z aktuální element table; neznámé číslo je odmítnuté (`no_element`).
  Model si nemůže vymyslet cíl.
- **Hesla** – na prvek označený jako `is_password` Pilot nezasáhne (`secure_field`). Pokud má
  fokus pole s heslem a plán chce psát nebo mačkat klávesy, gate se zeptá (`credentials`).
- **Rizikové labely** – tlačítka a prvky s nevratně znějícími názvy (Odeslat, Smazat,
  Zaplatit, Zavřít, Odstranit, Odinstalovat, … v češtině i angličtině) vyžadují potvrzení
  s vysokým rizikem.
- **Rizikové klávesové kombinace** – `alt+f4`, `ctrl+w`/`ctrl+f4`, `ctrl+shift+w`,
  `shift+delete`/`ctrl+shift+delete`, `win+l`, `win+r`, `ctrl+alt+delete` vyžadují potvrzení
  (na pořadí modifikátorů nezáleží).
- **Mailto** – `open "mailto:…"` (koncept e-mailu) vyžaduje potvrzení.
- **Dlouhé psaní v drive** – v režimu `drive` lze jedním `type` napsat nejvýš 1000 znaků;
  delší řádek gate odmítne (`type_too_long`).
- **Timeout potvrzení = ne** – v terminálu se ptá `[a/N]` (ano: `a`, `ano`, `y`, `yes`, `j`,
  `jo`). Neinteraktivní vstup (non-TTY) i timeout znamenají zamítnutí; `--approve` potvrzení
  předem schválí (používej vědomě).
- **Drive jen výslovně** – režim `drive` se nespustí bez `--allow-drive`.
- **`--fake`** – fake executor na plochu nikdy nic neprovede.

## Gramatika příkazů

Plán je text, **jeden příkaz na řádek**; prázdné řádky a řádky s markdown fence se
přeskakují. Souřadnice jsou pixely screenshotu. Přehled podporovaných řádků
(viz [`crates/pilot-lines/src/lib.rs`](crates/pilot-lines/src/lib.rs)):

```text
move X Y                click X Y [left|right|middle] [xN]    double X Y
drag X1 Y1 X2 Y2        scroll X Y DX DY                      type "text"
type #N "text"          press KEY[+KEY]                       press #N
focus #N                hold KEY | release KEY                wait MS
hold mouse [button]     release mouse [button]
inspect X Y W H         say "short reply"                     done "summary"
task add "..." | task activate ID | task done ID | note "..."
open "..."              point X Y ["label"] | point #N ["label"]
point "described target"   (pointer lane, fáze 2)
circle X Y R            arrow X1 Y1 X2 Y2    highlight X Y W H    clear
```

`say` a `done` končí na CHIPu (a v terminálu jako `PILOT: …`), `done` zároveň ukončí tah;
řádky po `done` se ignorují. `wait` je omezený na 120 s, počet kliknutí `xN` na 1–20.

## Co je hotové a co zbývá

**Hotové (Rust):**

- **Workspace 13 crate** (protocol, lines, gate, core, brain, client, windows, capture,
  voice, mcp, update, app, cli); **225 testů zelených** (+1 ignored live capture test).
- Brain: WebSocket server `/v1/session` (+ `/health`), stav sezení, orchestrace tahu,
  potvrzení, Stop, providery `fake:demo`, `opencode:`, OpenAI-compatible (`ollama:`,
  `openrouter:`, `deepseek:`, `openai:`, `openai-compatible:`), `auto`, český prompt,
  vision snímky (OpenCode session files API + OpenAI-compatible `image_url`).
- **Instant commands bez modelu** (`scroll up/down`, `next/previous tab`, `zoom in/out`,
  `press`, `click`, `type`, `open`…).
- **Vision**: GDI screenshot primárního monitoru → JPEG, `frames` v protokolu, automaticky
  před úkolem (mimo `--fake` / `--no-vision`).
- Windows: CHIP overlay, Guide/Dry-run ink overlay, Esc twice `StopWatcher`, úklid držených
  kláves/myši, `WindowsExecutor` (SendInput drive, ShellExecute open), **UI Automation**
  snapshot aktivního okna + `press #N` / `focus #N` / `type #N` (kontrola identity, hesla
  odmítnuta).
- **Hlas**: `pilot listen` (hotkey F9, mikrofon winmm, WAV, VAD kontrola ticha, cloud/lokální
  STT přes OpenAI-compatible `/audio/transcriptions`).
- **MCP server** (`pilot mcp`): `pilot_run_task`, `pilot_task_status`, `pilot_tasks`,
  `pilot_stop`, `pilot_health`.
- **Instalátor + updater**: Inno Setup `Pilot-Setup-<verze>.exe`, `SHA256SUMS`, per-user
  instalace, Start menu zástupce, PATH, odinstalace; okno `pilot app` s **Zkontrolovat
  aktualizace** / **Stáhnout a nainstalovat**; CLI `pilot update [--check] [--yes]`;
  release workflow na tag `v*.*.*`.
- Skripty `build-release.ps1`, `build-installer.ps1`, `install.ps1`, `uninstall.ps1`,
  `demo.ps1`, CI (`rust.yml`) a release workflow (`release.yml`).

**Zbývá (backlog fáze 2B/3, viz [`docs/RUST_PLAN.md`](docs/RUST_PLAN.md)):**

- Multi-monitor vision (offset + scale souřadnic), Private mode screenshotu (jen okno aplikace),
  change-gated kontinuální snímání.
- `--private-app` skutečný bind (PID + creation time) pro Background; takeover pohybem myši;
  Drive consent obrazovka; audit log akcí.
- Decision model providery (OpenAI Decisions / structured JSON) nad rámec lokálních heuristik.
- Lokální Whisper/Parakeet přibalený v instalátoru (teď jen přes OpenAI-compatible endpoint).
- Tray ikona, okno nastavení, onboarding/consent obrazovka, per-app poznámky, `pilot.toml`,
  historie úkolů, autostart.
- MCP rozšíření (`observe`, `act`, `decide`, `set_mode`; HTTP MCP s tokenem).
- Live režim (Gemini Live / OpenAI Realtime), browser CDP/extension most.
- Benchmarky latencí, Windows E2E s fixture oknem, MSI/auto-update kanály.

## Vývoj a testy

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo test --workspace
cargo check --workspace          # non-Windows stuby (stejné jako CI na Linuxu)
cargo build --release -p pilot-cli
```

Layout repozitáře:

```text
crates/
  pilot-protocol/   JSON zprávy přes WebSocket, frames (vision), Mode, Platform, ElementInfo
  pilot-lines/      gramatika příkazů po řádcích + Display round-trip
  pilot-gate/       bezpečnostní gate (Allow / DryRun / Confirm / Deny)
  pilot-core/       StreamAssembler, TurnProcessor, TaskStore, instant commands, Planner/Decider
  pilot-brain/      axum WS server, session pipeline, providery, český prompt, vision
  pilot-client/     WS klient, Executor / Presenter / Confirmer, FakeExecutor
  pilot-windows/    CHIP overlay, Guide ink overlay, StopWatcher, WindowsExecutor (SendInput, ShellExecute, UIA)
  pilot-capture/    GDI screenshot primárního monitoru → JPEG
  pilot-voice/      mikrofon (winmm), WAV, hotkey, STT klient, VAD helpery
  pilot-mcp/        stdio MCP server (JSON-RPC 2.0)
  pilot-update/     GitHub Releases check, SHA-256 download, tichý installer
  pilot-app/        nativní okno Pilot s Check for updates
  pilot-cli/        binárka pilot: serve, run, ask, listen, mcp, app, update, chip, doctor
docs/
  RUST_PLAN.md      plán, fáze, checklist a známá omezení Rust verze
  LEGACY_PYTHON.md  původní dokumentace Python verze
installer/
  pilot.iss         Inno Setup instalátor (Pilot-Setup-<verze>.exe)
  pilot.ico         ikona aplikace/instalátoru
scripts/
  build-release.ps1   sestaví dist\pilot.exe
  build-installer.ps1 sestaví dist\Pilot-Setup-<verze>.exe + dist\SHA256SUMS
  install.ps1         portable per-user instalace bez Inno (volitelné)
  uninstall.ps1       odinstalace portable instalace
  make_icon.py        vygeneruje installer/pilot.ico
  demo.ps1            krátké demo s fake:demo
```

CI je v [`.github/workflows/rust.yml`](.github/workflows/rust.yml):

- **`test-windows`** (`windows-latest`): `cargo test --workspace --no-fail-fast` a
  `cargo build --release -p pilot-cli`.
- **`check-linux`** (`ubuntu-latest`): `cargo check --workspace` – non-Windows stuby musí
  projít.

Vydávání: [`.github/workflows/release.yml`](.github/workflows/release.yml) na tag `v*.*.*`
sestaví binárku + instalátor + `SHA256SUMS` a vydá GitHub Release (viz sekce
*Instalace, aktualizace a vydávání nových buildů*).

Testy nepoužívají skutečný CHIP overlay, plochu, mikrofon ani hotkey (jedou přes
`FakeExecutor` / fake providera / mock servery), takže nepotřebují interaktivní desktop.
Původní Python testy a workflow (`.github/workflows/ci.yml`) zůstávají vedle toho.

Na Windows můžeš release binárku a instalátor sestavit i přes PowerShell (funguje z
libovolného adresáře, nepotřebuje správce):

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
powershell -ExecutionPolicy Bypass -File scripts\build-installer.ps1
powershell -ExecutionPolicy Bypass -File scripts\demo.ps1
```

`build-release.ps1` najde `cargo` v `PATH` nebo v `%USERPROFILE%\.cargo\bin\cargo.exe`,
sestaví `pilot-cli --release` a zkopíruje `target\release\pilot.exe` do `dist\pilot.exe`.
`build-installer.ps1` najde Inno Setup 6 (`ISCC.exe`), sestaví instalátor a `SHA256SUMS`.
`demo.ps1` spustí `pilot.exe ask "ahoj" --provider fake:demo` z `dist\pilot.exe`, jinak z
`target\release\pilot.exe`, jinak přes `cargo run --release -p pilot-cli --`.

## Původní Python verze

Původní Python aplikace (`voice-pilot`) zůstává v repu **funkční** jako referenční
implementace, dokud Rust verze nedosáhne parity – diktování (F9 + Whisper), Gemini Live,
TTS (edge-tts / Piper), UI Automation, klikání s potvrzením i instalátor. Najdeš ji v
[`pilot/`](pilot/), spouští se přes `run.py` a `install.bat`.

- Kompletní původní návod: [`docs/LEGACY_PYTHON.md`](docs/LEGACY_PYTHON.md)
- Živý hovor (Gemini Live): [`docs/LIVE.md`](docs/LIVE.md)
- Testy Python verze: [`docs/TESTING.md`](docs/TESTING.md)
- Vydání a instalátor: [`docs/RELEASE.md`](docs/RELEASE.md)

## Poděkování

- **Freefall / SkyDive** – architektonická inspirace (mozek jako lokální server + tenký
  klient, příkazy po řádcích, safety gate, režimy, element table), MIT.
- **Původní Python verze** – diktování, UI Automation, OpenCode integrace, TTS a roky
  provozních zkušeností, ze kterých Rust Pilot vychází.

## Licence

MIT – viz [LICENSE](LICENSE).
