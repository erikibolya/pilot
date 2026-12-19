# Živý hovor — Gemini 4 Live + DeepSeek worker

Stav: **živý hovor s lokálním VAD gate, potlačením ozvěny, odhadem ceny
a obnovitelnou session**. Hlasová vrstva, worker, okno i přepínač
v nastavení jsou hotové a testované. Spouští se z okna nebo z terminálu
přes `run.py --live`.

## Proč jiný režim

Dnešní diktování je dávkové:

```
mikrofon → Whisper → UI Automation → DeepSeek → edge-tts
```

Jedno kolo trvá ~4,5 s a nedá se do něj mluvit. Živý hovor potřebuje
plný duplex, přerušování a odpověď do půl sekundy. To umí nativní
audio model, ne Whisper + TTS.

## Architektura

```
mikrofon ──16 kHz PCM──► Gemini 4 Live
      ▲   (echo gate)          │
      │                        │ delegate_task (NON_BLOCKING)
      │                        ▼
      │              Worker: OpenCode + DeepSeek
      │              UI Automation, klikání, potvrzení
      │                        │
      │                        │ výsledek
      │                        ▼
reproduktory ◄──── Gemini 4 Live
```

Hlasový model **nikdy nekliká sám**. Dostane jen tři vysoké nástroje:

| Nástroj | Význam |
|---|---|
| `delegate_task` | Předá úkol workerovi. Běží asynchronně, výsledek přijde později. |
| `get_task_status` | Co worker právě dělá. |
| `cancel_task` | Zruší běžící úkol. |

Worker používá stávající `Brain.next_step` a `actions.execute`, takže
platí všechny pojistky: prvky mají čísla, nevratné akce čekají na
potvrzení a kliknutí na posunuté souřadnice se neprovede.

## Soukromí: mikrofon se posílá do Google

**Živý hovor posílá mikrofonní zvuk do Google.** Je to nutná součást
Gemini Live: model běží v cloudu a bez audia by neslyšel. Zvuk se
neukládá do repa ani do configu, ale odchází přes síť do Gemini API.

Co se posílá a co ne:

- Do Gemini jde jen **řeč** a krátký **pre-roll** (výchozí 300 ms) před
  jejím začátkem, aby nezmizela první slabika.
- **Ticho a nečinnost zůstávají lokálně.** Když mikrofon nic neslyší,
  `MicGate` chunky zahodí a do sítě neposílá prázdná data. Neplatíš tedy
  ticho a Google nedostane zvuk z místnosti, když nemluvíš.
- Po konci řeči jde ještě **omezený dozvuk** (výchozí 700 ms). Gemini má
  zapnutý serverový VAD a konec věty pozná jen ze vzorků ticha, které
  skutečně dorazí. Dozvuk skončí, takže se neposílá nekonečné ticho.
- Během přehrávání odpovědi mikrofon navíc úplně zavře echo gate:
  **neposílá se nic**, ani ticho. Model tak neslyší sám sebe a neplatíš
  ticho pod odpovědí.
- Dokud je spojení otevřené, je na obrazovce **trvalý indikátor
  „LIVE · mikrofon → Google“** a v okně štítek `LIVE`. Zmizí, jakmile se
  hovor ukončí nebo spojení spadne.

Když nechceš, aby zvuk odcházel do cloudu, živý hovor nezapínej. Použij
běžné diktování (`F9`): Whisper běží lokálně a edge-tts posílá do sítě
jen text odpovědi.

## Nastavení

1. Získej Gemini API klíč na <https://aistudio.google.com/apikey>.
2. Nastav ho jednou z cest:

   ```bash
   # Windows (Git Bash)
   export GEMINI_API_KEY="..."
   ```

   nebo do `config.json` vedle aplikace:

   ```json
   {
     "live_api_key_file": "C:\\Users\\eriki\\.config\\voice-pilot\\gemini.key"
   }
   ```

   Soubor s klíčem drž mimo repo.

3. Ověř nastavení:

   ```bash
   .venv\Scripts\python.exe run.py --live-check
   ```

4. Spusť hovor:

   ```bash
   .venv\Scripts\python.exe run.py --live
   ```

## V instalátoru

Živý režim je součástí instalátoru, ne doinstalovaná volba:

- `tools/vendor_deps.ps1` stáhne `google-genai` i přenosové závislosti
  (`google-auth`, `pydantic`, `websockets`, `httpx`, `tenacity`, …)
  do `installer/vendor/wheels` a ověří, že celý `requirements.txt` jde
  vyřešit jen z nich.
- `installer/voice-pilot.iss` přibaluje `vendor/python` a `vendor/wheels`.
- `installer/bootstrap.ps1` nainstaluje balíčky z místních kol a ověří
  `import google.genai` i `import pilot.live`.

Na čistém Windows bez systémového Pythonu proto funguje i tohle:

```powershell
$app = "$env:LOCALAPPDATA\VoicePilot"
& "$app\python\python.exe" "$app\run.py" --live-check
& "$app\python\python.exe" "$app\run.py" --live
# nebo zkratkou:
& "$app\launch.cmd" --live-check
```

`--live-check` ověří klíč, model a že přibalené `google-genai` obsahuje
Live API. Síť k tomu nepotřebuje; `--live` ano. Kompletní kontrolní seznam
pro vydání je v [RELEASE.md](RELEASE.md).

## Ozvěna a sluchátka

Gemini Live slyší i vlastní hlas z reproduktorů. Bez ošetření se může
přerušit, protože si myslí, že mluví uživatel. `LiveSession` proto zná
**playback-aware echo gate**: dokud má ve výstupním bufferu zvuk (plus
krátký dozvuk zařízení a místnosti), mikrofonní callback neposílá nic —
ani ticho. Mikrofon se otevře, jakmile přehrávání dohraje, a do pre-rollu
se tak nedostanou nuly z echo gate.

Chování se nastavuje v `config.json`:

```json
{
  "live_echo_suppression": "auto",
  "live_echo_guard_ms": 350
}
```

| Hodnota | Kdy použít |
|---|---|
| `"auto"` (výchozí) | Podle názvu výstupního zařízení pozná sluchátka a tam gate vypne. Reproduktory nechá chráněné. |
| `"gate"` | Vždy ztlumit mikrofon během přehrávání. Vhodné pro reproduktory a sdílené místnosti. |
| `"off"` | Mikrofon jde vždy dál. Vhodné pro sluchátka s vlastním AEC, kde má fungovat barge-in (přerušení řečí). |

`live_echo_guard_ms` je dozvuk po konci přehrávání. Když model na
reproduktorech stále slyší sám sebe, zvyš ho (např. na `500`). Když je
naopak mikrofon zbytečně dlouho zavřený, sniž ho.

## Ticho se neposílá

`MicGate` je lokální VAD přímo před odesláním do Gemini. Práh, pre-roll
a dozvuk jsou v `config.json`:

```json
{
  "live_mic_gate": true,
  "live_mic_gate_threshold": 0.008,
  "live_mic_preroll_ms": 300,
  "live_mic_tail_ms": 700
}
```

| Klíč | Význam |
|---|---|
| `live_mic_gate` | `true` (výchozí) zapne lokální gate. `false` pošle všechno včetně ticha. |
| `live_mic_gate_threshold` | Normalizovaná hlasitost 0–1, od které jde o řeč. Vyšší = méně citlivé. |
| `live_mic_preroll_ms` | Kolik zvuku před začátkem řeči se pošle, aby nezmizela první slabika. |
| `live_mic_tail_ms` | Kolik ticha se pošle po konci řeči, aby serverový VAD uzavřel tah. Musí být víc než `silence_duration_ms` (500 ms). |

Během nečinnosti (nikdo nemluví) se neposílá nic. Po řeči jde jen
dozvuk shora omezený `live_mic_tail_ms`; potom síť ztichne, dokud
uživatel znovu nepromluví. Během přehrávání odpovědi je mikrofon zavřený
úplně — neposílá se ani ticho.

Když je v místnosti hluk a gate se otevírá sám, zvyš práh. Když se
naopak ztrácí začátek tichých vět, práh sniž nebo prodluž pre-roll.
Když model neodpovídá na konec věty, zkontroluj, že `live_mic_tail_ms`
je větší než 500 ms.

## Odhad ceny

Gemini posílá v odpovědích `usage_metadata`. `CostMeter` z nich počítá
orientační cenu hovoru: audio tokeny převede na minuty a vynásobí cenou
za vstup a výstup. Odhad se zobrazuje v kartě živého hovoru a v trvalém
indikátoru; po reconnectu nikdy neuskočí zpět.

Ceny a tokenizaci lze upravit v `config.json`:

```json
{
  "live_price_input_per_min": 0.005,
  "live_price_output_per_min": 0.018,
  "live_audio_tokens_per_second": 32
}
```

Jde o **odhad**, ne o fakturu. Skutečná cena závisí na tarifu Google,
poměru textu a audia a na tom, co Google započítá.

## Když spojení selže

- **Chybí klíč** — aplikace to pozná ještě před připojením, ukáže českou
  hlášku a rovnou přepne na diktování.
- **Neplatný nebo expirovaný klíč (auth 401/403)** — Live se ukončí bez
  zbytečného opakování, zobrazí se česká hláška a zapne se
  Whisper/edge-tts cesta.
- **Výpadek sítě** — Live zkusí spojení obnovit; když se to opakovaně
  nedaří, ukončí se, ukáže českou hlášku a přepne na diktování.

Ve všech případech zůstává `F9` funkční a běžné diktování jede dál.

## Dlouhý hovor a obnovení

Audio session Gemini má přibližně **15minutový limit**. Živý hovor to
řeší sám:

- `LiveSession` drží nejnovější `session_resumption` handle a při
  `go_away` se okamžitě připojí znovu se stejným kontextem.
- Když se během reconnectu dokončí worker, jeho `FunctionResponse`
  zůstane ve frontě a pošle se, jakmile je nová session připravená.
  Mapování task → function call se do té doby nezahazuje.
- Každé dokončené kolo se ukládá i lokálně (`ConversationMemory`).
  Když server handle odmítne, nová session dostane krátký přehled
  dosavadního hovoru, takže ani 20+ minutový hovor neztratí téma.

## Co uslyšíš

- `ty: …` — průběžný přepis tvé řeči.
- `pilot: …` — průběžný přepis odpovědi.
- `→ delegate [id]: …` — co dostal worker.
- `[worker] …` — důležité stavy workeru.

Mluv česky. Gemini má `language_code: cs-CZ` a český přepis.

## Cena

Gemini 4 Live se platí za audio tokeny:

| | Cena |
|---|---|
| Vstup (poslouchání) | $0,005 / min |
| Výstup (mluvení) | $0,018 / min |

Při 30 minutách aktivního hovoru denně to je řádově **$8–10 měsíčně**.
Lokální gate posílá jen řeč a krátký dozvuk po konci věty, takže neplatíš
ticho ani dlouhé pauzy. Aktuální odhad ceny hovoru vidíš v kartě živého
hovoru a v indikátoru `LIVE`; počítá se z `usage_metadata` od Gemini.

## Omezení

- **Echo gate není WebRTC AEC.** Ztlumí mikrofon během přehrávání, takže
  na reproduktorech nefunguje barge-in (přerušení řečí) uprostřed
  odpovědi. Pro barge-in použij sluchátka a `live_echo_suppression:
  "off"`; skutečný AEC (adaptivní filtr) je možné doplnit později.
- **Handle může vypršet.** Když Google resumption handle odmítne,
  navážeme novou session z lokálního přehledu. Ten drží jen posledních
  40 kol / 8000 znaků, ne celou historii.
- **Potvrzení** běží v terminálu (`a/N`). V okně ho nahradí stávající
  Ctrl+Alt+Enter panel.
- **Jeden úkol najednou.** Když worker běží, druhý `delegate_task`
  vrátí `busy`.
- **Jedna akce na krok.** Worker provede první akci z plánu, podívá se
  znovu a nechá model naplánovat zbytek. Je to pomalejší než dávka, ale
  bezpečnější, když se obrazovka mezi rozhodnutím a kliknutím změní.
- **Model nevidí obrazovku.** Vidí ji worker přes UI Automation.
  Obrazovka se dá doplnit později přes `send_realtime_input(video=…)`.

## Přepnutí zpět

Normální `run.py` bez přepínače používá dál Whisper + edge-tts. `F9`
zůstává diktování; když zrovna běží živý hovor, F9 ho ukončí a přepne na
diktování. `Ctrl+Alt+Esc` zruší běžící úkol workeru. Změny modelu, hlasu,
jazyka a cesty ke klíči se dělají v **Nastavení → Živý hovor**.

## Testy

```bash
.venv\Scripts\python.exe -m pytest tests/test_live.py tests/test_live_gui.py -q
```

Pokrývají tvar nástrojů, přepis tool callu, doručení výsledku, worker
loop, odmítnutí nevratné akce bez potvrzení, limit kroků, playback
gating, lokální VAD (ticho se neposílá, pre-roll se pošle, po řeči jde
omezený dozvuk pro serverový VAD), odhad ceny
z `usage_metadata`, viditelný indikátor jen při připojení, pád na
diktování při chybě klíče/auth/sítě, reconnect na `go_away`
s resumption handlem, doručení pending výsledků po reconnectu (právě
jednou i při souběhu s dokončeným workerem) a kontext 20+ minutového
hovoru. Preflight ověřuje chybějící klíč i platný klíč s modelem
a verzí přibaleného `google-genai`. Skutečné připojení k Gemini
a mikrofon se testují ručně přes `run.py --live`; instalaci na čistém
Windows ověřuje `docs/RELEASE.md` a release workflow.
