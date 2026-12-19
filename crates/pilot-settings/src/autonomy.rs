//! Autonomy levels, configuration and the derived [`AutonomyPolicy`].
//!
//! The policy is the single place where the user's autonomy level and explicit
//! opt-ins are translated into concrete permissions for the safety gate.

use serde::{Deserialize, Serialize};

use crate::config::PilotConfig;

/// Autonomy level, ordered from the most cautious (0) to full autonomy (4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AutonomyLevel {
    /// 0 – only plans and explains, never touches the desktop.
    Prepare,
    /// 1 – every action line must be confirmed first.
    ConfirmEverything,
    /// 2 – default; routine actions allowed, destructive/sending confirmed.
    Cautious,
    /// 3 – routine forms and sending allowed, destructive confirmed.
    Independent,
    /// 4 – everything allowed unless an explicit opt-in switch disables it.
    Full,
}

impl AutonomyLevel {
    /// All levels in ascending order.
    pub const ALL: [AutonomyLevel; 5] = [
        AutonomyLevel::Prepare,
        AutonomyLevel::ConfirmEverything,
        AutonomyLevel::Cautious,
        AutonomyLevel::Independent,
        AutonomyLevel::Full,
    ];

    /// Map a numeric level to [`AutonomyLevel`], clamping values above 4 to `Full`.
    pub fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Prepare,
            1 => Self::ConfirmEverything,
            2 => Self::Cautious,
            3 => Self::Independent,
            _ => Self::Full,
        }
    }

    /// Numeric representation (0..=4).
    pub fn as_u8(self) -> u8 {
        match self {
            Self::Prepare => 0,
            Self::ConfirmEverything => 1,
            Self::Cautious => 2,
            Self::Independent => 3,
            Self::Full => 4,
        }
    }

    /// Kebab-case identifier (same spelling as the serde representation).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Prepare => "prepare",
            Self::ConfirmEverything => "confirm-everything",
            Self::Cautious => "cautious",
            Self::Independent => "independent",
            Self::Full => "full",
        }
    }

    /// Parse a level from its kebab-case, underscore or numeric representation.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "0" | "prepare" => Some(Self::Prepare),
            "1" | "confirm" | "confirm-everything" | "confirm_everything"
            | "confirm everything" => Some(Self::ConfirmEverything),
            "2" | "cautious" => Some(Self::Cautious),
            "3" | "independent" => Some(Self::Independent),
            "4" | "full" => Some(Self::Full),
            _ => None,
        }
    }
}

impl Default for AutonomyLevel {
    fn default() -> Self {
        Self::Cautious
    }
}

impl std::fmt::Display for AutonomyLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Persisted autonomy settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AutonomyConfig {
    /// Autonomy level 0..=4; default 2 (Cautious).
    pub level: u8,
    /// Explicit opt-in allowing typing into password fields (level >= Independent).
    pub allow_passwords: bool,
    /// Explicit opt-in allowing payments (level == Full).
    pub allow_payments: bool,
    /// Explicit opt-in allowing terminal/shell/script launches without
    /// confirmation (level == Full).
    #[serde(default)]
    pub allow_terminal: bool,
    /// Send without confirmation; enabled by the level (>= Independent).
    pub allow_send_without_confirm: bool,
    /// Free-form notes attached to specific applications.
    pub per_app_notes: Vec<AppNote>,
}

impl Default for AutonomyConfig {
    fn default() -> Self {
        Self {
            level: AutonomyLevel::Cautious.as_u8(),
            allow_passwords: false,
            allow_payments: false,
            allow_terminal: false,
            allow_send_without_confirm: false,
            per_app_notes: Vec::new(),
        }
    }
}

/// A note about how Pilot should behave in a particular application.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppNote {
    /// Application name or executable.
    pub app: String,
    /// Note for the planner/gate.
    pub note: String,
}

/// Effective permissions derived from [`AutonomyConfig`] by [`PilotConfig::autonomy_policy`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutonomyPolicy {
    /// Effective autonomy level (clamped to 0..=4).
    pub level: AutonomyLevel,
    /// Whether Pilot may perform any desktop-changing action at all (false only at `Prepare`).
    pub allow_actions: bool,
    /// Whether every action has to be confirmed (true only at `ConfirmEverything`).
    pub confirm_all: bool,
    /// Whether destructive actions need confirmation (true below `Full`).
    pub confirm_destructive: bool,
    /// Whether sending (forms/messages) may proceed without confirmation (true at `Independent` and `Full`).
    pub allow_send_without_confirm: bool,
    /// Whether typing passwords is allowed (level >= `Independent` and explicit opt-in).
    pub allow_passwords: bool,
    /// Whether payments are allowed (level == `Full` and explicit opt-in).
    pub allow_payments: bool,
    /// Whether terminal/shell/script launches are allowed without confirmation
    /// (level == `Full` and explicit opt-in).
    pub allow_terminal: bool,
}

impl PilotConfig {
    /// Autonomy level, clamped to the valid 0..=4 range.
    pub fn autonomy_level(&self) -> AutonomyLevel {
        AutonomyLevel::from_u8(self.autonomy.level)
    }

    /// Translate the configured autonomy level and opt-ins into concrete permissions.
    pub fn autonomy_policy(&self) -> AutonomyPolicy {
        let level = self.autonomy_level();
        AutonomyPolicy {
            level,
            allow_actions: level != AutonomyLevel::Prepare,
            confirm_all: level == AutonomyLevel::ConfirmEverything,
            confirm_destructive: level != AutonomyLevel::Full,
            allow_send_without_confirm: level == AutonomyLevel::Full
                || (level == AutonomyLevel::Independent
                    && self.autonomy.allow_send_without_confirm),
            allow_passwords: level.as_u8() >= AutonomyLevel::Independent.as_u8()
                && self.autonomy.allow_passwords,
            allow_payments: level == AutonomyLevel::Full && self.autonomy.allow_payments,
            allow_terminal: level == AutonomyLevel::Full && self.autonomy.allow_terminal,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{default_config, CONFIG_VERSION};

    #[test]
    fn autonomy_level_u8_conversion_and_clamping() {
        let cases = [
            (AutonomyLevel::Prepare, 0u8, "prepare"),
            (AutonomyLevel::ConfirmEverything, 1, "confirm-everything"),
            (AutonomyLevel::Cautious, 2, "cautious"),
            (AutonomyLevel::Independent, 3, "independent"),
            (AutonomyLevel::Full, 4, "full"),
        ];
        assert_eq!(AutonomyLevel::ALL.len(), 5);
        for (level, number, text) in cases {
            assert_eq!(level.as_u8(), number);
            assert_eq!(AutonomyLevel::from_u8(number), level);
            assert_eq!(level.as_str(), text);
            assert_eq!(level.to_string(), text);
            assert_eq!(AutonomyLevel::parse(text), Some(level));
            assert_eq!(AutonomyLevel::ALL[number as usize], level);
        }
        assert_eq!(AutonomyLevel::from_u8(5), AutonomyLevel::Full);
        assert_eq!(AutonomyLevel::from_u8(u8::MAX), AutonomyLevel::Full);
        assert_eq!(AutonomyLevel::default(), AutonomyLevel::Cautious);
    }

    #[test]
    fn autonomy_level_parse_and_serde_kebab() {
        for level in AutonomyLevel::ALL {
            let text = level.as_str();
            let json = serde_json::to_string(&level).unwrap();
            assert_eq!(json, format!("\"{text}\""));
            let parsed: AutonomyLevel = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, level);
            assert_eq!(AutonomyLevel::parse(&text.to_uppercase()), Some(level));
        }
        assert_eq!(AutonomyLevel::parse(" 3 "), Some(AutonomyLevel::Independent));
        assert_eq!(AutonomyLevel::parse("confirm everything"), Some(AutonomyLevel::ConfirmEverything));
        assert_eq!(AutonomyLevel::parse("confirm_everything"), Some(AutonomyLevel::ConfirmEverything));
        assert_eq!(AutonomyLevel::parse("bogus"), None);
        assert_eq!(AutonomyLevel::parse(""), None);
        assert_eq!(AutonomyLevel::parse("5"), None);
        assert!(serde_json::from_str::<AutonomyLevel>("\"bogus\"").is_err());
    }

    #[test]
    fn default_autonomy_is_cautious_level_two() {
        let autonomy = AutonomyConfig::default();
        assert_eq!(autonomy.level, 2);
        assert!(!autonomy.allow_passwords);
        assert!(!autonomy.allow_payments);
        assert!(!autonomy.allow_terminal);
        assert!(!autonomy.allow_send_without_confirm);
        assert!(autonomy.per_app_notes.is_empty());
        assert_eq!(PilotConfig::default().autonomy, autonomy);
    }

    #[test]
    fn autonomy_config_serde_roundtrip() {
        let config = AutonomyConfig {
            level: 3,
            allow_passwords: true,
            allow_payments: false,
            allow_terminal: false,
            allow_send_without_confirm: true,
            per_app_notes: vec![
                AppNote { app: "explorer".into(), note: "Nemazat soubory".into() },
                AppNote { app: "bank".into(), note: "Jen čtení".into() },
            ],
        };
        let json = serde_json::to_string(&config).unwrap();
        let back: AutonomyConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back, config);

        // Missing fields fall back to defaults (level 2, opt-ins off).
        let partial: AutonomyConfig = serde_json::from_str(r#"{"level":3}"#).unwrap();
        assert_eq!(partial.level, 3);
        assert!(!partial.allow_passwords);
        assert!(!partial.allow_payments);
        assert!(partial.per_app_notes.is_empty());

        let defaulted: AutonomyConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(defaulted, AutonomyConfig::default());
    }

    #[test]
    fn autonomy_policy_truth_table_all_levels_without_opt_in() {
        // level, allow_actions, confirm_all, confirm_destructive, allow_send_without_confirm
        // Without the explicit send opt-in, sending always asks for confirmation.
        let expected = [
            (0u8, false, false, true, false),
            (1, true, true, true, false),
            (2, true, false, true, false),
            (3, true, false, true, false),
            (4, true, false, false, true),
        ];
        for (raw, allow_actions, confirm_all, confirm_destructive, allow_send) in expected {
            let mut config = default_config();
            config.autonomy.level = raw;
            assert_eq!(config.autonomy_level(), AutonomyLevel::from_u8(raw));
            let policy = config.autonomy_policy();
            assert_eq!(policy.level, AutonomyLevel::from_u8(raw), "level {raw}");
            assert_eq!(policy.allow_actions, allow_actions, "level {raw} allow_actions");
            assert_eq!(policy.confirm_all, confirm_all, "level {raw} confirm_all");
            assert_eq!(
                policy.confirm_destructive, confirm_destructive,
                "level {raw} confirm_destructive"
            );
            assert_eq!(
                policy.allow_send_without_confirm, allow_send,
                "level {raw} allow_send_without_confirm"
            );
            assert!(!policy.allow_passwords, "level {raw} passwords off");
            assert!(!policy.allow_payments, "level {raw} payments off");
            assert!(!policy.allow_terminal, "level {raw} terminal off");
        }
    }

    #[test]
    fn autonomy_policy_passwords_require_level_three_and_opt_in() {
        for level in 0..=4u8 {
            for opt_in in [false, true] {
                let mut config = default_config();
                config.autonomy.level = level;
                config.autonomy.allow_passwords = opt_in;
                let policy = config.autonomy_policy();
                let expected = opt_in && level >= 3;
                assert_eq!(policy.allow_passwords, expected, "level {level}, opt_in {opt_in}");
            }
        }
    }

    #[test]
    fn autonomy_policy_payments_require_full_level_and_opt_in() {
        for level in 0..=4u8 {
            for opt_in in [false, true] {
                let mut config = default_config();
                config.autonomy.level = level;
                config.autonomy.allow_payments = opt_in;
                let policy = config.autonomy_policy();
                let expected = opt_in && level == 4;
                assert_eq!(policy.allow_payments, expected, "level {level}, opt_in {opt_in}");
            }
        }
    }

    #[test]
    fn autonomy_policy_terminal_requires_full_level_and_opt_in() {
        for level in 0..=4u8 {
            for opt_in in [false, true] {
                let mut config = default_config();
                config.autonomy.level = level;
                config.autonomy.allow_terminal = opt_in;
                let policy = config.autonomy_policy();
                let expected = opt_in && level == 4;
                assert_eq!(policy.allow_terminal, expected, "level {level}, opt_in {opt_in}");
            }
        }
    }

    #[test]
    fn autonomy_policy_send_without_confirm_is_enabled_by_level() {
        for level in 0..=4u8 {
            for flag in [false, true] {
                let mut config = default_config();
                config.autonomy.level = level;
                config.autonomy.allow_send_without_confirm = flag;
                let policy = config.autonomy_policy();
                assert_eq!(
                    policy.allow_send_without_confirm,
                    level == 4 || (flag && level == 3),
                    "level {level}, flag {flag}"
                );
            }
        }
    }

    #[test]
    fn autonomy_policy_clamps_out_of_range_level() {
        let mut config = default_config();
        config.autonomy.level = 200;
        config.autonomy.allow_passwords = true;
        config.autonomy.allow_payments = true;
        config.autonomy.allow_send_without_confirm = true;
        assert_eq!(config.autonomy_level(), AutonomyLevel::Full);
        let policy = config.autonomy_policy();
        assert_eq!(policy.level, AutonomyLevel::Full);
        assert!(policy.allow_actions);
        assert!(!policy.confirm_all);
        assert!(!policy.confirm_destructive);
        assert!(policy.allow_send_without_confirm);
        assert!(policy.allow_passwords);
        assert!(policy.allow_payments);
    }

    #[test]
    fn default_config_policy_is_cautious() {
        let policy = default_config().autonomy_policy();
        assert_eq!(policy.level, AutonomyLevel::Cautious);
        assert!(policy.allow_actions);
        assert!(!policy.confirm_all);
        assert!(policy.confirm_destructive);
        assert!(!policy.allow_send_without_confirm);
        assert!(!policy.allow_passwords);
        assert!(!policy.allow_payments);
        assert_eq!(CONFIG_VERSION, 1);
    }
}
