# Pilot — plán produktového UX, tray aplikace, settings a streamovaného hlasu

Stav: **návrh k odsouhlasení** (18. 12. 2026). Cíl: z funkčního Rust základu udělat
moderní mezinárodně působící produkt: tray aplikace bez ošklivého starého Win32 okna,
moderní settings okno, autonomní režimy, overlaye (poslouchání, CHIP, rámec kontroly)
a rychlý streamovaný hlasový vstup.

## 1. Co je teď a co bolí

- `pilot app` je nativní Win32 dialog starého vzhledu (screenshot: „Pilot 0.1.0 … Zatím
  nejsou žádné vydané buildy…“), jediné okno = updater. Vypadá jako vývojářský nástroj,
  ne jako produkt.
- Instalátor dělá zástupce na ploše/Start menu místo tray ikony; aplikace nemá tray,
  settings, ani skutečný app shell.
- Hlas v okně: mikrofon se snímá, po 0,9 s ticha se **jednorázově spustí Python
  faster-whisper** (`small`, CPU), model se načítá znovu (~3–4 s), pak teprve model
  (OpenCode, non-streaming + vision session polling). Celková odezva je několik sekund;
  žádný průběžný přepis během mluvení.
- Potvrzování rizikových akcí v okně neexistuje (GUI používá `DenyConfirmer` – vše
  rizikové se rovnou zamítne); chybí stupně autonomie a nastavení důvěry.
- Chybí vizuální stavy: animace poslouchání, živý přepis, barevný rámec kolem oken při
  ovládání počítače, moderní CHIP. Guide ink overlay a CHIP už jsou nativní ARGB vrstvy,
  na kterých lze stavět.

## 2. Vize produktu

- **Tray-first aplikace.** Po přihlášení (volitelně autostart) běží jen ikona v tray;
  žádné konzolové okno, žádný desktop zástupce. Levý klik na tray = poslouchat/pauza,
  pravý klik = menu (Open Settings, režim/autonomie, Pause listening, Check for updates,
  About, Quit). Stav ikony: idle / listening / transcribing / thinking / acting / error.
- **Jedno moderní Settings okno** (tmavé i světlé téma, čisté karty, plynulé animace,
  angličtina jako výchozí + čeština). Otevírá se z tray nebo klávesovou zkratkou.
- **Okamžitá zpětná vazba:** při mluvení se dole uprostřed zobrazí Siri-like animace
  (pulzující orb/vlny) + živý průběžný přepis; po dokončení věty se plynule přepne na
  „přemýšlím / dělám“ a odpověď se zobrazí na moderním CHIPu.
- **Když Pilot ovládá počítač**, kolem všech monitorů se rozsvítí barevný rámec
  (jemný glow, barva podle režimu/autonomie, štítek „Pilot ovládá počítač“) – stejná
  myšlenka jako `ControlFrame` v původním Python voice-pilotu, ale moderněji.
- **Autonomie je volitelná v settings** – od „jen připravuje, všechno odsouhlasím“ po
  plnou autonomii, s explicitními bezpečnostními přepínači.

## 3. Autonomie a bezpečnost

Navrhované stupně (jeden slider v Settings → Autonomy, plus jednotlivé přepínače):

| Stupeň | Název | Co Pilot smí bez ptaní | Co se potvrzuje |
|---|---|---|---|
| 0 | **Návrh** (dry-run) | nic nemění, jen plánuje a ukazuje co by udělal | – |
| 1 | **Vše potvrdit** | jen čtení/plánování | každá akční linka (klik, psaní, scroll…) předem |
| 2 | **Opatrný** (výchozí) | běžný klik/scroll/psaní do normálních polí | odeslat, smazat, zaplatit, zavřít, odinstalovat, přihlašovací údaje |
| 3 | **Samostatný** | i běžné formuláře/odeslání (bez plateb) | mazání, platby, zavření, změna systémového nastavení |
| 4 | **Plná autonomie** | vše včetně odesílání a mazání | jen to, co uživatel výslovně vypne v přepínačích (opt-in) |

- **Hesla:** Pilot nikdy hesla nečte, neposílá modelu ani je neukládá. Ve stupni 3/4 lze
  zvlášť povolit „psát znaky do pole s heslem“ (model dostane jen `type "…"` od uživatele,
  neobsahuje-li ho kontext); výchozí je zakázáno. Toto je samostatný přepínač s varováním.
- **Platby:** vždy samostatný přepínač (výchozí vypnuto i ve stupni 4).
- **Potvrzovací UI v aplikaci:** místo terminálu `[a/N]` vyskočí moderní potvrzovací
  karta/overlay (název akce, riziko, detaily, tlačítka Povolit / Zamítnout, klávesy
  `Ctrl+Alt+Enter` / `Ctrl+Alt+Esc` jako v původním pilotu, timeout = ne). Volitelně
  i hlasové potvrzení jen pro nízké riziko.
- **Per-app pravidla a audit log:** whitelist/blacklist aplikací a historie akcí
  v Settings.
- **Esc twice** zůstává globální stop; v tray appce bude fungovat vždy (i při ovládání).

## 4. UX a overlaye (nativní Win32 vrstvy nad `pilot-windows`)

1. **Listening animation** (dole uprostřed, nad hlavním panelem): průhledné ARGB okno,
   bez fokusu a click-through; tmavý „glass“ pill + animovaný gradientní orb / vlny
   (Siri-like), 60 fps, plynulé stavy: listening → transcribing (shimmer) → thinking
   (pomalu rotující prstenec) → acting (pulz) → done (fade). Nad ním malý živý přepis
   (poslední 1–2 řádky, šedě; finální text světle).
2. **Response CHIP** (modernizace stávajícího): tmavá skleněná karta s jemným okrajem
   a stínem, zaoblené rohy, typografie Segoe UI Variable / Inter, vstupní fade/slide
   animace, fronta zpráv, delší text wrap, ikonka podle typu (info / hotovo / chyba).
3. **Control frame**: jemný barevný glow rámeček po obvodu každého monitoru, když Pilot
   přebírá kontrolu (drive = amber, background = cyan, guide = fialová, čekání na
   potvrzení = pulz), s malým štítkem „Pilot ovládá počítač · Esc Esc stop“. Fade in/out,
   nebere fokus, click-through.
4. **Confirm bar**: moderní karta vpravo dole (nebo u listening pillu) s popisem akce,
   rizikem, tlačítky a countdownem; klávesové zkratky; nebere fokus (WS_EX_NOACTIVATE).
5. **Settings okno** (samostatné normální okno): sidebar sekce, tmavé/světlé téma.

## 5. Settings okno — sekce

- **General:** jazyk (EN/CS), start with Windows, chování při zavření (do tray),
  aktualizace (check now, auto-check, verze, kanál), odkazy.
- **Voice:** mikrofon (výběr zařízení + level meter), režim (hands-free vs push-to-talk
  klávesa, nastavení VAD prahu a ticha), STT engine (local GPU/CPU, model, device,
  cloud endpoint + klíč), jazyk, živý přepis on/off, zvukové signály.
- **Brain & Integrations:** OpenCode (auto-detekce, URL, cesta k `service.json`, model),
  OpenAI-compatible providery (base URL, model, API klíč uložený šifrovaně přes Windows
  Credential Manager/DPAPI), Ollama, výchozí model a „fast model“ pro rychlé odpovědi;
  test připojení.
- **MCP & Tools:** zapnout/vypnout MCP server, port, token (generovat/kopírovat),
  hotové konfigurační snippety pro Claude Code / Codex / Cursor, přehled dostupných
  nástrojů; volitelně browser/CDP most (fáze později).
- **Autonomy & Safety:** slider 0–4, přepínače (potvrzování, hesla, platby, zavírání,
  dlouhé psaní), Esc twice info, audit log, reset na výchozí.
- **Appearance:** motiv, barva akcentu, pozice/velikost CHIPu a listening animace,
  control frame styl (barva, síla, vypnout), průhlednost.
- **About & Diagnostics:** verze, `doctor` přehled, otevřít logy, kontrola aktualizací.

Konfigurace se ukládá do `%APPDATA%\Pilot\config.json` (verzovaná schema, migrace,
atomický zápis); tajné klíče nikdy do souboru v plaintextu (Windows Credential Manager,
případně DPAPI přes `windows` crate). CLI flagy a env proměnné mají přednost.

## 6. Technická architektura

Navrhované nové/modifikované části:

- **`pilot-settings`** (nový crate): typovaný config (serde), výchozí hodnoty, validace,
  ukládání, čtení/zápis secrets (Credential Manager), mapování autonomie na gate pravidla,
  live reload; sdílí CLI, brain, app i tray.
- **`pilot-app` (přepis shellu):**
  - **Tray + single-instance + Settings okno** v moderním UI stacku (viz otázka č. 1).
    Doporučení: **Tauri v2 + React/TypeScript/CSS** (WebView2 je na Windows 11;
    Node v20 je na stroji) – settings okno může vypadat přesně jako Codex/Claude
    (tmavé karty, sidebar, typografie, animace), Rust backend drží tray, voice loop,
    config, updater. Alternativa: `egui`/Slint v čistém Rustu (jednodušší build, méně
    „webového“ lesku). Overlaye (CHIP, poslouchání, rámec, confirm) zůstávají nativní
    Win32 okna v `pilot-windows`, nezávislá na UI frameworku.
  - **Voice pipeline service** v Rustu: mikrofon → VAD (Silero/energy hybrid) →
    průběžné framy do STT workeru → partial přepis eventy do UI → final transcript →
    brain → streaming command eventy → executor.
  - **Single instance / IPC:** jedna tray instance; `pilot app` jen otevře settings
    existující instance (pojmenovaný mutex/pipe); CLI (`pilot ask/run/listen`) funguje dál.
- **`pilot-windows`:** nové nativní overlaye: `ListeningOverlay` (animace + partial
  transcript), `ControlFrame` (glow kolem monitorů), modernizovaný `Chip`, `ConfirmBar`
  (vrací rozhodnutí přes callback/kanál do voice loopu). Stávající `InkOverlay`,
  `StopWatcher`, UIA, Drive executor zůstávají.
- **`pilot-voice`:** persistentní STT worker (dlouho běžící proces s modelem v paměti,
  ne spawn na každou větu), průběžné přepisy (partial/final), správce mikrofonu
  s výběrem zařízení, VAD; lokální GPU akcelerace; případně nativní ONNX/whisper.cpp.
- **`pilot-brain`:** streamovaný planner (OpenCode streaming/events API, OpenAI-compatible
  SSE už je), rychlé směrování (instant commands → lokální akce bez modelu; text-only
  dotazy bez zbytečného screenshotu; vision jen když je potřeba), persistentní vision
  session místo nové session na každý tah, „fast model“ pro krátké odpovědi; rozšířený
  protokol o partial transcript / phase stavy / autonomy kontext.
- **`pilot-gate` + autonomie:** gate dostane `AutonomyLevel` + per-action policy;
  potvrzovací kanál může být terminál, GUI ConfirmBar nebo MCP deny.
- **`pilot-update`, instalátor:** tray aplikace bez desktop zástupce; Start menu jen
  volitelně / žádné; autostart do tray (volitelné v settings, registrace HKCU Run);
  updater volaný z tray/settings; release pipeline beze změny (tag → installer).
- **`pilot-mcp`:** beze změny API, jen napojení na config (port/token z settings).

## 7. Hlas a latence — cíl a plán

**Dnešní řetěz:** 0,9 s čekání na ticho + start Pythonu + načtení modelu (~2 s) +
přepis na CPU (~1,5 s) + OpenCode non-streaming + vision session (~1–5 s) → celkem
často 5–10 s. Vizuálně jen statický text „Poslouchám…“.

**Cíle:**
- vizuální reakce na hlas (animace) < 50 ms od detekce řeči,
- průběžný přepis během mluvení (partial každých ~250–400 ms),
- finální přepis po konci věty < 400 ms (lokálně na GPU / rychlý model),
- okamžité akce bez modelu (scroll, next tab, open, type…) < 100 ms,
- první akce/slovo odpovědi od modelu < 1–1,5 s (streamování + rychlý model),
- žádné „zamrzlé“ ticho: UI vždy ukazuje fázi (poslouchám / přepisuji / přemýšlím / dělám).

**Kroky:**
1. **Persistentní STT worker** (Python helper jako dlouho běžící server přes stdin/stdout
   nebo lokální HTTP, model v paměti; jednou načíst, pak přepisovat průběžně). Přestat
   spouštět Python na každou větu.
2. **GPU na RTX 3070:** doinstalovat `nvidia-cublas-cu12` + `nvidia-cudnn-cu12` do
   `.venv` (legacy Python instalátor to uměl), ověřit faster-whisper na CUDA; změřit
   `small` / `medium` / `large-v3-turbo` / `distil-large-v3` na českých vzorcích.
3. **Alternativní lokální engine:** vyzkoušet **Parakeet TDT 0.6B v3** (ONNX, 25
   evropských jazyků, velmi rychlý, umí partials po framech) nebo `sherpa-onnx` streaming
   zipformer; vybrat podle české přesnosti a latence (ideálně nativní Rust/ONNX runtime,
   případně persistentní Python).
4. **Streaming architektura:** VAD (Silero ONNX nebo energetický + histeréze) → průběžné
   framy do workeru → partial přepis do ListeningOverlay; konec řeči → final transcript
   → brain. Zvážit „eager“ odeslání po prvních slovech pro instant commands.
5. **Zrychlit mozek:** OpenCode streaming (prozkoumat SSE/events API; jinak použít
   OpenAI-compatible streaming provider nebo lokální model), vision session reuse,
   screenshots只在 když je potřeba (ne každý dotaz), menší/faster model pro rozhodování
   a jednoduché odpovědi; měřit šest fází (capture, STT partial, STT final, model first
   token, akce) do lokálního logu.
6. **Benchmark harness:** sada českých WAV vět + měření cold/warm latence a přesnosti
   pro kandidátní modely; výsledky do docs/README.

## 8. Fáze implementace

- **Fáze A — Základ produktu (tray + settings shell):** nový UI stack, tray ikona a menu,
  single instance, settings okno se sekcemi (nejdřív General/Voice/Autonomy/Integrations),
  config + secrets + autonomie napojené na gate/klienta, odstranění starého dialogu,
  installer bez desktop zástupce, autostart volba.
- **Fáze B — Overlaye a živý hlas:** ListeningOverlay (animace + partial přepis),
  redesign CHIPu, ControlFrame glow při ovládání, GUI ConfirmBar napojený na autonomii,
  voice loop v tray appce (hands-free VAD, stavové přechody).
- **Fáze C — Rychlý streamovaný přepis:** persistentní STT worker, GPU/CUDA nebo
  Parakeet/sherpa, partials, benchmarky, výběr zařízení v settings.
- **Fáze D — Rychlý mozek a integrace:** OpenCode/providers streaming, vision session
  reuse, fast routing, MCP sekce v settings, audit log, per-app pravidla.
- **Fáze E — Polish a vydání:** i18n EN/CS, témata, README ve stylu Freefallu, screenshoty,
  installer/tray/autostart, release tag a otestování updateru.

## 9. Rozhodnutí (z odpovědí uživatele)

- **UI stack: stejný jako Atrium** — Tauri v2 + React 19 + TypeScript + Tailwind CSS 4 +
  Vite + Radix/shadcn komponenty + design tokens (lucide-react ikony), lokální Node 24
  (`D:\dev\Atrium\.tools\win-x64\node` jako vzor; v Pilotu vlastní `.tools` nebo systémový
  Node s pinem). Tauri pluginy jako v Atrium: `tray-icon`, `single-instance`, `autostart`,
  `updater`; secrets přes `keyring`/DPAPI; instalace NSIS per-user (nebo Inno Setup pro
  stávající `Pilot-Setup-*.exe` pipeline). Rust Tauri shell bude vlastní workspace
  (`apps/desktop/src-tauri`), aby hlavní `cargo test --workspace` nepotřeboval WebView.
  Overlaye zůstávají nativní Win32 v `pilot-windows`.
- **Jazyk UI:** angličtina + čeština přepínatelně (výchozí EN, lokalizace všech textů).
- **TTS:** žádné mluvení zpět; řeší se jen přepis řeči (STT).
- **Autonomie:** stupně 0–4; plná autonomie (vč. odesílání/mazání) je samostatný opt-in,
  vyplňování hesel samostatný opt-in přepínač (Pilot hesla nikdy nečte ani neposílá
  modelu), platby vždy vlastní přepínač (výchozí vypnuto).
- **Tray/start:** jen tray, žádný zástupce na ploše ani Start menu; autostart volitelný
  přepínač v Settings.
- **STT:** viz sekce 10 (doporučení: persistentní lokální GPU faster-whisper + volitelné
  cloud presety v Settings; nativní ONNX/Parakeet jako pozdější optimalizace).

## 10. STT — odpovědi na otázky (DeepSeek, levné cloud modely, nativní ONNX/whisper.cpp)

### Umí to DeepSeek?
DeepSeek má ASR API `POST https://api.deepseek.com/v1/tools/asr` (od 13. 11. 2026):
- cena **$0,116 / hodinu** (aktuálně 50 % promo $0,058/h; 60s věta ≈ $0,002),
- **celý soubor najednou, žádný streaming**, max 120 s / 8 MiB,
- **čeština mezi podporovanými jazyky není** (jen zh, yue, en, ja, ko, de, fr, es, pt, it,
  ru, ar, hi, id, vi, th, tr, ms, fil, pl, hu) → pro české hlasové ovládání nevhodné.

### Levné a rychlé alternativy (česky umí Whisper modely)
| Služba / model | Cena / hod | Streaming | Poznámka |
|---|---|---|---|
| **Lokální faster-whisper na RTX 3070** (turbo/medium) | zdarma | pseudo (chunkované partials) | persistentní proces, model v paměti; po GPU ~0,2–0,5 s/věta; potřeba doinstalovat cuBLAS/cuDNN (~1,3 GB) do `.venv` |
| **Lokální Parakeet TDT 0.6B v3 ONNX** | zdarma | ano (po framech) | 25 evropských jazyků (vč. češtiny), ~650 MB, rychlý i na CPU; nativní Rust `ort` nebo Python onnxruntime |
| Groq `whisper-large-v3-turbo` | $0,04/h (min. 10 s/request) | ne (batch, ale velmi rychlé) | OpenAI-compatible `/audio/transcriptions`; stačí přidat `PILOT_STT_BASE_URL=https://api.groq.com/openai/v1` + klíč |
| DeepInfra `whisper-large-v3-turbo` | ~$0,012/h | ne | nejlevnější batch |
| Together Whisper large-v3 | $0,09/h batch / $0,21/h streaming | ano (WS) | streaming WS |
| Deepgram Nova-3 streaming | $0,29–0,46/h | ano (WS) | nejnižší latence, ale placené spojení |
| OpenAI gpt-transcribe / live | $0,27 / $1,02/h | live ano | živé je drahé |

### Co by znamenal nativní ONNX / whisper.cpp v Rustu?
- **whisper.cpp přes `whisper-rs`**: model běží lokálně (CPU nebo CUDA), žádný Python;
  na RTX 3070 GPU je přepis věty řádově 0,1–0,3 s, na CPU `base/small` ~0,5–2 s podle
  CPU; RAM ~0,5–1,5 GB, disk model 150–800 MB. Streaming partials jdou přes průběžné
  přeřezávání bufferu (whisper.cpp sám o sobě není nativně streamingový).
- **ONNX Runtime (`ort` crate) + Parakeet v3 / Whisper ONNX**: podobné parametry, Parakeet
  je rychlejší a má přirozenější chunkové partials; potřeba stáhnout model a případně
  CUDA Execution Provider.
- **Náročnost:** na běžný PC nic hrozného (jednorázově ~0,5–1 GB modelu, ~1 GB RAM, GPU
  volitelně), ale **vývojově je to středně těžké**: build whisper.cpp/ONNX Runtime na
  Windows (CMake/MSVC, CUDA toolchain pro GPU EP), streaming state, VAD a testy.
  Proto doporučuji nejdřív **persistentní faster-whisper na GPU** (rychlé dodání, stejné
  modely, Czech ověřené) a nativní ONNX/whisper.cpp přidat později jako volitelný engine
  za stejným rozhraním `pilot-voice` (a případně cloud presety v Settings).

### Doporučený plán STT
1. Persistence + GPU: nainstalovat `nvidia-cublas-cu12` + `nvidia-cudnn-cu12` do `.venv`,
   persistentní Python worker (model načtený jednou) s `large-v3-turbo` / `medium` na
   RTX 3070; partial přepis každých ~300–400 ms (přeřezávaný buffer), final do ~0,4 s.
2. V Settings nabídnout výběr: Local (GPU/CPU, model) / Cloud (Groq/OpenAI-compatible/
   Deepgram… s klíčem v Credential Manageru), výchozí Local.
3. Volitelně později nativní `ort`/Parakeet nebo `whisper-rs` engine pro odstranění Pythonu.

## 11. Rozhodnutí STT: všechny možnosti (unified engine vrstva)

Uživatel chce **všechny cesty** — v `pilot-voice` vznikne jednotné rozhraní
`SttEngine` s implementacemi a výběrem v Settings (a automatickým fallbackem):

| Engine | Režim | Kdy / poznámka |
|---|---|---|
| `local-gpu` (faster-whisper persistent worker, CUDA) | partial + final, lokálně | výchozí doporučený; RTX 3070, model `large-v3-turbo`/`medium`, cuBLAS/cuDNN v `.venv` |
| `local-cpu` (stejný worker, CPU `small`) | partial + final, lokálně | fallback bez GPU / pro méně výkonné PC |
| `native-onnx` (Parakeet/Whisper ONNX přes `ort` nebo whisper.cpp přes `whisper-rs`) | partial + final, bez Pythonu | rychlé, ~0,5–1 GB RAM, model ~0,65 GB; středně náročný vývoj |
| `cloud-http` (OpenAI-compatible `/audio/transcriptions`: Groq, DeepSeek…, OpenAI, lokální whisper.cpp server) | batch (rychlé) | konfigurovatelné v Settings; klíč v Credential Manageru; Groq $0,04/h min. 10 s/request |
| `cloud-stream` (Deepgram Nova-3 / Together WS apod.) | průběžný streaming | nejnižší latence, placené otevřené spojení; klíč v Settings |
| `hybrid` (lokální partial během řeči + cloud final po konci věty) | partial lokálně, final cloud | maximální přesnost s okamžitou odezvou; kombinuje lokální partial z `local-*` a `cloud-http` final (Groq…) |

Společné: Silero/energetický VAD, živý partial přepis v ListeningOverlay, finální text do
~0,4 s, fallback při výpadku (cloud → local), benchmark harness a Settings stránka
s výběrem enginu, modelu, zařízení, jazyka a testem mikrofonu.
