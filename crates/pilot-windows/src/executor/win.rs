//! Windows desktop executor: mode gate, `Drive`-mode raw input built on
//! `SendInput`/`ShellExecuteW`, best-effort UI Automation for element
//! snapshots and `#N` element commands, and the guide-ink overlay.
//!
//! `DryRun` never touches the desktop. `Guide` refuses acting commands and
//! draws ink commands on the click-through overlay. `Background` acts only on
//! `#N` elements through UI Automation (raw coordinates/keys are refused).
//! `Drive` posts real mouse/keyboard/shell actions, draws ink and also
//! supports `#N` element commands via UI Automation. Password fields are
//! always refused. Keys and mouse buttons held via `hold` are tracked and
//! released on `release_all` or when the executor is dropped.

use std::ptr::{null, null_mut};
use std::thread;
use std::time::Duration;

use pilot_client::Executor;
use pilot_lines::{Button, Command, PointTarget};
use pilot_protocol::{ElementInfo, ElementRect, Mode};

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT, VK_RETURN, VK_TAB,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOWNORMAL, WHEEL_DELTA,
};

use super::keys::{self, KeyCombo, KeySpec};
use super::uia::{self, ElementSnapshot, TypeMethod};
use crate::helpers::{
    normalize_abs, to_wide_nul, HeldAction, HeldKey, HeldState, INJECTED_EXTRA_INFO,
};
use crate::ink::{InkItem, InkOverlay, InkRect};

/// Upper bound for `wait` so a bad plan cannot hang the client forever.
const MAX_WAIT_MS: u64 = 60_000;
/// Parser already limits click count to 20; clamp defensively anyway.
const MAX_CLICK_COUNT: u32 = 20;
const CLICK_HOLD: Duration = Duration::from_millis(20);
const MULTI_CLICK_GAP: Duration = Duration::from_millis(70);
const MOVE_SETTLE: Duration = Duration::from_millis(12);
const DRAG_STEPS: i64 = 12;
const DRAG_STEP_DELAY: Duration = Duration::from_millis(15);
/// Number of keyboard events per `SendInput` call while typing.
const TYPE_BATCH: usize = 64;
/// Maximum wheel notches per axis for one `scroll` command.
const MAX_SCROLL_NOTCHES: i32 = 120;

/// Desktop executor backed by Windows APIs: `SendInput`/`ShellExecuteW` for
/// raw `Drive` actions and UI Automation for element snapshots and `#N`
/// element commands (`Background` and `Drive`).
pub struct WindowsExecutor {
    mode: Mode,
    private_app: Option<String>,
    /// Last UI Automation snapshot of the foreground window (plain `Send` data,
    /// no COM pointers).
    snapshot: ElementSnapshot,
    /// Guide ink overlay, started lazily on the first real ink command and
    /// closed when the executor drops.
    ink: Option<InkOverlay>,
    /// Keys and mouse buttons still held through `hold` left by the plan.
    held: HeldState,
    /// Virtual-screen origin `(left, top)` of the monitor whose screenshot the
    /// planner is currently looking at; raw coordinate commands are relative to it.
    capture_origin: (i32, i32),
}

/// Which element action `execute_element` should run.
enum ElementAction<'a> {
    Press,
    Focus,
    Type(&'a str),
}

/// True for `press #N`, `focus #N` and `type #N "..."`.
fn is_element_command(command: &Command) -> bool {
    matches!(
        command,
        Command::PressElement { .. }
            | Command::Focus { .. }
            | Command::Type {
                target: Some(_),
                ..
            }
    )
}

impl WindowsExecutor {
    pub fn new(mode: Mode, private_app: Option<String>) -> Result<Self, String> {
        Ok(Self {
            mode,
            private_app,
            snapshot: ElementSnapshot::default(),
            ink: None,
            held: HeldState::default(),
            capture_origin: (0, 0),
        })
    }

    /// Release every key and mouse button still held via `hold` /
    /// `hold mouse`, using `SendInput`. Never panics; errors are ignored so it
    /// is safe to call from `Drop` or an emergency stop path.
    pub fn release_all(&mut self) {
        if self.held.is_empty() {
            return;
        }
        let actions = self.held.take_releases();
        let inputs = release_inputs(&actions);
        let _ = send_inputs(&inputs, "uvolnění držených vstupů");
    }

    /// Translate one ink command into an overlay item, validating element
    /// targets against the stored snapshot. `Clear` (and non-ink commands)
    /// yield `None`; errors carry clear Czech messages.
    fn ink_item_for(&self, command: &Command) -> Result<Option<InkItem>, String> {
        let (ox, oy) = self.capture_origin;
        let item = match command {
            Command::Point { target, label } => match target {
                PointTarget::Coords { x, y } => Some(InkItem::Point {
                    x: *x + ox,
                    y: *y + oy,
                    label: label.clone(),
                }),
                PointTarget::Element(index) => {
                    let Some(entry) = self.snapshot.get(*index) else {
                        return Err(uia::stale_error(*index));
                    };
                    let Some(rect) = entry.rect else {
                        return Err(uia::missing_rect_error(*index));
                    };
                    let Some((x, y)) = rect.center() else {
                        return Err(uia::missing_rect_error(*index));
                    };
                    Some(InkItem::Point {
                        x,
                        y,
                        label: label.clone(),
                    })
                }
                PointTarget::PointerLane(_) => {
                    return Err("Pointer lane není v této verzi dostupný".to_string());
                }
            },
            Command::Circle { x, y, r } => Some(InkItem::Circle {
                x: *x + ox,
                y: *y + oy,
                r: r.abs().max(1),
            }),
            Command::Arrow { x1, y1, x2, y2 } => Some(InkItem::Arrow {
                x1: *x1 + ox,
                y1: *y1 + oy,
                x2: *x2 + ox,
                y2: *y2 + oy,
            }),
            Command::Highlight { x, y, w, h } => Some(InkItem::Highlight {
                rect: InkRect::new(*x + ox, *y + oy, *w, *h),
            }),
            Command::Clear => None,
            _ => return Ok(None),
        };
        Ok(item)
    }

    /// Draw or clear guide ink. Validation happens in every build; the actual
    /// overlay is a no-op test double in unit-test builds so cargo tests never
    /// create desktop windows.
    fn execute_ink(
        &mut self,
        command: &Command,
        raw_line: &str,
        tag: &str,
    ) -> Result<String, String> {
        match self.ink_item_for(command)? {
            Some(item) => {
                if self.ink.is_none() {
                    self.ink = Some(
                        InkOverlay::spawn()
                            .map_err(|err| format!("nelze otevřít ink overlay: {err}"))?,
                    );
                }
                if let Some(overlay) = &self.ink {
                    overlay.draw(item);
                }
            }
            None => {
                if let Some(overlay) = &self.ink {
                    overlay.clear();
                }
            }
        }
        Ok(format!("[{tag}] {raw_line}"))
    }

    fn background_error(&self) -> String {
        let base = "Background režim ovládá jen prvky #N přes UI Automation; souřadnicové příkazy použij --mode drive nebo --mode dry-run";
        match &self.private_app {
            Some(app) => format!("{base} (privátní aplikace: {app})"),
            None => base.to_string(),
        }
    }

    /// Execute a `#N` element command through UI Automation in `Background`
    /// or `Drive` mode. The snapshot table must still match the screen.
    fn execute_element(&self, command: &Command, _raw_line: &str) -> Result<String, String> {
        let (index, action) = match command {
            Command::PressElement { index } => (*index, ElementAction::Press),
            Command::Focus { index } => (*index, ElementAction::Focus),
            Command::Type {
                target: Some(index),
                text,
            } => (*index, ElementAction::Type(text.as_str())),
            // The caller only routes element commands here.
            _ => return Err("Nepodporovaný prvek: chybí číslo prvku.".to_string()),
        };
        let snapshot = &self.snapshot;
        let Some(entry) = snapshot.get(index) else {
            return Err(uia::stale_error(index));
        };
        if entry.is_password {
            return Err(uia::password_error(index));
        }
        let name = entry.name.clone();
        match action {
            ElementAction::Press => {
                uia::press_element(snapshot, entry)?;
                Ok(format!("[uia] stisknuto #{index} {name}"))
            }
            ElementAction::Focus => {
                uia::focus_element(snapshot, entry)?;
                Ok(format!("[uia] zaměřeno #{index} {name}"))
            }
            ElementAction::Type(text) => {
                match uia::type_into_element(snapshot, entry, text)? {
                    TypeMethod::ValuePattern => {}
                    TypeMethod::SendInput => {
                        // UIA moved focus to the element; type Czech/Unicode
                        // text through the existing SendInput helper.
                        thread::sleep(Duration::from_millis(30));
                        type_text(text)?;
                    }
                }
                Ok(format!("[uia] napsáno #{index} {name}"))
            }
        }
    }
}

impl Executor for WindowsExecutor {
    fn execute(&mut self, command: &Command, raw_line: &str) -> Result<String, String> {
        match self.mode {
            Mode::DryRun => {
                // Planning mode: echo the command, never touch the desktop.
                return Ok(format!("[dry-run] {raw_line}"));
            }
            Mode::Guide => {
                if command.is_acting() {
                    return Err("Guide režim neprovádí akce na ploše.".to_string());
                }
                if command.is_ink() {
                    // Guide never posts input; ink is drawn on the overlay.
                    return self.execute_ink(command, raw_line, "guide");
                }
                return Ok(format!("[guide] {raw_line}"));
            }
            Mode::Background => {
                // Background acts only on numbered elements through UIA.
                if is_element_command(command) {
                    return self.execute_element(command, raw_line);
                }
                if command.is_acting() {
                    return Err(self.background_error());
                }
                if command.is_ink() {
                    return Ok(format!("[background] {raw_line}"));
                }
                return execute_control(command, raw_line, "background");
            }
            Mode::Drive => {}
        }

        if command.is_ink() {
            // Draw on the guide ink overlay; never post input for ink commands.
            return self.execute_ink(command, raw_line, "ink");
        }
        if is_element_command(command) {
            return self.execute_element(command, raw_line);
        }
        if command.is_acting() {
            return self.execute_acting(command, raw_line);
        }
        execute_control(command, raw_line, "drive")
    }

    fn mode(&self) -> Mode {
        self.mode
    }

    fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    fn release_all(&mut self) {
        WindowsExecutor::release_all(self);
    }

    /// Read the foreground window's actionable controls via UI Automation and
    /// remember them for `#N` element commands. Read-only; safe in any mode.
    /// Returns an empty table when no foreground window or UI Automation is
    /// available.
    fn snapshot_elements(&mut self) -> Vec<ElementInfo> {
        self.snapshot = uia::snapshot_foreground();
        self.snapshot
            .entries
            .iter()
            .map(element_info_from_entry)
            .collect()
    }

    /// True when the focused UI Automation element is a password field; any
    /// failure reports `false`.
    fn secure_focus(&mut self) -> bool {
        uia::is_secure_focus()
    }

    fn set_capture_viewport(&mut self, origin: Option<(i32, i32)>) {
        self.capture_origin = origin.unwrap_or((0, 0));
    }
}

/// Control / meta commands: no desktop input, only `wait` sleeps briefly.
fn execute_control(command: &Command, raw_line: &str, tag: &str) -> Result<String, String> {
    match command {
        Command::Wait { ms } => {
            let wait = (*ms).min(MAX_WAIT_MS);
            if wait > 0 {
                thread::sleep(Duration::from_millis(wait));
            }
        }
        Command::Inspect { .. } => {
            // Screen capture is driven by the brain/client, nothing to post.
        }
        Command::Say { .. } | Command::Done { .. } => {
            // Speech is rendered by the presenter, not by the executor.
        }
        Command::TaskAdd { .. }
        | Command::TaskActivate { .. }
        | Command::TaskDone { .. }
        | Command::Note { .. }
        | Command::Remember { .. }
        | Command::Forget { .. }
        | Command::AutomationAdd { .. }
        | Command::AutomationPause { .. }
        | Command::AutomationResume { .. }
        | Command::AutomationRemove { .. } => {
            // Task list, knowledge and automations live in the brain.
        }
        _ => {}
    }
    Ok(format!("[{tag}] {raw_line}"))
}

impl Drop for WindowsExecutor {
    fn drop(&mut self) {
        // Never leave a key or mouse button stuck down after a session/task.
        self.release_all();
    }
}

impl WindowsExecutor {
    /// Execute an acting command for real (`Drive` mode only). Held keys and
    /// mouse buttons are remembered so `release_all` / `Drop` can clean up.
    fn execute_acting(&mut self, command: &Command, raw_line: &str) -> Result<String, String> {
        let (ox, oy) = self.capture_origin;
        match command {
            Command::Move { x, y } => move_cursor(x + ox, y + oy)?,
            Command::Click {
                x,
                y,
                button,
                count,
            } => click_at(x + ox, y + oy, *button, *count)?,
            Command::DoubleClick { x, y } => click_at(x + ox, y + oy, Button::Left, 2)?,
            Command::Drag { x1, y1, x2, y2 } => {
                drag(x1 + ox, y1 + oy, x2 + ox, y2 + oy)?
            }
            Command::Scroll { x, y, dx, dy } => scroll(x + ox, y + oy, *dx, *dy)?,
            Command::Type { text, target } => {
                // Targeted typing is routed through `execute_element` (UIA).
                if target.is_some() {
                    return Err("Prvek #N lze ovládat jen přes UI Automation.".to_string());
                }
                type_text(text)?;
            }
            Command::Press { keys } => {
                let combo = keys::parse_key_combo(keys)?;
                press_combo(&combo)?;
            }
            // Element commands are routed through `execute_element` (UIA).
            Command::PressElement { .. } | Command::Focus { .. } => {
                return Err("Prvek #N lze ovládat jen přes UI Automation.".to_string());
            }
            Command::Hold { key } => {
                let spec = keys::parse_single_key(key)?;
                send_key(&spec, false)?;
                self.held.press_key(HeldKey {
                    vk: spec.vk,
                    extended: spec.extended,
                });
            }
            Command::Release { key } => {
                let spec = keys::parse_single_key(key)?;
                send_key(&spec, true)?;
                self.held.release_key(HeldKey {
                    vk: spec.vk,
                    extended: spec.extended,
                });
            }
            Command::HoldMouse { button } => {
                send_mouse_button(*button, false)?;
                self.held.press_button(*button);
            }
            Command::ReleaseMouse { button } => {
                send_mouse_button(*button, true)?;
                self.held.release_button(*button);
            }
            Command::Open { target } => open_target(target)?,
            // Non-acting commands are filtered out by the caller.
            _ => {}
        }
        Ok(format!("[drive] {raw_line}"))
    }
}

// ---------------------------------------------------------------------------
// Low-level SendInput helpers
// ---------------------------------------------------------------------------

fn last_error() -> u32 {
    // SAFETY: GetLastError has no preconditions.
    unsafe { GetLastError() }
}

fn key_input(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                // Tag synthetic input so the Esc stop watcher ignores it.
                dwExtraInfo: INJECTED_EXTRA_INFO,
            },
        },
    }
}

fn mouse_input(dx: i32, dy: i32, data: u32, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: INJECTED_EXTRA_INFO,
            },
        },
    }
}

/// Build the release `INPUT` events for the planned held actions. Pure data:
/// never calls `SendInput`, so it is safe to unit test.
fn release_inputs(actions: &[HeldAction]) -> Vec<INPUT> {
    let mut inputs = Vec::with_capacity(actions.len());
    for action in actions {
        match *action {
            HeldAction::KeyUp(key) => {
                inputs.push(key_input_for(key.vk, key.extended, true));
            }
            HeldAction::MouseUp(button) => {
                let (_, up) = button_flags(button);
                inputs.push(mouse_input(0, 0, 0, up));
            }
        }
    }
    inputs
}

fn send_inputs(inputs: &[INPUT], action: &str) -> Result<(), String> {
    if inputs.is_empty() {
        return Ok(());
    }
    // SAFETY: `inputs` is a valid slice of initialised INPUT structs and
    // cbSize is the size of INPUT for this target.
    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        )
    };
    if sent as usize == inputs.len() {
        Ok(())
    } else {
        Err(format!(
            "{action} se nezdařilo (SendInput odeslal {sent}/{} událostí, chyba Win32 {})",
            inputs.len(),
            last_error()
        ))
    }
}

/// Bounding box of the virtual screen as `(x, y, width, height)`.
fn virtual_screen() -> (i32, i32, i32, i32) {
    // SAFETY: GetSystemMetrics only reads system parameters.
    unsafe {
        let mut vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let mut vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let mut vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let mut vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if vw <= 0 || vh <= 0 {
            vx = 0;
            vy = 0;
            vw = GetSystemMetrics(SM_CXSCREEN).max(1);
            vh = GetSystemMetrics(SM_CYSCREEN).max(1);
        }
        (vx, vy, vw, vh)
    }
}

/// Absolute mouse move to a virtual-screen pixel position.
fn abs_move_input(x: i32, y: i32) -> INPUT {
    let (vx, vy, vw, vh) = virtual_screen();
    let (nx, ny) = normalize_abs(x, y, vx, vy, vw, vh);
    mouse_input(
        nx,
        ny,
        0,
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
    )
}

fn move_cursor(x: i32, y: i32) -> Result<(), String> {
    send_inputs(
        &[abs_move_input(x, y)],
        &format!("přesun kurzoru na {x},{y}"),
    )
}

fn button_flags(button: Button) -> (u32, u32) {
    match button {
        Button::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
        Button::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        Button::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
    }
}

fn click_at(x: i32, y: i32, button: Button, count: u32) -> Result<(), String> {
    let (down, up) = button_flags(button);
    let count = count.clamp(1, MAX_CLICK_COUNT);
    move_cursor(x, y)?;
    thread::sleep(MOVE_SETTLE);
    for index in 0..count {
        send_inputs(&[mouse_input(0, 0, 0, down)], "stisk tlačítka myši")?;
        thread::sleep(CLICK_HOLD);
        send_inputs(&[mouse_input(0, 0, 0, up)], "uvolnění tlačítka myši")?;
        if index + 1 < count {
            thread::sleep(MULTI_CLICK_GAP);
        }
    }
    Ok(())
}

fn drag(x1: i32, y1: i32, x2: i32, y2: i32) -> Result<(), String> {
    move_cursor(x1, y1)?;
    thread::sleep(Duration::from_millis(15));
    send_inputs(
        &[mouse_input(0, 0, 0, MOUSEEVENTF_LEFTDOWN)],
        "stisk levého tlačítka pro tažení",
    )?;
    let mut result = Ok(());
    let dx = x2 as i64 - x1 as i64;
    let dy = y2 as i64 - y1 as i64;
    for step in 1..=DRAG_STEPS {
        let x = x1 + (dx * step / DRAG_STEPS) as i32;
        let y = y1 + (dy * step / DRAG_STEPS) as i32;
        if let Err(err) = send_inputs(&[abs_move_input(x, y)], "pohyb při tažení") {
            result = Err(err);
            break;
        }
        thread::sleep(DRAG_STEP_DELAY);
    }
    thread::sleep(Duration::from_millis(30));
    // Always release the button, even if a move failed mid-drag.
    if let Err(err) = send_inputs(
        &[mouse_input(0, 0, 0, MOUSEEVENTF_LEFTUP)],
        "uvolnění tlačítka po tažení",
    ) {
        if result.is_ok() {
            result = Err(err);
        }
    }
    result
}

/// Convert an element snapshot entry into the wire element table, including
/// its bounding rectangle when UIA reported a valid one.
fn element_info_from_entry(entry: &uia::SnapshotEntry) -> ElementInfo {
    let rect = entry
        .rect
        .filter(|rect| rect.is_valid())
        .map(|rect| ElementRect::new(rect.left, rect.top, rect.width(), rect.height()));
    ElementInfo {
        index: entry.index,
        name: entry.name.clone(),
        role: entry.role.clone(),
        is_password: entry.is_password,
        rect,
    }
}

/// Clamp wheel notches to a safe range and convert them to `mouseData` units.
/// Pure integer math: no overflow even for extreme plan values.
fn scroll_delta_units(notches: i32) -> i32 {
    notches
        .clamp(-MAX_SCROLL_NOTCHES, MAX_SCROLL_NOTCHES)
        .saturating_mul(WHEEL_DELTA as i32)
}

fn scroll(x: i32, y: i32, dx: i32, dy: i32) -> Result<(), String> {
    move_cursor(x, y)?;
    thread::sleep(MOVE_SETTLE);
    let mut inputs = Vec::new();
    let dy = dy.clamp(-MAX_SCROLL_NOTCHES, MAX_SCROLL_NOTCHES);
    let dx = dx.clamp(-MAX_SCROLL_NOTCHES, MAX_SCROLL_NOTCHES);
    if dy != 0 {
        inputs.push(mouse_input(
            0,
            0,
            scroll_delta_units(dy) as u32,
            MOUSEEVENTF_WHEEL,
        ));
    }
    if dx != 0 {
        inputs.push(mouse_input(
            0,
            0,
            scroll_delta_units(dx) as u32,
            MOUSEEVENTF_HWHEEL,
        ));
    }
    if inputs.is_empty() {
        return Ok(());
    }
    send_inputs(&inputs, "kolečko myši")
}

fn send_mouse_button(button: Button, release: bool) -> Result<(), String> {
    let (down, up) = button_flags(button);
    let flag = if release { up } else { down };
    send_inputs(
        &[mouse_input(0, 0, 0, flag)],
        if release {
            "uvolnění tlačítka myši"
        } else {
            "stisk tlačítka myši"
        },
    )
}

/// Build the `INPUT` events that type `text` using `KEYEVENTF_UNICODE` (Czech
/// diacritics and surrogate pairs included). Newlines and tabs are sent as
/// virtual keys because many edit controls ignore them as Unicode characters.
fn text_inputs(text: &str) -> Vec<INPUT> {
    let mut inputs: Vec<INPUT> = Vec::with_capacity(text.len().saturating_mul(2));
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                inputs.push(key_input_for(VK_RETURN, false, false));
                inputs.push(key_input_for(VK_RETURN, false, true));
            }
            '\n' => {
                inputs.push(key_input_for(VK_RETURN, false, false));
                inputs.push(key_input_for(VK_RETURN, false, true));
            }
            '\t' => {
                inputs.push(key_input_for(VK_TAB, false, false));
                inputs.push(key_input_for(VK_TAB, false, true));
            }
            _ => {
                let mut buf = [0u16; 2];
                for unit in ch.encode_utf16(&mut buf) {
                    inputs.push(key_input(0, *unit, KEYEVENTF_UNICODE));
                    inputs.push(key_input(0, *unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
                }
            }
        }
    }
    inputs
}

/// Type `text` for real, in batches that keep surrogate pairs together.
fn type_text(text: &str) -> Result<(), String> {
    let inputs = text_inputs(text);
    for chunk in inputs.chunks(TYPE_BATCH) {
        send_inputs(chunk, "psaní textu")?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Keyboard helpers
// ---------------------------------------------------------------------------

fn vk_scan(vk: u16) -> u16 {
    // SAFETY: MapVirtualKeyW is a pure translation call.
    unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16 }
}

fn key_input_for(vk: u16, extended: bool, keyup: bool) -> INPUT {
    let mut flags: u32 = 0;
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if keyup {
        flags |= KEYEVENTF_KEYUP;
    }
    key_input(vk, vk_scan(vk), flags)
}

/// Build modifier-down, key-down/up, modifier-up events for a combination.
fn combo_inputs(combo: &KeyCombo) -> Vec<INPUT> {
    let mut inputs = Vec::with_capacity(combo.modifiers.len() * 2 + 2);
    for modifier in &combo.modifiers {
        inputs.push(key_input_for(modifier.vk(), modifier.extended(), false));
    }
    inputs.push(key_input_for(combo.key.vk, combo.key.extended, false));
    inputs.push(key_input_for(combo.key.vk, combo.key.extended, true));
    for modifier in combo.modifiers.iter().rev() {
        inputs.push(key_input_for(modifier.vk(), modifier.extended(), true));
    }
    inputs
}

/// Press modifiers down, tap the key, then release the modifiers in reverse.
fn press_combo(combo: &KeyCombo) -> Result<(), String> {
    send_inputs(&combo_inputs(combo), "stisk klávesové zkratky")
}

fn send_key(spec: &KeySpec, keyup: bool) -> Result<(), String> {
    send_inputs(
        &[key_input_for(spec.vk, spec.extended, keyup)],
        if keyup {
            "uvolnění klávesy"
        } else {
            "stisk klávesy"
        },
    )
}

// ---------------------------------------------------------------------------
// Shell
// ---------------------------------------------------------------------------

fn open_target(target: &str) -> Result<(), String> {
    let operation = to_wide_nul("open");
    let file = to_wide_nul(target);
    // SAFETY: all strings are NUL-terminated UTF-16 buffers alive for the call;
    // null window / parameters / directory are explicitly allowed.
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            operation.as_ptr(),
            file.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    let code = result as isize;
    if code > 32 {
        Ok(())
    } else {
        Err(format!(
            "nelze otevřít {target:?} (ShellExecuteW vrátil {code}, chyba Win32 {})",
            last_error()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pilot_lines::parse_line;

    fn executor(mode: Mode) -> WindowsExecutor {
        WindowsExecutor::new(mode, None).expect("executor")
    }

    fn run(executor: &mut WindowsExecutor, line: &str) -> Result<String, String> {
        let command = parse_line(line).expect("test line should parse");
        executor.execute(&command, line)
    }

    #[test]
    fn dry_run_never_posts_and_echoes_the_line() {
        let mut exec = executor(Mode::DryRun);
        for line in [
            "move 10 20",
            "click 100 200 right x2",
            "double 5 6",
            "drag 1 2 3 4",
            "scroll 960 540 0 -5",
            "type \"ahoj\"",
            "press ctrl+t",
            "open \"notepad\"",
            "circle 1 2 3",
            "arrow 1 2 3 4",
            "highlight 1 2 30 40",
            "clear",
            "wait 5000",
            "say \"Ahoj\"",
            "done \"Hotovo\"",
            "task add \"něco\"",
        ] {
            assert_eq!(run(&mut exec, line).unwrap(), format!("[dry-run] {line}"));
        }
        assert_eq!(exec.mode(), Mode::DryRun);
    }

    #[test]
    fn guide_refuses_actions_but_reports_ink_without_drawing() {
        let mut exec = executor(Mode::Guide);
        for line in [
            "move 1 2",
            "click 1 2",
            "double 1 2",
            "drag 1 2 3 4",
            "scroll 1 2 0 3",
            "type \"x\"",
            "press enter",
            "hold a",
            "release a",
            "hold mouse",
            "release mouse right",
            "open \"notepad\"",
            "press #3",
            "focus #2",
        ] {
            let err = run(&mut exec, line).unwrap_err();
            assert!(err.contains("Guide režim neprovádí akce"), "{line}: {err}");
        }
        for line in [
            "point 10 20 \"Tady\"",
            "circle 10 20 30",
            "arrow 1 2 3 4",
            "highlight 1 2 30 40",
            "clear",
        ] {
            assert_eq!(run(&mut exec, line).unwrap(), format!("[guide] {line}"));
        }
        // Pointing at an element without a snapshot is a stale reference.
        let err = run(&mut exec, "point #4").unwrap_err();
        assert_eq!(err, "Prvek #4 už na obrazovce není nebo se změnil.");
        assert_eq!(run(&mut exec, "wait 0").unwrap(), "[guide] wait 0");
    }

    #[test]
    fn background_refuses_raw_commands_with_clear_message() {
        let mut exec = executor(Mode::Background);
        for line in [
            "click 10 20",
            "move 1 2",
            "double 5 6",
            "drag 1 2 3 4",
            "scroll 1 2 0 3",
            "type \"x\"",
            "press ctrl+t",
            "open \"notepad\"",
            "hold a",
            "release mouse",
        ] {
            let err = run(&mut exec, line).unwrap_err();
            assert!(
                err.contains("Background režim ovládá jen prvky #N přes UI Automation"),
                "{line}: {err}"
            );
            assert!(err.contains("--mode drive"), "{line}: {err}");
            assert!(err.contains("--mode dry-run"), "{line}: {err}");
        }
        assert_eq!(
            run(&mut exec, "circle 1 2 3").unwrap(),
            "[background] circle 1 2 3"
        );
        assert_eq!(run(&mut exec, "wait 0").unwrap(), "[background] wait 0");
        assert_eq!(run(&mut exec, "clear").unwrap(), "[background] clear");
    }

    #[test]
    fn background_error_mentions_bound_app() {
        let exec = WindowsExecutor::new(Mode::Background, Some("notepad".into())).unwrap();
        let err = exec.background_error();
        assert!(err.starts_with(
            "Background režim ovládá jen prvky #N přes UI Automation; souřadnicové příkazy použij --mode drive nebo --mode dry-run"
        ));
        assert!(err.contains("notepad"), "{err}");
    }

    #[test]
    fn element_commands_without_snapshot_report_stale_table() {
        // No snapshot was taken, so every #N must fail before any COM/UIA call.
        for mode in [Mode::Background, Mode::Drive] {
            let mut exec = executor(mode);
            for (line, index) in [("press #3", 3), ("focus #2", 2), ("type #1 \"text\"", 1)] {
                let err = run(&mut exec, line).unwrap_err();
                assert_eq!(
                    err,
                    format!("Prvek #{index} už na obrazovce není nebo se změnil."),
                    "{line} in {mode:?}"
                );
            }
        }
    }

    fn entry(index: u32, name: &str, is_password: bool) -> uia::SnapshotEntry {
        uia::SnapshotEntry {
            index,
            name: name.to_string(),
            role: "textové pole".to_string(),
            control_type: 50004, // UIA_EditControlTypeId
            is_password,
            runtime_id: vec![42, index as i32],
            rect: None,
        }
    }

    fn entry_with_rect(
        index: u32,
        name: &str,
        rect: Option<uia::ElementRect>,
    ) -> uia::SnapshotEntry {
        uia::SnapshotEntry {
            rect,
            ..entry(index, name, false)
        }
    }

    #[test]
    fn point_element_uses_snapshot_rect_center_and_reports_missing_rect() {
        for (mode, tag) in [(Mode::Guide, "guide"), (Mode::Drive, "ink")] {
            let mut exec = executor(mode);
            // Stale / missing element.
            let err = run(&mut exec, "point #2").unwrap_err();
            assert_eq!(err, "Prvek #2 už na obrazovce není nebo se změnil.");
            // Present element without a valid rectangle is reported clearly.
            exec.snapshot = ElementSnapshot {
                hwnd: 0,
                entries: vec![entry_with_rect(2, "Uložit", None)],
            };
            let err = run(&mut exec, "point #2").unwrap_err();
            assert!(err.contains("#2"), "{err}");
            assert!(err.contains("polohu"), "{err}");
            // Empty rectangle is treated as missing too.
            exec.snapshot = ElementSnapshot {
                hwnd: 0,
                entries: vec![entry_with_rect(
                    2,
                    "Uložit",
                    Some(uia::ElementRect {
                        left: 10,
                        top: 10,
                        right: 10,
                        bottom: 40,
                    }),
                )],
            };
            assert!(run(&mut exec, "point #2").is_err());
            // Valid rectangle draws at its centre (overlay is a no-op in unit tests).
            exec.snapshot = ElementSnapshot {
                hwnd: 0,
                entries: vec![entry_with_rect(
                    2,
                    "Uložit",
                    Some(uia::ElementRect {
                        left: 100,
                        top: 200,
                        right: 300,
                        bottom: 240,
                    }),
                )],
            };
            assert_eq!(
                run(&mut exec, "point #2 \"Uložit\"").unwrap(),
                format!("[{tag}] point #2 \"Uložit\"")
            );
            assert_eq!(run(&mut exec, "clear").unwrap(), format!("[{tag}] clear"));
        }
    }

    #[test]
    fn pointer_lane_point_has_a_clear_error_in_guide_and_drive() {
        for mode in [Mode::Guide, Mode::Drive] {
            let mut exec = executor(mode);
            let err = run(&mut exec, "point \"tlačítko Uložit\"").unwrap_err();
            assert_eq!(err, "Pointer lane není v této verzi dostupný");
        }
        // Dry-run still only echoes the line.
        let mut dry = executor(Mode::DryRun);
        assert_eq!(
            run(&mut dry, "point \"tlačítko Uložit\"").unwrap(),
            "[dry-run] point \"tlačítko Uložit\""
        );
        // Background leaves ink alone.
        let mut background = executor(Mode::Background);
        assert_eq!(
            run(&mut background, "point \"tlačítko Uložit\"").unwrap(),
            "[background] point \"tlačítko Uložit\""
        );
    }

    #[test]
    fn ink_geometry_commands_accept_all_shapes_in_guide_and_drive() {
        for (mode, tag) in [(Mode::Guide, "guide"), (Mode::Drive, "ink")] {
            let mut exec = executor(mode);
            for line in [
                "circle 100 200 30",
                "arrow 1 2 300 400",
                "highlight 10 20 300 200",
                "highlight 300 200 -50 -40",
                "clear",
            ] {
                assert_eq!(run(&mut exec, line).unwrap(), format!("[{tag}] {line}"));
            }
        }
    }

    #[test]
    fn held_release_plan_builds_keyup_and_mouseup_inputs() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            MOUSEEVENTF_LEFTUP, MOUSEEVENTF_RIGHTUP,
        };
        let actions = vec![
            HeldAction::MouseUp(Button::Right),
            HeldAction::KeyUp(HeldKey {
                vk: 0x41,
                extended: false,
            }),
        ];
        let inputs = release_inputs(&actions);
        assert_eq!(inputs.len(), 2);
        // SAFETY: reading the active union fields of inputs we just created.
        unsafe {
            assert_eq!(inputs[0].r#type, INPUT_MOUSE);
            assert_eq!(inputs[0].Anonymous.mi.dwFlags, MOUSEEVENTF_RIGHTUP);
            assert_ne!(inputs[0].Anonymous.mi.dwFlags, MOUSEEVENTF_LEFTUP);
            assert_eq!(inputs[1].r#type, INPUT_KEYBOARD);
            assert_eq!(inputs[1].Anonymous.ki.wVk, 0x41);
            assert_ne!(inputs[1].Anonymous.ki.dwFlags & KEYEVENTF_KEYUP, 0);
            // Every synthetic event carries the Pilot tag for the Esc watcher.
            assert_eq!(inputs[0].Anonymous.mi.dwExtraInfo, INJECTED_EXTRA_INFO);
            assert_eq!(inputs[1].Anonymous.ki.dwExtraInfo, INJECTED_EXTRA_INFO);
        }
        // Empty plan builds nothing and release_all on fresh executors is a no-op.
        assert!(release_inputs(&[]).is_empty());
        let mut exec = executor(Mode::Drive);
        exec.release_all();
        assert!(exec.held.is_empty());
    }

    #[test]
    fn password_elements_are_refused_in_every_acting_mode() {
        for mode in [Mode::Background, Mode::Drive] {
            let mut exec = executor(mode);
            exec.snapshot = ElementSnapshot {
                hwnd: 0,
                entries: vec![entry(1, "Heslo", true), entry(2, "Poznámka", false)],
            };
            for (line, index) in [("press #1", 1), ("focus #1", 1), ("type #1 \"tajné\"", 1)] {
                let err = run(&mut exec, line).unwrap_err();
                assert!(err.contains(&format!("#{index}")), "{line}: {err}");
                assert!(err.contains("heslem"), "{line}: {err}");
            }
            // Out-of-range index is reported as stale without touching UIA.
            let err = run(&mut exec, "press #9").unwrap_err();
            assert_eq!(err, "Prvek #9 už na obrazovce není nebo se změnil.");
        }
    }

    #[test]
    fn drive_ink_and_control_commands_do_not_post_input() {
        let mut exec = executor(Mode::Drive);
        assert_eq!(
            run(&mut exec, "circle 1 2 3").unwrap(),
            "[ink] circle 1 2 3"
        );
        assert_eq!(
            run(&mut exec, "point 10 20 \"Tady\"").unwrap(),
            "[ink] point 10 20 \"Tady\""
        );
        assert_eq!(run(&mut exec, "clear").unwrap(), "[ink] clear");
        assert_eq!(run(&mut exec, "wait 0").unwrap(), "[drive] wait 0");
        assert_eq!(
            run(&mut exec, "note \"bez soli\"").unwrap(),
            "[drive] note \"bez soli\""
        );
        assert_eq!(
            run(&mut exec, "task add \"koupit mléko\"").unwrap(),
            "[drive] task add \"koupit mléko\""
        );
        assert_eq!(
            run(&mut exec, "say \"Ahoj\"").unwrap(),
            "[drive] say \"Ahoj\""
        );
    }

    #[test]
    fn key_inputs_are_built_for_combos_and_unicode_text() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN,
        };
        // Left-hand modifier virtual keys must translate to scan codes so the
        // generated KEYBDINPUT events are complete.
        for vk in [VK_LCONTROL, VK_LSHIFT, VK_LMENU, VK_LWIN, VK_RETURN, VK_TAB] {
            assert_ne!(vk_scan(vk), 0, "no scan code for vk {vk:#x}");
        }

        // The combo builder emits modifier downs, key down/up, modifier ups.
        let combo = keys::parse_key_combo("ctrl+shift+a").unwrap();
        let inputs = combo_inputs(&combo);
        assert_eq!(inputs.len(), 6);
        // SAFETY: reading the active union field of inputs we just created as
        // keyboard events is valid.
        unsafe {
            let key = |i: usize| &inputs[i].Anonymous.ki;
            for input in &inputs {
                assert_eq!(input.r#type, INPUT_KEYBOARD);
            }
            assert_eq!(key(0).wVk, VK_LCONTROL);
            assert_eq!(key(0).dwFlags & KEYEVENTF_KEYUP, 0);
            assert_eq!(key(1).wVk, VK_LSHIFT);
            assert_eq!(key(1).dwFlags & KEYEVENTF_KEYUP, 0);
            assert_eq!(key(2).dwFlags & KEYEVENTF_KEYUP, 0);
            assert_ne!(key(3).dwFlags & KEYEVENTF_KEYUP, 0);
            assert_eq!(key(4).wVk, VK_LSHIFT);
            assert_ne!(key(4).dwFlags & KEYEVENTF_KEYUP, 0);
            assert_eq!(key(5).wVk, VK_LCONTROL);
            assert_ne!(key(5).dwFlags & KEYEVENTF_KEYUP, 0);
        }

        // A lone modifier (press win) is a plain key tap: down + up, extended.
        let tap = keys::parse_key_combo("win").unwrap();
        let inputs = combo_inputs(&tap);
        assert_eq!(inputs.len(), 2);
        // SAFETY: reading the active union field of inputs we just created as
        // keyboard events is valid.
        unsafe {
            assert_eq!(inputs[0].Anonymous.ki.wVk, VK_LWIN);
            assert_eq!(inputs[0].Anonymous.ki.dwFlags & KEYEVENTF_KEYUP, 0);
            assert_ne!(inputs[0].Anonymous.ki.dwFlags & KEYEVENTF_EXTENDEDKEY, 0);
            assert_eq!(inputs[1].Anonymous.ki.wVk, VK_LWIN);
            assert_ne!(inputs[1].Anonymous.ki.dwFlags & KEYEVENTF_KEYUP, 0);
        }

        // Unicode typing sends each UTF-16 code unit as UNICODE down/up.
        let inputs = text_inputs("ě\nA");
        // ě -> 2 events, \n -> 2 (VK_RETURN), A -> 2.
        assert_eq!(inputs.len(), 6);
        // SAFETY: reading the active union field of inputs we just created.
        unsafe {
            let key = |i: usize| &inputs[i].Anonymous.ki;
            assert_eq!(key(0).wScan, 0x011B); // 'ě'
            assert_eq!(key(0).wVk, 0);
            assert_eq!(key(0).dwFlags, KEYEVENTF_UNICODE);
            assert_eq!(key(1).dwFlags, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP);
            assert_eq!(key(2).wVk, VK_RETURN);
            assert_eq!(key(2).dwFlags & KEYEVENTF_UNICODE, 0);
            assert_eq!(key(3).dwFlags & KEYEVENTF_KEYUP, KEYEVENTF_KEYUP);
            assert_eq!(key(4).wScan, b'A' as u16);
            assert_eq!(key(5).dwFlags, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP);
        }

        // A surrogate pair (emoji) yields four UNICODE events.
        let inputs = text_inputs("😀");
        assert_eq!(inputs.len(), 4);
        // SAFETY: reading the active union field of inputs we just created.
        unsafe {
            assert_eq!(inputs[0].Anonymous.ki.wScan, 0xD83D);
            assert_eq!(inputs[2].Anonymous.ki.wScan, 0xDE00);
        }
    }

    #[test]
    fn scroll_deltas_are_clamped_and_do_not_overflow() {
        let delta = WHEEL_DELTA as i32;
        assert_eq!(scroll_delta_units(0), 0);
        assert_eq!(scroll_delta_units(3), 3 * delta);
        assert_eq!(scroll_delta_units(-3), -3 * delta);
        assert_eq!(scroll_delta_units(120), 120 * delta);
        assert_eq!(scroll_delta_units(-120), -120 * delta);
        assert_eq!(scroll_delta_units(121), 120 * delta);
        assert_eq!(scroll_delta_units(-121), -120 * delta);
        assert_eq!(scroll_delta_units(i32::MAX), 120 * delta);
        assert_eq!(scroll_delta_units(i32::MIN), -120 * delta);
        // Negative deltas survive the u32 wire encoding bit-for-bit.
        assert_eq!(scroll_delta_units(-1) as u32, (-delta) as u32);
    }

    #[test]
    fn element_info_carries_valid_rect_only() {
        let mut base = entry(3, "Send", false);
        base.rect = None;
        assert_eq!(element_info_from_entry(&base).rect, None);

        base.rect = Some(uia::ElementRect {
            left: 10,
            top: 20,
            right: 10,
            bottom: 50,
        });
        assert_eq!(element_info_from_entry(&base).rect, None);

        base.rect = Some(uia::ElementRect {
            left: 10,
            top: 20,
            right: 110,
            bottom: 60,
        });
        let info = element_info_from_entry(&base);
        assert_eq!(info.rect, Some(ElementRect::new(10, 20, 100, 40)));
        assert_eq!(info.index, 3);
        assert_eq!(info.name, "Send");
        assert_eq!(info.role, "textové pole");
        assert!(!info.is_password);
    }

    #[test]
    fn mode_can_be_switched() {
        let mut exec = executor(Mode::DryRun);
        exec.set_mode(Mode::Guide);
        assert_eq!(exec.mode(), Mode::Guide);
        exec.set_mode(Mode::Drive);
        assert_eq!(exec.mode(), Mode::Drive);
        // Non-posting command to confirm the Drive path is active: with an
        // empty snapshot it fails as stale before any UIA/COM call.
        assert!(run(&mut exec, "press #1").is_err());
        exec.set_mode(Mode::Background);
        assert_eq!(exec.mode(), Mode::Background);
        assert!(run(&mut exec, "click 1 2").is_err());
    }
}
