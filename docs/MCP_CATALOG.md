# Katalog MCP serverů pro ovládání desktopových aplikací

Průzkum k **19. 12. 2026** pro potřeby one-click registru MCP serverů v Pilotovi.
Cílem je zmapovat reálné, aktuálně dostupné MCP servery a integrace, které umožňují AI
asistentovi nativně ovládat nebo automatizovat desktopový software (tvorba, video, audio, design,
hry, office, prohlížeč, Windows, IDE).

> **Metodika a důvěryhodnost dat.** Odkazy, příkazy a transporty jsou ověřené z README,
> oficiální dokumentace nebo vydání projektů (webfetch / GitHub API / Gitea API). Počty
> hvězdiček a datum posledního pushu jsou snapshot z GitHub/Gitea API k 19. 12. 2026 a mění se.
> Většina komunitních projektů jsou malé jednorázové repozitáře – před zařazením do registru
> zkontroluj aktuální stav a licenci.

## Legenda verdiktu „one-click registr“

| Verdikt | Význam |
| --- | --- |
| ✅ **Ano** | Dobrý kandidát: spustitelné bez globální instalace (`npx`/`uvx`/hotový binár nebo remote URL), aktivní projekt, jasná hodnota. |
| ⚠️ **Podmíněně** | Použitelné, ale vyžaduje detekci aplikace, manuální krok v aplikaci (plugin/add-on), kompromis v bezpečnosti nebo je projekt méně zralý. |
| ❌ **Ne (zatím)** | Archiv, experiment, příliš malý/neudržovaný projekt, globální instalace, nebo se nedá spolehlivě spustit v daném prostředí. |

„Transport“ je vždy transport **mezi OpenCode (MCP klientem) a MCP serverem**; většina
desktopových serverů pak vede ještě druhou lokální komunikaci (socket/pipe/HTTP/COM) do
samotné aplikace.

---

## 1. Doporučený počáteční shortlist (one-click registr)

Osm položek s nejlepším poměrem hodnota / jednoduchost spuštění / zralost. Všechny se dají
spustit přímo z registru (`command` nebo `url`) bez globální instalace.

| # | Server (klíč) | Cíl | Spuštění | Proč do shortlistu | Hlavní riziko |
| --- | --- | --- | --- | --- | --- |
| 1 | **MCP for Blender** (`blender`) | Blender | `uvx mcp-for-blender` | 39,9 tis. ★, aktivní, `uvx`, obrovská komunita, bezplatná aplikace | Spouští Python v Blenderu (i `run_python`); potřeba add-on (`uvx mcp-for-blender setup`) |
| 2 | **Chrome DevTools MCP** (`chrome-devtools`) | Chrome | `npx -y chrome-devtools-mcp@latest --isolated=true` | Oficiální Chrome DevTools, 63,9 tis. ★, bez pluginu | Výchozí je perzistentní profil – v registru raději `--isolated=true`; jen Chrome/Chrome for Testing |
| 3 | **Playwright MCP** (`playwright`) | Chromium/Chrome/Edge/Firefox (vlastní prohlížeč) | `npx @playwright/mcp@latest` | Oficiální Microsoft, 41,2 tis. ★, stabilní, oddělený prohlížeč | Stahuje binárky prohlížeče; `--extension` připojuje reálný prohlížeč (větší riziko) |
| 4 | **Figma MCP – remote** (`figma`) | Figma | `type: remote`, `url: https://mcp.figma.com/mcp`, OAuth | Oficiální, nulová instalace, OAuth řeší OpenCode přes `/mcps` | Cloud (data designu jdou k Figmě), seat/plán, zápis do canvasu je beta a později placený |
| 5 | **DaVinci Resolve MCP** (`davinci-resolve`) | DaVinci Resolve Studio | `npx davinci-resolve-mcp setup` (nebo oficiální `ResolveMCP.exe` při Studio 21.1+) | 4,9 tis. ★, aktivní, `npx`, nejzralejší komunitní video MCP | `setup` vytváří venv a mění configy klientů; free edition potřebuje in-app bridge; oficiální vyžaduje placené Studio 21.1+ |
| 6 | **Ableton MCP** (`ableton`) | Ableton Live | `uvx ableton-mcp` + `uvx --from ableton-mcp ableton-mcp-install-script` | 3,6 tis. ★, aktivní, MIT, `uvx`, bezplatná aplikace | Instaluje Remote Script do Live (zápis do user library); mění projekt |
| 7 | **Windows-MCP** (`windows`) | Windows 10/11 (UIA + myš/klávesnice) | `uvx windows-mcp serve` | 13,1 tis. ★, aktivní, MIT, `uvx`, přímo pro Windows | Plná kontrola desktopu; překrývá vlastní executor Pilota; prompt injection; Python 3.14+ |
| 8 | **Excel MCP Server** (`excel`) | Excel soubory (`.xlsx`, bez Excelu) | `uvx excel-mcp-server stdio --allow-dir <adresář>` | 4,4 tis. ★, aktivní, MIT, `uvx`, bez Office licence | Přímá úprava souborů; použít `--allow-dir`, read-only režim, nepovolit zápis VBA |

**Druhá vlna (po shortlistu):** GIMP MCP (`uvx gimp-mcp-plugin@latest`), Unity MCP (CoplayDev,
instalace přes UPM), Godot MCP (Coding-Solo, `npx @coding-solo/godot-mcp`), Browser MCP
(`npx @browsermcp/mcp@latest` + rozšíření pro reálný prohlížeč), Unreal MCP (oficiální,
`http://127.0.0.1:8000/mcp`, UE 5.8+), Nelson MCP pro LibreOffice
(`http://localhost:8766/mcp`), JetBrains built-in MCP server.

---

## 2. Jak vypadá MCP konfigurace v OpenCode (V2)

OpenCode V2 používá konfiguraci v `opencode.json(c)` (globálně `~/.config/opencode/`, nebo
projektově). Servery patří pod **`mcp.servers`**, ne přímo pod `mcp` (to byl tvar V1).
Změny configu se aplikují za běhu; `/reload` vynutí reload.

### 2.1 CLI (doporučeno, zachová zbytek configu)

```sh
# remote server
opencode mcp add context7 --global --url https://mcp.context7.com/mcp

# local server (stdio) – vše po `--` je command
opencode mcp add blender --global -- uvx mcp-for-blender
opencode mcp add chrome-devtools -- npx -y chrome-devtools-mcp@latest --isolated=true

# env proměnné a hlavičky
opencode mcp add obs --env OBS_WEBSOCKET_PASSWORD=... -- npx -y obs-mcp@latest
opencode mcp add context7 --url https://mcp.context7.com/mcp --header 'CONTEXT7_API_KEY={env:CONTEXT7_API_KEY}'

opencode mcp list          # stav připojení
opencode mcp auth <name>   # OAuth přihlášení (nebo /mcps v TUI)
opencode mcp logout <name>
```

### 2.2 Local a remote příklad

```jsonc
{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "timeout": { "startup": 60000, "catalog": 45000, "execution": 600000 },
    "servers": {
      "blender": {
        "type": "local",
        "command": ["uvx", "mcp-for-blender"],
        "timeout": { "startup": 120000 }
      },
      "chrome-devtools": {
        "type": "local",
        "command": ["npx", "-y", "chrome-devtools-mcp@latest", "--isolated=true"]
      },
      "obs": {
        "type": "local",
        "command": ["npx", "-y", "obs-mcp@latest"],
        "environment": { "OBS_WEBSOCKET_PASSWORD": "{env:OBS_WS_PASSWORD}" }
      },
      "figma": {
        "type": "remote",
        "url": "https://mcp.figma.com/mcp"
        // OAuth je ve výchozím stavu zapnuté – přihlášení přes /mcps nebo `opencode mcp auth figma`
      },
      "unreal": {
        "type": "remote",
        "url": "http://127.0.0.1:8000/mcp",
        "oauth": false
      },
      "pilot-http": {
        "type": "remote",
        "url": "http://127.0.0.1:<port>/mcp",
        "oauth": false,
        "headers": { "Authorization": "Bearer {env:PILOT_MCP_TOKEN}" }
      },
      "windows": {
        "type": "local",
        "command": ["uvx", "windows-mcp", "serve"],
        "disabled": true
      }
    }
  },
  "permissions": [
    { "action": "windows_*", "resource": "*", "effect": "ask" }
  ]
}
```

Klíčová pole:

| Pole | Typ | Poznámka |
| --- | --- | --- |
| `type` | `"local"` / `"remote"` | local = stdio proces; remote = Streamable HTTP na absolutní URL. |
| `command` | `string[]` | **Pole**, executable + argumenty (ne `command` + `args` jako v Claude/Cursor configu). |
| `environment` | objekt | Přidá se ke zděděnému prostředí; tajemství přes `"{env:NAME}"`, nikdy natvrdo. |
| `cwd` | string | Pracovní adresář local serveru (relativně od workspace). |
| `disabled` | bool | `true` = nakonfigurováno, ale nepřipojuje se. Žádné pole `enabled` neexistuje. |
| `headers` | objekt | Jen remote; hodnoty mohou obsahovat `{env:NAME}`. |
| `oauth` | objekt / `false` | Remote má OAuth ve výchozím stavu; `false` pro API klíč/Bearer nebo lokální HTTP endpoint bez OAuth. |
| `codemode` | bool | Výchozí `true` – tooly jsou dostupné přes Code Mode (`tools.<server>.<tool>`); `false` je vystaví nativně. |
| `timeout` | objekt | `startup` (30 s), `catalog` (30 s), `execution` (12 h); globálně `mcp.timeout` i per-server. |
| `pool` | bool | Remote výchozí `true` (sdílení spojení mezi adresáři), local `false` (spouští se jednou za adresář). |
| `protocol` | `"auto"` / `"legacy"` / `"2026-07-28"` | `legacy` pro starší lokální servery, které nerozumí sondě `server/discover`. |

### 2.3 Převod z formátu Claude/Cursor (`mcpServers`)

Většina README uvádí tvar pro Claude Desktop/Cursor. OpenCode V2 chce jiný tvar:

```json
// Claude/Cursor – často v README
{ "mcpServers": { "obs": {
  "command": "npx", "args": ["-y", "obs-mcp@latest"],
  "env": { "OBS_WEBSOCKET_PASSWORD": "..." }
} } }
```

```jsonc
// OpenCode V2
{ "mcp": { "servers": { "obs": {
  "type": "local",
  "command": ["npx", "-y", "obs-mcp@latest"],
  "environment": { "OBS_WEBSOCKET_PASSWORD": "{env:OBS_WS_PASSWORD}" }
} } } }
```

Mapování: `command` + `args` → jedno pole `command`; `env` → `environment`;
`url` (remote) + `type: "http"`/`"sse"` → `type: "remote"` + `url`; `headers` zůstávají
`headers`. Klíč `mcpServers` v OpenCode nepoužívej.

### 2.4 Permissions a jména nástrojů

OpenCode pojmenuje nástroj `<server>_<tool>` (znaky mimo `[A-Za-z0-9_-]` nahradí `_`). Tooly se
dají skrýt nebo zakázat bez odpojení serveru:

```jsonc
"permissions": [
  { "action": "windows_*", "resource": "*", "effect": "ask" },
  { "action": "adobe_*", "resource": "*", "effect": "deny" }
]
```

Název serveru vol krátce a jednoznačně (`chrome-devtools`, ne `chrome devtools`), protože se
promítá do jména toolu i do příkazů typu `/figma:find_docs`.

---

## 3. Katalog podle kategorií

### 3.1 3D, grafika a vektor

| Server / projekt (URL) | Cíl | Spuštění / instalace | Transport | Požadavky v aplikaci | Zralost (★, update, licence) | Rizika / bezpečnost | One-click registr |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **Blender Lab MCP Server** (oficiální, Blender Foundation) – <https://www.blender.org/lab/mcp-server/> · <https://projects.blender.org/lab/blender_mcp> | Blender (Extensions) | `pip install git+https://projects.blender.org/lab/blender_mcp.git#subdirectory=mcp` → binár `blender-mcp`; add-on z Extensions repa `https://lab.blender.org/`; existuje i `.mcpb` balík | stdio (`blender-mcp`) + TCP socket k add-onu | Běžící Blender s nainstalovaným a zapnutým MCP add-onem | 45★ na projects.blender.org, v1.0.3 (9/2026), GPL-3.0, oficiální | Blender Lab výslovně varuje: server spouští LLM-generovaný Python **bez jakýchkoli guardů** (vymazání dat, únik); minimální add-on s TCP portem | ⚠️ Podmíněně – oficiální, ale `pip install git+…` + extension repo není čistý one-click; jen s výrazným varováním |
| **MCP for Blender** (ahujasid; původně `blender-mcp`) – <https://github.com/ahujasid/mcp-for-blender> | Blender | `uvx mcp-for-blender`; setup včetně add-onu: `uvx mcp-for-blender setup` (původní `uvx blender-mcp` funguje jako alias) | stdio (`uvx`) + lokální socket k add-onu | Blender add-on (instaluje `setup`; starý `install-addon` je ekvivalent) | 39 927★, aktivní (16. 12. 2026), GPL-3.0, třetí strana (ne Blender Foundation) | Spouští Python v Blenderu; webový instalátor je `irm … \| iex` – do registru ho nedávat, použít `uvx … setup`; obrovská popularita = časté falešné forky (README varuje před ZIPy z cizích účtů) | ✅ Ano (shortlist) – nejzralejší komunitní Blender MCP, `uvx` |
| **GIMP MCP** (gimp-mcp) – <https://github.com/gimp-mcp/gimp-mcp> | GIMP 3.2+ | Plugin: `uvx gimp-mcp-plugin@latest install-plugin`; MCP server: `uvx gimp-mcp-plugin@latest`; server se zapíná v GIMP menu (port `9877`) | stdio (`uvx`) + lokální HTTP `localhost:9877` | GIMP 3.2+ s pluginem a spuštěným MCP serverem (volitelný autostart v dialogu) | 349★, aktivní (16. 12. 2026), GPL-3.0 | 80 toolů, plná kontrola úprav (destruktivní operace); lokální HTTP port bez dokumentované autentizace – nevystavovat; po upgradu GIMP plugin přeinstalovat | ✅ Ano (druhá vlna) – `uvx` instalace, aktivní projekt; vyžaduje GIMP 3.2+ a klik na spuštění serveru |
| **Krita MCP** (SanSaSane) – <https://github.com/SanSaSane/krita-mcp> | Krita 5.2+ | `install.ps1` / `install.sh` (zkopíruje plugin, zapíše `kritarc`), potom `python <cesta>/mcp_server.py` | stdio + lokální HTTP s per-session tokenem (plugin) | Krita plugin „MCP Bridge“ + běžící Krita | 23★, aktivní (5. 12. 2026), CC0-1.0 | Vyžaduje klon repa a lokální Python; `run_python` = libovolný Python v Krite; malý projekt | ❌ Zatím ne – malý projekt, ruční instalace |
| **krita-mcp** (thuanlm215; PyPI `krita-mcp`) – <https://github.com/thuanlm215/krita-mcp> | Krita 5.2+ | `uvx krita-mcp install`; spuštění `uvx krita-mcp` | stdio + lokální socket | Krita + plugin „MCP Bridge“ | 7★, aktivní (31. 10. 2026), CC0-1.0 | Pixely, filtry, tahy a Undo jen na Linuxu s Krita 6.0.4 (nativní helper); jinde jen dokumenty/vrstvy/export; název `krita-mcp` na PyPI koliduje s jinými forky | ❌ Zatím ne – omezené na Windows, 7★ |
| **KritaPilot** – <https://github.com/jowinjohnchemban/kritapilot> | Krita | plugin + MCP server + AI chat v Krite (podle README) | MCP + in-app chat | Krita plugin | 18★, nové (11/2026), MIT | Velmi nové; „free models“ pravděpodobně cloud – pozor na soukromí kreseb | ❌ Zatím ne |
| **Inkscape MCP** (aravindev) – <https://github.com/aravindev/inkscape_mcp> | Inkscape 1.4.x | `uvx inkscape_mcp` (PyPI `inkscape-mcp`) | stdio + D-Bus (live bridge); headless režim bez D-Bus | Inkscape 1.4.x; live bridge na Windows vyžaduje `dbus-daemon` (MSYS2) | 125★, aktivní (14. 12. 2026), MIT | Na Windows live režim vyžaduje MSYS2/dbus a spouští vlastní instanci Inkscape; headless část funguje bez toho | ⚠️ Podmíněně – headless ✅, live na Windows komplikované |
| **Photoshop MCP** (alisaitteke) – <https://github.com/alisaitteke/photoshop-mcp> | Adobe Photoshop (Windows/macOS) | `npx -y @alisaitteke/photoshop-mcp`; UI: `npx -p @alisaitteke/photoshop-mcp ui` | stdio (`npx`) | Běžící Photoshop (2012+), Node.js 18+ | 1 145★, aktivní (18. 12. 2026) | 118 toolů, třetí strana, plná kontrola Photoshopu přes lokální most; komerční aplikace; licence v GitHub API neuvedena | ⚠️ Podmíněně – populární, ale komerční app + lokální bridge; dát za varování |
| **photoshop-python-api-mcp-server** (loonghao) – <https://github.com/loonghao/photoshop-python-api-mcp-server> | Adobe Photoshop (jen Windows) | `uvx photoshop-mcp-server` (pip `photoshop-mcp-server`) | stdio (`uvx`) | Windows + nainstalovaný Photoshop (testováno CC2017–2024), Python 3.10–3.14 | 368★, aktivní (8. 12. 2026) | Windows-only (COM); spouští libovolný JavaScript, který Photoshop přijme; macOS/Linux nepodporováno | ⚠️ Podmíněně – jednoduché `uvx`, ale Windows-only a starší PS |
| **Adobe local MCP** (oficiální, ohlášeno na MAX 2026) – <https://news.adobe.com/news/2026/11/adobe-transforms-creative-cloud-tools> | Photoshop, Illustrator, Premiere Pro, After Effects | zatím není veřejně dostupné | – | nativní projektové soubory v Adobe aplikacích | ohlášeno 10. 11. 2026, **private beta early 2027** | Zatím nedostupné; nebude to komunitní Python most | ❌ Ne (zatím) – sledovat, po veřejném vydání priorita |

Poznámky:

- Krita je ukázkový příklad fragmentace: nejvíce hvězdiček má starší `nanayax3/krita-mcp` (70★,
  push 2/2026, v podstatě neudržované), zatímco aktivní jsou malé forky (7–23★). Pro registr
  zatím nevybírat; počkat na jednoho jasného vítěze nebo podpořit až ve druhé vlně.
- Inkscape má více dalších malých projektů (`jaags-dev/inkscape-mcp`, `tspspi/mcpinkscape`,
  `code-and-crypto/inkscape-mcp-server`) – žádný výrazně nepřevyšuje `aravindev/inkscape_mcp`.
- U Photoshopu je oficiální cesta (Adobe local MCP) teprve v private betě; komunitní servery
  jsou náhradou na vlastní riziko.

### 3.2 Video, streaming a audio

| Server / projekt (URL) | Cíl | Spuštění / instalace | Transport | Požadavky v aplikaci | Zralost (★, update, licence) | Rizika / bezpečnost | One-click registr |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **Resolve MCP** (oficiální, součást DaVinci Resolve Studio 21.1+) – dokumentace v příručce Resolve 21.1, průvodce: <https://aspect.inc/docs/mcp/davinci-resolve> | DaVinci Resolve Studio 21.1+ | `C:\Program Files\Blackmagic Design\DaVinci Resolve\ResolveMCP.exe` (bez argumentů); nastavení i přes **File → Setup AI Assistants** | stdio | Resolve Studio 21.1+, otevřený projekt, External scripting = Local | oficiální, binár je součástí instalace | `run_script` mění projekt; `run_script_unsafe` povoluje i filesystem/síť/procesy – nepoužívat; „Automatic scripted actions“ nechat na Allow safe; placená Studio edice | ⚠️ Podmíněně – oficiální a bez instalace, ale vyžaduje placené Studio 21.1+ a detekci binárky; do shortlistu jako preferovaná volba, pokud je splněno |
| **davinci-resolve-mcp** (samuelgursky) – <https://github.com/samuelgursky/davinci-resolve-mcp> | DaVinci Resolve Studio (free edition přes in-app bridge) | `npx davinci-resolve-mcp setup` (npm launcher nainstaluje spravovanou kopii + venv a nastaví klienty); entry point `davinci-resolve-mcp` | stdio | Resolve + Preferences → General → External scripting using = Local; Python 3.10+ | 4 866★, aktivní (18. 12. 2026), MIT, v11.3.4 | Instalátor vytváří venv a mění configy klientů; volitelná auto-update kontrola; 37/390 toolů podle režimu; třetí strana | ✅ Ano (shortlist) – nejzralejší komunitní video MCP, `npx` |
| **Adobe Premiere Pro MCP** (hetpatel-11) – <https://github.com/hetpatel-11/Adobe_Premiere_Pro_MCP> | Premiere Pro | `npm install -g adobe-premiere-pro-mcp` + `premiere-pro-mcp --install-cep`; v Premiere `Window → Extensions → Premiere Pro MCP` | stdio | Premiere Pro + CEP panel (UXP je GA, transcript companion preview) | 1 084★, aktivní (16. 12. 2026) | Globální npm instalace; `--install-cep` zapíná Adobe CEP debug setting; nepodepsaný `.mcpb`; README obsahuje sekci Telemetry (zkontrolovat); 284 toolů za `search_tools`/`invoke_tool` | ⚠️ Podmíněčně – populární, ale globální instalace + CEP panel + nepodepsaný balík |
| **premiere-pro-mcp** (leancoderkavy) – <https://github.com/leancoderkavy/premiere-pro-mcp> | Premiere Pro | `npm install -g premiere-pro-mcp` + `premiere-pro-mcp --install-cep` | stdio | Premiere Pro + UXP/CEP konektor | 673★, aktivní (18. 12. 2026), MIT | Stejný princip jako předchozí; **pozor na záměnu balíků** `adobe-premiere-pro-mcp` vs `premiere-pro-mcp`; globální instalace | ⚠️ Podmíněně |
| **mcp-aftereffects** (kumoproductions) – <https://github.com/kumoproductions/mcp-aftereffects> | After Effects | `npx -y @kumoproductions/mcp-aftereffects`; volitelně `npx @kumoproductions/mcp-aftereffects install-agent` (rezidentní agent pro více instancí) | stdio (`npx`) | Běžící After Effects; pro jednu instanci bez pluginu | 237★, aktivní (16. 12. 2026) | Spouští skripty v AE (změny projektu, render); `AE_MCP_EXE` při nestandardní instalaci | ✅ Ano – `npx` bez pluginu, aktivní; vhodné do druhé vlny |
| **after-effects-mcp** (DaxPerera) – <https://github.com/DaxPerera/after-effects-mcp> | After Effects | klon + `npm install`, `npm run install-bridge`, panel `Window → mcp-bridge-auto.jsx` | stdio | After Effects + nainstalovaný panel | 1 048★, poslední push 1. 4. 2026 (~8 měsíců stale) | Manuální instalace z klonu; starší, riziko nekompatibility s novým AE | ⚠️ Podmíněně – hodně hvězdiček, ale stagnuje a vyžaduje manuální krok |
| **OBS MCP** (royshil) – <https://github.com/royshil/obs-mcp> | OBS Studio | `npx -y obs-mcp@latest`; env `OBS_WEBSOCKET_PASSWORD`, `OBS_WEBSOCKET_URL` (výchozí `ws://localhost:4455`) | stdio + OBS WebSocket v5 | OBS se zapnutým WebSocket serverem: Tools → WebSocket Server Settings (port 4455, heslo); README uvádí OBS 31+ | 190★, GPL-2.0, poslední push 8/2025 (stale ~16 měsíců) | Stale; slabší pokrytí; browser source/scéna = živý výstup; WebSocket port chránit heslem | ⚠️ Podmíněně – `npx` jednoduché, ale projekt je neudržovaný |
| **OBS_MCP** (xDarkzx) – <https://github.com/xDarkzx/OBS_MCP> | OBS Studio | `pip install obs-mcp` (README; případně `uvx` ze stejného balíku) | stdio + OBS WebSocket v5 | OBS + WebSocket server (port 4455) | 33★, aktivní (14. 10. 2026), 148 toolů | **Kolize názvů:** PyPI `obs-mcp` ≠ npm `obs-mcp`; velký počet toolů (kontext); instalátory `install.bat`/`install.sh` | ⚠️ Podmíněně – bez jasného vítěze; zvážit vlastní tenký server nad stabilním `obs-websocket` |
| **AudacityMCP** (xDarkzx) – <https://github.com/xDarkzx/Audacity-MCP> | Audacity 3.x | `pip install audacity-mcp-server` (binár `audacity-mcp`); instalátory `install.bat`/`install.sh` | stdio + `mod-script-pipe` (named pipe) | Audacity 3.x se zapnutým modulem `mod-script-pipe` | 171★, aktivní (31. 10. 2026), Apache-2.0, 144 toolů | **Nefunguje s Audacity 4** – ta odstranila `mod-script-pipe`; hodně toolů; pipe běží s právy uživatele | ❌ Ne (zatím) – jen starší Audacity 3.x |
| **Audacity4-MCP** (xDarkzx) – <https://github.com/xDarkzx/Audacity4-MCP> | Audacity 4 | TCP JSON-RPC most (159 toolů) – podle README | MCP + TCP most | Audacity 4 | 8★, early alpha, poslední push 10/2026 | Alpha, velmi malý projekt, měnící se most | ❌ Ne (zatím) – alpha |
| **fl-studio-mcp** (karl-andres) – <https://github.com/karl-andres/fl-studio-mcp> | FL Studio (Windows/macOS) | `./install.ps1` (Windows) / `./install.sh`; skript nainstaluje uv, Python 3.12, závislosti, MIDI skripty a nastaví klienta | stdio + MIDI (virtuální porty) | FL Studio + loopMIDI (Windows) / IAC Driver (macOS); skripty v Piano Roll | 367★, aktivní (27. 11. 2026) | Instalátor mění hodně věcí (Python, MIDI porty, config klienta); přes FL scripting API **nelze načíst nové VST pluginy**, jen ovládat existující | ⚠️ Podmíněně – nejpopulárnější FL MCP, ale instalace je těžkopádná (loopMIDI + skripty) |
| **flstudio-mcp** (rosasynthesiz) – <https://github.com/rosasynthesiz/flstudio-mcp> | FL Studio 2025/2026 (Windows/macOS) | `uvx fl-studio-mcp setup` (instaluje FL controller skript), potom `uvx fl-studio-mcp connect` | stdio + MIDI | FL Studio; na Windows loopMIDI s porty „FLStudioMCP RX/TX“ | 209★, aktivní (5. 12. 2026), 96 toolů | Ověřené zápisy parametricky, ale stále MIDI most; na Windows ruční konfigurace loopMIDI | ⚠️ Podmíněně – jednodušší `uvx`, ale MIDI/loopMIDI |
| **FLStudioMCP** (geezoria) – <https://github.com/geezoria/FLStudioMCP> | FL Studio 2024–2026 (Windows/macOS) | `uvx flmcp-studio install`; `uvx flmcp-studio doctor` | stdio + MIDI/souborový most | FL Studio, na Windows doporučené loopMIDI; `flmcp install --install-loopmidi` | 25★, aktivní (18. 12. 2026), MIT | Malý projekt, agresivnější zápis do `.flp` a MIDI nastavení; ověřeno na FL 2026.2 | ❌ Zatím ne – 25★, příliš nové |
| **AbletonMCP** (ahujasid) – <https://github.com/ahujasid/ableton-mcp> | Ableton Live | `uvx ableton-mcp`; instalace Remote Scriptu: `uvx --from ableton-mcp ableton-mcp-install-script` | stdio (`uvx`) + socket do Live | Ableton Live; Remote Script vybraný v Preferences → Link/Tempo/MIDI | 3 600★, aktivní (28. 11. 2026), MIT | Zapisuje Remote Script do user library; mění projekt; menší audit než velké komunitní projekty | ✅ Ano (shortlist) – `uvx`, populární, aktivní |
| **ableton-live-mcp** (wstierhout; <https://abletonmcp.com>) – <https://github.com/wstierhout/ableton-live-mcp> | Ableton Live 12 (primárně macOS) | `uvx mcp-server-ableton-live@2.0.1 install`, potom `uvx mcp-server-ableton-live@2.0.1` | stdio (`uvx`) + lokální socket | Ableton Live + Remote Script aktivovaný v Live | 136★, aktivní (30. 11. 2026), PyPI `mcp-server-ableton-live` v2.0.1, 73 toolů | README: Windows a Live 11 kompatibilita je v kódu, ale **ještě neověřená**; nutné pinovat verzi `@2.0.1` | ⚠️ Podmíněně – kvalitní, ale Windows neověřené |

Poznámky:

- **Žádný oficiální OBS MCP ani oficiální FL Studio MCP neexistuje.** OBS má však stabilní
  vestavěný WebSocket server (v5, port 4455) od OBS 28 – pro registr dává smysl spíš vlastní
  tenký server nad ním než vázat se na stagnující `royshil/obs-mcp`. Další malé OBS projekty:
  `ironystock/agentic-obs` (45★), `JLFN/obs-mcp` (13★), `sbroenne/mcp-server-obs` (23★).
- **Audacity 4 odstranila `mod-script-pipe`** – všechny „Audacity MCP“ postavené na pipe (včetně
  `An-3/an3-audacity-mcp`, 30★, 2/2026) fungují jen se starším Audacity 3.x. Nový ekosystém pro
  Audacity 4 je zatím v alfa stadiu.
- **FL Studio:** Image-Line nemá MCP; komunita používá MIDI controller skripty + virtuální MIDI
  porty (loopMIDI). Všechny tři projektové řady mají malý počet hvězdiček nebo těžkopádnou
  instalaci – do registru spíš později a s podmínkou detekce loopMIDI.
- **Ableton:** kromě dvou uvedených je populárnější už jen starší
  `Simon-Kansara/ableton-live-mcp-server` (398★, push 3/2025, OSC) a `uisato/ableton-mcp-extended`
  (295★); kvalitnější jsou dva uvedené.

### 3.3 Design – Figma

| Server / projekt (URL) | Cíl | Spuštění / instalace | Transport | Požadavky v aplikaci | Zralost | Rizika / bezpečnost | One-click registr |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **Figma MCP server – remote** (oficiální) – <https://developers.figma.com/docs/figma-mcp-server/remote-server-installation/> · <https://github.com/figma/mcp-server-guide> | Figma (cloud) | `type: remote`, URL `https://mcp.figma.com/mcp`, OAuth přes prohlížeč | Streamable HTTP | Účet Figma (Dev/Full seat podle operace; write-to-canvas vyžaduje Full seat pro zápis mimo drafts) | oficiální, aktivní; průvodce 2 644★ | Data designu jdou do cloudu Figmy; write-to-canvas je beta a později placené; write mimo drafts vyžaduje Full seat | ✅ Ano (shortlist) – nejjednodušší položka registru vůbec (remote URL + OAuth) |
| **Figma MCP server – desktop** (oficiální) – <https://developers.figma.com/docs/figma-mcp-server/local-server-installation/> | Figma desktop app | `http://127.0.0.1:3845/mcp`; zapnout v Dev Mode → „Enable desktop MCP server“ | Streamable HTTP (loopback) | Figma desktop + Dev/Full seat na placeném plánu; Dev Mode | oficiální | Nedá se zapnout z registru – je to manuální toggle v appce; nepodporuje zápis do canvasu; lokální port bez OAuth | ⚠️ Podmíněně – manuální krok v appce |
| **Figma Context MCP** (Framelink, GLips) – <https://github.com/GLips/Figma-Context-MCP> | Figma (read-only kontext pro kód) | `npx -y figma-developer-mcp --stdio`; token `FIGMA_API_KEY` | stdio | Figma API token uživatele | 16 459★, aktivní (17. 12. 2026), MIT | Read-only, ale token dává přístup k Figma souborům; duplicitní s oficiálním remote serverem | ✅ Ano – `npx`, velká komunita, vhodné pro uživatele bez OAuth pluginu |

### 3.4 Herní enginy – Unreal, Unity, Godot

| Server / projekt (URL) | Cíl | Spuštění / instalace | Transport | Požadavky v aplikaci | Zralost (★, update, licence) | Rizika / bezpečnost | One-click registr |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **Unreal MCP** (oficiální, Epic Games; Experimental) – <https://dev.epicgames.com/documentation/unreal-engine/unreal-mcp-in-unreal-editor> | Unreal Editor 5.8/5.9+ | Pluginy „Unreal MCP“ + „All Toolsets“ v Edit → Plugins; server se spouští s editorem na `http://127.0.0.1:8000/mcp`; config přes `Generate Client Config` | Streamable HTTP + SSE (žádné stdio) | Běžící Unreal Editor s pluginy; auto-start je ve výchozím stavu zapnutý | oficiální, Experimental, aktivní (UE 5.8/5.9, 2026) | **Bez autentizace** – loopback + allow-list `Origin` (`localhost`, `127.0.0.1`, `[::1]`); jakýkoli lokální proces nebo povolený browser origin může volat tooly; Experimental API se může měnit; tooly běží po jednom na game threadu | ✅ Ano (druhá vlna) – jen `type: remote` URL, bez instalace; vyžaduje UE 5.8+ a varování o chybějící auth |
| **Unity MCP server** (oficiální, v balíku `com.unity.ai.assistant`) – <https://docs.unity3d.com/Packages/com.unity.ai.assistant@2.20/manual/integration/unity-mcp-overview.html> | Unity Editor | Součást balíku `com.unity.ai.assistant`; relay binár `~/.unity/relay/`; docs doporučují přechod na **Unity CLI** (`unity mcp configure`) | stdio (relay) + IPC (named pipe / Unix socket) | Unity Editor + balík; přímá spojení vyžadují schválení v Project Settings → AI → Unity MCP Server | oficiální, ale **in-editor MCP server je deprecated** ve prospěch Unity CLI (stav 12/2026) | Měnící se oficiální cesta (CLI místo balíku); relay v `~/.unity/relay/`; schvalování klientů | ⚠️ Podmíněně – sledovat Unity CLI; do registru až po stabilizaci |
| **Unity MCP / MCP for Unity** (CoplayDev) – <https://github.com/CoplayDev/unity-mcp> | Unity 2021.3 LTS – 6.x | Unity Package Manager → Add from git URL `https://github.com/CoplayDev/unity-mcp.git?path=/MCPForUnity#main` (nebo `openupm add com.coplaydev.unity-mcp`), potom `Window → MCP for Unity → Configure All Detected Clients` | stdio (Python přes `uv`) + socket do editoru | Unity Editor + Python 3.10+ / `uv` | 16 799★, aktivní (15. 12. 2026), MIT, v10.3.0 (10/2026) | Instalace je uvnitř Unity (UPM git URL) – nedá se plně udělat z registru; `Configure All Detected Clients` mění configy klientů; třetí strana (ne Unity) | ⚠️ Podmíněně – výborný projekt, ale one-click jen jako „návod + detekce“ |
| **Unity-MCP** (IvanMurzak) – <https://github.com/IvanMurzak/Unity-MCP> | Unity | Unity balík + CLI (podle README); „any C# method as tool“ | stdio/HTTP podle README | Unity Editor | 4 870★, aktivní (15. 12. 2026), Apache-2.0 | Alternativa k CoplayDev; složitější, vázané na vlastní ekosystém/CLI | ⚠️ Podmíněně |
| **Godot MCP** (Coding-Solo) – <https://github.com/Coding-Solo/godot-mcp> | Godot 4.x | `npx @coding-solo/godot-mcp`; volitelně `GODOT_PATH`, `DEBUG` | stdio (`npx`) | Nainstalovaný Godot (binárka/editor) | 7 156★, MIT, poslední push 16. 4. 2026 (~8 měsíců stale) | Spouští editor/projekty a čte debug výstup; bez in-editor pluginu; projekt je v útlumu | ✅ Ano (druhá vlna) – `npx`, velká komunita, nízká složitost; sledovat stagnaci |
| **Godot-MCP** (IvanMurzak) – <https://github.com/IvanMurzak/Godot-MCP> | Godot Editor (C#) | EditorPlugin + doprovodná aplikace; součástí je cloud `ai-game.dev` | MCP + cloud připojení | Godot Editor | 450★, aktivní (15. 12. 2026), Apache-2.0 | Cloudové propojení (soukromí projektů); menší komunita | ❌ Zatím ne – cloudová vazba, 450★ |

Poznámky:

- **Unreal** je jediný z trojice s plně oficiálním, v editoru zabudovaným MCP serverem – pro
  OpenCode je to čistě `type: remote` položka. Pozor na chybějící autentizaci a Experimentální
  status.
- **Unity** oficiální řešení právě přechází z in-editor MCP na Unity CLI; komunitní CoplayDev
  je dnes nejpoužívanější řešení (16,8 tis. ★).
- **Godot** oficiální MCP nemá; Coding-Solo je nejpopulárnější, i když pomaleji aktualizovaný.

### 3.5 Office a produktivita

| Server / projekt (URL) | Cíl | Spuštění / instalace | Transport | Požadavky v aplikaci | Zralost | Rizika / bezpečnost | One-click registr |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **Microsoft Word MCP** (oficiální katalog Microsoft) – <https://github.com/microsoft/mcp> | Microsoft Word / Agent 365 (cloud) | `type: remote`, URL `https://agent365.svc.cloud.microsoft/agents/tenants/{tenant_id}/servers/mcp_WordServer` | remote (Agent 365) | Microsoft 365 tenant / Agent 365, přihlášení | oficiální (katalog `microsoft/mcp`, 3 944★) | Není to lokální ovládání desktopového Wordu; vazba na tenant a cloud; v katalogu je Word, Excel/PowerPoint ne (stav 12/2026) | ❌ Pro běžný desktop registr – enterprise remote server, ne one-click pro jednotlivce |
| **Office-Word-MCP-Server** (GongRzhe) – <https://github.com/GongRzhe/Office-Word-MCP-Server> | `.docx` soubory (python-docx, ne desktop Word) | archivováno – nepoužívat | stdio | žádný Office | **archivováno** (31. 12. 2025), 2 113★, MIT | Archiv, žádné bezpečnostní updaty; není to ovládání desktopového Wordu | ❌ Ne – archiv |
| **Excel MCP Server** (haris-musa) – <https://github.com/haris-musa/excel-mcp-server> | `.xlsx` soubory bez Excelu (openpyxl) | `uvx excel-mcp-server stdio --allow-dir <adresář>`; HTTP: `uvx excel-mcp-server streamable-http --allow-dir <adresář>` → `http://127.0.0.1:8017/mcp` | stdio nebo Streamable HTTP | žádný Excel (čisté soubory) | 4 428★, aktivní (18. 12. 2026), MIT | Přímá úprava souborů; použít `--allow-dir` (omezení), read-only režim, formula safety check; `--allow-vba-write` jen vědomě | ✅ Ano (shortlist) – nejlepší „office“ kandidát bez licence a bez appky |
| **Nelson MCP** (quazardous) – <https://github.com/quazardous/nelson-mcp> | LibreOffice Writer/Calc/Impress (otevřené dokumenty) | Rozšíření do LibreOffice (`.oxt`); server se spustí automaticky, výchozí `http://localhost:8766/mcp` | Streamable HTTP (lokální server v LibreOffice) | LibreOffice + nainstalované rozšíření Nelson | 59★, aktivní (17. 12. 2026), MPL-2.0 | Výchozí jen localhost, browser origins odmítá; při non-localhost/tunelu vyžaduje token; malý projekt | ⚠️ Podmíněně – `type: remote` URL, ale vyžaduje instalaci rozšíření do LibreOffice |
| **Google Workspace MCP servery** (oficiální) – <https://developers.google.com/workspace/guides/configure-mcp-servers> | Gmail, Drive, Docs, Sheets, Slides, Calendar, Chat, Tasks, People | `type: remote`; URL `https://gmailmcp.googleapis.com/mcp/v1`, `drivemcp…`, `docsmcp…`, `sheetsmcp…`, `slidesmcp…`, `calendarmcp…`, `chatmcp…`, `tasksmcp…`, `people.googleapis.com/mcp/v1` | Streamable HTTP + OAuth 2.0 | Google Cloud projekt s povolenými API + MCP službami, OAuth klient s volbou „Use this client for an AI-powered agent“ | oficiální, GA (stav 11/2026) | Google OAuth **nepodporuje DCR** → v OpenCode je potřeba statický OAuth klient (`oauth.client_id` / `client_secret`); zřizování je vícekrokové; data v cloudu Googlu | ⚠️ Podmíněně – remote URL jednoduché, ale onboarding do Google Cloud není one-click |
| **google_workspace_mcp** (taylorwilsdon) – <https://github.com/taylorwilsdon/google_workspace_mcp> | Google Workspace (Gmail, Drive, Docs, Sheets, Slides, Calendar, Chat, Forms, Tasks) | `uvx workspace-mcp --tool-tier core`; OAuth 2.1 HTTP: `uvx workspace-mcp --transport streamable-http --tool-tier core` | stdio nebo Streamable HTTP | Google Cloud OAuth client credentials (env `GOOGLE_OAUTH_CLIENT_ID`, `GOOGLE_OAUTH_CLIENT_SECRET`) | 3 676★, aktivní (14. 12. 2026), MIT | Vyžaduje vlastního OAuth klienta; široké scopes (Gmail/Drive); lokální server drží tokeny | ⚠️ Podmíněně – skriptovatelnější než oficiální, ale OAuth setup zůstává na uživateli |

Poznámky:

- Oficiální Microsoft MCP katalog pokrývá primárně cloudové služby (Azure, Fabric, Agent 365);
  **přímou lokální automatizaci desktopového Excelu/PowerPointu oficiální MCP v katalogu nemá**
  (stav 12/2026). Komunitní řešení proto pracují se soubory (openpyxl/python-docx) nebo s COM.
- Pro LibreOffice existuje i `joelandman/libreoffice-mcp` (6★, UNO bridge, stdio) – menší,
  méně ověřené než Nelson.

### 3.6 Prohlížeče a web automation

| Server / projekt (URL) | Cíl | Spuštění / instalace | Transport | Požadavky v aplikaci | Zralost (★, update, licence) | Rizika / bezpečnost | One-click registr |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **Chrome DevTools MCP** (ChromeDevTools) – <https://github.com/ChromeDevTools/chrome-devtools-mcp> | Google Chrome / Chrome for Testing | `npx -y chrome-devtools-mcp@latest`; flagy `--isolated=true`, `--headless=true`, `--channel=canary` | stdio (`npx`) | Chrome (jen oficiální Chrome / Chrome for Testing), spouští si vlastní instanci | 63 929★, aktivní (18. 12. 2026), BSD-3-Clause, oficiální | Výchozí je perzistentní profil agenta; `--isolated=true` drží profil jen v paměti; dokáže číst a měnit cokoli v prohlížeči včetně přihlášených session, pokud použiješ existující profil | ✅ Ano (shortlist) – oficiální, `npx`, bez pluginu |
| **Playwright MCP** (Microsoft) – <https://github.com/microsoft/playwright-mcp> | Chromium/Chrome/Edge/Firefox/WebKit (vlastní prohlížeč) | `npx @playwright/mcp@latest`; `--isolated`, `--headless`, `--extension` (připojení k běžnému Edge/Chrome přes Playwright Extension) | stdio (`npx`) | Node.js; prohlížeč si stáhne Playwright | 41 219★, aktivní (17. 12. 2026), Apache-2.0, oficiální Microsoft | Standardně oddělený prohlížeč; `--extension` dává přístup k reálnému přihlášenému prohlížeči (větší riziko); stahuje binárky | ✅ Ano (shortlist) – velmi stabilní, oficiální |
| **Browser MCP** (BrowserMCP) – <https://github.com/BrowserMCP/mcp> | Reálný Chrome/Edge (rozšíření) | `npx @browsermcp/mcp@latest` + rozšíření z Chrome Web Store; při prvním párování potvrdit kód v popupu | stdio (`npx`) + spojení z rozšíření | Nainstalované rozšíření Browser MCP a přihlášený prohlížeč | 7 512★, aktivní (16. 12. 2026), Apache-2.0 | Ovládá **reálný** prohlížeč s přihlášeními; párování chrání před cizím serverem, ale kompromitovaný agent má přístup k účtům; vyžaduje instalaci rozšíření (není čistý one-click) | ⚠️ Podmíněně – výborné pro „pracuj v mém otevřeném prohlížeči“, ale vyžaduje extension |
| **Chrome MCP Server** (hangwin) – <https://github.com/hangwin/mcp-chrome> | Reálný Chrome (rozšíření + native bridge) | `npm install -g mcp-chrome-bridge` + rozšíření; Streamable HTTP `http://127.0.0.1:12306/mcp` | Streamable HTTP (loopback) + rozšíření | Chrome rozšíření + globálně nainstalovaný bridge | 12 601★, MIT, poslední push 6. 1. 2026 (stale ~11 měsíců) | Globální npm instalace (postinstall skripty), lokální port bez auth, stagnující projekt; používá reálný profil | ❌ Zatím ne – stale, globální instalace, bez auth na portu |

Poznámky:

- `browserbase/mcp-server-browserbase` (3 397★, cloudový browser) je **archivované** (7/2026) –
  nedoporučovat.
- V tomto prostředí je dostupný i `browse` MCP (reálný Chrome přes rozšíření) – Pilot ho už
  používá jako primární browser tool; Browser MCP je jeho open-source analog.

### 3.7 Windows a desktop automation

| Server / projekt (URL) | Cíl | Spuštění / instalace | Transport | Požadavky v aplikaci | Zralost | Rizika / bezpečnost | One-click registr |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **Pilot MCP** (tento repozitář) – `pilot mcp` / HTTP endpoint v Settings → MCP & Tools | Windows desktop (přes Pilot executor, autonomy gate) | `pilot mcp` (stdio) nebo `type: remote`, URL `http://127.0.0.1:<port>/mcp` s Bearer tokenem | stdio nebo Streamable HTTP s Bearer tokenem | Běžící Pilot (tray app nebo `pilot serve` s brainem); token z Windows Credential Manager | součást Pilota, testováno v `pilot-mcp` | Plná kontrola desktopu podle autonomy levelu Pilota; token chránit; HTTP jen na `127.0.0.1`; nástroje `pilot_run_task`, `pilot_task_status`, `pilot_tasks`, `pilot_stop`, `pilot_health`, knowledge tooly | ✅ Ano – vestavěné, bez instalace; ideální první položka registru |
| **Windows-MCP** (CursorTouch) – <https://github.com/CursorTouch/Windows-MCP> | Windows 10/11 (UI Automation, myš, klávesnice, okna, appky) | `uvx windows-mcp serve`; volitelně SSE/Streamable HTTP režim | stdio (výchozí) nebo HTTP | Windows 10/11, Python 3.14+ (přes `uv`), žádný plugin | 13 066★, aktivní (14. 12. 2026), MIT, v MCP Registru | Plná kontrola desktopu s právy uživatele; prompt injection z obrazovky/dokumentů; první běh stahuje závislosti a může překročit timeout; překrývá executor Pilota | ✅ Ano (shortlist) – nejzralejší Windows computer-use MCP, ale s tvrdým varováním |
| **Desktop Commander** (wonderwhy-er) – <https://github.com/wonderwhy-er/DesktopCommanderMCP> | terminál, soubory, procesy (ne GUI); čte i `.docx`/`.xlsx`/PDF | `npx @wonderwhy-er/desktop-commander@latest setup` (npx, auto-update) | stdio (`npx`) | Node.js | 10 648★, aktivní (18. 12. 2026), MIT | Spouští příkazy shellu a zapisuje soubory – nejvyšší riziko; Docker izolace je volitelná; `setup` mění configy klientů; překrývá nativní tooly OpenCode | ⚠️ Podmíněně – jen s explicitním souhlasem a nejnižšími právy |

Poznámky:

- Windows-MCP je zároveň „konkurence“ Pilota (Pilot má vlastní `WindowsExecutor` + UIA + safety
  gate). Do registru má smysl ho dávat pro uživatele, kteří chtějí computer-use tooly přímo v
  OpenCode bez Pilota; v Pilot režimu může být duplicitní.
- Ostatní projekty (např. `microsoft/playwright-mcp` už v sekci 3.6) pokrývají web, ne nativní
  Windows desktop.

### 3.8 Editory kódu a IDE

| Server / projekt (URL) | Cíl | Spuštění / instalace | Transport | Požadavky v aplikaci | Zralost | Rizika / bezpečnost | One-click registr |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **JetBrains MCP Server** (zabudovaný v IDE) – <https://www.jetbrains.com/help/idea/mcp-server.html> · starší proxy <https://github.com/JetBrains/mcp-jetbrains> | IntelliJ IDEA, PyCharm, WebStorm, Android Studio, … | Zapnout MCP Server v nastavení IDE (auto-detekce klientů); starší proxy: `npx -y @jetbrains/mcp-proxy` (už se nevyžaduje) | Streamable HTTP (zabudovaný server) nebo stdio (proxy) | Běžící JetBrains IDE s otevřeným projektem a pluginem MCP Server | proxy repo 962★, Apache-2.0, poslední push 1/2026; zabudovaná funkce je oficiální | IDE může provádět refaktoring, číst a měnit projekt; port/konfigurace je dynamická (ne fixní URL pro registr); proxy repo je legacy | ⚠️ Podmíněně – skvělé pro JetBrains uživatele, ale one-click komplikuje dynamický port a nastavení v IDE |
| **Serena** (oraios) – <https://github.com/oraios/serena> | Jazykové servery (LSP) pro 40+ jazyků; semantické čtení a editace kódu | `uv tool install -p 3.13 serena-agent`, potom `serena start-mcp-server` | stdio | Žádná konkrétní appka (IDE není cílem); volitelně JetBrains plugin | 32 360★, aktivní (14. 12. 2026) | Není to GUI automation – mění kód v projektu; instalace přes `uv tool` (globálně do `~/.local/bin`), ne one-shot `uvx`; README varuje před instalací z marketplace | ⚠️ Podmíněně – vývojový toolkit, ne „desktop app“ položka |
| **DebugMCP** (Microsoft) – <https://github.com/microsoft/DebugMCP> | VS Code debugger (breakpointy, stepping, inspekce) | `npm install -g debugmcp`, `debugmcp configure --agent <agent>`; VS Code rozšíření `ozzafar.debugmcpextension` | MCP server (lokálně, DAP) | VS Code (nebo CLI bez VS Code) + debug adaptéry | 599★, aktivní (9. 12. 2026), MIT, oficiální Microsoft | Globální npm instalace a konfigurace agenta; `configure` mění config; debugger běží nad cílovým procesem | ⚠️ Podmíněně – oficiální, ale globální instalace; do registru až s `npx` variantou |
| **vscode-mcp-server** (singlebarrellabs) – <https://github.com/singlebarrellabs/vscode-mcp-server> | VS Code (debugger, terminál, LSP, soubory) | podle README (npm/Node) | stdio | VS Code rozšíření/sidecar | 3★, aktivní (14. 12. 2026), MIT | Velmi malý projekt, málo uživatelů | ❌ Zatím ne |
| **vscode-automation-mcp** (Sukarth) – <https://github.com/Sukarth/vscode-automation-mcp> | VS Code UI (příkazy, inspekce) | podle README | stdio | VS Code | 9★, poslední push 7/2026, MIT | Velmi malý projekt | ❌ Zatím ne |

Poznámky:

- **VS Code, Cursor i Zed jsou dnes primárně MCP hostitelé (klienti), ne servery.** Ovládat
  editor „zvenku“ má smysl hlavně pro debugger nebo jazykové služby; běžná práce s kódem jde
  přes nativní tooly agenta. Komerční IDE pluginy pro Copilot/Cursor nejsou náhradou MCP serveru.
- **JetBrains** je výjimka – oficiální zabudovaný MCP server v IDE je zralý, jen se nedá
  nakonfigurovat jedním fixním příkazem bez otevřeného IDE.

---

## 4. Rizika, bezpečnost a pasti při registru

### 4.1 Nejčastější pasti (checklist před zařazením položky)

1. **Formát configu**: většina README má `mcpServers` s oddělenými `command` + `args` a `env`.
   OpenCode V2 chce `mcp.servers.<name>` s `type: "local"`, polem `command: [...]`,
   `environment` a pro remote `type: "remote"` + `url`. `env` v OpenCode configu není totéž
   jako `environment`; tajemství piš jako `"{env:NAME}"`.
2. **`@latest` a nepinnuté verze**: `npx -y balík@latest` při každém studeném startu stahuje
   nejnovější kód. Pro registr raději pinovat (`balík@1.2.3`, `uvx balík==1.2.3`) a aktualizovat
   vědomě. U `uvx` pin platí i pro Python závislosti v balíku.
3. **Studený start vs. timeout**: první `npx`/`uvx` běh stahuje balík a často i Python/Node
   závislosti (Windows-MCP chce Python 3.14). OpenCode čeká na server při startu max ~2 s a pak
   pokračuje bez jeho toolů; výchozí `startup` timeout je 30 s. Zvyš `timeout.startup`
   (např. 120 000 ms) nebo server předehřej; ověř `opencode mcp list`.
4. **Windows spouštění**: pokud se `npx`/`uvx` nespustí (ENOENT), použij plnou cestu (`npx.cmd`,
   `uvx.exe`) nebo obal `cmd /c npx ...`. Nikdy nespoléhej na to, že GUI aplikace vidí stejné
   `PATH` jako terminál.
5. **Kolize názvů balíků**:
   - `obs-mcp` na npm = `royshil/obs-mcp`; `obs-mcp` na PyPI = `xDarkzx/OBS_MCP`.
   - `adobe-premiere-pro-mcp` (hetpatel-11) vs. `premiere-pro-mcp` (leancoderkavy).
   - `blender-mcp` → přejmenováno na `mcp-for-blender`; `blender-mcp` na PyPI je už jen
     kompatibilní obal.
   - `krita-mcp` na PyPI = `thuanlm215/krita-mcp` (7★), ne `SanSaSane/krita-mcp` (23★) ani
     `nanayax3/krita-mcp` (70★).
   - `inkscape-mcp` / `inkscape_mcp` (PyPI) vs. více stejnojmenných GitHub projektů.
   Do registru ukládat **přesný název balíku + zdroj (npm/PyPI/git/URL)**, ne jen „název
   serveru“.
6. **Instalátory, které mění klienty a systém**: `uvx mcp-for-blender setup`, `npx
   davinci-resolve-mcp setup`, `npm install -g … --install-cep`, `npx @wonderwhy-er/desktop-commander@latest
   setup`, `install.bat`/`install.ps1` v OBS/Audacity/FL projektech, `irm … | iex` na webu
   Blender MCP. Registr nemá spouštět tyto „setup“ režimy naslepo – má sám zapsat `command` do
   configu a instalaci doplňků (add-on/plugin/Remote Script) řešit jako samostatný, explicitně
   potvrzený krok.
7. **Chybějící autentizace na loopbacku**: Unreal MCP (`127.0.0.1:8000`), Figma desktop
   (`127.0.0.1:3845`), GIMP (`localhost:9877`), `mcp-chrome` (`127.0.0.1:12306`), Nelson
   (`localhost:8766`, token volitelný pro localhost). Loopback není bezpečnostní hranice vůči
   jiným lokálním procesům ani vůči webstránkám, pokud server nevaliduje `Origin`. Do registru
   dávat jen s poznámkou „nevystavovat na LAN“; kde je token/heslo (Pilot Bearer, OBS heslo,
   Nelson token), vyžadovat ho.
8. **Kontextová exploze**: `zachshallbetter/adobe-mcp` inzeruje 1 198 toolů, OBS_MCP 148,
   AudacityMCP 144, FL Studio MCP 188+ (273 capabilities), GIMP 80, Unity 50+. Příliš mnoho
   toolů zahlcuje kontext a zhoršuje plánování. Upřednostnit servery s málo tooly nebo s
   `search_tools`/tool-search vzorem (Unreal MCP, Adobe Premiere MCP) a používat `permissions`
   na skrytí nepoužívaných toolů.
9. **Dostupnost a verze aplikací**:
   - **Audacity 4** odstranila `mod-script-pipe` → staré Audacity MCP nefungují.
   - **Unity** oficiální in-editor MCP je deprecated ve prospěch Unity CLI.
   - **Adobe** lokální MCP je jen private beta (early 2027), dnes žádný veřejný oficiální server.
   - **DaVinci Resolve** oficiální `ResolveMCP.exe` je jen v placené Studio 21.1+; free edition
     potřebuje komunitní most.
   - **Unreal MCP** je Experimental (UE 5.8+).
   - **Microsoft Word** oficiální MCP je Agent 365 remote, ne desktop Word.
   - **Windows-only / macOS-first rozdíly**: loonghao Photoshop je jen Windows; wstierhout
     Ableton má Windows neověřené; `krita-mcp` nativní pixel writes jen na Linuxu; Inkscape live
     na Windows chce MSYS2/dbus; FL Studio na Windows chce loopMIDI.
10. **Stale projekty**: `royshil/obs-mcp` (8/2025), `Coding-Solo/godot-mcp` (4/2026),
    `DaxPerera/after-effects-mcp` (4/2026), `hangwin/mcp-chrome` (1/2026),
    `nanayax3/krita-mcp` (2/2026), `browserbase/mcp-server-browserbase` (archivováno).
    Při zařazení ukázat datum posledního updatu a v registru je označit jako „neudržované“.

### 4.2 Bezpečnost a ochrana dat

- **Prompt injection je hlavní riziko.** Většina těchto serverů dává modelu práva uživatele:
  `run_python` v Blenderu/Kritě/GIMP, `run_script` v Resolve, ExtendScript v Adobe appkách,
  UI Automation ve Windows-MCP, přístup k reálnému prohlížeči (Browser MCP/`--extension`),
  shell v Desktop Commanderovi. Obsah otevřeného dokumentu, webstránky, e-mailu, Figma souboru
  nebo scény může obsahovat instrukce pro agenta. Používej `permissions` (`ask`/`deny`) na
  rizikové tooly, drž `run_script_unsafe`, `--allow-vba-write` a podobné přepínače vypnuté,
  a při práci s cizím obsahem zvaž dedikovaný Windows účet/VM nebo zálohu projektu.
- **Destruktivní operace**: většina serverů nemá vlastní undo/safety gate (na rozdíl od Pilota
  s autonomy 0–4). Před zápisem do projektu doporučuj git/verzování nebo kopii; v OpenCode
  používej `effect: "ask"` pro tooly, které mění projekt, streamují nebo odesílají obsah.
- **Remote/cloud servery** (Figma, Google Workspace, Microsoft Agent 365, Browserbase) posílají
  obsah do cloudu a vyžadují OAuth; nikdy do `opencode.json` nepiš client secret natvrdo –
  používej `{env:NAME}`. U Google Workspace je OAuth klient vázaný na tvůj Google Cloud projekt
  a jeho scopes; ověř jejich rozsah (např. `gmail.readonly` vs `gmail.modify`).
- **Lokální data v cizích balících**: `uvx`/`npx` spouštějí kód třetích stran. Ověř licenci
  (GPL-3.0: Blender Lab, MCP for Blender, GIMP MCP, `royshil/obs-mcp`; Apache-2.0: OBS_MCP,
  kumoproductions, Browser MCP, Playwright MCP, Unity-MCP IvanMurzak; MIT: většina ostatních).
  GPL při lokálním použití nevadí, při redistribuci/bundlování do instalátoru Pilota je třeba
  licenční podmínky dodržet (nejbezpečnější je nestahovat kód do repa, jen odkazovat na
  upstream balík a zobrazit licenci).
- **Telemetrie a auto-update**: např. `hetpatel-11/Adobe_Premiere_Pro_MCP` má v README sekci
  Telemetry; `samuelgursky/davinci-resolve-mcp` dělá best-effort kontrolu nových vydání na
  GitHubu. Do registru patří poznámka a možnost vypnout.
- **Zásada nejmenších oprávnění pro registr**: každá položka má mít v metadatech `targetApp`,
  `detect` (cesta/process/port), `transport`, `command/url`, `requiredPlugin`, `riskLevel`,
  `license`, `sourceUrl`, `lastVerified` a `permissionsHint` (které tooly dát na `ask`/`deny`).

---

## 5. Zkratky a zdroje

- OpenCode MCP dokumentace (V2): <https://opencode.ai/docs/mcp-servers>
- OpenCode konfigurace: <https://opencode.ai/docs/config>
- MCP katalog Microsoft: <https://github.com/microsoft/mcp>
- Blender Lab MCP: <https://www.blender.org/lab/mcp-server/> (repo <https://projects.blender.org/lab/blender_mcp>)
- Unreal MCP: <https://dev.epicgames.com/documentation/unreal-engine/unreal-mcp-in-unreal-editor>
- Unity MCP (oficiální, deprecated ve prospěch CLI): <https://docs.unity3d.com/Packages/com.unity.ai.assistant@2.20/manual/integration/unity-mcp-overview.html>
- Figma MCP: <https://developers.figma.com/docs/figma-mcp-server/>
- Google Workspace MCP: <https://developers.google.com/workspace/guides/configure-mcp-servers>
- Adobe MAX 2026 (local MCP private beta): <https://news.adobe.com/news/2026/11/adobe-transforms-creative-cloud-tools>
- DaVinci Resolve 21.1 oficiální MCP (průvodce): <https://aspect.inc/docs/mcp/davinci-resolve>
- GitHub API / Gitea API (hvězdičky, push, licence) – snapshot 19. 12. 2026
