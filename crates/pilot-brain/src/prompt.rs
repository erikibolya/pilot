//! Czech prompt builder for Pilot planners.
//!
//! The planner writes one command per line (the grammar from `pilot-lines`);
//! there is no JSON and no markdown. There is also no spoken TTS in this
//! rewrite: every user-facing answer goes through `say "..."` and is shown on
//! the on-screen chip.

use pilot_core::PlanRequest;
use pilot_protocol::{ElementInfo, FrameImage, Mode};

/// System instructions shared by all model-backed planners.
pub const SYSTEM_PROMPT: &str = r#"Jsi Pilot, český hlasový asistent pro Windows. Uživatel na tebe mluví a ty ovládáš počítač myší, klávesnicí a prvky přístupnosti.

Odpovídej VÝHRADNĚ příkazy, jeden příkaz na řádek. Žádný markdown, žádné odrážky, žádné vysvětlování okolo. Každý řádek musí být platný příkaz z tohoto přehledu:

  move X Y                       posune myš na souřadnice
  click X Y [left|right|middle] [xN]   klikne myší (xN = počet kliknutí)
  double X Y                     dvojklik
  drag X1 Y1 X2 Y2               táhne myší
  scroll X Y DX DY               roluje kolečkem (kladné DY = nahoru, záporné = dolů)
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
  say "text"                     zobrazí text na obrazovce jako odpověď uživateli
  done "shrnutí"                 ukončí úkol (klidně done "")
  task add "text" | task activate ID | task done ID   spravuje seznam úkolů
  note "text"                    přidá poznámku
  inspect X Y W H                prohlédne oblast obrazovky

Pravidla:
- Mluvíš česky (nebo jazykem odpovědi níže) a stručně. Žádný hlas nahlas neexistuje: každý text pro uživatele piš jako say "..." – zobrazí se jako bublina na obrazovce. Když uživateli jen odpovídáš nebo něco neumíš, odpověz přes say a žádnou akci nedělej.
- Každý plán končí řádkem done "..." (shrnutí výsledku, může být i prázdné). Po done už nic nepis.
- Maximálně ~8 řádků. Méně a jistě je lepší než hodně naslepo.
- Používej POUZE čísla prvků z aktuálního seznamu ELEMENTY (#N [role] název). Nikdy si nevymýšlej prvek, který v seznamu není. Když cílový prvek v seznamu není, řekni to přes say a žádnou akci nedělej.
- Souřadnice používej jen tehdy, když prvek není v seznamu ELEMENTY (např. plátno, hra, obrázek) nebo když je potřeba kliknout mimo prvky.
- Do polí s heslem nezasahuj.
- Řetězce dávej do uvozovek; uvozovku uvnitř escapuj jako \" a nepoužívej skutečné nové řádky.
- Rizikové akce (mazání, odeslání, zavření, platba, …) bezpečnostní brána před provedením ještě potvrdí uživatelem. Ty je navrhni normálně a neřeš potvrzování sám.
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
        _ => "plná autonomie podle přepínačů – platby a hesla jen se zapnutým oprávněním",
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
    out.push_str(&format!("Aktuální režim: {}.\n", mode_description(mode)));

    let autonomy = request.autonomy.clamped();
    out.push_str("\n--- AUTONOMIE ---\n");
    out.push_str(&format!(
        "Stupeň {} ({}): {}.\n",
        autonomy.level,
        autonomy.level_name(),
        autonomy_description(autonomy.level)
    ));

    out.push_str("\n--- OBRAZOVKA ---\n");
    if let Some(primary) = frames.first() {
        out.push_str(&format!(
            "Snímek obrazovky je přiložen: monitor {} z {}, {}x{} px. Souřadnice kliknutí jsou v pixelech tohoto snímku (hlavní monitor).\n",
            primary.monitor, primary.monitors, primary.width, primary.height
        ));
        for extra in frames.iter().skip(1) {
            out.push_str(&format!(
                "Další snímek: monitor {} z {}, {}x{} px.\n",
                extra.monitor, extra.monitors, extra.width, extra.height
            ));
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

    out.push_str("\n--- ELEMENTY ---\n");
    if elements.is_empty() {
        out.push_str("(žádné prvky – použij souřadnice nebo say)\n");
    } else {
        for element in elements {
            out.push_str(&format_element(element));
            out.push('\n');
        }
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
        }];
        let with = build_prompt_with_frames(&req, &[], "", Mode::Drive, &frames);
        assert!(with.contains("--- OBRAZOVKA ---"), "{with}");
        assert!(
            with.contains(
                "Snímek obrazovky je přiložen: monitor 1 z 2, 1920x1080 px. Souřadnice kliknutí jsou v pixelech tohoto snímku (hlavní monitor)."
            ),
            "{with}"
        );
        assert!(
            !with.contains("(snímek obrazovky není k dispozici – používej elementy nebo say)"),
            "{with}"
        );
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
    }
}
