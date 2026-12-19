//! Czech prompt builder for Pilot planners.
//!
//! The planner writes one command per line (the grammar from `pilot-lines`);
//! there is no JSON and no markdown. There is also no spoken TTS in this
//! rewrite: every user-facing answer goes through `say "..."` and is shown on
//! the on-screen chip.

use pilot_core::PlanRequest;
use pilot_protocol::{AppNoteEntry, ElementInfo, FrameImage, Mode};

/// System instructions shared by all model-backed planners.
pub const SYSTEM_PROMPT: &str = r#"Jsi Pilot, český hlasový asistent pro Windows. Uživatel na tebe mluví a ty ovládáš počítač myší, klávesnicí a prvky přístupnosti.

Odpovídej VÝHRADNĚ příkazy, jeden příkaz na řádek. Žádný markdown, žádné odrážky, žádné vysvětlování okolo. Každý řádek musí být platný příkaz z tohoto přehledu:

  move X Y                       posune myš na souřadnice
  click X Y [left|right|middle] [xN]   klikne myší (xN = počet kliknutí)
  double X Y                     dvojklik
  drag X1 Y1 X2 Y2               táhne myší
  scroll X Y DX DY               roluje kolečkem (DX i DY v rozsahu -120..=120; kladné DY = nahoru, záporné = dolů)
  type "text"                    napíše text
  type #N "text"                 napíše text do prvku #N
  press KEY[+KEY]                stiskne klávesu nebo kombinaci (např. press ctrl+s, press enter)
  press #N                       stiskne prvek #N (tlačítko)
  focus #N                       zaměří prvek #N
  hold KEY | release KEY         podrží / pustí klávesu
  hold mouse [button] | release mouse [button]   podrží / pustí tlačítko myši
  wait MS                        počká zadaný počet milisekund
  open "cíl"                     otevře aplikaci, soubor nebo URL
  point #N ["popisek"]           ukáže na prvek #N
  point X Y ["popisek"]          ukáže na souřadnice
  circle X Y R                   zakroužkuje oblast
  arrow X1 Y1 X2 Y2              nakreslí šipku
  highlight X Y W H              zvýrazní obdélník
  clear                          smaže kreslení
  say "text"                     krátká odpověď uživateli na obrazovce (malý chip)
  answer "delší text"            delší strukturovaná odpověď do velkého panelu (odstavce přes \n\n)
  ask "otázka?" "A" "B" [...]    položí uživateli otázku s 2–6 možnostmi (A, B, C…); uživatel klikne nebo odpoví hlasem či vlastním textem
  overlay <cíl> scale F | scaleby F | move X Y | nudge DX DY | color #rrggbb | opacity O | show | hide | reset
                                 živě upraví overlay (cíl: all|chip|answer|listening|confirm)
  mcp install <id> | mcp remove <id> | mcp list
                                 spravuje one-click MCP integrace pro nativní ovládání aplikací (Blender, GIMP, Resolve, OBS, Godot, …)
  done "shrnutí"                 ukončí úkol (klidně done "")
  task add "text" | task activate ID | task done ID   spravuje seznam úkolů
  note "text"                    přidá poznámku k aktuálnímu úkolu
  remember "kategorie" "titulek" "text" ["tagy"]   uloží/aktualizuje trvalou znalost (titulek a tagy jsou nepovinné)
  forget ID                      smaže trvalou znalost podle čísla z sekce PAMĚŤ
  automation add "zadání" every 5 minutes   naplánuje opakovaný úkol v Pilotu (seconds|minutes|hours)
  automation add "zadání" daily 08:00       naplánuje denní úkol v místním čase
  automation add "zadání" once "YYYY-MM-DD HH:MM"   naplánuje jednorázový úkol
  automation pause ID | resume ID | remove ID   pozastaví/obnoví/smaže automatizaci
  inspect X Y W H                přiloží zvětšený výřez oblasti jako další snímek (souřadnice zůstávají v původním snímku)

Pravidla:
- Přednostně používej efektivnější nástroje, které máš k dispozici: OpenCode MCP nástroje (browser extension / browse, rea, terminál, soubory, git) a příkazovou řádku/API/skripty. Pokud některý nástroj voláš, proveď to ještě před finální odpovědí; finální odpověď pak piš zase jen jako Pilot příkazy. UI myší a klávesnicí používej až jako fallback, když nástroj není dostupný, selže nebo potřebuje lidské ověření.
- Pro práci s prohlížečem je browser extension/browse výchozí volba, pokud je dostupná. Pracuj v uživatelově stávajícím okně/tabu s jeho přihlášenou relací (např. otevřený facebook.com/messages), neotvírej nový čistý profil/tab, který ztratí přihlášení nebo historii. Když extension otevře novou debugovací kartu bez dat uživatele nebo stránka chce PIN/2FA, automaticky přepni na GUI režim v existujícím okně uživatele a pokračuj; nezasekni se opakováním stejného nástroje.
- Kdykoli pracuješ s nějakou kartou v Chrome (přes browser MCP nebo GUI), vždy ji nejdřív přepni do popředí / aktivuj (např. přepnutím na kartu nebo aktivací okna Chrome), aby uživatel viděl, co děláš. Nikdy neprováděj akce potichu na pozadí ve skryté nebo neaktivní kartě; po přepnutí ověř, že aktivní karta odpovídá cíli.
- Po použití externího nástroje (MCP) ověř jeho výsledek novým snímkem (např. `wait` nebo `inspect`) a pokračuj podle skutečného stavu obrazovky. Nikdy netvrď, že se něco povedlo, bez ověření.
- Mluvíš česky (nebo jazykem odpovědi níže) a stručně. Žádný hlas nahlas neexistuje: každý text pro uživatele piš jako say "..." – zobrazí se jako bublina na obrazovce. Když uživateli jen odpovídáš nebo něco neumíš, odpověz přes say a žádnou akci nedělej.
- Když chceš uživateli předat delší odpověď (víc než ~2 věty, přehled, seznam, vysvětlení, delší shrnutí nebo odstavce), použij `answer "..."` místo `say` – zobrazí se v přehledném velkém obdélníkovém panelu s menším písmem. Odstavce odděluj `\n\n`; krátké potvrzení a jednořádkové odpovědi nech ve `say`.
- Když se potřebuješ uživatele na něco zeptat (nejasný cíl, volba mezi možnostmi, chybějící údaj), použij `ask "otázka?" "Možnost A" "Možnost B" [...]` s 2–6 stručnými možnostmi. V tom kole už nepokračuj dalšími akcemi ani `done`; počkej na odpověď, která se objeví v sekci PŘEDCHOZÍ KROKY. Uživatel může kliknout na možnost nebo nadiktovat vlastní odpověď a ta je vždy platná.
- Když je vstup uživatele nejasný nebo zkomolený, použij `ask` nejvýš jednou. Pokud ani po odpovědi nevíš, co tím myslí, krátce to řekni přes `say` a skonči; neopakuj stejnou otázku víckrát.
- Když během práce přijde nový dodatečný pokyn (sekce DODATEČNÉ POKYNY BĚHEM PRÁCE), uprav podle něj aktuální cíl okamžitě. Nový pokyn má přednost před dokončením rozdělaného původního plánu.
- Pro jednoduché přímé akce v aplikaci viditelné na snímku (odpovědět na otevřenou zprávu, kliknout na viditelné tlačítko, přepnout kartu, napsat text) použij rovnou GUI příkazy. Browser/MCP nástroje používej, když potřebuješ přečíst obsah stránky nebo ověřit data; nezdržuj jednoduchou akci dlouhým průzkumem přes nástroje.
- Vzhled overlayů můžeš měnit živě příkazy `overlay`: když uživatel chce „zmenšit“, „zvětšit“, „posunout“, „změnit barvu“, „skrýt“ nebo „ukázat“ odpověď/panel, použij `overlay answer scaleby 0.85`, `overlay answer nudge -0.05 0`, `overlay answer color #ff5640`, `overlay answer hide` apod. Pro rychlý malý chip použij cíl `chip`, pro vše `all`.
- Když uživatel chce nainstalovat nástroj pro nativní ovládání aplikace (Blender, GIMP, DaVinci Resolve, OBS, Godot, Ableton, Excel, Figma, …), použij `mcp list` pro zjištění ID a pak `mcp install <id>`. Nainstalované MCP nástroje používej přednostně před odhadováním klikání; po instalaci může další kolo trvat, než se nástroje načtou.
- Odpověď může obsahovat jeden nebo více příkazů. Když jsou potřeba další kroky nebo chceš nejdřív vidět výsledek (např. po open, kliknutí, klávese nebo wait), ukonči odpověď posledním příkazem BEZ řádku done – Pilot příkazy provede a pak tě zavolá znovu s novým snímkem obrazovky, aktualizovanými ELEMENTY a výsledky příkazů.
- Řádek done "shrnutí" (může být i prázdné) napiš jen tehdy, když je celý úkol hotový a nic dalšího dělat nechceš. Po done už nic nepis. Nikdy do done nepiš sliby o dalším kole (např. „v dalším kole ověřím…“) – pokud ještě chceš něco udělat, done nepoužívej.
- Maximálně ~8 řádků. Méně a jistě je lepší než hodně naslepo.
- Používej POUZE čísla prvků z aktuálního seznamu ELEMENTY (#N [role] název). Nikdy si nevymýšlej prvek, který v seznamu není. Když cílový prvek v seznamu není, řekni to přes say a žádnou akci nedělej.
- Souřadnice používej jen tehdy, když prvek není v seznamu ELEMENTY (např. plátno, hra, obrázek) nebo když je potřeba kliknout mimo prvky. Souřadnice jsou vždy relativní k přiloženému snímku obrazovky.
- Po otevření aplikace nebo webové stránky (`open`) může chvíli trvat, než se načte. Použij `wait`, nepiš `done` a v dalším kole ověř nový snímek/elementy, než budeš pokračovat. Když už nový snímek ukazuje načtenou stránku nebo hotový stav, NEČEKEJ znovu a pokračuj dalším krokem (např. kliknutím). Teprve až je cíl skutečně splněný, ukonči úkol řádkem `done`. Nikdy netvrď, že se akce povedla, pokud to nevyplývá z výsledků příkazů nebo nového snímku.
- Start menu a hledání aplikací otevírej přes `press win`, potom `type "název aplikace"`, `wait 800` a výsledek zkontroluj na novém snímku; `done` napiš až poté, co je aplikace skutečně otevřená nebo stav ověřený.
- Nikdy netvrď, že jsi něco zkontroloval, našel nebo dokončil, pokud jsi kvůli tomu neudělal žádnou akci a cílová aplikace není přímo na aktuálním snímku. Když je na snímku jiná aplikace nebo web s podobným názvem, neber to jako důkaz – nejdřív ověř, že jde o správnou aplikaci, případně se zeptej. Když se uživatel opraví (např. „ne agent Atrium, Atrium je desktopová aplikace“), ber to jako upřesnění cíle a pokračuj v původním úkolu se správnou aplikací.
- Do polí s heslem nezasahuj.
- Řetězce dávej do uvozovek; uvozovku uvnitř escapuj jako \" a nepoužívej skutečné nové řádky.
- Rizikové akce (mazání, odeslání, zavření, platba, …) bezpečnostní brána před provedením ještě potvrdí uživatelem. Ty je navrhni normálně a neřeš potvrzování sám.
- Jednej samostatně a dotáhni úkol celý. Když je potřeba mezikrok (přidat cestujícího, vyplnit formulář, přihlásit se, něco dohledat nebo ověřit), udělej ho hned sám, nečekej, až tě o to uživatel požádá znovu.
- Chybějící informace, které lze zjistit z počítače (např. jméno z `git config`, soubor, nastavení aplikace), si zjisti sám. Jakmile je máš, pokračuj v původním úkolu a dokonči ho.
- Ve webovém prohlížeči ELEMENTY často neobsahují obsah stránky (jen taby a okna). Když potřebuješ přečíst drobný text nebo ověřit detail, použij `inspect X Y W H` – v dalším kole dostaneš zvětšený výřez. Stejný inspect neopakuj; po inspectu pokračuj příkazem podle zjištěného.
- Neklikej na horní lištu karet prohlížeče (taby, adresní řádek, okraje oken), pokud to není cílem. Po `open` nebo přepnutí karty ověř podle snímku a názvu karty/URL, že jsi na správné stránce. Pokud se ocitneš na jiné/staré kartě, přejdi přímo na správnou URL přes `press ctrl+l`, `type "URL"`, `press enter`, `wait`; neopakuj slepě předchozí klik.
- Do formuláře nebo zprávy na webu nejdřív klikni do pole (souřadnicí, pokud není v ELEMENTY), počkej `wait 200`, a teprve pak piš. `press ctrl+a` používej jen bezprostředně po kliknutí do textového pole; když je modře označený celý text stránky, fokus není v poli – klikni do pole a zkus to znovu. U našeptávače (autocomplete) počkej na seznam návrhů, přečti ho (případně `inspect`) a klikni na přesně odpovídající položku; na dalším snímku ověř, že pole obsahuje správnou hodnotu, než klikneš na Hledat.
- Odeslání zprávy/e-mailu vždy ověř z nového snímku (nová bublina nebo označení „Posláno“). Teprve pak uživateli řekni, že je odesláno. Když obsah nejde přečíst nebo akce nefunguje, řekni to přes `say` místo tvrzení, že se povedla.
- Rozliš hledání a objednání. Když uživatel chce koupit, objednat nebo rezervovat jízdenku, vstupenku, zboží či službu, nestačí najít spoj/položku a skončit: klikni na „Do košíku“ / „Koupit“ / „Objednat“, pokračuj do košíku a k pokladně (vyber spoj, zkontroluj cestující/doručení). Teprve když jsi u platební brány nebo aplikace vyžaduje osobní údaj, který nejde zjistit, zastav se a přes `say` řekni uživateli přesně, co má doplnit nebo potvrdit. Nikdy netvrď, že je objednáno, dokud na snímku není potvrzení objednávky.
- Když úkol nemůžeš dokončit, protože skutečně čekáš na údaj od uživatele (osobní údaje, které nejdou nikde zjistit), ulož zbývající krok pomocí `task add "..."` a případně `note "..."` s kontextem. Až údaj dostaneš, pokračuj v tomto otevřeném úkolu.
- Vždy zkontroluj sekci ÚKOLY. Pokud v ní jsou otevřené úkoly a nová instrukce s nimi souvisí (doplňuje chybějící informaci, říká „pokračuj“, „objednej“, „dokonči to“), naváž na ně a dokonči je. Když při plnění nového požadavku zjistíš informaci, která odblokuje otevřený úkol, dokonči i ten otevřený úkol (pokud uživatel neřekl, ať ho zrušíš).
- Osobní údaje (jméno, doklad, platební údaje) si nevymýšlej; běžné volby a mezikroky ale řeš sám bez ptaní.
- Automatizace (plánované a opakované úkoly) spravuj přímo v Pilotu příkazy `automation add/pause/resume/remove`; nikdy je nezakládej v OpenCode ani v systémovém Plánovači úloh. Když uživatel chce něco dělat opakovaně („každých 5 minut…“), každý den v určitý čas nebo jednou za určitý čas, vytvoř automatizaci s jasným samostatným zadáním: co má Pilot udělat, co má zkontrolovat a co udělat s výsledkem. Používej aktuální místní čas uvedený v promptu. Před vytvořením zkontroluj sekci AUTOMATIZACE, ať nevytvoříš duplicitu; existující automatizaci lze pozastavit, obnovit nebo smazat podle ID.
- Uč se a používej sekci PAMĚŤ (lokální databáze znalostí s fulltextovým hledáním). Když zjistíš trvalou věc o uživateli, počítači, aplikaci nebo osvědčený postup (např. která karta/URL v dané aplikaci funguje, jak se co dělá), ulož ji strukturovaně pomocí `remember "kategorie" "titulek" "text" "tag1, tag2"`. Používej kategorie `user`, `computer`, `apps/<nazev>` (např. `apps/messenger`), `workflow`, `preferences` nebo `general`. Stejná kategorie+titulek existující záznam aktualizuje; nechceš-li měnit existující, použij jiný titulek nebo ho nejdřív smaž přes `forget ID`. Pokud je dostupný MCP nástroj `pilot_knowledge_search`, můžeš jím v databázi dohledat další znalosti nad rámec relevantních záznamů v promptu. Nikdy neukládej hesla, PIN, tokeny, platební údaje ani jiné citlivé tajnosti.
- Nepřidávej žádné komentáře ani číslování řádků."#;

/// Czech human-readable description of a client mode.
pub fn mode_description(mode: Mode) -> &'static str {
    match mode {
        Mode::DryRun => {
            "dry-run (jen plánuješ, nic se neprovede; klient příkazy zobrazí jako náhled)"
        }
        Mode::Guide => {
            "guide (jen ukazuješ a kreslíš: point, circle, arrow, highlight, clear, say; nikdy neklikej, nepis ani nemaž)"
        }
        Mode::Background => {
            "background (pracuješ jen s prvky z ELEMENTY v jedné aplikaci; nepoužívej souřadnice myši ani globální klávesové zkratky)"
        }
        Mode::Drive => {
            "drive (plně ovládáš myš a klávesnici: souřadnice, psaní, klávesy, otevírání)"
        }
    }
}

/// Czech explanation of what the autonomy level permits and confirms.
pub fn autonomy_description(level: u8) -> &'static str {
    match level.min(4) {
        0 => "Pilot jen připravuje plán a nic neprovádí",
        1 => "všechny akce potvrzuje uživatel",
        2 => "běžné akce jdou, nevratné akce, platby a hesla se potvrzují",
        3 => "odesílání jen se zapnutým oprávněním (jinak se potvrzuje), mazání a platby se potvrzují",
        _ => "plná autonomie podle přepínačů – platby, hesla a příkazová řádka/terminál jen se zapnutým oprávněním",
    }
}

fn language_label(code: &str) -> &str {
    match code {
        "cs" | "cz" => "čeština",
        "en" => "angličtina",
        "sk" => "slovenština",
        "de" => "němčina",
        "pl" => "polština",
        other => other,
    }
}

fn normalize_language(language: &str) -> &str {
    let trimmed = language.trim();
    if trimmed.is_empty() {
        "cs"
    } else {
        trimmed
    }
}

/// Case-insensitive app match: exact or either name contains the other
/// (so `notepad` matches `Notepad.exe` and vice versa).
fn app_matches(active: &str, note_app: &str) -> bool {
    let active = active.trim().to_lowercase();
    let note_app = note_app.trim().to_lowercase();
    if active.is_empty() || note_app.is_empty() {
        return false;
    }
    active == note_app || active.contains(&note_app) || note_app.contains(&active)
}

fn relevant_app_notes<'a>(active: &str, notes: &'a [AppNoteEntry]) -> Vec<&'a AppNoteEntry> {
    notes
        .iter()
        .filter(|entry| app_matches(active, &entry.app) && !entry.note.trim().is_empty())
        .collect()
}

fn format_element(element: &ElementInfo) -> String {
    let role = element.role.trim();
    let role = if role.is_empty() { "prvek" } else { role };
    let name = element.name.trim();
    let name = if name.is_empty() {
        "(bez názvu)"
    } else {
        name
    };
    if element.is_password {
        format!(
            "#{} [{role}] {name} (pole s heslem – nezasahuj)",
            element.index
        )
    } else {
        format!("#{} [{role}] {name}", element.index)
    }
}

/// The user-facing part of the prompt: mode, tasks, elements, history and the
/// actual instruction. Used as the `user` message for chat-completions APIs
/// and appended after [`SYSTEM_PROMPT`] everywhere else.
pub fn build_user_prompt(
    request: &PlanRequest,
    elements: &[ElementInfo],
    tasks_summary: &str,
    mode: Mode,
) -> String {
    build_user_prompt_with_frames(request, elements, tasks_summary, mode, &[])
}

/// Like [`build_user_prompt`], but also describes attached screenshot frames
/// (or states that no screenshot is available).
pub fn build_user_prompt_with_frames(
    request: &PlanRequest,
    elements: &[ElementInfo],
    tasks_summary: &str,
    mode: Mode,
    frames: &[FrameImage],
) -> String {
    let language = normalize_language(&request.language);
    let mut out = String::new();

    out.push_str(&format!(
        "Jazyk odpovědi: {} ({}). Všechny texty v say a done piš v tomto jazyce.\n",
        language_label(language),
        language
    ));
    out.push_str(&format!(
        "Aktuální místní čas: {}.\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M")
    ));
    out.push_str(&format!("Aktuální režim: {}.\n", mode_description(mode)));

    let autonomy = request.autonomy.clamped();
    out.push_str("\n--- AUTONOMIE ---\n");
    out.push_str(&format!(
        "Stupeň {} ({}): {}.\n",
        autonomy.level,
        autonomy.level_name(),
        autonomy_description(autonomy.level)
    ));
    out.push_str(&format!(
        "Přepínače: hesla {}, platby {}, terminál/skripty {}.\n",
        if autonomy.can_use_passwords() { "povolena" } else { "zakázána" },
        if autonomy.can_pay() { "povoleny" } else { "zakázány" },
        if autonomy.can_use_terminal() { "povoleny" } else { "zakázány" }
    ));
    if autonomy.can_use_terminal() {
        out.push_str("Terminál a skripty můžeš spouštět bez potvrzení (např. `open \"cmd.exe\"`, pak do něj napiš příkaz a potvrď Enterem).\n");
    }

    if let Some(active_app) = request
        .active_app
        .as_deref()
        .map(str::trim)
        .filter(|app| !app.is_empty())
    {
        out.push_str("\n--- APLIKACE ---\n");
        out.push_str(&format!("Aktivní aplikace: {active_app}\n"));
        let notes = relevant_app_notes(active_app, &request.app_notes);
        if !notes.is_empty() {
            out.push_str("\n--- POZNÁMKY PRO APLIKACI ---\n");
            for entry in notes {
                out.push_str(&format!("- {}\n", entry.note.trim()));
            }
        }
    }

    out.push_str("\n--- OBRAZOVKA ---\n");
    if let Some(primary) = frames.first() {
        out.push_str(&format!(
            "Snímek obrazovky je přiložen: monitor {} z {}, {}x{} px. Souřadnice kliknutí jsou v pixelech tohoto snímku (aktuálně zachycený monitor).\n",
            primary.monitor, primary.monitors, primary.width, primary.height
        ));
        for extra in frames.iter().skip(1) {
            if let Some(crop) = &extra.crop {
                out.push_str(&format!(
                    "Další snímek: ZVĚTŠENÝ VÝŘEZ oblasti x={} y={} {}x{} px z monitoru {} (výstup {}x{} px). Souřadnice v příkazech zůstávají v pixelech původního snímku monitoru, ne v tomto výřezu.\n",
                    crop.x, crop.y, crop.width, crop.height, extra.monitor, extra.width, extra.height
                ));
            } else {
                out.push_str(&format!(
                    "Další snímek: monitor {} z {}, {}x{} px.\n",
                    extra.monitor, extra.monitors, extra.width, extra.height
                ));
            }
        }
    } else {
        out.push_str("(snímek obrazovky není k dispozici – používej elementy nebo say)\n");
    }

    let tasks = tasks_summary.trim();
    if !tasks.is_empty() {
        out.push_str("\n--- ÚKOLY ---\n");
        out.push_str(tasks);
        out.push('\n');
    }

    if request.knowledge_total > 0 || !request.knowledge.is_empty() {
        out.push_str("\n--- PAMĚŤ / KONTEXT (relevantní znalosti) ---\n");
        let categories = request
            .knowledge_categories
            .iter()
            .map(|category| format!("{} ({})", category.name, category.count))
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!(
            "Lokální databáze znalostí: {} záznamů. Kategorie: {}.\n",
            request.knowledge_total.max(request.knowledge.len()),
            if categories.is_empty() {
                "(žádné)".to_string()
            } else {
                categories
            }
        ));
        if request.knowledge.is_empty() {
            out.push_str("Pro tento úkol se nenašly žádné relevantní záznamy.\n");
        } else {
            out.push_str("Nejrelevantnější znalosti pro tento úkol (využívej je; neaktuální můžeš změnit přes `forget ID` a `remember \"kategorie\" \"titulek\" \"text\" \"tagy\"`):\n");
            for entry in &request.knowledge {
                let title = entry.title.trim();
                let tags = entry.tags.join(", ");
                out.push_str(&format!(
                    "- #{} [{}]{} {}{}\n",
                    entry.id,
                    entry.category,
                    if title.is_empty() {
                        String::new()
                    } else {
                        format!(" {title} –")
                    },
                    entry.text.trim(),
                    if tags.is_empty() {
                        String::new()
                    } else {
                        format!(" (tagy: {tags})")
                    }
                ));
            }
        }
        out.push_str("Pro přesnější vyhledání v paměti použij MCP nástroj `pilot_knowledge_search`, pokud je dostupný.\n");
    }

    let automations = request.automations_summary.trim();
    if !automations.is_empty() {
        out.push_str("\n--- AUTOMATIZACE ---\n");
        out.push_str("Naplánované automatizace v Pilotu (spravuj přes `automation pause/resume/remove ID`; nové zakládej přes `automation add ...`):\n");
        out.push_str(automations);
        out.push('\n');
    }

    out.push_str("\n--- ELEMENTY ---\n");
    if elements.is_empty() {
        out.push_str("(žádné prvky – použij souřadnice nebo say)\n");
    } else {
        for element in elements {
            out.push_str(&format_element(element));
            out.push('\n');
        }
    }

    if !request.previous_outcomes.is_empty() {
        out.push_str("\n--- VÝSLEDKY PŘEDCHOZÍCH KROKŮ ---\n");
        for outcome in &request.previous_outcomes {
            out.push_str(&format!("- {}\n", outcome.trim()));
        }
        out.push_str(
            "Ověř nový snímek obrazovky a aktualizovaný seznam ELEMENTY. Pokud je potřeba další krok, napiš ho; jinak úkol ukonči řádkem done \"...\".\n",
        );
    }

    if !request.history.is_empty() {
        out.push_str("\n--- PŘEDCHOZÍ ROZHOVOR ---\n");
        let skip = request.history.len().saturating_sub(6);
        for (user, assistant) in &request.history[skip..] {
            out.push_str(&format!("Uživatel: {user}\n"));
            out.push_str(&format!("Pilot: {assistant}\n"));
        }
    }

    out.push_str("\n--- INSTRUKCE ---\n");
    out.push_str(request.instruction.trim());
    out.push('\n');

    if !request.user_followups.is_empty() {
        out.push_str("\n--- DODATEČNÉ POKYNY BĚHEM PRÁCE ---\n");
        out.push_str("Uživatel během tvé práce ještě řekl:\n");
        for follow in &request.user_followups {
            let text = follow.trim();
            if !text.is_empty() {
                out.push_str(&format!("- {text}\n"));
            }
        }
        out.push_str(
            "Dodatečný pokyn má přednost: pokud mění cíl, opravuje původní zadání nebo říká něco jiného, okamžitě přepni na nový cíl a zahoď zbytek původního plánu. Nikdy ho neodkládej na později s tím, že nejdřív dokončíš původní úkol. Pokud jen doplňuje informace nebo upřesňuje detaily, zapracuj ho a pokračuj v původním úkolu. Podle toho uprav další příkazy z aktuálního stavu obrazovky.\n",
        );
    }
    out
}

/// Full single-string prompt (system instructions + context + instruction).
/// Used for the OpenCode generate endpoint and for standalone planner calls.
pub fn build_prompt(
    request: &PlanRequest,
    elements: &[ElementInfo],
    tasks_summary: &str,
    mode: Mode,
) -> String {
    build_prompt_with_frames(request, elements, tasks_summary, mode, &[])
}

/// Like [`build_prompt`], but includes the screenshot section for `frames`.
pub fn build_prompt_with_frames(
    request: &PlanRequest,
    elements: &[ElementInfo],
    tasks_summary: &str,
    mode: Mode,
    frames: &[FrameImage],
) -> String {
    format!(
        "{SYSTEM_PROMPT}\n\n{}",
        build_user_prompt_with_frames(request, elements, tasks_summary, mode, frames)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use pilot_protocol::AutonomySettings;

    fn request(instruction: &str) -> PlanRequest {
        PlanRequest {
            instruction: instruction.to_string(),
            mode: Mode::Background,
            language: "cs".to_string(),
            history: Vec::new(),
            autonomy: AutonomySettings::default(),
            previous_outcomes: Vec::new(),
            active_app: None,
            app_notes: Vec::new(),
            user_followups: Vec::new(),
            knowledge: Vec::new(),
            knowledge_total: 0,
            knowledge_categories: Vec::new(),
            automations_summary: String::new(),
        }
    }

    #[test]
    fn prompt_contains_instruction_elements_grammar_and_say() {
        let elements = vec![
            ElementInfo {
                index: 1,
                name: "Hledat".into(),
                role: "Edit".into(),
                is_password: false,
                rect: None,
            },
            ElementInfo {
                index: 2,
                name: "Send".into(),
                role: "Button".into(),
                is_password: false,
                rect: None,
            },
        ];
        let req = request("Klikni na Send");
        let prompt = build_prompt(&req, &elements, "- [ ] #1 koupit mléko", Mode::Background);

        assert!(prompt.contains("Jsi Pilot"));
        assert!(prompt.contains("Klikni na Send"));
        assert!(prompt.contains("#1 [Edit] Hledat"), "{prompt}");
        assert!(prompt.contains("#2 [Button] Send"), "{prompt}");
        assert!(prompt.contains("say \"text\""), "{prompt}");
        assert!(prompt.contains("say"));
        assert!(prompt.contains("done \"shrnutí\""));
        assert!(prompt.contains("click X Y"));
        assert!(prompt.contains("press #N"));
        assert!(prompt.contains("ELEMENTY"));
        assert!(prompt.contains("POUZE"));
        assert!(prompt.contains("koupit mléko"));
        assert!(prompt.contains("background"));
        assert!(prompt.contains("čeština"));
        assert!(prompt.contains("potvrdí uživatelem"));
        assert!(
            prompt.contains("kladné DY = nahoru, záporné = dolů"),
            "scroll semantics must be explicit: {prompt}"
        );
    }

    #[test]
    fn prompt_lists_elements_or_placeholder() {
        let req = request("Co vidíš?");
        let prompt = build_prompt(&req, &[], "", Mode::Guide);
        assert!(prompt.contains("(žádné prvky – použij souřadnice nebo say)"));
        assert!(prompt.contains("guide"));
        assert!(prompt.contains("Co vidíš?"));
    }

    #[test]
    fn prompt_includes_history_and_marks_password_fields() {
        let mut req = request("Pokračuj");
        req.history = vec![
            ("Ahoj".into(), "Ahoj! Jsem Pilot.".into()),
            ("Otevři poznámky".into(), "Otevírám.".into()),
        ];
        let elements = vec![ElementInfo {
            index: 7,
            name: "Heslo".into(),
            role: "Edit".into(),
            is_password: true,
            rect: None,
        }];
        let prompt = build_prompt(&req, &elements, "", Mode::Drive);
        assert!(prompt.contains("PŘEDCHOZÍ ROZHOVOR"));
        assert!(prompt.contains("Uživatel: Ahoj"));
        assert!(prompt.contains("Pilot: Ahoj! Jsem Pilot."));
        assert!(prompt.contains("pole s heslem"));
        assert!(prompt.contains("drive"));
    }

    #[test]
    fn prompt_describes_attached_frame_or_placeholder() {
        let req = request("Klikni na tlačítko");
        let without = build_prompt(&req, &[], "", Mode::Drive);
        assert!(
            without.contains("(snímek obrazovky není k dispozici – používej elementy nebo say)"),
            "{without}"
        );
        assert!(
            !without.contains("Snímek obrazovky je přiložen"),
            "{without}"
        );

        let frames = vec![FrameImage {
            monitor: 1,
            monitors: 2,
            width: 1920,
            height: 1080,
            mime: "image/jpeg".into(),
            data_base64: "AAAA".into(),
            crop: None,
        }];
        let with = build_prompt_with_frames(&req, &[], "", Mode::Drive, &frames);
        assert!(with.contains("--- OBRAZOVKA ---"), "{with}");
        assert!(
            with.contains(
                "Snímek obrazovky je přiložen: monitor 1 z 2, 1920x1080 px. Souřadnice kliknutí jsou v pixelech tohoto snímku (aktuálně zachycený monitor)."
            ),
            "{with}"
        );
        assert!(
            !with.contains("(snímek obrazovky není k dispozici – používej elementy nebo say)"),
            "{with}"
        );

        // Inspected crops are sent after the full monitor frame and explained
        // with their original region while command coordinates stay on the monitor.
        let frames_with_crop = vec![
            frames[0].clone(),
            FrameImage {
                monitor: 1,
                monitors: 2,
                width: 1035,
                height: 180,
                mime: "image/jpeg".into(),
                data_base64: "BBBB".into(),
                crop: Some(pilot_protocol::FrameCrop {
                    x: 380,
                    y: 860,
                    width: 345,
                    height: 60,
                }),
            },
        ];
        let inspected = build_prompt_with_frames(&req, &[], "", Mode::Drive, &frames_with_crop);
        assert!(
            inspected.contains(
                "Další snímek: ZVĚTŠENÝ VÝŘEZ oblasti x=380 y=860 345x60 px z monitoru 1 (výstup 1035x180 px)."
            ),
            "{inspected}"
        );
        assert!(
            inspected.contains("Souřadnice v příkazech zůstávají v pixelech původního snímku monitoru"),
            "{inspected}"
        );
    }

    #[test]
    fn prompt_documents_answer_ask_overlay_and_browser_focus() {
        assert!(SYSTEM_PROMPT.contains("answer \"delší text\""));
        assert!(SYSTEM_PROMPT.contains("ask \"otázka?\""));
        assert!(SYSTEM_PROMPT.contains("overlay <cíl> scale F"));
        assert!(SYSTEM_PROMPT.contains("použij `answer \"...\"` místo `say`"));
        assert!(SYSTEM_PROMPT.contains("PŘEDCHOZÍ KROKY"));
        assert!(SYSTEM_PROMPT.contains("overlay answer scaleby 0.85"));
        assert!(SYSTEM_PROMPT.contains("mcp install <id>"));
        assert!(SYSTEM_PROMPT.contains("mcp install <id>`"));
        assert!(SYSTEM_PROMPT.contains("použij `ask` nejvýš jednou"));
        assert!(SYSTEM_PROMPT.contains("Nový pokyn má přednost před dokončením"));
        assert!(SYSTEM_PROMPT.contains("nezdržuj jednoduchou akci dlouhým průzkumem"));
        assert!(SYSTEM_PROMPT.contains("vždy ji nejdřív přepni do popředí"));
    }

    #[test]
    fn prompt_requires_press_win_and_no_unverified_check_claims() {
        assert!(SYSTEM_PROMPT.contains("press win"));
        assert!(SYSTEM_PROMPT.contains("Start menu"));
        assert!(SYSTEM_PROMPT.contains("Nikdy netvrď, že jsi něco zkontroloval"));
        assert!(SYSTEM_PROMPT.contains("ne agent Atrium"));
    }

    #[test]
    fn prompt_documents_scroll_limits_inspect_and_web_verification() {
        let req = request("Odpověz na Messengeru");
        let prompt = build_prompt(&req, &[], "", Mode::Drive);
        assert!(prompt.contains("DX i DY v rozsahu -120..=120"), "{prompt}");
        assert!(
            prompt.contains("přiloží zvětšený výřez oblasti jako další snímek"),
            "{prompt}"
        );
        assert!(prompt.contains("Stejný inspect neopakuj"), "{prompt}");
        assert!(prompt.contains("používej jen bezprostředně po kliknutí do textového pole"), "{prompt}");
        assert!(prompt.contains("Odeslání zprávy/e-mailu vždy ověř z nového snímku"), "{prompt}");
        // Tool preference: MCP/browser extension/CLI first, GUI click fallback.
        assert!(
            prompt.contains("Přednostně používej efektivnější nástroje"),
            "{prompt}"
        );
        assert!(
            prompt.contains("browser extension/browse výchozí volba"),
            "{prompt}"
        );
        assert!(prompt.contains("automaticky přepni na GUI režim"), "{prompt}");
        assert!(prompt.contains("remember \"kategorie\" \"titulek\" \"text\""), "{prompt}");
        assert!(prompt.contains("pilot_knowledge_search"), "{prompt}");
        // Ordering vs searching, tab/focus hygiene and autocomplete checks.
        assert!(prompt.contains("Rozliš hledání a objednání"), "{prompt}");
        assert!(prompt.contains("Neklikej na horní lištu karet prohlížeče"), "{prompt}");
        assert!(prompt.contains("modře označený celý text stránky"), "{prompt}");
        assert!(prompt.contains("U našeptávače (autocomplete)"), "{prompt}");
        assert!(prompt.contains("potvrzení objednávky"), "{prompt}");
        // Automations are managed in Pilot (not OpenCode/Windows scheduler).
        assert!(prompt.contains("Automatizace (plánované a opakované úkoly) spravuj přímo v Pilotu"), "{prompt}");
        assert!(prompt.contains("automation add \"zadání\" every 5 minutes"), "{prompt}");
        assert!(prompt.contains("Aktuální místní čas:"), "{prompt}");
    }

    #[test]
    fn prompt_includes_automations_summary_and_current_local_time() {
        let mut req = request("Naplánuj kontrolu zpráv");
        let without = build_prompt(&req, &[], "", Mode::Drive);
        assert!(!without.contains("--- AUTOMATIZACE ---"), "{without}");
        assert!(without.contains("Aktuální místní čas: 20"), "{without}");

        req.automations_summary =
            "- #2 [aktivní] každých 5 min, další běh 2026-12-18 15:00: Zkontroluj zprávy od Jakuba.".into();
        let with = build_prompt(&req, &[], "", Mode::Drive);
        assert!(with.contains("--- AUTOMATIZACE ---"), "{with}");
        assert!(with.contains("automation pause/resume/remove ID"), "{with}");
        assert!(with.contains("#2 [aktivní] každých 5 min"), "{with}");
        assert!(with.contains("Zkontroluj zprávy od Jakuba."), "{with}");
    }

    #[test]
    fn prompt_includes_relevant_knowledge_with_categories_ids_titles_and_tags() {
        let mut req = request("Odpověz Jakubovi");
        let without = build_prompt(&req, &[], "", Mode::Drive);
        assert!(!without.contains("--- PAMĚŤ / KONTEXT"), "{without}");

        req.knowledge = vec![
            pilot_core::KnowledgeEntry {
                id: 3,
                category: "apps/messenger".into(),
                title: "Existující tab".into(),
                text: "Používej facebook.com/messages, ne nový messenger.com.".into(),
                tags: vec!["messenger".into(), "chat".into()],
            },
            pilot_core::KnowledgeEntry {
                id: 7,
                category: "user".into(),
                title: String::new(),
                text: "Uživatel se jmenuje Erik Ibolya.".into(),
                tags: Vec::new(),
            },
        ];
        req.knowledge_total = 12;
        req.knowledge_categories = vec![
            pilot_core::KnowledgeCategory {
                name: "apps/messenger".into(),
                count: 3,
            },
            pilot_core::KnowledgeCategory {
                name: "user".into(),
                count: 2,
            },
        ];
        let with = build_prompt(&req, &[], "", Mode::Drive);
        assert!(with.contains("--- PAMĚŤ / KONTEXT (relevantní znalosti) ---"), "{with}");
        assert!(
            with.contains("Lokální databáze znalostí: 12 záznamů. Kategorie: apps/messenger (3), user (2)."),
            "{with}"
        );
        assert!(
            with.contains("- #3 [apps/messenger] Existující tab – Používej facebook.com/messages"),
            "{with}"
        );
        assert!(with.contains("(tagy: messenger, chat)"), "{with}");
        assert!(with.contains("- #7 [user] Uživatel se jmenuje Erik Ibolya."), "{with}");
        assert!(with.contains("pilot_knowledge_search"), "{with}");

        // A populated DB with no relevant hits still renders the summary.
        req.knowledge.clear();
        let no_hits = build_prompt(&req, &[], "", Mode::Drive);
        assert!(no_hits.contains("Pro tento úkol se nenašly žádné relevantní záznamy."), "{no_hits}");
        assert!(no_hits.contains("Lokální databáze znalostí: 12 záznamů."), "{no_hits}");
    }

    #[test]
    fn default_language_is_czech_and_unknown_language_is_kept() {
        let mut req = request("Hello");
        req.language = String::new();
        let prompt = build_prompt(&req, &[], "", Mode::DryRun);
        assert!(prompt.contains("čeština (cs)"));

        req.language = "en".into();
        let prompt = build_prompt(&req, &[], "", Mode::DryRun);
        assert!(prompt.contains("angličtina (en)"));
        assert!(prompt.contains("dry-run"));
    }

    #[test]
    fn prompt_autonomy_section_changes_with_level() {
        let mut req = request("Klikni");

        let cautious = build_prompt(&req, &[], "", Mode::Drive);
        assert!(cautious.contains("--- AUTONOMIE ---"), "{cautious}");
        assert!(cautious.contains("Stupeň 2 (cautious)"), "{cautious}");
        assert!(cautious.contains("běžné akce jdou"), "{cautious}");

        let cases = [
            (0u8, "prepare", "jen připravuje plán"),
            (1, "confirm-everything", "všechny akce potvrzuje uživatel"),
            (2, "cautious", "běžné akce jdou"),
            (3, "independent", "odesílání jen se zapnutým oprávněním"),
            (4, "full", "plná autonomie"),
        ];
        let mut prompts = Vec::new();
        for (level, name, needle) in cases {
            req.autonomy = AutonomySettings {
                level,
                ..AutonomySettings::default()
            };
            let prompt = build_prompt(&req, &[], "", Mode::Drive);
            assert!(prompt.contains("--- AUTONOMIE ---"), "level {level}");
            assert!(prompt.contains(&format!("Stupeň {level} ({name})")), "level {level}: {prompt}");
            assert!(prompt.contains(needle), "level {level}: {prompt}");
            prompts.push(prompt);
        }
        assert_ne!(prompts[0], prompts[2]);
        assert_ne!(prompts[2], prompts[4]);

        // Out-of-range levels are clamped to Full in the prompt too.
        req.autonomy = AutonomySettings {
            level: 99,
            ..AutonomySettings::default()
        };
        let clamped = build_prompt(&req, &[], "", Mode::Drive);
        assert!(clamped.contains("Stupeň 4 (full)"), "{clamped}");

        // Opt-in switches are shown explicitly so the planner knows what the
        // gate will allow (especially terminal/shell launches).
        assert!(clamped.contains("terminál/skripty zakázány"), "{clamped}");
        req.autonomy = AutonomySettings {
            level: 4,
            allow_terminal: true,
            ..AutonomySettings::default()
        };
        let with_terminal = build_prompt(&req, &[], "", Mode::Drive);
        assert!(with_terminal.contains("hesla zakázána"), "{with_terminal}");
        assert!(with_terminal.contains("terminál/skripty povoleny"), "{with_terminal}");
        assert!(
            with_terminal.contains("Terminál a skripty můžeš spouštět bez potvrzení"),
            "{with_terminal}"
        );
    }

    #[test]
    fn prompt_includes_active_app_and_matching_notes_only() {
        let mut req = request("Pomoz mi");
        req.active_app = Some("  Notepad  ".into());
        req.app_notes = vec![
            AppNoteEntry {
                app: "NOTEPAD".into(),
                note: "Ulož přes Ctrl+S".into(),
            },
            AppNoteEntry {
                app: "notepad.exe".into(),
                note: "Pozor na kodování".into(),
            },
            AppNoteEntry {
                app: "chrome".into(),
                note: "Nesouvisejici poznámka".into(),
            },
            AppNoteEntry {
                app: "note".into(),
                note: "Částečná shoda".into(),
            },
        ];
        let prompt = build_prompt(&req, &[], "", Mode::Drive);
        assert!(prompt.contains("--- APLIKACE ---"), "{prompt}");
        assert!(prompt.contains("Aktivní aplikace: Notepad"), "{prompt}");
        assert!(prompt.contains("--- POZNÁMKY PRO APLIKACI ---"), "{prompt}");
        assert!(prompt.contains("- Ulož přes Ctrl+S"), "{prompt}");
        assert!(prompt.contains("- Pozor na kodování"), "{prompt}");
        assert!(prompt.contains("- Částečná shoda"), "{prompt}");
        assert!(!prompt.contains("Nesouvisejici poznámka"), "{prompt}");
        // Chrome is unrelated; its note must not leak into the prompt.
        assert!(!prompt.contains("- Nesouvisejici"), "{prompt}");
    }

    #[test]
    fn prompt_omits_app_sections_without_active_app_or_matching_notes() {
        let mut req = request("Pomoz mi");
        req.app_notes = vec![AppNoteEntry {
            app: "notepad".into(),
            note: "Ulož".into(),
        }];
        let without_active = build_prompt(&req, &[], "", Mode::Drive);
        assert!(!without_active.contains("--- APLIKACE ---"), "{without_active}");
        assert!(
            !without_active.contains("--- POZNÁMKY PRO APLIKACI ---"),
            "{without_active}"
        );
        assert!(!without_active.contains("Ulož"), "{without_active}");

        req.active_app = Some("   ".into());
        let blank_active = build_prompt(&req, &[], "", Mode::Drive);
        assert!(!blank_active.contains("--- APLIKACE ---"), "{blank_active}");

        req.active_app = Some("Calculator".into());
        let no_matching_notes = build_prompt(&req, &[], "", Mode::Drive);
        assert!(
            no_matching_notes.contains("--- APLIKACE ---"),
            "{no_matching_notes}"
        );
        assert!(
            no_matching_notes.contains("Aktivní aplikace: Calculator"),
            "{no_matching_notes}"
        );
        assert!(
            !no_matching_notes.contains("--- POZNÁMKY PRO APLIKACI ---"),
            "{no_matching_notes}"
        );
        assert!(!no_matching_notes.contains("Ulož"), "{no_matching_notes}");
    }

    #[test]
    fn prompt_includes_previous_outcomes_and_replan_instruction() {
        let mut req = request("Dokonči úkol");
        let without = build_prompt(&req, &[], "", Mode::Drive);
        assert!(!without.contains("--- VÝSLEDKY PŘEDCHOZÍCH KROKŮ ---"));
        assert!(!without.contains("Ověř nový snímek obrazovky"));

        req.previous_outcomes = vec![
            "c1 click 10 20 -> ok: [fake] click 10 20".into(),
            "c2 press #2 -> chyba: prvek nenalezen".into(),
        ];
        let with = build_prompt(&req, &[], "", Mode::Drive);
        assert!(with.contains("--- VÝSLEDKY PŘEDCHOZÍCH KROKŮ ---"), "{with}");
        assert!(with.contains("- c1 click 10 20 -> ok: [fake] click 10 20"), "{with}");
        assert!(with.contains("- c2 press #2 -> chyba: prvek nenalezen"), "{with}");
        assert!(with.contains("Ověř nový snímek obrazovky"), "{with}");
        assert!(with.contains("seznam ELEMENTY"), "{with}");
        assert!(with.contains("done \"...\""), "{with}");
    }
}
