//! Adaptive effort routing helpers (fast start → deeper reasoning).
//!
//! Pilot can pair a cheap/fast model or reasoning-effort variant (for example
//! `opencode:deepseek/deepseek-flash#low`) with the main/deep variant
//! (`#max`). The first planner turn of a simple request uses the fast tier for
//! quick response; clearly complex requests, open tasks and follow-ups go
//! straight to the deep tier, and a fast turn that needs another observation
//! turn escalates to the deep tier for the rest of the task.

use crate::{BrainError, ProviderSpec};

use crate::providers::{choose_effort_variants, parse_provider_spec};

/// Minimum instruction length (characters) that suggests a multi-step task.
const COMPLEX_INSTRUCTION_CHARS: usize = 160;
/// Minimum word count that suggests a multi-step task.
const COMPLEX_INSTRUCTION_WORDS: usize = 24;

/// Heuristic used for the very first planner turn of a task. Simple questions
/// and one-step requests stay on the fast tier; clearly complex requests go
/// straight to the deep tier.
pub fn looks_complex(
    instruction: &str,
    has_open_tasks: bool,
    user_followups: &[String],
) -> bool {
    if has_open_tasks || !user_followups.is_empty() {
        return true;
    }
    let text = instruction.trim().to_lowercase();
    if text.is_empty() {
        return false;
    }
    if text.chars().count() >= COMPLEX_INSTRUCTION_CHARS
        || text.split_whitespace().count() >= COMPLEX_INSTRUCTION_WORDS
    {
        return true;
    }
    // Multi-step connectives or a newline almost always mean planning ahead.
    if text.contains('\n')
        || text.contains("; ")
        || text.contains(" a pak")
        || text.contains(" a potom")
        || text.contains(" a zároveň")
        || text.contains(" a zaroven")
        || text.contains("then ")
        || text.contains("after that")
    {
        return true;
    }
    const COMPLEX_KEYWORDS: &[&str] = &[
        // ordering / payments / sign-in / forms / writing
        "objedn", "koup", "nakup", "rezerv", "vstupenk", "jízden", "jizden",
        "zapla", "platb", "přihlaš", "prihlas", "registr", "vyplň", "vypln",
        "formulář", "formular", "napiš", "napis", "napsat", "e-mail", "email",
        // files, code, research, multi-step work
        "vytvoř", "vytvor", "soubor", "složk", "slozk", "uprav", "oprav",
        "refaktor", "analyz", "porovn", "vysvětl", "vysvetl", "shrň", "shrn",
        "přelož", "preloz", "naplán", "naplan", "automatiz", "stáhni", "stahni",
        "nainstaluj", "nakonfigur", "přesuň", "presun", "zkopír", "zkopir",
        "přejmen", "prejmen", "zkontrol", "skontrol", "ověř", "zkontroluj",
        "několik", "nekolik", "všechny", "vsechny", "všechno", "vsechno",
        "nejdřív", "nejdriv", "nejprve", "potom",
        // English fallbacks
        "book ", "order ", "buy ", "purchase", "send ", "write ", "create ",
        "compare", "research", "summar", "analy", "explain", "translate",
        "install", "configure", "rename", "delete",
    ];
    COMPLEX_KEYWORDS.iter().any(|keyword| text.contains(keyword))
}

/// Derive the effective deep and automatic-fast OpenCode specs for a resolved
/// strong provider spec. Explicit primary variants are kept; when the primary
/// has no variant, the strongest available variant (`max`, then `high`) is
/// selected for deep work and the lowest (`low`, then `none`) for the automatic
/// fast tier. Non-OpenCode and fake providers are returned unchanged.
pub fn derive_effort_specs(
    strong_spec: &str,
    adaptive: bool,
    variants: &[String],
) -> Result<(String, Option<String>), BrainError> {
    let parsed = parse_provider_spec(strong_spec)?;
    if !adaptive {
        return Ok((parsed.canonical(), None));
    }
    let ProviderSpec::OpenCode {
        provider,
        model,
        variant,
    } = parsed
    else {
        return Ok((parsed.canonical(), None));
    };
    let (fast_variant, deep_variant) = choose_effort_variants(variants);
    let chosen_deep = variant.clone().or(deep_variant);
    let effective_strong = match &chosen_deep {
        Some(variant) => format!("opencode:{provider}/{model}#{variant}"),
        None => format!("opencode:{provider}/{model}"),
    };
    let fast = fast_variant.filter(|fast| chosen_deep.as_deref() != Some(fast.as_str()));
    let fast_spec = fast.map(|fast| format!("opencode:{provider}/{model}#{fast}"));
    Ok((effective_strong, fast_spec))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_chat_and_single_actions_stay_on_fast_tier() {
        for text in [
            "Ahoj",
            "co vidíš?",
            "Kolik je hodin?",
            "řekni mi vtip",
            "Poděkuj za mě",
            "zavři okno",
            "jak se máš?",
            "Vyhledej mi nejbližší železářství v okolí",
            "Přečti mi poslední zprávu",
        ] {
            assert!(!looks_complex(text, false, &[]), "{text:?} should be simple");
        }
    }

    #[test]
    fn complex_requests_open_tasks_and_followups_go_deep_immediately() {
        for text in [
            "Objednej jízdenku do Brna",
            "Najdi na webu nejlevnější monitor a porovnej ceny",
            "Napiš e-mail kolegovi a pošli mu zápis z porady",
            "Přelož tento text do angličtiny",
            "Nejdřív otevři prohlížeč a pak vyhledej recept",
            "Stáhni a nainstaluj novou verzi",
            "Skontroluj Atrium, jestli tam nejsou nějaké nové úkoly",
        ] {
            assert!(looks_complex(text, false, &[]), "{text:?} should be complex");
        }
        // Direct single-step actions (including replying/sending in a visible
        // app) stay on the fast tier for <2 s responses.
        for text in [
            "Odepiš na messengeru Ondrovi.",
            "Odpověz mu, že dorazím v pět.",
            "Pošli to.",
        ] {
            assert!(!looks_complex(text, false, &[]), "{text:?} should stay fast");
        }
        assert!(looks_complex("ahoj", true, &[]), "open task list means complex");
        assert!(
            looks_complex("ahoj", false, &["ještě doplním".to_string()]),
            "follow-ups mean complex"
        );
        let long = "Toto je velmi dlouhá instrukce ".repeat(8);
        assert!(looks_complex(&long, false, &[]));
    }

    #[test]
    fn effort_specs_pick_none_for_fast_and_max_for_deep() {
        let variants: Vec<String> = ["none", "low", "high", "max"]
            .into_iter()
            .map(str::to_string)
            .collect();
        let (strong, fast) = derive_effort_specs(
            "opencode:deepseek/deepseek-flash",
            true,
            &variants,
        )
        .unwrap();
        assert_eq!(strong, "opencode:deepseek/deepseek-flash#max");
        assert_eq!(
            fast.as_deref(),
            Some("opencode:deepseek/deepseek-flash#none")
        );

        // An explicit primary variant is respected; fast is still derived.
        let (strong, fast) = derive_effort_specs(
            "opencode:deepseek/deepseek-flash#high",
            true,
            &variants,
        )
        .unwrap();
        assert_eq!(strong, "opencode:deepseek/deepseek-flash#high");
        assert_eq!(
            fast.as_deref(),
            Some("opencode:deepseek/deepseek-flash#none")
        );

        // Without adaptive mode or variants, the strong spec is unchanged.
        let (strong, fast) = derive_effort_specs(
            "opencode:deepseek/deepseek-flash",
            false,
            &variants,
        )
        .unwrap();
        assert_eq!(strong, "opencode:deepseek/deepseek-flash");
        assert_eq!(fast, None);
        let (strong, fast) =
            derive_effort_specs("opencode:deepseek/deepseek-flash", true, &[]).unwrap();
        assert_eq!(strong, "opencode:deepseek/deepseek-flash");
        assert_eq!(fast, None);

        // Non-OpenCode providers are never given an OpenCode variant.
        let (strong, fast) =
            derive_effort_specs("openrouter:meta/llama-3", true, &variants).unwrap();
        assert_eq!(strong, "openrouter:meta/llama-3");
        assert_eq!(fast, None);
    }
}
