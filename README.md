# Pilot

**Český hlasový/obrazovkový asistent pro Windows v Rustu, bez mluvení – odpovědi a `say` texty ukazuje velký CHIP na obrazovce** (inspirováno Freefall/SkyDive).

Repozitář: [erikibolya/pilot](https://github.com/erikibolya/pilot)

## Stav

> **Raná Rust verze (fáze 1).** Rust workspace je v `crates/`, binárka se jmenuje `pilot`.
> Rozhraní, CLI flagy i formát zpráv se ještě mohou měnit. Plán a checklist najdeš v
> [`docs/RUST_PLAN.md`](docs/RUST_PLAN.md).

- **Rust Pilot** je nová implementace: mozek jako lokální WebSocket server, tenký nativní
  klient, textový CHIP overlay a příkazy po řádcích se safety gate.
- **Původní Python verze** zůstává funkční v [`pilot/`](pilot/) (spouští se přes `run.py`,
  umí diktování, Gemini Live i TTS). Její dokumentace je v
  [`docs/LEGACY_PYTHON.md`](docs/LEGACY_PYTHON.md).
- V Rust verzi zatím **není mikrofon, STT ani hlasová klávesa** – vstupem je text
  (`ask`, případně `run --text`). Hlas, screenshoty/vision a další parity přijdou ve fázi 2.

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
| [`pilot-windows`](crates/pilot-windows/) | nativní Win32 CHIP overlay (layered, topmost, click-through, bez fokusu, automatické mizení), `WindowsExecutor` (dry-run, guide, drive přes SendInput, `open` přes ShellExecute, UI Automation snapshot + akce `#N` pro Background/Drive); na ne-Windows jsou stuby |
| [`pilot-cli`](crates/pilot-cli/) | binárka `pilot`: `serve`, `run`, `ask`, `chip`, `doctor` |

Podrobný plán, fáze a známá omezení: [`docs/RUST_PLAN.md`](docs/RUST_PLAN.md).

## Rychlý start

Předpoklady: Windows 10/11, Rust (stable, přes `rustup`) a Git Bash. `cargo` bývá v
`~/.cargo/bin`, tak ho přidej do `PATH`:

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo build --release -p pilot-cli
./target/release/pilot.exe doctor
./target/release/pilot.exe chip "Ahoj, jsem Pilot"
./target/release/pilot.exe ask "ahoj" --provider fake:demo
./target/release/pilot.exe ask "ahoj" --provider fake:demo --no-chip     # bez overlay
./target/release/pilot.exe ask "plan: say \"Ahoj\"\nclick 10 20\ndone \"Hotovo\"" --provider fake:demo --mode dry-run
# reálný mozek přes OpenCode (lokální služba 127.0.0.1:28894 + ~/.config/opencode/service.json):
./target/release/pilot.exe ask "Vysvětli mi, co vidíš na obrazovce" --provider opencode:deepseek/deepseek-flash --mode dry-run
# server + klient zvlášť (serve nech běžet v jednom terminálu, run spusť v druhém):
./target/release/pilot.exe serve --provider fake:demo
./target/release/pilot.exe run --brain ws://127.0.0.1:8765/v1/session --text "scroll down" --mode dry-run --fake
```

Poznámky:

- `ask` i `run` na Windows ve výchozím stavu **ukazují CHIP**; `--no-chip` overlay vypne
  (logy a `PILOT:` text zůstávají v terminálu). Na ne-Windows overlay není dostupný.
- `--fake` znamená **fake desktop executor** – na plochu se nic neprovede, ale mozek běží
  normálně (hodí se třeba na bezpečné vyzkoušení reálného planneru).
- `--mode drive` ovládá skutečnou myš a klávesnici, proto vyžaduje `--allow-drive`; bez něj
  CLI odmítne start.
- Rizikové akce se v terminálu ptají `[a/N]` (výchozí je ne); `--approve` je předem potvrdí.
- `PILOT_CHIP_LINGER_MS` řídí, jak dlouho proces po zobrazení posledního textu na chipu
  počká, než skončí (výchozí `2500` ms, maximum `15000` ms).

## Příkazová řádka (CLI)

`pilot --help`, `pilot <příkaz> --help`, `pilot --version`.

| Příkaz | Parametry a flagy | Co dělá |
|---|---|---|
| `serve` | `--port <PORT>` (výchozí `8765`), `--provider <SPEC>` (výchozí `PILOT_PROVIDER` → `auto`), `--language <KÓD>` (výchozí `cs`) | Spustí mozek (WebSocket server) na `127.0.0.1:<port>`. Ukončení `Ctrl+C`. |
| `run` | `--text <TEXT>` (povinné), `--brain <URL>` (env `PILOT_BRAIN`, výchozí `ws://127.0.0.1:8765/v1/session`), `--mode <dry-run\|background\|guide\|drive>` (výchozí `dry-run`), `--private-app <APP>` (aplikace pro Background), `--fake`, `--no-chip`, `--approve`, `--allow-drive`, `--seconds <S>` (výchozí `120`), `--language <KÓD>` (výchozí `cs`) | Připojí se k běžícímu mozku a provede jeden textový úkol. |
| `ask` | `<TEXT>` (pozicionální, povinné), `--provider <SPEC>` (výchozí `PILOT_PROVIDER` → `auto`), `--mode <dry-run\|background\|guide\|drive>` (výchozí `dry-run`), `--fake`, `--no-chip`, `--approve`, `--allow-drive`, `--seconds <S>` (výchozí `120`), `--language <KÓD>` (výchozí `cs`) | Spustí mozek uvnitř procesu na volném portu a hned provede jeden textový úkol – bez druhého terminálu. |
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

**Hotové ve fázi 1 (Rust):**

- Workspace osmi crate, JSON protokol, gramatika příkazů, safety gate a core turn pipeline
  s unit testy.
- Brain: WebSocket server `/v1/session` (+ `/health`), stav sezení, orchestrace tahu,
  potvrzení, Stop, providery `fake:demo`, `opencode:`, OpenAI-compatible (`ollama:`,
  `openrouter:`, `deepseek:`, `openai:`, `openai-compatible:`), `auto` a český system prompt.
- **Instant commands bez modelu** (`pilot-core::instant`, napojené v brainu): `scroll up/down`,
  `next/previous tab`, `zoom in/out`, `press …`, `click/double/right click X Y`, `type …`,
  `open …` (česky i anglicky); jdou stejnou gate cestou (potvrzení platí).
- Klient: WS `run_text`, `FakeExecutor`, presenter, confirmer, timeouty; E2E test přes
  skutečný loopback WebSocket.
- Windows: nativní textový CHIP overlay (layered, topmost, click-through, bez fokusu,
  automatické mizení) a `WindowsExecutor` – dry-run/guide/drive přes `SendInput` (pohyb,
  klik, drag, scroll, unicode psaní, klávesové kombinace, hold/release), `open` přes
  `ShellExecute`, **UI Automation**: snapshot prvků aktivního okna (`#N`, název, role,
  `is_password`) a akce `press #N` / `focus #N` / `type #N "…"` v režimu `background`
  i `drive` (s kontrolou, že prvek je stále stejný; hesla odmítnuta).
- CLI: `serve`, `run`, `ask`, `chip`, `doctor`; skript `scripts/build-release.ps1` a CI
  (Windows testy + build, Linux `cargo check`).

**Zbývá (fáze 2 a 3, viz [`docs/RUST_PLAN.md`](docs/RUST_PLAN.md)):**

- **Oči:** screenshoty (multi-monitor) + vision prompt; change-gated kontinuální snímání;
  UIA zatím čte jen aktivní okno, `--private-app` nefiltruje.
- **Hlas:** push-to-talk (F9 / Ctrl+Space), lokální STT (whisper.cpp / ONNX Parakeet),
  volitelně cloud STT; hlas vstoupí do stejného brain protokolu. Zatím žádný mikrofon.
- **Decision model** (strukturovaná rozhodnutí / lokální heuristiky).
- **Režimy:** Guide kreslení na overlay, Drive consent flow, Esc twice / takeover /
  uvolnění držených kláves.
- **MCP server** (`pilot mcp`: observe / run_task / task_status / act / stop / set_mode).
- **UI a produkt:** per-app poznámky, task list v UI, tray a okno nastavení, updater, live
  mode, browser CDP/extension most, instalátor/MSI, onboarding, consent obrazovka,
  benchmarky latencí.

**Aktuální omezení fáze 1:** žádný mikrofon/STT ani hotkey (vstup je text), žádné
screenshoty/vision v promptu (model dostane jen text + element table aktivního okna),
CHIP je jen textový overlay, UIA čte jen aktivní okno.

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
  pilot-protocol/   JSON zprávy přes WebSocket, Mode, Platform, ElementInfo
  pilot-lines/      gramatika příkazů po řádcích + Display round-trip
  pilot-gate/       bezpečnostní gate (Allow / DryRun / Confirm / Deny)
  pilot-core/       StreamAssembler, TurnProcessor, TaskStore, Planner/Decider
  pilot-brain/      axum WS server, session pipeline, providery, český prompt
  pilot-client/     WS klient, Executor / Presenter / Confirmer, FakeExecutor
  pilot-windows/    Win32 CHIP overlay, WindowsExecutor (SendInput, ShellExecute, UIA)
  pilot-cli/        binárka pilot: serve, run, ask, chip, doctor (+ E2E test)
docs/
  RUST_PLAN.md      plán, fáze, checklist a známá omezení Rust verze
  LEGACY_PYTHON.md  původní dokumentace Python verze
scripts/
  build-release.ps1 sestaví dist\pilot.exe
  demo.ps1          krátké demo s fake:demo
```

CI je v [`.github/workflows/rust.yml`](.github/workflows/rust.yml):

- **`test-windows`** (`windows-latest`): `cargo test --workspace --no-fail-fast` a
  `cargo build --release -p pilot-cli`.
- **`check-linux`** (`ubuntu-latest`): `cargo check --workspace` – non-Windows stuby musí
  projít.

Testy nepoužívají skutečný CHIP overlay ani plochu (jedou přes `FakeExecutor` / fake
providera), takže nepotřebují interaktivní desktop. Původní Python testy a workflow
(`.github/workflows/ci.yml`) zůstávají vedle toho.

Na Windows můžeš release binárku sestavit a vyzkoušet i přes PowerShell (funguje z
libovolného adresáře, nepotřebuje správce):

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
powershell -ExecutionPolicy Bypass -File scripts\demo.ps1
```

`build-release.ps1` najde `cargo` v `PATH` nebo v `%USERPROFILE%\.cargo\bin\cargo.exe`,
sestaví `pilot-cli --release` a zkopíruje `target\release\pilot.exe` do `dist\pilot.exe`.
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
