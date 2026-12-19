# Studie: rychlé a robustní ovládání OS

Srovnání Freefallu, OpenAI Skydive a open-source alternativ a doporučení pro Pilot (Windows/Rust). Stav kódu Pilota: commit `f636d95` (19. 12. 2026). Dokument je rešerše; nemění architekturu ani kód.

## 1. Shrnutí

- Rychlost nevzniká jen rychlejším modelem, ale odstraněním sériových turnů: průběžný obraz, příkazy prováděné po řádcích, lokální instant příkazy, rozhodovací model pro drobná Ano/Ne a spuštění úkolu ještě během řeči.
- Robustnost stojí na vázání cíle (aplikace/okno), tabulce prvků s revalidací, bezpečnostní bráně, která při nejistotě žádá potvrzení, a na zastavení, které funguje uprostřed akce.
- OpenAI Skydive je uzavřený; veřejně popsané jsou principy a benchmarky výrobce.
- Freefall řeší nejkomplexnější celek (mozek + nativní klienti, linkový protokol, rozhodovací model, režimy, gate). Approximate Labs OpenSkydive ukazuje skutečný průběžný motor (5 Hz), DeskDive produkční Rust daemon a NanoSkydive nejmenší čitelný dvoufázový smyčkový návrh.
- Pilot už má správnou kostru (WS mozek/klient, řádková gramatika, gate, element table, overlaye, Esc Esc). Úzká hrdla: pozorování blokuje každý řádek, OpenCode provider nevrací řádky průběžně, partials slouží jen UI, `Decider` není zapojen, UIA čte jen foreground, stop není okamžitý a chybí takeover myší.

## 2. Referenční implementace

### 2.1 OpenAI Skydive (uzavřený)

[Oficiální popis](https://openai.com/index/meet-skydive/) uvádí průběžný live video feed celé obrazovky a zvuk jako stream audio tokenů místo smyčky screenshot → model → akce. Agent začne na prvním kroku, ještě když uživatel domlouvá větu; před akcí běží bezpečnostní kontroly a u odeslání nebo trvalého smazání se pozastaví na potvrzení. Pohyb myši převezme kontrolu, `Esc` dvakrát nebo tlačítko Stop relaci ukončí. Benchmarky výrobce: 17×/26× rychlejší odezva kroku a ~2 minuty místo 11 minut na úloze OSWorld 2.1 při podobné úspěšnosti. Architektura není veřejná; čísla jsou marketing výrobce, ne nezávislý audit. Podle [disambiguation Approximate Labs](https://openskydive.ai/for-ai/disambiguation.md) většina „OpenSkydive“ repozitářů nadále používá turn-based screenshot smyčku.

### 2.2 Freefall

[Repo](https://github.com/walidboulanouar/freefall) a [protokol v1](https://github.com/walidboulanouar/freefall/blob/main/protocol/README.md). Mozek je Python, klienti nativní (macOS Swift, Windows/Linux Rust preview), spojení je loopback WebSocket s validovaným schématem. Jeden řádek = jeden příkaz.

- **Streamování řádků.** Plánovač píše příkazy po řádcích a každý řádek se provede, jakmile dorazí nový řádek. `StreamGuard` ([kód](https://github.com/walidboulanouar/freefall/blob/main/src/freefall/brain/stream_guard.py)) řeší duplicitní, přeházené a znovu zahájené chunky; když nový pokus nesouhlasí s už provedenými řádky, turn skončí a plánuje se znovu. Oříznutý poslední řádek při limitu tokenů se nespouští.
- **Instant příkazy.** Scroll, další karta, zoom, klávesová zkratka, klik, psaní, otevření aplikace/URL, „again“ do 15 s – bez modelu, přes stejný gate a režim. `find`, `back`, `reload`, `new tab` se pustí lokálně jen v známém prohlížeči ([instant.py](https://github.com/walidboulanouar/freefall/blob/main/src/freefall/instant.py)).
- **Částečný přepis řeči.** `VoicePipeline` ([voice.py](https://github.com/walidboulanouar/freefall/blob/main/src/freefall/audio/voice.py)) přepisuje průběžně; u partials se rozhodovacího modelu ptá na `addressed_to_agent` a `intent_complete` a při pravděpodobnosti ≥ 0,7 spustí `on_intent`. Finální přepis úlohu „upgraduje“ (`task_from_partial`), případně opraví zadání. `EarlyTranscriber` ([early.py](https://github.com/walidboulanouar/freefall/blob/main/src/freefall/audio/early.py)) začne přepisovat už v pauze před uvolněním klávesy.
- **Rozhodovací model.** Typované otázky `predicate` / `choice` / `score` ([decide/base.py](https://github.com/walidboulanouar/freefall/blob/main/src/freefall/decide/base.py)): `addressed_to_agent`, `target`, `step_done`, `risk`, `needs_replan`. Backendy jsou OpenAI Decisions, structured output, Gemini Decisions, Jev, Nemotron a lokální heuristika. **MalformedDecision** (backend odpověděl nesmyslem) je fail-closed: gate raději žádá potvrzení. Rizikový skór se počítá souběžně s psaním dalších řádků.
- **Element table vs. souřadnice.** Souřadnice jsou pixely screenshotu a executor je mapuje na obrazovku. Elementy `#N` jsou jen z cílové aplikace; před akcí se prvek znovu ověří a při změně se odmítne (`stale_target`). Klepnutí na pojmenované textové pole má rychlou cestu bez rizikového modelu.
- **Režimy.** Dry-run (výchozí pro CLI), Guide (jen ukazuje/kreslí), Background (v aplikaci přes Accessibility, případně vstup jen té aplikaci, ukazatel se nehne) a Drive (skutečná myš/klávesnice, opt-in). Background na Windows vyžaduje `--private APP` a odmítá akce, které kradou fokus ([Windows README](https://github.com/walidboulanouar/freefall/blob/main/clients/windows/README.md)).
- **Bezpečnost.** Potvrzení pro odeslání, mazání, platby a přihlašovací údaje; zavření okna a ukončení aplikace se ptá vždy. `Esc` dvakrát do 1 s funguje ve všech režimech a uvolní držené klávesy. V Drive/Dry-run pohyb myši nebo psaní přeruší agenta; v Background uživatel pracuje jinde. Držené klávesy se uvolní při stopu, takeoveru, zkráceném `SendInput` i pádu. Na macOS se hesla zakrývají ve framech; Chromium je best-effort.
- **Známá omezení.** Background přes UIA může krást foreground ([#747](https://github.com/walidboulanouar/freefall/issues/747)); Linux Chrome pole neimplementují `EditableText.InsertText` ([#2112](https://github.com/walidboulanouar/freefall/issues/2112)); browser lane přes CDP je jen otevřený návrh ([#135](https://github.com/walidboulanouar/freefall/issues/135)).

### 2.3 Approximate Labs OpenSkydive

[Repo](https://github.com/approximatelabs/OpenSkydive), [protokol motoru](https://github.com/approximatelabs/OpenSkydive/blob/main/docs/PROTOCOL.md), [3-lane runtime](https://github.com/approximatelabs/OpenSkydive/blob/main/affordance/README.md). Netrénují jen prompt, ale vlastní 9B vizuální motor.

- Smyčka ~každých 200–300 ms: frame 1280×720 JPEG (s nakresleným kurzorem) → motor → 6 řezů po ~33 ms popisujících příštích 200 ms vstupu (relativní pohyb, tlačítka, klávesy). Model vidí předchozí framy a akce, takže opravuje pohyb za letu.
- Odpověď se parsuje striktně (přesně 6 řezů, známé klávesy, meze) a neopravuje. Držené klávesy přetrvávají mezi chunky; při stopu se vše uvolní.
- 3-lane runtime odděluje hlas, pomalý plánovač a rychlý motor. Koordinátor drží generaci cíle: direktivy plánovače ze staré generace se po stopu/změně cíle zahodí. Hlas „stop“ má přednost a motor se zastaví do ~0,2 s.
- Výrobce uvádí 9,0 Hz action-only / 7,7 Hz s uvažováním na RTX PRO 6000. Omezení: trénink 1920×1080 Linux, malé cíle a dlouhé dragy selhávají, motor sám neumí odmítnout, vyžaduje ~18 GB VRAM, je pre-alpha a server nemá autentizaci.

### 2.4 DeskDive

[Repo](https://github.com/lymvista/DeskDive), [architektura](https://github.com/lymvista/DeskDive/blob/main/docs/architecture.md). Nativní Rust binárka (Linux X11/Wayland, macOS, Windows), jeden rezidentní daemon.

- Jeden zapisovatel (`DesktopClaim`), lokální IPC (Unix socket 0700 / Windows Named Pipe omezený na SID), režimy `standard`, `confirm_all`, `dry_run`.
- Pět swappable rolí: Speech, Brain, Decide, Motor, Verify. Fyzický takeover (pohyb myši / klávesy) pauzuje běh; `Calm` 300 ms guard před klikem zruší akci při pohybu ukazatele o ≥ 3 px. Vlastní HUD je vyloučen z capture.
- Výrobcem publikované benchmarky (X11, RTX 4090): capture 1080p p50 5,74 ms, Stop ack 10,74 ms, krok smyčky ~49 ms. Jsou to měření projektu, ne nezávislý audit. Potvrzení nelze schválit přes MCP ani syntetickým vstupem; na Waylandu bez ověřitelného fyzického vstupu je karta potvrzení nedostupná.

### 2.5 NanoSkydive

[Repo](https://github.com/TianyuCodings/NanoSkydive), [nano.py](https://github.com/TianyuCodings/NanoSkydive/blob/main/nano.py), [desktop.py](https://github.com/TianyuCodings/NanoSkydive/blob/main/desktop.py). ~900 řádků, dva vision modely přes OpenAI-compatible streaming, žádný trénink.

- **Decision model** dostane screenshot a instrukci a píše řádky s koordináty; každý řádek se provede po novém řádku. **Instruction model** koordináty nikdy nepíše: hodnotí výsledek (`done`), plánuje další krok slovy (`do`) nebo přímo vydá klávesy/psaní. Výchozí `--lead decide` nechá decision model jednat hned a instruction model výsledek zkontroluje; `--lead instruct` je opatrnější varianta.
- Po akci `observe()` čeká až 0,6 s, dokud se obraz mění (porovnává thumbnail), pak posílá další pohled. Limity na kroky/čas/cenu, detekce zaseknutí (dva plány bez akce); po `ok` po akcích vyžaduje nový pohled.
- Dry-run je výchozí, živý režim opt-in. Guard zastaví běh při pohybu myši nebo kurzoru v rohu obrazovky. Na Linuxu doporučuje privátní Xvfb display; deny listy jsou jen tripwire.

### 2.6 Ostatní „open-skydive“

Název používá mnoho nesouvisejících projektů. [Anil-matcha/open-skydive](https://github.com/anil-matcha/open-skydive) je turn-based wrapper s change-gated screenshoty, řádkovým streamingem, element table a dry-run výchozím nastavením; netrénuje vlastní akční váhy. Pro srovnání architektur je užitečný jako „tenká“ varianta Freefallu, nikoli jako zdroj nových mechanismů.

## 3. Mechanismy podle témat

### 3.1 Streamované provádění příkazů

Klíčové je udělat z nového řádku commit hranici: model píše dál, první akce už běží a riziko se vyhodnocuje průběžně. Freefall i NanoSkydive proto drží odpověď jako textovou linku, ne jako JSON dokument, který musí dorazit celý. Aby to bylo robustní, nestačí jen `split('\n')`:

1. **Idempotence a pořadí.** Retry, výpadek spojení nebo znovuzaslání může chunk doručit dvakrát. Freefall posílá offsety a `StreamGuard` zahodí duplicity, počká na mezeru a při rozdílném restartu zastaví turn.
2. **Oříznutý konec.** Poslední neúplný řádek po `max_tokens`/filtru se nesmí provést.
3. **Oddělení pozorování.** Po každém řádku se nesmí synchronně spát a screenshotovat; tím by se výhoda streamu smazala. Pozorování má být debouncované/paralelní a čekat na změnu obrazu, případně na explicitní hranici (nová obrazovka, koordinátový klik).
4. **Bezpečnostní hranice.** Potvrzení nebo zastavení přeruší další řádky; po schválení se pokračuje jen tehdy, pokud je cíl stále platný.
5. **Limity.** Freefall žádá max ~6 řádků na tah; NanoSkydive max 12 příkazů a nový pohled po vyčerpání. Delší plán bez mezipozorování je slepý odhad.

### 3.2 Instant příkazy

Instant příkaz je lokální gramatika před voláním modelu: převede větu na běžné řádky a pošle ji stejnou bezpečnostní branou a stejným režimem. Musí být konzervativní – vícevětné nebo nejednoznačné zadání jde modelu. Freefall ukazuje tři detaily: kontextové klávesy (např. `reload`) jen když je cílem známý prohlížeč, jinak mohou znamenat něco jiného (Xcode, Mail); opakování (`again`, `a little more`) má časové okno a zná poslední scroll; instant cesta se měří zvlášť (offline simulovaný scroll 23 ms p50, u modelových příkazů se připočítá čas k prvnímu tokenu).

### 3.3 Časné spuštění z částečného přepisu

OpenAI Skydive podle oficiálního popisu začíná první krok ještě během popisu úkolu. Freefall to řeší měřitelně a opatrně:

- partials se zkouší zhruba každou sekundu (konfigurovatelné), minimálně po 4 slovech;
- rozhodovací model dostane dvě otázky najednou („je to pro agenta?“ a „obsahuje už část kompletní actionable zadání?“), použije minimum pravděpodobností, práh 0,7;
- po `on_intent` mozek začne plánovat. Finální přepis přijde jako korekce: pokud se liší, přidá se do kontextu jako „uživatel domluvil: …“, nebo se úloha přeznačí;
- když rozhodovací model selže, finální přepis se nezahodí potichu (fail-closed);
- `EarlyTranscriber` pouští STT už po ~250 ms ticha, aby se finální přepis nečekal na uvolnění klávesy nebo hangover VAD.

Podmínky použitelnosti: nikdy nespouštět předčasně nevratnou akci bez potvrzení; zajistit, aby stejný úkol nevznikl dvakrát (idempotentní task id / generace); umět starý úkol zrušit, když finální přepis změní smysl; hlasové „stop“ musí mít přednost před vším.

### 3.4 Rozhodovací model a typované výstupy

Samostatný rychlý rozhodovací model je užitečný tam, kde velký plánovač odpovídá pomalu a otázka je malá: adresováno agentovi? je krok hotový? je akce riziková? je plán zastaralý? Freefall proto definuje tři typy otázek: `predicate` → pravděpodobnost (`step_done`), `choice` → jedna z možností (`target`), `score` → diskrétní úroveň rizika (0..levels−1).

- **Fail-closed.** Malformed odpověď není „nízké riziko“; gate si vyžádá potvrzení. Selhání backendu může spadnout na lokální heuristiku, ale ta nesmí tvrdit, že akce je bezpečná, když nevidí cíl.
- **Souběh.** Risk check běží, jakmile řádek dorazí, paralelně s psaním dalších řádků. Před vykonáním se jen dokončí (`finalize`), takže latence rozhodnutí se překryje s tokem modelu.
- **Rychlá cesta.** Press na obyčejné pojmenované textové pole nebo psaní do něj nepotřebuje modelové riziko; složitější klik na pixely, Enter v neznámém poli a potvrzení dialogu ano.
- **Oddělení plánování a řízení.** NanoSkydive ukazuje dělbu: „rozhodovací“ model smí psát koordináty a jednat hned, „instrukční“ model koordináty nevidí a jen hodnotí či zadává další krok slovy. Snižuje se tím chybovost halucinovaných kliků.

### 3.5 Element table versus screenshot coordinates

- **Souřadnice** jsou univerzální fallback (canvas, hry, obrázky, vlastní kreslené prvky). Musejí být v pixelech screenshotu, který model viděl, a executor je překládá na virtuální obrazovku. Při změně měřítka, monitoru nebo oříznutí se musí mapování explicitně změnit.
- **Element table `#N`** je sémantický cíl: `press #1`, `type #2 "text"`, `focus #3`. Model nemusí hádat pixely a akce je přesnější a často rychlejší. Tabulka musí být z aktuálního sezení a z cílové aplikace; před akcí se prvek znovu najde a ověří (runtime id / typ / password flag). Pokud neexistuje, akce se odmítne místo kliknutí naslepo.
- **Duplicity a stabilita.** Duplicitní číslo prvku se odmítá. Freefall řadí prvky v otevřeném menu/popoveru/sheetu/dialogu dopředu, protože překrývají prvky za sebou.
- **Accessibility je jen kostra.** Windows UIA, macOS AX a Linux AT-SPI nabízejí podobné patterny (Invoke, Toggle, SelectionItem, ExpandCollapse, Value, SetFocus), ale liší se pokrytím. Chrome 138+ na Windows přidal nativní UIA ([Chrome blog](https://developer.chrome.com/blog/windows-uia-support-update)), přesto obsah stránek závisí na zapnuté accessibility a bývá jen pro aktivní kartu.

### 3.6 Accessibility API, Background vs. Drive

- **Background** znamená „jednej v cílové aplikaci, uživatel pokračuje jinde“. Je možný jen tehdy, když je sezení svázané s konkrétní aplikací/oknem a akce jde přes patterny nebo zprávy cílovému oknu, ne přes globální `SendInput`. Freefall na Windows vyžaduje `--private APP`, používá `InvokePattern`, `TogglePattern`, `SelectionItemPattern`, `ExpandCollapsePattern`, `ValuePattern` a `SetFocus`; myš se nehne. Klávesové zkratky s modifikátory v Background nejsou podporované (musí Drive).
- **Pasti Backgroundu.** `SetFocus` nebo `ValuePattern` může změnit foreground (Freefall bug [#747](https://github.com/walidboulanouar/freefall/issues/747)); když `ValuePattern` nefunguje a executor spadne na `SetFocus` + `SendInput`, záruka Backgroundu padá. Bezpečnější je v Background selhat (`ax_focus_failed`) než tiše přepnout na globální klávesy. Electron/Chromium mohou vracet jiný strom podle fokusu a viditelnosti.
- **Drive** je vědomý opt-in: skutečná myš a klávesnice, kurzor se hýbe, uživatel vidí control frame. V Private režimu musí být cílové okno vpředu před každým vstupem, jinak se klávesy neposílají. Pohyb myši/klávesy uživatele je takeover: akce se přeruší, držené klávesy/tlačítka se uvolní.
- **Esc Esc** je globální kill switch přes low-level hook. Windows hook nevidí vstup směřovaný do elevated okna, pokud Pilot sám neběží elevated; to musí být vidět v UI.
- **Wayland** je zvláštní případ: bez ověření fyzického vstupu nelze bezpečně řešit potvrzení ani takeover, proto DeskDive kartu potvrzení odmítne.

### 3.7 Safety gate, stop a takeover

Bezpečnostní vrstvy se doplňují, žádná nestačí sama:

1. **Režim** (dry-run/guide/background/drive) rozhoduje, co je vůbec dovoleno; klient musí guide a dry-run vynutit sám, nevěřit jen mozku.
2. **Pravidla** (klávesové kombinace, otevírání shellů, víceřádkové psaní, rizikové názvy tlačítek) jsou deterministický floor. Rizikový skór modelu je nesmí přebít směrem dolů.
3. **Kontext cíle**: klik na souřadnice se kontroluje proti prvkům pod bodem; Enter po psaní se ptá; hesla se nečtou a neovládají.
4. **Potvrzení**: timeout = ne, potvrzení nesmí schválit syntetický vstup ani stejný řádek, který ho vyvolal; zavření/ukončení se ptá vždy.
5. **Stop** musí být kontrolovaný před každým vstupem a uvnitř dlouhých operací (psaní, drag, wait), ne jen mezi příkazy. Držené klávesy a tlačítka se uvolní při stopu, takeoveru, chybě `SendInput` i pádu procesu.
6. **Takeover**: v Drive se pohyb myši nebo stisk klávesy uživatele pozná podle tagu syntetického vstupu (`dwExtraInfo`/`LLKHF_INJECTED`), okamžitě zastaví další řádky a pustí držené věci. V Background se uživatelova práce v jiné aplikaci za takeover nepovažuje, ale `Esc Esc` funguje vždy.

Příklady: Freefall pouští rizikový dotaz souběžně se streamem a při stopu uvolňuje držené klávesy; OpenSkydive drží generaci cíle, takže pozdní direktiva plánovače po stopu neprojde; DeskDive má `Calm` 300 ms guard před klikem a jednoho zapisovatele; NanoSkydive má jen tripwire deny listy a spoléhá na dry-run / privátní display.

### 3.8 Prohlížeč: fokus, viditelnost a karty

Prohlížeč není obyčejné okno. Tři fakta mění návrh:

- **Screenshot vidí jen aktivní vykreslovanou kartu.** Chromium má [occlusion tracking](https://chromium.googlesource.com/chromium/src/+/lkgr/docs/windows_native_window_occlusion_tracking.md): když je okno zakryté, minimalizované nebo na jiném virtuálním desktopu, tváří se jeho karta jako background – render se zastaví a JS se throttluje. Background karta má `document.visibilityState = "hidden"`, `requestAnimationFrame` neběží a časovače jsou omezené zhruba na 1 Hz ([Page Visibility](https://developer.mozilla.org/en-US/docs/Web/API/Page_Visibility_API), [měření](https://mosaicbrowser.com/blog/requestanimationframe-background-tab)).
- **Accessibility strom není plný strom pozadí.** Chromium zapíná accessibility, až když detekuje AT, a optimalizuje ho na aktivní kartu ([Chrome performance](https://developer.chrome.com/blog/chromium-accessibility-performance), [commit „enable accessibility for tabs only when they are shown“](https://github.com/chromium/chromium/commit/92d069b4311d47b19a65d9e80c829f64b317971c)). UIA na Windows tak často vidí jen lištu oken/karet, ne obsah stránky.
- **Ovládat kartu na pozadí vyžaduje aktivaci nebo CDP.** Pouhé připojení přes CDP kartu neaktivuje; `Target.activateTarget` ([docs](https://chromedevtools.github.io/devtools-protocol/tot/Target/#method-activateTarget)) nebo `Page.bringToFront` ([docs](https://chromedevtools.github.io/devtools-protocol/tot/Page/#method-bringToFront)) ji přivede dopředu a spustí blur/visibilitychange/focus. Focus emulace je jen náhrada pro některé throttling scénáře, ne skutečná viditelnost.

Freefall proto navrhuje samostatnou browser lane přes CDP ([#135](https://github.com/walidboulanouar/freefall/issues/135)), opt-in, protože mění bezpečnostní model (stránka může měnit DOM bez pixelů). Pilot už v promptu správně říká, že UIA v prohlížeči často neobsahuje obsah stránky, a preferuje existující browser extension / browse MCP v uživatelově profilu před otevíráním čisté karty.

## 4. Stav Pilota a úzká hrdla

Pilot je Rust workspace; mozek (`pilot-brain`) běží jako loopback WS server, klient (`pilot-client` + `pilot-windows`) vykonává příkazy. Tok: screenshot + element table → `UserText` → `TurnProcessor` (`pilot-core`) → gate (`pilot-gate`) → `Commands` → executor → `CommandResult` → nový screenshot/elementy → další tah.

Co už odpovídá referencím:

- **Řádková gramatika a gate.** `pilot-core/src/lib.rs` (`StreamAssembler`, `TurnProcessor`) dělí stream na řádky a každý řádek předá gate; `pilot-gate` řeší autonomii 0–4, rizikové labely, klávesy, hesla, `mailto:`, délku psaní a prvky mimo aktuální tabulku.
- **SSE streaming.** OpenAI-compatible provider skutečně streamuje delty ([providers.rs](../crates/pilot-brain/src/providers.rs)); server dispatchuje každý řádek zvlášť ([server.rs](../crates/pilot-brain/src/server.rs)).
- **Instant příkazy.** `pilot-core/src/instant.rs` umí scroll, další/předchozí kartu, zoom, `press`, klik na souřadnice, `type`, `open`, česky i anglicky, konzervativně.
- **Element table.** `pilot-windows/src/executor/uia.rs` čte foreground okno, max 70 prvků, hloubka 7, max 600 uzlů, soft limit 1,4 s / hard 1,65 s; ukládá runtime id, kontrolu typu a password flag; před akcí strom znovu projde a ověří identitu. Prvky přesouvá do souřadnic zachyceného monitoru.
- **Overlaye a stop.** CHIP, Listening, Control frame, Confirm bar jsou click-through a neberou fokus; `StopWatcher` je `WH_KEYBOARD_LL` hook na dvojí Esc do 1 s.

Kde jsou dnes brzdy a rizika:

1. **OpenCode provider není streamovaný.** Vision cesta polluje `/api/session/{id}/message` po 150 ms a čeká na `time.completed`/`finish`, takže vrátí celý text najednou ([providers.rs](../crates/pilot-brain/src/providers.rs)). Řádkový stream funguje jen u OpenAI-compatible SSE, ne u výchozí OpenCode cesty.
2. **Pozorování blokuje každý řádek.** Server posílá každý řádek jako samostatné `Commands` (vec o jednom příkazu). Klient po každém `Commands`, který něco vykonal, čeká 400 ms `paint_settle_ms`, pak dělá capture a UIA snapshot a pošle `Frames` + `Elements` ([session.rs](../crates/pilot-client/src/session.rs)). Streamované řádky se tím serializují: další řádek se nevykoná, dokud nedoběhne screenshot a UIA. U `open` je navíc čekání až 650 ms na nové foreground okno + 550 ms před screenshotem; UIA snapshot sám může trvat až 1,65 s.
3. **Částečné přepisy jsou jen pro oči.** `voice_runtime.rs` posílá partials do overlaye a eventu `transcript` (každých ~400 ms), ale mozku je neposílá. Úkol vzniká až z finálního přepisu po tichu; během úkolu jdou do mozku jen finální follow-upy (`UserFollowUp`), které mozek zařadí až do dalšího plánovacího kola. `MAX_TURN` je 32 s a žádný `intent_complete` neexistuje.
4. **Rozhodovací model je jen typ.** `Decider` a `HeuristicDecider` v `pilot-core` jsou synchronní a mimo unit testy je nikdo nevolá. Gate je čistě pravidlový; neběží souběžně s tokem modelu, neumí se zeptat na `step_done`/`stale_plan` a nemá modelový rizikový skór.
5. **UIA je jen foreground a Background není skutečný.** `snapshot_foreground()` čte `GetForegroundWindow`; `private_app` se u `WindowsExecutor` používá jen v textu chyby. V `Background` se povolí jen elementové příkazy, ale `type #N` po neúspěšném `ValuePattern` udělá `SetFocus` + `SendInput` ([uia.rs](../crates/pilot-windows/src/executor/uia.rs), [win.rs](../crates/pilot-windows/src/executor/win.rs)). Tray runtime přitom pro autonomii > 0 volí rovnou `Drive`; `Background` v hlasové smyčce nepoužívá.
6. **Stop není okamžitý a chybí takeover.** `StopWatcher` sleduje jen klávesnici, runtime ho polluje po 80 ms. Executor je synchronní: `type_text` posílá dávky po 64 INPUT událostech bez kontroly stopu, drag má 12 kroků s 15 ms spánkem. Během této doby nelze úkol přerušit; `release_all()` proběhne až po skončení futures. Tlačítko Stop na overlayi je během práce ignorované (nejdřív Pause). Hook nevidí elevated okna.
7. **Prohlížeč spoléhá na prompt a MCP browse.** Když MCP není k dispozici, Pilot řeší web přes screenshot + UIA + `inspect` výřez; prompt už varuje, že UIA často obsahuje jen taby/okna, a zakazuje slepé klikání na lištu karet. Chybí CDP/extension most s ověřením `visibilityState` a fokusu karty. Capture je GDI celého jednoho monitoru v nativním rozlišení (JPEG q70), bez downscale a bez change-gatingu.

## 5. Doporučení pro Pilot (prioritizovaně)

### P0 — udělat hned

**P0.1 Skutečný řádkový streaming bez blokujícího pozorování.**

- Zavést streamovanou cestu i pro OpenCode (stream endpoint / SSE, případně použít OpenAI-compatible SSE jako primární), jinak zůstane řádkový stream jen na papíře.
- V `ClientSession` neřešit screenshot/UIA uvnitř smyčky příkazů synchronně. Příkazy přijímat průběžně, ale `Frames`/`Elements` posílat z debouncovaného observeru (např. po 150–250 ms od posledního vstupu nebo po změně obrazu), případně před dalším rizikovým nebo souřadnicovým příkazem. 400 ms pevný spánek zrušit nebo přesunout mimo hot path.
- Do `StreamAssembler`/`TurnProcessor` přidat offset/attempt a `StreamGuard`-like ochranu proti duplicitám, přeházení a restartu; poslední neúplný řádek po limitu tokenů zahodit.
- Per-turn limit řádků (např. 6–8) a pravidlo „po změně obrazovky počkej na nový frame“ řešit na úrovni plánovače, ne synchronním blokováním celého klienta.

**P0.2 Okamžitý stop, takeover a cancellable executor.**

- Zavést `CancelToken` (atomic + event) sdílený do `WindowsExecutor`; kontrolovat ho před každým `SendInput`, uvnitř psaní po malých dávkách (1–8 znaků / ≤ 20–50 ms), v drag krocích, ve `wait` a před každým řádkem. Při zrušení nejdřív uvolnit držené klávesy a tlačítka, pak vrátit chybu `cancelled`.
- `StopWatcher` už sleduje klávesnici (`WH_KEYBOARD_LL`); doplnit `WH_MOUSE_LL` pro pohyb a klik myši a v Drive vyhodnocovat obojí jako takeover. Syntetické eventy ignorovat podle `INJECTED_EXTRA_INFO`/`LLKHF_INJECTED`. V Drive takeover řešit před každou další akcí i uprostřed ní.
- Stop na overlayi během práce musí opravdu zastavit (Pause nechat jako samostatnou akci). Při stopu poslat `ClientToBrain::Stop`, abortnout lokální task a uvolnit vstupy okamžitě; disconnect mozku ponechat jako záložní cestu.
- Před každým Drive vstupem ověřit, že foreground okno patří cíli (v Private/Background vynutit); při změně fokusu akci odmítnout, ne poslat klávesy jinam.

**P0.3 Časné spuštění z částečného přepisu a early STT.**

- Oddělit zobrazování partials od rozhodování. Po ≥ 4 slovech a nejvýš 2–4× za sekundu poslat partial rozhodovacímu modelu s otázkami `addressed_to_agent` a `intent_complete` (timeout ~400–600 ms). Když obojí ≥ ~0,7, založit „provisional“ úkol.
- Finální přepis musí provisional úkol upravit: stejný text → potvrdit; rozšíření → doplnit kontext; změna cíle → starý úkol zrušit a založit nový (generace úkolu). Nevratné akce (send/delete/pay) nesmí začít dřív než z finálního textu nebo bez potvrzení.
- Slovo „stop“/„zastav“ vyhodnotit lokálně a okamžitě, bez čekání na rozhodovací model.
- Přidat early STT v pauze před uvolněním PTT / před koncem VAD (obdoba `EarlyTranscriber`), aby se finální přepis nečekal až po tichu.
- Během běžícího úkolu posílat partials jako „měkké“ follow-upy jen po stejné kontrole adresovanosti; finální follow-up nechat jako korekci. Zvážit frontu jen pro poslední adresovaný follow-up, ne slepé řazení všech.

**P0.4 Napojit typovaný rozhodovací model.**

- `Decider` udělat `async`, přidat varianty otázek `intent_complete`, `stale_plan`, `step_done` (s framem) a `risk` (score); implementovat OpenAI-compatible structured output (JSON schema / `response_format`) a lokální heuristiku jako fallback.
- Malformed/nevalidní odpověď = fail-closed (potvrzení), timeout = fail-closed; odpověď bez skóre rizika nesmí být „schváleno“. Rizikový dotaz pouštět souběžně s příjmem dalších řádků a před dispatchem jen dokončit.
- Zavést rychlou lokální cestu pro bezpečné elementové psaní do obyčejného pole (bez modelu), modelové riziko nechat na souřadnicové kliky, Enter, dialogy a nejasné cíle.
- Měřit zvlášť: přesnost `addressed`/`intent_complete` proti finálnímu přepisu, latenci decision backendu, podíl potvrzení a falešných zamítnutí.

### P1 — důležité pro robustnost a Windows

**P1.5 Skutečný Background/Private mode vázaný na aplikaci.**

- Zavést bind na `HWND` + PID + čas vytvoření procesu (ne jen jméno `.exe`), přes který se dělají snapshoty, UIA akce i kontrola fokusu. `private_app` nesmí být jen text v chybě.
- V Background používat jen patterny a zprávy cílovému oknu; když `ValuePattern` selže, vrátit `ax_focus_failed`, nikoli spadnout na `SetFocus` + `SendInput`. Do UI dát jasný indikátor, že Background nefunguje pro danou aplikaci, a nabídnout Drive.
- Tray runtime nemá pro autonomii > 0 automaticky znamenat Drive. Režim nechat explicitní volbou (nebo odvodit z typu akce), s consent obrazovkou pro Drive.
- Zvážit, co nejde bezpečně v Background: globální zkratky, `alt+tab`/`win`, `ctrl+w`, psaní do neznámého fokusu, souborové dragy. Pro ně vyžadovat Drive.

**P1.6 Element table v2 a efektivnější UIA.**

- Do snapshotu přidat, které patterny prvek reálně podporuje (`Invoke`, `Value`, `Toggle`, `SelectionItem`, `ExpandCollapse`), enabled/focusable/offscreen, roli a případně hodnotu jen u nechráněných polí; model tak nedostane `type #N` na pole, které nejde zapsat.
- Nesnímat strom dvakrát (snapshot + re-walk při každé akci). Udržet mapu runtime id → slabý odkaz / index a při akci ověřit jen cílový prvek; u velkých oken stránkovat nebo filtrovat.
- Doplnit priority pro otevřené menu/dialog/popover a deduplikaci; čísla prvků držet stabilní v rámci sezení, dokud se strom nezmění. Předávání `#N` mezi obrazovkami řešit verzí tabulky; při změně verze staré `#N` odmítnout s jasným kódem (`stale_table`).

**P1.7 Browser lane s řízením fokusu a viditelnosti.**

- Pro web použít primárně browser extension/CDP most (existující browse MCP je dobrý start), který pracuje v uživatelově profilu a ověří `document.visibilityState` a `document.hasFocus()`. Před DOM akcí kartu aktivovat (`Target.activateTarget` / `Page.bringToFront`), ne jen připojit.
- Nepředpokládat, že background karta běží: práci na pozadí (čekání na načtení, JS) neřešit bez aktivní karty; pro screenshot použít aktivní viditelnou kartu, jinak uživatele vyzvat k přepnutí.
- Zachovat GUI fallback pro 2FA, PIN, systémové dialogy a stránky, které CDP/extension nevidí. Před odesláním ve webovém formuláři aplikovat stejný gate a potvrzení jako na nativní tlačítko.
- Do promptu dát tvrdé pravidlo: pokud web nejde přes browser lane, neklikat naslepo na kartovou lištu; použít `ctrl+l`, URL a ověření novým screenshotem.

**P1.8 Pozorování řízené změnou a ochrana proti starému framu.**

- Capture zmenšit na rozumné maximum (např. delší strana 1280–1920 px podle modelu), change-gating (hash/thumbnail), timestamp a frame id; neposílat identické framy.
- Po akci čekat na nový frame od klienta, ale s timeoutem a pravidlem „frame starší než ~1–2 s = pauza/stop, nikdy na něm neplánovat akci“ (Freefall při podržení framu > ~2 s zastaví a pojmenuje příčinu).
- Sledovat šest fází: observe → transport → inference (first token) → dispatch → app response → feedback. Do traceru přidat `frame_id`, `batch`, `paint_settle_ms`, `uia_ms`, `decision_ms` a měřit p50/p95.

### P2 — až po P0/P1

**P2.9 Limity, opakování a evaluace.**

- Per-task budget akcí/času, opakování stejného příkazu, zastavení po zamítnutém řádku, detekce zaseknutí a návrat k plánovači s chybou. Držet `wait` cap a max řádků; po `done` s příslibem dalšího kola pokračovat jen po novém pohledu.
- Testovací inventář: fixture Win32 app (UIA patterny, fokus, modalita), reálný Chrome s více kartami, simulace pomalého UIA provideru, dvojí Esc / pohyb myši během dragu a psaní, timeout potvrzení. Měřit: čas od prvního řádku k akci, čas stopu, čas od konce řeči k první akci, podíl zbytečných kliků.

**P2.10 Volitelný průběžný motor později.**

- Teprve když P0/P1 dobudou stabilní, zvážit lokální „motorovou“ linku (styl OpenSkydive či Dexter) pro pohyblivé cíle, dragy a hry: 5 Hz frame → malý model → krátké řezy vstupu. Vyžaduje GPU, vlastní trénink/ověření a přepis bezpečnostního modelu; není to první krok pro Pilot na Windows.

## 6. Cílový tok Pilota (návrh)

```text
mikrofon → VAD + průběžné STT
  ├─ partial (≥4 slova, 2–4×/s) → Decider(addressed? intent_complete?) ─┐
  │        ≥ práh → provisional task (id + generace)                   │
  └─ final → potvrzení/oprava/zrušení provisional tasku ←──────────────┘

plánovač (SSE, řádky) → StreamGuard → parser → gate
  ├─ riziko: lokální pravidla + Decider(risk) souběžně s tokem
  ├─ potvrzení: UI (timeout = ne)
  └─ řádky → executor s CancelTokenem → výsledek okamžitě

observer (oddělený, debounced/change-gated)
  └─ frame + element table + timestamp → další tah plánovače

kdykoliv: Esc Esc / Stop / pohyb myši (Drive) → CancelToken → uvolnit vstupy → Stop mozku
```

## 7. Závěr a top 5 pro Pilot

1. **Oddělit řádkové provádění od pozorování** a dodat skutečný streaming i pro OpenCode; zrušit 400 ms blokující settle mezi řádky, přidat StreamGuard a limity.
2. **Okamžitý, kooperativní stop a takeover** přes `CancelToken` v executoru, hook i na myš, uvolnění držených vstupů a funkční Stop během práce.
3. **Využít partials k předčasnému spuštění** přes rozhodovací model (`addressed` + `intent_complete`), s finální korekcí, ochranou nevratných akcí a early STT.
4. **Zapojit typovaný rozhodovací model fail-closed** pro riziko, hotový krok a zastaralý plán; riziko počítat souběžně se streamem.
5. **Udělat Background/Private skutečně vázaný na aplikaci** (UIA bez krádeže fokusu) a pro web přidat browser lane s aktivací karty a kontrolou viditelnosti.

## Zdroje

- OpenAI: [Meet Skydive](https://openai.com/index/meet-skydive/), [Using Skydive](https://help.openai.com/en/articles/20001745-using-skydive-on-mac-and-windows)
- Freefall: [README](https://github.com/walidboulanouar/freefall), [protocol](https://github.com/walidboulanouar/freefall/blob/main/protocol/README.md), [stream_guard.py](https://github.com/walidboulanouar/freefall/blob/main/src/freefall/brain/stream_guard.py), [voice.py](https://github.com/walidboulanouar/freefall/blob/main/src/freefall/audio/voice.py), [early.py](https://github.com/walidboulanouar/freefall/blob/main/src/freefall/audio/early.py), [decide/base.py](https://github.com/walidboulanouar/freefall/blob/main/src/freefall/decide/base.py), [safety/gate.py](https://github.com/walidboulanouar/freefall/blob/main/src/freefall/safety/gate.py), [instant.py](https://github.com/walidboulanouar/freefall/blob/main/src/freefall/instant.py), [Windows client](https://github.com/walidboulanouar/freefall/blob/main/clients/windows/README.md), [v0.3.0 release notes](https://github.com/walidboulanouar/freefall/blob/main/docs/release-notes/v0.3.0.md), [issue #135](https://github.com/walidboulanouar/freefall/issues/135), [issue #747](https://github.com/walidboulanouar/freefall/issues/747), [issue #2112](https://github.com/walidboulanouar/freefall/issues/2112), [issue #959](https://github.com/walidboulanouar/freefall/issues/959)
- Approximate Labs: [OpenSkydive](https://github.com/approximatelabs/OpenSkydive), [motor protocol](https://github.com/approximatelabs/OpenSkydive/blob/main/docs/PROTOCOL.md), [affordance runtime](https://github.com/approximatelabs/OpenSkydive/blob/main/affordance/README.md), [disambiguation](https://openskydive.ai/for-ai/disambiguation.md)
- DeskDive: [repo](https://github.com/lymvista/DeskDive), [architecture](https://github.com/lymvista/DeskDive/blob/main/docs/architecture.md), [macOS notes](https://github.com/lymvista/DeskDive/blob/main/docs/macos.md)
- NanoSkydive: [repo](https://github.com/TianyuCodings/NanoSkydive), [nano.py](https://github.com/TianyuCodings/NanoSkydive/blob/main/nano.py), [desktop.py](https://github.com/TianyuCodings/NanoSkydive/blob/main/desktop.py)
- Anil-matcha: [open-skydive](https://github.com/anil-matcha/open-skydive)
- Chromium / web: [Windows UIA support](https://developer.chrome.com/blog/windows-uia-support-update), [accessibility performance](https://developer.chrome.com/blog/chromium-accessibility-performance), [occlusion tracking](https://chromium.googlesource.com/chromium/src/+/lkgr/docs/windows_native_window_occlusion_tracking.md), [accessibility only for shown tabs](https://github.com/chromium/chromium/commit/92d069b4311d47b19a65d9e80c829f64b317971c), [CDP Target.activateTarget](https://chromedevtools.github.io/devtools-protocol/tot/Target/#method-activateTarget), [CDP Page.bringToFront](https://chromedevtools.github.io/devtools-protocol/tot/Page/#method-bringToFront), [Page Visibility API](https://developer.mozilla.org/en-US/docs/Web/API/Page_Visibility_API)
- Pilot: [core](../crates/pilot-core/src/lib.rs), [brain server](../crates/pilot-brain/src/server.rs), [providers](../crates/pilot-brain/src/providers.rs), [prompt](../crates/pilot-brain/src/prompt.rs), [client session](../crates/pilot-client/src/session.rs), [executor win](../crates/pilot-windows/src/executor/win.rs), [UIA](../crates/pilot-windows/src/executor/uia.rs), [stop watcher](../crates/pilot-windows/src/stop/win.rs), [voice runtime](../apps/desktop/src-tauri/src/voice_runtime.rs)
