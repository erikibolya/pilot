# Vydání — kontrolní seznam

Postup pro vydání, které obsahuje živý hovor (Gemini 4 Live). Cíl je, aby
instalátor fungoval na **čistém Windows bez systémového Pythonu** a aby
`run.py --live-check` i `run.py --live` nastartovaly s platným klíčem.

## 1. Příprava na `dev`

- [ ] CI na `dev` je zelené (`testy`, Windows runner).
- [ ] `requirements.txt` obsahuje `google-genai`; přenosové závislosti
      (google-auth, websockets, pydantic, httpx, tenacity, …) řeší pip.
- [ ] `git grep -n "GEMINI_API_KEY\|live_api_key_file\|AIza"` nenajde klíč,
      `.env` ani soubor s klíčem. Klíč patří jen do prostředí nebo mimo repo.
- [ ] `docs/LIVE.md`, `docs/TESTING.md` a `README.md` popisují živý režim
      a jeho ověření.

## 2. Přibalená kola

- [ ] `powershell -ExecutionPolicy Bypass -File tools\vendor_deps.ps1`
      proběhne bez chyby a vypíše `google-genai a přenosové závislosti jsou
      v kolech (google_genai-…whl)`.
- [ ] `installer\vendor\wheels\` obsahuje `google_genai-*.whl`,
      `google_auth-*.whl`, `websockets-*.whl` a `pydantic-*.whl`.
- [ ] `pip install --dry-run --no-index --find-links installer\vendor\wheels
      -r requirements.txt` projde — celý strom jde vyřešit z místních kol.
- [ ] `installer\voice-pilot.iss` přibaluje `vendor\python\*` i
      `vendor\wheels\*.whl` (bez toho by instalace na čistém stroji neměla
      odkud instalovat).

## 3. Sestavení instalátoru

- [ ] `powershell -ExecutionPolicy Bypass -File tools\build_installer.ps1`
      projde; skript sám ověří, že `google_genai-*.whl` mezi koly je.
- [ ] `dist\voice-pilot-<verze>-setup.exe` existuje a má očekávanou velikost
      (řádově stovky MB — Python, PySide6 a Whisper kola).

## 4. Instalace na čistém Windows (bez systémového Pythonu)

Testuj na VM nebo v sandboxu, kde `python` v `PATH` není (nebo ho z `PATH`
dočasně vyřaď). Instalátor i aplikace musí používat jen svůj přibalený
Python.

- [ ] Spusť `voice-pilot-<verze>-setup.exe` (bez správce, do
      `%LOCALAPPDATA%\VoicePilot`).
- [ ] `install.log` skončí `Hotovo.` a neobsahuje `CHYBA:`.
- [ ] Instalace proběhla bez internetu (kola jsou přibalená; CUDA se stahuje
      jen když je NVIDIA karta).
- [ ] Import projde z přibaleného Pythonu:

      ```powershell
      & "$env:LOCALAPPDATA\VoicePilot\python\python.exe" -c "import google.genai; import pilot.live; print('ok')"
      ```

- [ ] Žádná chyba `ImportError`, `ModuleNotFoundError` ani chybějící DLL.

## 5. Živý smoke check s klíčem

Klíč získej na <https://aistudio.google.com/apikey> a nastav ho **jen pro
tenhle terminál**:

```powershell
$env:GEMINI_API_KEY = "<klíč>"
$app = "$env:LOCALAPPDATA\VoicePilot"
```

- [ ] `& "$app\python\python.exe" "$app\run.py" --live-check` vypíše
      `Gemini Live: gemini-4-live (google-genai …)` a skončí kódem 0.
- [ ] Bez klíče (`Remove-Item Env:GEMINI_API_KEY`) skončí kódem 1 a napíše
      srozumitelnou hlášku — ne traceback a ne chybějící import.
- [ ] `& "$app\python\python.exe" "$app\run.py" --live` se připojí
      (`[live] připojeno: gemini-4-live`), slyší mikrofon a mluví. Ctrl+C
      hovor ukončí.
- [ ] Totéž jde spustit i zkratkou: `"%LOCALAPPDATA%\VoicePilot\launch.cmd"
      --live-check`.
- [ ] Klíč se nikam neuložil do repa ani do `install.log`.

## 6. Vydání

- [ ] PR z `dev` do `main` je zelený (plná sada testů, ne jen smoke).
- [ ] Po mergi pushni tag `v*.*.*`. GitHub Actions sestaví instalátor,
      ověří v něm kola, nainstaluje ho na runner bez systémového Pythonu,
      pustí `--live-check` a teprve pak vytvoří release. Workflow používá
      zástupný klíč jen pro preflight; skutečný hovor `--live` s platným
      klíčem je ruční krok výše.
- [ ] Zkontroluj, že release má přiložený `voice-pilot-<verze>-setup.exe`
      a že `--check-update` z předchozí verze nabídne novou.
