//! Global push-to-talk hotkey (Win32 `RegisterHotKey` on a dedicated message-loop thread).

use crate::VoiceError;

/// Win32 `MOD_ALT`.
pub const MOD_ALT: u32 = 0x0001;
/// Win32 `MOD_CONTROL`.
pub const MOD_CONTROL: u32 = 0x0002;
/// Win32 `MOD_SHIFT`.
pub const MOD_SHIFT: u32 = 0x0004;
/// Win32 `MOD_WIN`.
pub const MOD_WIN: u32 = 0x0008;
/// Win32 `MOD_NOREPEAT` (added automatically when registering the hotkey).
pub const MOD_NOREPEAT: u32 = 0x4000;

/// Event emitted by [`Hotkey`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyEvent {
    /// The registered key combination was pressed (key-down; repeats are suppressed via `MOD_NOREPEAT`).
    Pressed,
}

/// Parsed key combination: Win32 modifier bitmask plus virtual-key code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotkeySpec {
    /// Combination of [`MOD_CONTROL`], [`MOD_SHIFT`], [`MOD_ALT`], [`MOD_WIN`] (without `MOD_NOREPEAT`).
    pub modifiers: u32,
    /// Win32 virtual-key code (e.g. `0x78` for F9, `0x20` for space).
    pub vk: u32,
}

/// Parse a hotkey string such as `"f9"`, `"ctrl+space"`, `"ctrl+alt+space"` or `"ctrl+shift+F12"`.
///
/// Modifiers: `ctrl`/`control`, `shift`, `alt`, `win`. Keys: `f1`..`f24`, `space`, `enter`,
/// `tab`, `esc`, `backspace`, `delete`, `insert`, `home`, `end`, `pageup`, `pagedown`, arrows,
/// `pause`, `printscreen`, single letters `a`..`z` and digits `0`..`9`. Case-insensitive.
pub fn parse_hotkey(key: &str) -> Result<HotkeySpec, VoiceError> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err(VoiceError::Hotkey(
            "klávesová zkratka je prázdná (např. f9, ctrl+space, ctrl+alt+space)".to_string(),
        ));
    }

    let mut modifiers = 0u32;
    let mut vk: Option<u32> = None;
    for raw in trimmed.split('+') {
        let token = raw.trim().to_ascii_lowercase();
        if token.is_empty() {
            return Err(VoiceError::Hotkey(format!(
                "neplatná klávesová zkratka `{trimmed}` – prázdná část mezi `+`"
            )));
        }
        if let Some(bit) = modifier_bit(&token) {
            modifiers |= bit;
            continue;
        }
        if let Some(code) = key_code(&token) {
            if vk.is_some() {
                return Err(VoiceError::Hotkey(format!(
                    "neplatná klávesová zkratka `{trimmed}` – může obsahovat jen jednu klávesu"
                )));
            }
            vk = Some(code);
            continue;
        }
        return Err(VoiceError::Hotkey(format!(
            "neznámý klíč `{}` v klávesové zkratce `{trimmed}` (podporuji např. f1–f24, space, enter, esc, tab, a–z, 0–9, šipky)",
            raw.trim()
        )));
    }

    let vk = vk.ok_or_else(|| {
        VoiceError::Hotkey(format!(
            "v klávesové zkratce `{trimmed}` chybí klávesa (samotné modifikátory nestačí)"
        ))
    })?;
    Ok(HotkeySpec { modifiers, vk })
}

fn modifier_bit(token: &str) -> Option<u32> {
    match token {
        "ctrl" | "control" => Some(MOD_CONTROL),
        "shift" => Some(MOD_SHIFT),
        "alt" => Some(MOD_ALT),
        "win" | "windows" => Some(MOD_WIN),
        _ => None,
    }
}

fn key_code(token: &str) -> Option<u32> {
    if let Some(rest) = token.strip_prefix('f') {
        if let Ok(number) = rest.parse::<u32>() {
            if (1..=24).contains(&number) {
                return Some(0x70 + (number - 1));
            }
        }
    }

    let mut chars = token.chars();
    if let (Some(single), None) = (chars.next(), chars.next()) {
        if single.is_ascii_lowercase() {
            return Some(single.to_ascii_uppercase() as u32);
        }
        if single.is_ascii_digit() {
            return Some(single as u32);
        }
    }

    match token {
        "space" => Some(0x20),
        "enter" | "return" => Some(0x0D),
        "tab" => Some(0x09),
        "esc" | "escape" => Some(0x1B),
        "backspace" | "bksp" => Some(0x08),
        "delete" | "del" => Some(0x2E),
        "insert" | "ins" => Some(0x2D),
        "home" => Some(0x24),
        "end" => Some(0x23),
        "pageup" | "pgup" => Some(0x21),
        "pagedown" | "pgdn" => Some(0x22),
        "up" => Some(0x26),
        "down" => Some(0x28),
        "left" => Some(0x25),
        "right" => Some(0x27),
        "pause" => Some(0x13),
        "printscreen" | "prtsc" => Some(0x2C),
        _ => None,
    }
}

#[cfg(windows)]
mod imp {
    use std::ptr;
    use std::sync::mpsc;
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    use tokio::sync::mpsc::UnboundedReceiver;
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, PeekMessageW, PostThreadMessageW, TranslateMessage, MSG,
        PM_NOREMOVE, WM_HOTKEY, WM_QUIT,
    };

    use super::{parse_hotkey, HotkeyEvent, HotkeySpec, MOD_NOREPEAT};
    use crate::VoiceError;

    /// Arbitrary application hotkey id (`"PL"`), unique within this process.
    const HOTKEY_ID: i32 = 0x504C;

    /// Handle to a registered global hotkey. Dropping it unregisters the hotkey and joins
    /// the message-loop thread.
    pub struct Hotkey {
        thread_id: u32,
        join: Option<JoinHandle<()>>,
    }

    impl Hotkey {
        /// Register a global hotkey such as `"f9"` or `"ctrl+alt+space"`.
        ///
        /// Waits until the hotkey is actually registered, so an invalid combination or one
        /// already taken by another application returns `Err(VoiceError::Hotkey)`.
        pub fn start(key: &str) -> Result<(Self, UnboundedReceiver<HotkeyEvent>), VoiceError> {
            let spec = parse_hotkey(key)?;
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<u32, String>>(1);
            let label = key.trim().to_string();
            let join = thread::Builder::new()
                .name("pilot-hotkey".to_string())
                .spawn(move || hotkey_thread(spec, label, tx, ready_tx))
                .map_err(|error| {
                    VoiceError::Hotkey(format!(
                        "nepodařilo se spustit vlákno pro globální klávesovou zkratku: {error}"
                    ))
                })?;

            match ready_rx.recv_timeout(Duration::from_secs(5)) {
                Ok(Ok(thread_id)) => Ok((
                    Self {
                        thread_id,
                        join: Some(join),
                    },
                    rx,
                )),
                Ok(Err(message)) => {
                    let _ = join.join();
                    Err(VoiceError::Hotkey(message))
                }
                Err(error) => {
                    let _ = join.join();
                    Err(VoiceError::Hotkey(format!(
                        "vlákno klávesové zkratky neodpovědělo: {error}"
                    )))
                }
            }
        }
    }

    impl Drop for Hotkey {
        fn drop(&mut self) {
            if let Some(join) = self.join.take() {
                // The thread created its message queue before signalling readiness, so this
                // WM_QUIT always lands in its queue and wakes GetMessageW.
                unsafe {
                    PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
                }
                let _ = join.join();
            }
        }
    }

    fn hotkey_thread(
        spec: HotkeySpec,
        label: String,
        tx: tokio::sync::mpsc::UnboundedSender<HotkeyEvent>,
        ready_tx: mpsc::SyncSender<Result<u32, String>>,
    ) {
        let thread_id = unsafe { GetCurrentThreadId() };
        let mut msg = MSG::default();
        // Force creation of this thread's message queue before RegisterHotKey / PostThreadMessage.
        unsafe {
            PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_NOREMOVE);
        }

        let modifiers: HOT_KEY_MODIFIERS = spec.modifiers | MOD_NOREPEAT;
        let registered = unsafe { RegisterHotKey(ptr::null_mut(), HOTKEY_ID, modifiers, spec.vk) };
        if registered == 0 {
            let code = unsafe { GetLastError() };
            let os_message = std::io::Error::from_raw_os_error(code as i32);
            let _ = ready_tx.send(Err(format!(
                "globální klávesovou zkratku `{label}` se nepodařilo zaregistrovat (možná ji už používá jiná aplikace): {os_message} (kód {code})"
            )));
            return;
        }
        let _ = ready_tx.send(Ok(thread_id));

        loop {
            let result = unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) };
            if result == 0 || result == -1 {
                break;
            }
            if msg.message == WM_HOTKEY {
                if tx.send(HotkeyEvent::Pressed).is_err() {
                    // Receiver was dropped; stop listening and clean up.
                    break;
                }
            } else {
                unsafe {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }

        unsafe {
            UnregisterHotKey(ptr::null_mut(), HOTKEY_ID);
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use tokio::sync::mpsc::UnboundedReceiver;

    use super::{parse_hotkey, HotkeyEvent};
    use crate::VoiceError;

    /// Non-Windows stub: global hotkeys are Windows-only.
    pub struct Hotkey {
        _private: (),
    }

    impl Hotkey {
        pub fn start(key: &str) -> Result<(Self, UnboundedReceiver<HotkeyEvent>), VoiceError> {
            parse_hotkey(key)?;
            Err(VoiceError::Hotkey(
                "globální klávesové zkratky jsou dostupné jen ve Windows".to_string(),
            ))
        }
    }
}

pub use imp::Hotkey;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_function_keys() {
        assert_eq!(
            parse_hotkey("f9").unwrap(),
            HotkeySpec {
                modifiers: 0,
                vk: 0x78
            }
        );
        assert_eq!(
            parse_hotkey("F10").unwrap(),
            HotkeySpec {
                modifiers: 0,
                vk: 0x79
            }
        );
        assert_eq!(
            parse_hotkey(" f1 ").unwrap(),
            HotkeySpec {
                modifiers: 0,
                vk: 0x70
            }
        );
        assert_eq!(
            parse_hotkey("f24").unwrap(),
            HotkeySpec {
                modifiers: 0,
                vk: 0x87
            }
        );
        assert_eq!(
            parse_hotkey("F12").unwrap(),
            HotkeySpec {
                modifiers: 0,
                vk: 0x7B
            }
        );
    }

    #[test]
    fn parses_modifiers_and_named_keys() {
        assert_eq!(
            parse_hotkey("ctrl+space").unwrap(),
            HotkeySpec {
                modifiers: MOD_CONTROL,
                vk: 0x20
            }
        );
        assert_eq!(
            parse_hotkey("control+space").unwrap(),
            HotkeySpec {
                modifiers: MOD_CONTROL,
                vk: 0x20
            }
        );
        assert_eq!(
            parse_hotkey("ctrl+alt+space").unwrap(),
            HotkeySpec {
                modifiers: MOD_CONTROL | MOD_ALT,
                vk: 0x20
            }
        );
        assert_eq!(
            parse_hotkey("Ctrl + Shift + F11").unwrap(),
            HotkeySpec {
                modifiers: MOD_CONTROL | MOD_SHIFT,
                vk: 0x7A
            }
        );
        assert_eq!(
            parse_hotkey("ctrl+shift+alt+win+a").unwrap(),
            HotkeySpec {
                modifiers: MOD_CONTROL | MOD_SHIFT | MOD_ALT | MOD_WIN,
                vk: 0x41,
            }
        );
        assert_eq!(
            parse_hotkey("win+windows+7").unwrap(),
            HotkeySpec {
                modifiers: MOD_WIN,
                vk: 0x37
            }
        );
        assert_eq!(
            parse_hotkey("alt+enter").unwrap(),
            HotkeySpec {
                modifiers: MOD_ALT,
                vk: 0x0D
            }
        );
        assert_eq!(parse_hotkey("esc").unwrap().vk, 0x1B);
        assert_eq!(parse_hotkey("tab").unwrap().vk, 0x09);
        assert_eq!(parse_hotkey("z").unwrap().vk, 0x5A);
        assert_eq!(parse_hotkey("0").unwrap().vk, 0x30);
        assert_eq!(parse_hotkey("pagedown").unwrap().vk, 0x22);
        assert_eq!(parse_hotkey("up").unwrap().vk, 0x26);
    }

    #[test]
    fn rejects_invalid_hotkeys_with_hotkey_error() {
        for bad in [
            "",
            "   ",
            "ctrl+",
            "+",
            "ctrl++space",
            "ctrl+alt",
            "ctrl+foo",
            "foo",
            "f0",
            "f25",
            "ctrl+space+a",
            "space+space",
        ] {
            let error = parse_hotkey(bad).expect_err("must reject");
            assert!(
                matches!(error, VoiceError::Hotkey(_)),
                "{bad:?} produced {error:?}"
            );
        }
    }
}
